//! Zirkshot: tray-resident screenshot tool. While idle the process is one
//! hidden window with a hotkey and a tray icon; nothing graphical is loaded
//! until a capture starts.

#![windows_subsystem = "windows"]

mod capture;
mod clipboard;
mod cursor;
mod draw;
mod geometry;
mod http;
mod ink;
mod install;
mod instance;
mod overlay;
mod pin;
mod registry;
mod save;
mod selection;
mod tray;
mod update;

use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::RRF_RT_REG_DWORD;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SNAPSHOT,
};
use windows_sys::Win32::UI::Shell::{KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::GUID;

const HOTKEY_ID: i32 = 1;
const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_CAPTURE: u32 = WM_APP + 2;
/// Sent by `--update-check` once it has put a newer exe in place.
const WM_APP_UPDATED: u32 = WM_APP + 3;
const UPDATE_TIMER: usize = 1;
const RESTART_TIMER: usize = 2;
const TRAY_TIMER: usize = 3;
const FIRST_CHECK_MS: u32 = 30_000;
const CHECK_EVERY_MS: u32 = 6 * 60 * 60 * 1000;
const RESTART_RETRY_MS: u32 = 60_000;
const TRAY_RETRY_MS: u32 = 5_000;

/// The message Explorer broadcasts when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Which hotkey is active, as a `Hotkey` discriminant, for the tray tooltip.
static ACTIVE_HOTKEY: AtomicU32 = AtomicU32::new(Hotkey::None as u32);
/// Our executable's path, read at start: an update renames the running file
/// to `.old` and puts the new version at this path.
static EXE: OnceLock<PathBuf> = OnceLock::new();
/// The tray menu runs its own message loop, which still delivers timers.
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, PartialEq)]
enum Hotkey {
    PrintScreen,
    CtrlPrintScreen,
    None,
}

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// The value following the argument `name`.
fn argument_value<T: FromStr>(arguments: &[String], name: &str) -> Option<T> {
    let at = arguments.iter().position(|argument| argument == name)?;
    arguments.get(at + 1)?.parse().ok()
}

fn exe() -> &'static Path {
    EXE.get_or_init(|| std::env::current_exe().unwrap_or_default())
}

/// A known folder such as Pictures. With `KF_FLAG_DEFAULT` a folder that does
/// not exist is `None`; `KF_FLAG_DONT_VERIFY` returns its path anyway.
fn known_folder(id: &GUID, flags: KNOWN_FOLDER_FLAG) -> Option<PathBuf> {
    let mut path = std::ptr::null_mut();
    // SAFETY: the shell allocates `path`, which must be freed whether or not
    // the call succeeded; it is read only up to its terminating zero.
    unsafe {
        let status = SHGetKnownFolderPath(id, flags as u32, std::ptr::null_mut(), &mut path);
        let folder = (status >= 0 && !path.is_null()).then(|| {
            let length = (0..).take_while(|&at| *path.add(at) != 0).count();
            PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(
                path, length,
            )))
        });
        CoTaskMemFree(path as *const _);
        folder
    }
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
    let mut value = [0u8; 4];
    let key = "Control Panel\\Keyboard";
    let name = "PrintScreenKeyForSnippingEnabled";
    registry::read(key, name, RRF_RT_REG_DWORD, &mut value).is_some()
        && u32::from_le_bytes(value) == 1
}

/// Registers PrintScreen, or Ctrl+PrintScreen when PrintScreen is taken.
fn register_hotkey(window: HWND) -> Hotkey {
    let key = VK_SNAPSHOT as u32;
    // SAFETY: `window` is our main window.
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

/// Puts the icon in the tray, trying again later when Explorer is not ready.
fn show_tray_icon(window: HWND) {
    // SAFETY: a timer on our own window.
    unsafe {
        if tray::add(window, WM_APP_TRAY, tray_tip()) {
            KillTimer(window, TRAY_TIMER);
        } else {
            SetTimer(window, TRAY_TIMER, TRAY_RETRY_MS, None);
        }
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

/// Starts `zirkshot.exe --update-check`, which does the network work in its
/// own process so none of it stays in this one, and schedules the next check.
fn start_update_check(window: HWND) {
    // SAFETY: re-arms our own window's timer with the regular interval.
    unsafe { SetTimer(window, UPDATE_TIMER, CHECK_EVERY_MS, None) };
    let _ = Command::new(exe()).arg("--update-check").spawn();
}

/// Restarts into the updated exe unless a capture, a pin or the tray menu is
/// open (a restart would lose them).
fn restart_if_idle(window: HWND) {
    if overlay::is_open() || pin::any_open() || MENU_OPEN.load(Relaxed) {
        return;
    }
    if instance::start_successor(exe(), "--updated").is_ok() {
        // SAFETY: destroying our own window ends the message loop and the process.
        unsafe { DestroyWindow(window) };
    }
}

fn show_tray_menu(window: HWND) {
    let start_with_windows = install::starts_with_windows();
    MENU_OPEN.store(true, Relaxed);
    let chosen = tray::show_menu(window, &update::version_label(), start_with_windows);
    MENU_OPEN.store(false, Relaxed);
    match chosen {
        Some(tray::COMMAND_CAPTURE) => start_capture(window),
        Some(tray::COMMAND_START_WITH_WINDOWS) => {
            if let Err(error) = install::set_start_with_windows(exe(), !start_with_windows) {
                tray::notify(window, "Zirkshot", &error);
            }
        }
        // SAFETY: destroying our own window ends the message loop.
        Some(tray::COMMAND_QUIT) => unsafe {
            DestroyWindow(window);
        },
        _ => {}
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
            WM_RBUTTONUP => show_tray_menu(window),
            _ => {}
        },
        WM_TIMER if wparam == UPDATE_TIMER => start_update_check(window),
        WM_TIMER if wparam == RESTART_TIMER => restart_if_idle(window),
        WM_TIMER if wparam == TRAY_TIMER => show_tray_icon(window),
        WM_APP_UPDATED => {
            // No more checks; the restart is retried until nothing is open.
            // A restart destroys the window, and its timers with it.
            // SAFETY: timers of our own window.
            unsafe {
                KillTimer(window, UPDATE_TIMER);
                SetTimer(window, RESTART_TIMER, RESTART_RETRY_MS, None);
            }
            restart_if_idle(window);
        }
        WM_DESTROY => {
            overlay::close();
            pin::close_all();
            // The icon stays until then, so a failed save can still be reported.
            save::finish();
            tray::remove(window);
            // SAFETY: unregistering our own hotkey and ending our own loop.
            unsafe {
                UnregisterHotKey(window, HOTKEY_ID);
                PostQuitMessage(0);
            }
        }
        // Windows is shutting down or the user signs out: the process may be
        // ended as soon as this returns.
        WM_ENDSESSION if wparam != 0 => save::finish(),
        _ if message != 0 && message == TASKBAR_CREATED.load(Relaxed) => show_tray_icon(window),
        // SAFETY: forwarding unhandled messages unchanged.
        _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
    0
}

/// `--update-check`: installs a newer release and tells the running Zirkshot.
fn check_for_update() {
    match update::check_and_install(exe()) {
        Ok(true) => instance::post(WM_APP_UPDATED),
        Ok(false) => {}
        // Visible only when started from a terminal; the next check retries.
        Err(error) => eprintln!("Zirkshot update check: {error}"),
    }
}

fn main() {
    let exe = exe();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| arguments.iter().any(|argument| argument == name);
    // Must happen before any window exists, so coordinates are physical pixels.
    // SAFETY: a process-wide setting with no pointers involved.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if let Some(owner) = argument_value::<usize>(&arguments, save::DIALOG_ARGUMENT) {
        return save::run_dialog(owner as HWND);
    }
    if flag("--update-check") {
        return check_for_update();
    }
    if flag("--uninstall") {
        return install::uninstall();
    }
    instance::wait_for_predecessor(&arguments);
    update::clean_up(exe);
    let capture_requested = flag("--capture");
    if !instance::claim() {
        // Another Zirkshot runs; pass `--capture` on to it.
        if capture_requested {
            instance::post(WM_APP_CAPTURE);
        }
        return;
    }
    if update::is_release() {
        if install::is_installed_copy(exe) {
            let _ = install::register(exe);
        } else if install::offer(exe) {
            return;
        }
    }
    overlay::register_class();
    pin::register_class();
    let class = wide(instance::CLASS_NAME);
    // Never shown, but not a message-only window: those get no broadcasts, and
    // without `TaskbarCreated` the tray icon would be gone for good once
    // Explorer restarts.
    // SAFETY: registers a class and creates a hidden window on this thread.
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
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return;
    }
    let hotkey = register_hotkey(window);
    show_tray_icon(window);
    // The hotkey was explained when Zirkshot first started; an update restart
    // only says what it updated to.
    if flag("--updated") {
        let text = format!("Now running {}.", update::version_label());
        tray::notify(window, "Zirkshot was updated", &text);
    } else if hotkey != Hotkey::PrintScreen {
        explain_hotkey(window, hotkey);
    } else if flag("--installed") {
        tray::notify(
            window,
            "Zirkshot is installed",
            "It starts with Windows and keeps itself up to date. Press PrintScreen to capture.",
        );
    }
    if update::is_release() {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(window, UPDATE_TIMER, FIRST_CHECK_MS, None) };
    }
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
