//! Freezes every monitor with GDI BitBlt, one thread per monitor.

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::core::BOOL;

use crate::geometry::Rect;

/// A frozen monitor: the captured image and a darkened copy, each a DIB
/// section selected into its own memory DC so painting is a plain BitBlt.
pub struct Shot {
    pub rect: Rect,
    pub bright: Surface,
    pub dim: Surface,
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
    /// An uninitialised surface, e.g. for composing frames off-screen.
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
            let r = *rect;
            (*(data as *mut Vec<Rect>)).push(Rect {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            });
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
        for (out, pixel) in target.iter_mut().zip(source) {
            *out = (pixel >> 1) & 0x007F_7F7F;
        }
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

/// Captures all monitors at the same moment. Monitors that fail are skipped.
pub fn capture_all() -> Vec<Shot> {
    let rects = monitor_rects();
    let raws: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = rects
            .iter()
            .map(|&rect| scope.spawn(move || capture_monitor(rect)))
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().ok().flatten())
            .collect()
    });
    rects
        .into_iter()
        .zip(raws)
        .filter_map(|(rect, raw)| {
            let (bright, dim) = raw?;
            let (width, height) = (rect.width(), rect.height());
            Some(Shot {
                rect,
                bright: into_surface(bright, width, height),
                dim: into_surface(dim, width, height),
            })
        })
        .collect()
}
