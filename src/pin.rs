//! Pinned captures: borderless windows that keep a capture on top of every
//! other window, pixel for pixel, starting where it was taken. Dragging one
//! anywhere moves it; Esc closes the one that has the keyboard focus.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::draw::colorref;
use crate::geometry::{Image, Rect};
use crate::selection::px;
use crate::wide;

const CLASS_NAME: &str = "ZirkshotPin";
/// The frame around the image, as 0xRRGGBB and in DIPs.
const BORDER_COLOUR: u32 = 0x00A0FF;
const BORDER: f32 = 1.0;

struct Pin {
    window: HWND,
    image: Image,
    border: i32,
}

thread_local! {
    static PINS: RefCell<Vec<Pin>> = const { RefCell::new(Vec::new()) };
}

pub fn register_class() {
    let class = wide(CLASS_NAME);
    // SAFETY: plain window class registration; the strings outlive the call.
    unsafe {
        let definition = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(std::ptr::null()),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&definition);
    }
}

/// Shows `image` on top of everything with its top-left pixel at `at` (in
/// virtual-desktop pixels), inside a thin frame sized for `scale`, and gives
/// it the keyboard focus so Esc closes it straight away.
pub fn open(image: Image, at: (i32, i32), scale: f32) {
    let border = px(BORDER, scale).max(1);
    let width = image.width as i32 + 2 * border;
    let height = image.height as i32 + 2 * border;
    let class = wide(CLASS_NAME);
    let title = wide("Zirkshot pin");
    // SAFETY: the class is registered; the strings outlive the call.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            at.0 - border,
            at.1 - border,
            width,
            height,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return;
    }
    PINS.with_borrow_mut(|pins| {
        pins.push(Pin {
            window,
            image,
            border,
        })
    });
    // SAFETY: our own window, created above; no borrow of PINS is held while
    // these calls send messages to it.
    unsafe {
        // No fade-in: the pin replaces the overlay showing the same pixels.
        let disabled: i32 = 1;
        DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &disabled as *const i32 as *const _,
            size_of::<i32>() as u32,
        );
        ShowWindow(window, SW_SHOW);
        UpdateWindow(window);
        SetForegroundWindow(window);
    }
}

pub fn close_all() {
    let windows: Vec<HWND> = PINS.with_borrow(|pins| pins.iter().map(|pin| pin.window).collect());
    for window in windows {
        // SAFETY: our own windows; each removes itself from PINS when destroyed.
        unsafe { DestroyWindow(window) };
    }
}

/// The frame and the image, each pixel drawn once.
fn draw(dc: HDC, pin: &Pin) {
    let (width, height) = (pin.image.width as i32, pin.image.height as i32);
    let border = pin.border;
    let (outer_width, outer_height) = (width + 2 * border, height + 2 * border);
    let sides = [
        Rect {
            left: 0,
            top: 0,
            right: outer_width,
            bottom: border,
        },
        Rect {
            left: 0,
            top: border + height,
            right: outer_width,
            bottom: outer_height,
        },
        Rect {
            left: 0,
            top: border,
            right: border,
            bottom: border + height,
        },
        Rect {
            left: border + width,
            top: border,
            right: outer_width,
            bottom: border + height,
        },
    ];
    // SAFETY: `info` describes `pin.image.pixels` exactly (32-bit top-down
    // rows of `width` pixels); the brush is ours and deleted after use.
    unsafe {
        let brush = CreateSolidBrush(colorref(BORDER_COLOUR));
        for side in sides {
            let side = RECT {
                left: side.left,
                top: side.top,
                right: side.right,
                bottom: side.bottom,
            };
            FillRect(dc, &side, brush);
        }
        DeleteObject(brush);
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height; // top-down
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        StretchDIBits(
            dc,
            border,
            border,
            width,
            height,
            0,
            0,
            width,
            height,
            pin.image.pixels.as_ptr() as *const _,
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}

fn paint(window: HWND) {
    // SAFETY: standard BeginPaint/EndPaint pairing on our window.
    unsafe {
        let mut paint: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(window, &mut paint);
        PINS.with_borrow(|pins| {
            if let Some(pin) = pins.iter().find(|pin| pin.window == window) {
                draw(dc, pin);
            }
        });
        EndPaint(window, &paint);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The whole pin is a caption: dragging anywhere moves it.
        WM_NCHITTEST => return HTCAPTION as LRESULT,
        WM_SETCURSOR => {
            // SAFETY: loading a shared system cursor; it is never freed.
            unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL)) };
            return 1;
        }
        // Double-clicking a caption would maximise the window; a right-click
        // would ask for a system menu it does not have.
        WM_NCLBUTTONDBLCLK | WM_NCRBUTTONUP | WM_CONTEXTMENU => return 0,
        // Keep the capture pixel for pixel on a monitor with another scale.
        WM_DPICHANGED => return 0,
        WM_PAINT => {
            paint(window);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_KEYDOWN if wparam as u16 == VK_ESCAPE => {
            // SAFETY: our own window.
            unsafe { DestroyWindow(window) };
            return 0;
        }
        WM_NCDESTROY => {
            PINS.with_borrow_mut(|pins| pins.retain(|pin| pin.window != window));
        }
        _ => {}
    }
    // SAFETY: forwarding unhandled messages unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
