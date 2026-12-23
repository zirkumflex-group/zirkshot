//! The one running Zirkshot: the single-instance mutex, its message window,
//! and handing over to a new process after an install or update. The new
//! process gets `--replaces <pid>` and waits for the old one to exit before it
//! takes the mutex.

use std::path::Path;
use std::process::Command;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HWND, WAIT_TIMEOUT,
};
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

#[derive(Debug, PartialEq)]
pub enum Claim {
    /// This process is the one Zirkshot.
    Ours,
    /// Another Zirkshot runs.
    Taken,
    /// Another Zirkshot runs as administrator. It gets no messages from here.
    Elevated,
}

/// Takes the single-instance mutex, held until this process exits.
pub fn claim() -> Claim {
    claim_named(MUTEX)
}

fn claim_named(mutex: &str) -> Claim {
    let name = wide(mutex);
    // SAFETY: creating a named mutex that lives until the process exits. The
    // error is read before anything else can change it.
    let (handle, error) = unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        (handle, GetLastError())
    };
    match error {
        ERROR_ALREADY_EXISTS => {
            // This process may stay a while to ask whether to install it. With
            // its handle it would keep the name taken, and the other Zirkshot
            // could not start again after an update.
            // SAFETY: the handle from above, not used again.
            unsafe { CloseHandle(handle) };
            Claim::Taken
        }
        ERROR_ACCESS_DENIED if handle.is_null() => Claim::Elevated,
        // Any other failure must not keep Zirkshot from starting.
        _ => Claim::Ours,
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

/// True when a Zirkshot runs that has got as far as creating its window.
pub fn is_running() -> bool {
    !window().is_null()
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
/// False when it still runs then.
pub fn close_running() -> bool {
    let running = window();
    if running.is_null() {
        return true;
    }
    let mut pid = 0;
    // SAFETY: `running` is another process's window; WM_CLOSE makes it
    // destroy itself, which ends that process.
    unsafe {
        GetWindowThreadProcessId(running, &mut pid);
        PostMessageW(running, WM_CLOSE, 0, 0);
    }
    wait_for_exit(pid, 10_000)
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

/// False when the process still runs after `timeout_ms`.
fn wait_for_exit(pid: u32, timeout_ms: u32) -> bool {
    // SAFETY: a handle that may only wait, closed after the wait.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if process.is_null() {
            return true;
        }
        let result = WaitForSingleObject(process, timeout_ms);
        CloseHandle(process);
        result != WAIT_TIMEOUT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_can_be_claimed_once() {
        let name = format!("Local\\Zirkshot-test-{}", std::process::id());
        assert_eq!(claim_named(&name), Claim::Ours);
        assert_eq!(claim_named(&name), Claim::Taken);
    }

    #[test]
    fn a_refused_claim_does_not_keep_the_name_taken() {
        let name = format!("Local\\Zirkshot-test-refused-{}", std::process::id());
        // SAFETY: a mutex made and closed here.
        let first = unsafe { CreateMutexW(std::ptr::null(), 0, wide(&name).as_ptr()) };
        assert_eq!(claim_named(&name), Claim::Taken);
        // SAFETY: as above.
        unsafe { CloseHandle(first) };
        assert_eq!(claim_named(&name), Claim::Ours);
    }
}
