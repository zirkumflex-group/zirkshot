//! Zirkshot: tray-resident screenshot tool. While idle the process is one
//! hidden window with a hotkey and a tray icon; nothing graphical is loaded
//! until a capture starts.

#![windows_subsystem = "windows"]

mod capture;
mod clipboard;
mod cursor;
mod draw;
mod geometry;
mod hotkey;
mod http;
mod ink;
mod install;
mod instance;
mod overlay;
mod pin;
mod registry;
mod save;
mod selection;
mod theme;
mod toolbar;
mod tray;
mod update;

use std::ffi::OsString;
use std::io::Write;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Shell::{
    KNOWN_FOLDER_FLAG, NIN_BALLOONUSERCLICK, SHGetKnownFolderPath,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::GUID;

use crate::hotkey::{Hotkey, Notice, Start, start_notice};
use crate::instance::Claim;

const WM_APP_TRAY: u32 = WM_APP + 1;
const WM_APP_CAPTURE: u32 = WM_APP + 2;
/// Sent by `--update-check` once it has put a newer exe in place.
const WM_APP_UPDATED: u32 = WM_APP + 3;
/// Sent when Zirkshot is started again while it runs.
const WM_APP_HELLO: u32 = WM_APP + 4;
/// Sent by `--update-check` when it could not find out or install the update.
const WM_APP_UPDATE_FAILED: u32 = WM_APP + 5;
const UPDATE_TIMER: usize = 1;
const RESTART_TIMER: usize = 2;
const TRAY_TIMER: usize = 3;
const HOTKEY_TIMER: usize = 4;
const CAPTURE_TIMER: usize = 5;
const FIRST_CHECK_MS: u32 = 30_000;
const RESTART_RETRY_MS: u32 = 60_000;
const TRAY_RETRY_MS: u32 = 5_000;
/// While the user is in the Windows settings to free PrintScreen: 2 minutes.
const HOTKEY_RETRY_MS: u32 = 2_000;
const HOTKEY_RETRIES: u32 = 60;
/// The chosen item of the tray menu fades out in this time.
const MENU_FADE_MS: u32 = 400;

/// The message Explorer broadcasts when the taskbar is (re)created.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
/// Our executable's path, read at start: an update renames the running file
/// to `.old` and puts the new version at this path.
static EXE: OnceLock<PathBuf> = OnceLock::new();
/// The tray menu runs its own message loop, which still delivers timers.
static MENU_OPEN: AtomicBool = AtomicBool::new(false);
/// `CAPTURE_TIMER` runs.
static CAPTURE_PENDING: AtomicBool = AtomicBool::new(false);
/// A newer exe is in place and this process only waits to restart.
static UPDATED: AtomicBool = AtomicBool::new(false);
static UPDATE_CHECKS: Mutex<update::Schedule> = Mutex::new(update::Schedule::new());
/// How often `HOTKEY_TIMER` still tries for PrintScreen.
static HOTKEY_RETRIES_LEFT: AtomicU32 = AtomicU32::new(0);
/// What to tell the user as soon as there is a tray icon to tell it from.
static START_NOTICE: Mutex<Option<Notice>> = Mutex::new(None);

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

fn windows_dir() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| r"C:\Windows".into(), PathBuf::from)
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

/// Puts the icon in the tray or updates it, trying again later when Explorer
/// is not ready.
fn show_tray_icon(window: HWND) {
    let tip = match hotkey::active().name() {
        Some(name) => format!("Zirkshot ({name})"),
        None => "Zirkshot (no hotkey)".to_owned(),
    };
    if !tray::add(window, WM_APP_TRAY, &tip) {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(window, TRAY_TIMER, TRAY_RETRY_MS, None) };
        return;
    }
    // SAFETY: a timer of our own window, which may not be set.
    unsafe { KillTimer(window, TRAY_TIMER) };
    // Taken out first: Explorer's messages can come in while it is asked to
    // show the notification, and lead back here.
    let notice = START_NOTICE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(notice) = notice {
        let clickable = notice.explains.is_some();
        if tray::show_notification(window, notice.title, &notice.text, clickable) {
            notice.shown();
        }
    }
}

/// Tries for a better hotkey than the active one, and shows the result in the
/// tooltip.
fn upgrade_hotkey(window: HWND) {
    if hotkey::upgrade(window) {
        show_tray_icon(window);
    }
}

/// The user clicked the notification that explains the hotkey: opens the
/// Windows setting, and tries for PrintScreen while they are there.
fn free_print_screen(window: HWND) {
    hotkey::open_windows_setting();
    HOTKEY_RETRIES_LEFT.store(HOTKEY_RETRIES, Relaxed);
    // SAFETY: a timer on our own window.
    unsafe { SetTimer(window, HOTKEY_TIMER, HOTKEY_RETRY_MS, None) };
}

fn retry_hotkey(window: HWND) {
    upgrade_hotkey(window);
    let left = HOTKEY_RETRIES_LEFT.load(Relaxed).saturating_sub(1);
    HOTKEY_RETRIES_LEFT.store(left, Relaxed);
    let done = hotkey::active() == Hotkey::PrintScreen;
    if done || left == 0 {
        // SAFETY: a timer of our own window.
        unsafe { KillTimer(window, HOTKEY_TIMER) };
    }
    if done {
        let how = hotkey::active().how_to_capture();
        tray::notify(window, "Zirkshot uses PrintScreen now", how);
    }
}

/// Appends one line to the file named by `ZIRKSHOT_TRACE`, an absolute path,
/// if set.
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

/// Captures once the tray menu has faded out, or it would be in the picture.
fn capture_after_menu(window: HWND) {
    CAPTURE_PENDING.store(true, Relaxed);
    // SAFETY: a timer on our own window.
    if unsafe { SetTimer(window, CAPTURE_TIMER, MENU_FADE_MS, None) } == 0 {
        start_capture(window, None);
    }
}

/// `previous` is the window the user was working in, when that is known.
fn start_capture(window: HWND, previous: Option<HWND>) {
    if CAPTURE_PENDING.swap(false, Relaxed) {
        // SAFETY: a timer of our own window. This is the capture it is for.
        unsafe { KillTimer(window, CAPTURE_TIMER) };
    }
    // Before the overlay is open and in the foreground.
    let upgraded = hotkey::upgrade(window);
    let auto_close = std::env::var("ZIRKSHOT_AUTOCLOSE_MS")
        .ok()
        .and_then(|value| value.parse().ok());
    if let Some(timing) = overlay::open(window, previous, auto_close) {
        trace(&timing);
    }
    if upgraded {
        show_tray_icon(window);
    }
}

/// Starts `zirkshot.exe --update-check`, which does the network work in its
/// own process so none of it stays in this one, and schedules the next check.
fn start_update_check(window: HWND) {
    let next = with_schedule(update::Schedule::started);
    // SAFETY: re-arms our own window's timer.
    unsafe { SetTimer(window, UPDATE_TIMER, next, None) };
    if Command::new(exe()).arg("--update-check").spawn().is_err() {
        update_check_failed(window);
    }
}

fn update_check_failed(window: HWND) {
    // After an update there are no more checks.
    if UPDATED.load(Relaxed) {
        return;
    }
    if let Some(retry) = with_schedule(update::Schedule::failed) {
        // SAFETY: re-arms our own window's timer.
        unsafe { SetTimer(window, UPDATE_TIMER, retry, None) };
    }
}

fn with_schedule<R>(change: impl FnOnce(&mut update::Schedule) -> R) -> R {
    change(&mut UPDATE_CHECKS.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Restarts into the updated exe unless a capture, a pin or the tray menu is
/// open or a capture about to start (a restart would lose them) or a file is
/// still being written.
fn restart_if_idle(window: HWND) {
    let busy = overlay::is_open()
        || pin::count() > 0
        || MENU_OPEN.load(Relaxed)
        || CAPTURE_PENDING.load(Relaxed)
        || save::in_progress();
    if busy {
        return;
    }
    if instance::start_successor(exe(), "--updated").is_ok() {
        // SAFETY: destroying our own window ends the message loop and the process.
        unsafe { DestroyWindow(window) };
    }
}

fn show_tray_menu(window: HWND) {
    // Before the menu takes the foreground.
    upgrade_hotkey(window);
    let start_with_windows = install::starts_with_windows();
    MENU_OPEN.store(true, Relaxed);
    let chosen = tray::show_menu(
        window,
        &update::version_label(),
        hotkey::active().name(),
        pin::count() > 0,
        start_with_windows,
    );
    MENU_OPEN.store(false, Relaxed);
    match chosen {
        Some(tray::COMMAND_CAPTURE) => capture_after_menu(window),
        Some(tray::COMMAND_CLOSE_PINS) => pin::close_all(),
        Some(tray::COMMAND_START_WITH_WINDOWS) => {
            if let Err(error) = install::set_start_with_windows(exe(), !start_with_windows) {
                tray::notify(
                    window,
                    "Zirkshot could not change the startup setting",
                    &error,
                );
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
        WM_HOTKEY => {
            // SAFETY: no arguments, no preconditions.
            let previous = unsafe { GetForegroundWindow() };
            start_capture(window, (!previous.is_null()).then_some(previous));
        }
        WM_APP_CAPTURE => start_capture(window, None),
        WM_APP_TRAY => match lparam as u32 {
            WM_LBUTTONUP => {
                start_capture(window, None);
                overlay::opened_by_click();
            }
            WM_RBUTTONUP => show_tray_menu(window),
            NIN_BALLOONUSERCLICK if tray::take_click() => free_print_screen(window),
            _ => {}
        },
        WM_APP_HELLO => {
            let how = hotkey::active().how_to_capture();
            tray::notify(window, "Zirkshot is running", how);
        }
        WM_TIMER if wparam == UPDATE_TIMER => {
            upgrade_hotkey(window);
            start_update_check(window);
        }
        WM_TIMER if wparam == RESTART_TIMER => restart_if_idle(window),
        WM_TIMER if wparam == TRAY_TIMER => show_tray_icon(window),
        WM_TIMER if wparam == HOTKEY_TIMER => retry_hotkey(window),
        WM_TIMER if wparam == CAPTURE_TIMER => start_capture(window, None),
        WM_APP_UPDATE_FAILED => update_check_failed(window),
        WM_APP_UPDATED => {
            UPDATED.store(true, Relaxed);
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
            hotkey::unregister(window);
            // SAFETY: ending our own loop.
            unsafe { PostQuitMessage(0) };
        }
        // Windows is shutting down or the user signs out: the process may be
        // ended as soon as this returns.
        WM_ENDSESSION if wparam != 0 => save::finish(),
        // Perhaps the one that gives PrintScreen to the Snipping Tool.
        WM_SETTINGCHANGE => {
            upgrade_hotkey(window);
            // SAFETY: forwarding the message unchanged.
            return unsafe { DefWindowProcW(window, message, wparam, lparam) };
        }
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
        Err(error) => {
            // Visible only when started from a terminal.
            eprintln!("Zirkshot update check: {error}");
            instance::post(WM_APP_UPDATE_FAILED);
        }
    }
}

/// `--self-test`: whether this exe starts at all, which takes every DLL it is
/// linked to. Stay clear of anything that shows or changes something here.
fn self_test() {
    overlay::register_class();
    pin::register_class();
    tray::app_icon();
}

/// Zirkshot was started while another one runs.
fn second_start(exe: &Path, arguments: &[String]) {
    let flag = |name: &str| arguments.iter().any(|argument| argument == name);
    if flag("--capture") {
        return instance::post(WM_APP_CAPTURE);
    }
    // The start after an install or update is not the user's. And while the
    // other one is still starting, say at its question whether to install it,
    // there is nobody to talk to.
    if flag("--replaces") || !instance::is_running() {
        return;
    }
    let installer = update::is_release() && !install::is_installed_copy(exe);
    if !(installer && install::offer(exe, true)) {
        instance::post(WM_APP_HELLO);
    }
}

/// Creates the main window. It is never shown, but not a message-only window:
/// those get no broadcasts, and without `TaskbarCreated` the tray icon would
/// be gone for good once Explorer restarts.
fn create_window() -> HWND {
    let class = wide(instance::CLASS_NAME);
    // SAFETY: registers a class and creates a hidden window on this thread.
    unsafe {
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
    }
}

fn main() {
    let exe = exe();
    // A process keeps its current folder from being deleted or renamed, and
    // passes it on to those it starts.
    let _ = std::env::set_current_dir(windows_dir().join("System32"));
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| arguments.iter().any(|argument| argument == name);
    // Must happen before any window exists, so coordinates are physical pixels.
    // SAFETY: a process-wide setting with no pointers involved.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    if flag(update::SELF_TEST) {
        return self_test();
    }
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
    match instance::claim() {
        Claim::Ours => {}
        Claim::Taken => return second_start(exe, &arguments),
        Claim::Elevated => return install::report("Zirkshot is already running as administrator."),
    }
    let mut start = if flag("--updated") {
        Start::Updated
    } else if flag("--installed") {
        Start::Installed {
            starts_with_windows: install::starts_with_windows(),
        }
    } else {
        Start::Quiet
    };
    if update::is_release() {
        if install::is_installed_copy(exe) {
            let _ = install::register(exe);
        } else if start != Start::Updated {
            // Not after an update: nobody expects a question then, and there
            // would be no hotkey until it is answered.
            if install::offer(exe, false) {
                return;
            }
            start = Start::NotInstalled;
        }
    }
    overlay::register_class();
    pin::register_class();
    let window = create_window();
    if window.is_null() {
        return;
    }
    let hotkey = hotkey::register(window);
    let notice = start_notice(start, hotkey, &update::version_label());
    *START_NOTICE.lock().unwrap_or_else(PoisonError::into_inner) = notice;
    show_tray_icon(window);
    if update::is_release() {
        // SAFETY: a timer on our own window.
        unsafe { SetTimer(window, UPDATE_TIMER, FIRST_CHECK_MS, None) };
    }
    if flag("--capture") {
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
