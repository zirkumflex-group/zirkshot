//! Zirkshot: tray-resident screenshot tool. While idle the process is one
//! hidden message window with a hotkey and a tray icon; nothing graphical is
//! loaded until a capture starts.

#![windows_subsystem = "windows"]

mod capture;
mod clipboard;
mod cursor;
mod draw;
mod geometry;
mod ink;
mod overlay;
mod pin;
mod save;
mod selection;
mod tray;

use std::io::Write;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SNAPSHOT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS_NAME: &str = "ZirkshotMessageWindow";
const INSTANCE_MUTEX: &str = "Local\\Zirkshot.SingleInstance";
const HOTKEY_ID: i32 = 1;
const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_CAPTURE: u32 = WM_APP + 2;

/// The message Explorer broadcasts when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Which hotkey is active, as a `Hotkey` discriminant, for the tray tooltip.
static ACTIVE_HOTKEY: AtomicU32 = AtomicU32::new(Hotkey::None as u32);

#[derive(Clone, Copy, PartialEq)]
enum Hotkey {
    PrintScreen,
    CtrlPrintScreen,
    None,
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// Turns off the fade the desktop compositor plays when `window` appears.
fn disable_transitions(window: HWND) {
    let disabled: i32 = 1;
    // SAFETY: passes a pointer to an i32 and its size, as the attribute expects.
    unsafe {
        DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &disabled as *const i32 as *const _,
            size_of::<i32>() as u32,
        );
    }
}

fn tray_tip() -> &'static str {
    match ACTIVE_HOTKEY.load(Relaxed) {
        value if value == Hotkey::PrintScreen as u32 => "Zirkshot (PrintScreen)",
        value if value == Hotkey::CtrlPrintScreen as u32 => "Zirkshot (Ctrl+PrintScreen)",
        _ => "Zirkshot (no hotkey)",
    }
}

/// True when Windows itself opens the Snipping Tool on PrintScreen.
fn snipping_tool_owns_print_screen() -> bool {
    let mut value: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: reads one DWORD into `value`; all pointers are valid for the call.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide("Control Panel\\Keyboard").as_ptr(),
            wide("PrintScreenKeyForSnippingEnabled").as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut value as *mut u32 as *mut _,
            &mut size,
        )
    };
    status == 0 && value == 1
}

/// Registers PrintScreen, or Ctrl+PrintScreen when PrintScreen is taken.
fn register_hotkey(window: HWND) -> Hotkey {
    let key = VK_SNAPSHOT as u32;
    // SAFETY: `window` is our message window.
    let registered = |modifiers| unsafe { RegisterHotKey(window, HOTKEY_ID, modifiers, key) != 0 };
    let hotkey = if registered(MOD_NOREPEAT) {
        Hotkey::PrintScreen
    } else if registered(MOD_CONTROL | MOD_NOREPEAT) {
        Hotkey::CtrlPrintScreen
    } else {
        Hotkey::None
    };
    ACTIVE_HOTKEY.store(hotkey as u32, Relaxed);
    hotkey
}

/// Tells the user when the default hotkey could not be used. Windows does not
/// say who holds a hotkey, so the Snipping Tool is only named when its setting
/// is on.
fn explain_hotkey(window: HWND, hotkey: Hotkey) {
    let holder = if snipping_tool_owns_print_screen() {
        "Windows uses PrintScreen for the Snipping Tool (Settings > Accessibility > Keyboard)."
    } else {
        "Another program is using PrintScreen."
    };
    match hotkey {
        Hotkey::PrintScreen => {}
        Hotkey::CtrlPrintScreen => tray::notify(
            window,
            "Zirkshot uses Ctrl+PrintScreen",
            &format!("{holder} PrintScreen is tried again at the next start."),
        ),
        Hotkey::None => tray::notify(
            window,
            "Zirkshot has no hotkey",
            &format!("{holder} Ctrl+PrintScreen is taken too. Capture from the tray icon."),
        ),
    }
}

/// Appends one line to the file named by `ZIRKSHOT_TRACE`, if set.
fn trace(timing: &overlay::Timing) {
    let Some(path) = std::env::var_os("ZIRKSHOT_TRACE") else {
        return;
    };
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(
            file,
            "captured_ms={:.1} shown_ms={:.1}",
            timing.captured_ms, timing.shown_ms
        );
    }
}

fn start_capture(window: HWND) {
    let auto_close = std::env::var("ZIRKSHOT_AUTOCLOSE_MS")
        .ok()
        .and_then(|value| value.parse().ok());
    if let Some(timing) = overlay::open(window, auto_close) {
        trace(&timing);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_HOTKEY | WM_APP_CAPTURE => start_capture(window),
        WM_APP_TRAY => match lparam as u32 {
            WM_LBUTTONUP => start_capture(window),
            WM_RBUTTONUP => match tray::show_menu(window) {
                Some(tray::COMMAND_CAPTURE) => start_capture(window),
                // SAFETY: destroying our own window ends the message loop.
                Some(tray::COMMAND_QUIT) => unsafe {
                    DestroyWindow(window);
                },
                _ => {}
            },
            _ => {}
        },
        WM_DESTROY => {
            overlay::close();
            pin::close_all();
            tray::remove(window);
            // SAFETY: unregistering our own hotkey and ending our own loop.
            unsafe {
                UnregisterHotKey(window, HOTKEY_ID);
                PostQuitMessage(0);
            }
        }
        _ if message != 0 && message == TASKBAR_CREATED.load(Relaxed) => {
            tray::add(window, WM_APP_TRAY, tray_tip());
        }
        // SAFETY: forwarding unhandled messages unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

/// Returns true when another Zirkshot is already running; passes `--capture`
/// on to it.
fn hand_over_to_running_instance(capture_requested: bool) -> bool {
    // SAFETY: creating a named mutex that lives until the process exits.
    let exists = unsafe {
        CreateMutexW(std::ptr::null(), 0, wide(INSTANCE_MUTEX).as_ptr());
        GetLastError() == ERROR_ALREADY_EXISTS
    };
    if exists && capture_requested {
        // SAFETY: looking up the other instance's message window by class name.
        unsafe {
            let other = FindWindowExW(
                HWND_MESSAGE,
                std::ptr::null_mut(),
                wide(CLASS_NAME).as_ptr(),
                std::ptr::null(),
            );
            if !other.is_null() {
                PostMessageW(other, WM_APP_CAPTURE, 0, 0);
            }
        }
    }
    exists
}

fn main() {
    // Must happen before any window exists, so coordinates are physical pixels.
    // SAFETY: a process-wide setting with no pointers involved.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let capture_requested = std::env::args().any(|argument| argument == "--capture");
    if hand_over_to_running_instance(capture_requested) {
        return;
    }
    overlay::register_class();
    pin::register_class();
    let class = wide(CLASS_NAME);
    // SAFETY: registers a class and creates a message-only window on this thread.
    let window = unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let definition = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&definition);
        TASKBAR_CREATED.store(
            RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
            Relaxed,
        );
        CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return;
    }
    let hotkey = register_hotkey(window);
    tray::add(window, WM_APP_TRAY, tray_tip());
    explain_hotkey(window, hotkey);
    if capture_requested {
        // SAFETY: posting to our own window.
        unsafe { PostMessageW(window, WM_APP_CAPTURE, 0, 0) };
    }
    // SAFETY: the standard message loop for this thread.
    unsafe {
        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}
