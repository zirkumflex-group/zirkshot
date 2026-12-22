//! The one running Zirkshot: the single-instance mutex, its message window,
//! and handing over to a new process after an install or update. The new
//! process gets `--replaces <pid>` and waits for the old one to exit before it
//! takes the mutex.

use std::path::Path;
use std::process::Command;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowExW, GetWindowThreadProcessId, HWND_MESSAGE, PostMessageW,
    WM_CLOSE,
};

use crate::{argument_value, wide};

/// The class of the hidden main window every running Zirkshot has.
pub const CLASS_NAME: &str = "ZirkshotMessageWindow";
const MUTEX: &str = "Local\\Zirkshot.SingleInstance";

/// Takes the single-instance mutex, held until this process exits. False when
/// another Zirkshot already holds it.
pub fn claim() -> bool {
    // SAFETY: creating a named mutex that lives until the process exits.
    unsafe {
        CreateMutexW(std::ptr::null(), 0, wide(MUTEX).as_ptr());
        GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// The main window of the running Zirkshot, or null when none runs. Build 1
/// had a message-only window, which is looked up separately; it can still be
/// running when a newer exe has replaced it on disk.
fn window() -> HWND {
    let class = wide(CLASS_NAME);
    let find = |parent| {
        // SAFETY: looking up a window by class name.
        unsafe {
            FindWindowExW(
                parent,
                std::ptr::null_mut(),
                class.as_ptr(),
                std::ptr::null(),
            )
        }
    };
    let found = find(std::ptr::null_mut());
    if found.is_null() {
        find(HWND_MESSAGE)
    } else {
        found
    }
}

/// Posts `message` to the running Zirkshot, if there is one.
pub fn post(message: u32) {
    let running = window();
    if running.is_null() {
        return;
    }
    let mut pid = 0;
    // SAFETY: posting to the running instance's window.
    unsafe {
        // Windows lets the program the user just started take the foreground,
        // not one in the background. Pass that on, or the overlay opened by
        // `--capture` would not get the keyboard. Without the right to it this
        // fails, which does no harm.
        GetWindowThreadProcessId(running, &mut pid);
        AllowSetForegroundWindow(pid);
        PostMessageW(running, message, 0, 0);
    }
}

/// Asks the running Zirkshot to quit and waits up to 10 s for it to exit.
pub fn close_running() {
    let running = window();
    if running.is_null() {
        return;
    }
    let mut pid = 0;
    // SAFETY: `running` is another process's window; WM_CLOSE makes it
    // destroy itself, which ends that process.
    unsafe {
        GetWindowThreadProcessId(running, &mut pid);
        PostMessageW(running, WM_CLOSE, 0, 0);
    }
    wait_for_exit(pid, 10_000);
}

/// Starts `exe` to take over from this process. `notice` (`--installed` or
/// `--updated`) tells it which notification to show.
pub fn start_successor(exe: &Path, notice: &str) -> std::io::Result<()> {
    let pid = std::process::id().to_string();
    Command::new(exe)
        .args(["--replaces", &pid, notice])
        .spawn()
        .map(drop)
}

/// Waits up to 30 s for the process `--replaces` names, which may still be
/// exiting and holding the mutex.
pub fn wait_for_predecessor(arguments: &[String]) {
    if let Some(pid) = argument_value(arguments, "--replaces") {
        wait_for_exit(pid, 30_000);
    }
}

fn wait_for_exit(pid: u32, timeout_ms: u32) {
    // SAFETY: a handle that may only wait, closed after the wait.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            WaitForSingleObject(process, timeout_ms);
            CloseHandle(process);
        }
    }
}
