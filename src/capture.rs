//! Freezes every monitor with GDI BitBlt, one thread per monitor, and finds the
//! windows on them.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DWMWINDOWATTRIBUTE, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetClassNameW, GetWindowLongW, GetWindowRect, IsIconic,
    IsWindowVisible, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
};
use windows_sys::core::BOOL;

use crate::geometry::Rect;

/// A frozen monitor: the captured image, and the frame its window shows, which
/// starts out as a darkened copy of it. Each is a DIB section selected into its
/// own memory DC, so showing the frame is a plain BitBlt.
pub struct Shot {
    pub rect: Rect,
    pub bright: Surface,
    pub frame: Surface,
}

/// Fills `target` with a darkened copy of `source`.
pub fn darken(target: &mut [u32], source: &[u32]) {
    for (out, pixel) in target.iter_mut().zip(source) {
        *out = (pixel >> 1) & 0x007F_7F7F;
    }
}

/// A 32-bit top-down DIB section selected into its own memory DC.
pub struct Surface {
    pub dc: HDC,
    pub width: i32,
    pub height: i32,
    bitmap: HBITMAP,
    bits: *mut u32,
    len: usize,
}

impl Surface {
    /// A surface that nothing has been drawn on yet.
    pub fn new(width: i32, height: i32) -> Option<Surface> {
        let (bitmap, bits) = create_bitmap(width, height)?;
        let raw = RawBitmap {
            bitmap: bitmap as usize,
            bits: bits as usize,
        };
        Some(into_surface(raw, width, height))
    }

    pub fn pixels(&self) -> &[u32] {
        // SAFETY: `bits` points at `len` pixels owned by `bitmap`, which lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.bits, self.len) }
    }

    /// Call `GdiFlush` first when GDI has drawn into this surface.
    pub fn pixels_mut(&mut self) -> &mut [u32] {
        // SAFETY: as in `pixels`; `&mut self` makes this the only Rust view of them.
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.len) }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: both handles were created by this module and are not used after this.
        unsafe {
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

/// A DIB section that is not yet selected into a DC, so it can cross threads.
struct RawBitmap {
    bitmap: usize,
    bits: usize,
}

/// Where every monitor is on the virtual desktop.
pub fn monitor_rects() -> Vec<Rect> {
    unsafe extern "system" fn each(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: `data` is the Vec passed below and `rect` is valid during the callback.
        unsafe {
            (*(data as *mut Vec<Rect>)).push(Rect::from_win32(&*rect));
        }
        1
    }
    let mut rects: Vec<Rect> = Vec::new();
    // SAFETY: the callback only runs during this call and only touches `rects`.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(each),
            &mut rects as *mut _ as LPARAM,
        );
    }
    rects
}

/// Reads a window attribute from the compositor.
fn window_attribute<T: Default>(window: HWND, attribute: DWMWINDOWATTRIBUTE) -> Option<T> {
    let mut value = T::default();
    // SAFETY: `value` is plain data of the size given; the compositor writes no
    // more than that.
    let status = unsafe {
        DwmGetWindowAttribute(
            window,
            attribute as u32,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
        )
    };
    (status >= 0).then_some(value)
}

/// Whether a person sees `window` as one. Hidden and minimised windows are out,
/// and so are those on another virtual desktop (cloaked), those that let the
/// mouse through, overlays that never take the focus, and the desktop itself.
fn is_seen(window: HWND) -> bool {
    let mut class = [0u16; 16];
    // SAFETY: plain queries, which fail harmlessly when the window has gone;
    // `class` is as long as it is said to be.
    let (shown, style, length) = unsafe {
        (
            IsWindowVisible(window) != 0 && IsIconic(window) == 0,
            GetWindowLongW(window, GWL_EXSTYLE) as u32,
            GetClassNameW(window, class.as_mut_ptr(), class.len() as i32),
        )
    };
    let overlay = WS_EX_LAYERED | WS_EX_NOACTIVATE;
    if !shown || style & WS_EX_TRANSPARENT != 0 || style & overlay == overlay {
        return false;
    }
    let class = String::from_utf16_lossy(&class[..length.max(0) as usize]);
    class != "Progman"
        && class != "WorkerW"
        && window_attribute::<u32>(window, DWMWA_CLOAKED).unwrap_or(0) == 0
}

/// Where the windows a person sees are on the virtual desktop, topmost first.
pub fn window_rects() -> Vec<Rect> {
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
        if is_seen(window) {
            // Without the invisible border that is there for resizing.
            let bounds = window_attribute(window, DWMWA_EXTENDED_FRAME_BOUNDS);
            let rect = bounds.unwrap_or_else(|| {
                let mut rect = RECT::default();
                // SAFETY: writes into `rect`, or leaves it empty.
                unsafe { GetWindowRect(window, &mut rect) };
                rect
            });
            // SAFETY: `data` is the Vec passed below.
            unsafe { (*(data as *mut Vec<Rect>)).push(Rect::from_win32(&rect)) };
        }
        1
    }
    let mut rects: Vec<Rect> = Vec::new();
    // SAFETY: the callback only runs during this call and only touches `rects`.
    unsafe { EnumWindows(Some(each), &mut rects as *mut _ as LPARAM) };
    rects
}

/// Describes `width` by `height` pixels of 32 bits, top row first.
pub fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    // SAFETY: BITMAPINFO is plain data; zero is a valid starting value.
    let mut info: BITMAPINFO = unsafe { std::mem::zeroed() };
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = width;
    info.bmiHeader.biHeight = -height; // top-down
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    info.bmiHeader.biCompression = BI_RGB;
    info
}

fn create_bitmap(width: i32, height: i32) -> Option<(HBITMAP, *mut u32)> {
    let info = bitmap_info(width, height);
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: `info` describes a 32-bit top-down bitmap; GDI allocates the pixels.
    let bitmap = unsafe {
        CreateDIBSection(
            std::ptr::null_mut(),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        )
    };
    (!bitmap.is_null() && !bits.is_null()).then_some((bitmap, bits as *mut u32))
}

/// Captures one monitor and derives the darkened copy. Runs on a worker thread.
fn capture_monitor(rect: Rect) -> Option<(RawBitmap, RawBitmap)> {
    let (w, h) = (rect.width(), rect.height());
    let len = (w as usize) * (h as usize);
    let (bright, bright_bits) = create_bitmap(w, h)?;
    let Some((dim, dim_bits)) = create_bitmap(w, h) else {
        // SAFETY: `bright` was just created and is not selected anywhere.
        unsafe { DeleteObject(bright) };
        return None;
    };
    // SAFETY: the screen DC and memory DC are released before returning; both
    // pixel pointers are valid for `len` pixels.
    let copied = unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let memory = CreateCompatibleDC(screen);
        let previous = SelectObject(memory, bright);
        let ok = BitBlt(memory, 0, 0, w, h, screen, rect.left, rect.top, SRCCOPY);
        GdiFlush();
        SelectObject(memory, previous);
        DeleteDC(memory);
        ReleaseDC(std::ptr::null_mut(), screen);
        let source = std::slice::from_raw_parts(bright_bits, len);
        let target = std::slice::from_raw_parts_mut(dim_bits, len);
        darken(target, source);
        ok != 0
    };
    if !copied {
        // SAFETY: neither bitmap is selected into a DC any more.
        unsafe {
            DeleteObject(bright);
            DeleteObject(dim);
        }
        return None;
    }
    Some((
        RawBitmap {
            bitmap: bright as usize,
            bits: bright_bits as usize,
        },
        RawBitmap {
            bitmap: dim as usize,
            bits: dim_bits as usize,
        },
    ))
}

fn into_surface(raw: RawBitmap, width: i32, height: i32) -> Surface {
    // SAFETY: the bitmap came from `create_bitmap` with this size and is
    // selected into exactly this DC.
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        SelectObject(dc, raw.bitmap as HBITMAP);
        Surface {
            dc,
            width,
            height,
            bitmap: raw.bitmap as HBITMAP,
            bits: raw.bits as *mut u32,
            len: (width as usize) * (height as usize),
        }
    }
}

/// Captures the monitors at `rects`, all at the same moment, while this thread
/// does `meanwhile`. A monitor that fails gives `None`.
pub fn capture_all<T>(rects: &[Rect], meanwhile: impl FnOnce() -> T) -> (Vec<Option<Shot>>, T) {
    let (raws, done) = std::thread::scope(|scope| {
        let workers: Vec<_> = rects
            .iter()
            .map(|&rect| scope.spawn(move || capture_monitor(rect)))
            .collect();
        let done = meanwhile();
        let raws: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().ok().flatten())
            .collect();
        (raws, done)
    });
    let shots = rects.iter().zip(raws).map(|(&rect, raw)| {
        let (bright, dim) = raw?;
        let (width, height) = (rect.width(), rect.height());
        Some(Shot {
            rect,
            bright: into_surface(bright, width, height),
            frame: into_surface(dim, width, height),
        })
    });
    (shots.collect(), done)
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    use super::*;
    use crate::wide;

    /// Shows a window beyond every monitor, without activating it.
    fn show_window(at: Rect, style: WINDOW_EX_STYLE, class: &str) -> HWND {
        let class = wide(class);
        // SAFETY: a plain window of a system class, destroyed by the test.
        unsafe {
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW | style,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                at.left,
                at.top,
                at.width(),
                at.height(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!window.is_null());
            ShowWindow(window, SW_SHOWNA);
            window
        }
    }

    #[test]
    fn finds_the_windows_a_person_sees_topmost_first() {
        let desktop = monitor_rects()
            .iter()
            .fold(Rect::default(), |all, rect| all.union(rect));
        let beyond = (desktop.left - 3000, desktop.top - 3000);
        let place = |i: i32| Rect::from_points((0, 0), (150 + i, 90)).offset(beyond.0, beyond.1);
        let windows = [
            show_window(place(0), 0, "Static"),
            show_window(place(1), WS_EX_TOPMOST, "Static"),
            show_window(place(2), WS_EX_TRANSPARENT, "Static"),
            show_window(place(3), WS_EX_LAYERED | WS_EX_NOACTIVATE, "Static"),
            show_window(place(4), 0, "Static"),
        ];
        // SAFETY: our own window.
        unsafe { ShowWindow(windows[4], SW_HIDE) };
        let found = window_rects();
        for window in windows {
            // SAFETY: our own window.
            unsafe { DestroyWindow(window) };
        }
        let at = |i| found.iter().position(|&rect| rect == place(i));
        assert!(at(0).is_some() && at(1).is_some());
        assert!(at(1) < at(0), "the topmost one comes first");
        assert_eq!([at(2), at(3), at(4)], [None; 3]);
    }

    #[test]
    fn works_while_it_captures_and_reports_what_failed() {
        // Nothing can be captured in an area without pixels.
        let (shots, done) = capture_all(&[Rect::default()], || 7);
        assert_eq!(done, 7);
        assert_eq!(shots.len(), 1);
        assert!(shots[0].is_none());
    }
}
