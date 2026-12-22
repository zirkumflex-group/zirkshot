//! Notification-area icon, its menu and balloon notifications.

use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::wide;

const ICON_ID: u32 = 1;
/// The ID of the app icon that `build.rs` embeds in the executable.
const APP_ICON: u16 = 1;
pub const COMMAND_CAPTURE: usize = 1;
pub const COMMAND_QUIT: usize = 2;
pub const COMMAND_START_WITH_WINDOWS: usize = 3;

/// Copies `text` into a fixed-size UTF-16 field, truncated and zero-terminated.
fn copy_into(target: &mut [u16], text: &str) {
    let units: Vec<u16> = text.encode_utf16().take(target.len() - 1).collect();
    target[..units.len()].copy_from_slice(&units);
    target[units.len()] = 0;
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is plain data; zero is a valid starting value.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = ICON_ID;
    data
}

/// The app icon at the size of small icons, or the generic one when the
/// executable has none.
fn app_icon() -> HICON {
    // SAFETY: loads an icon of our own module by ID (MAKEINTRESOURCE). Shared
    // icons are kept by the system and never freed.
    unsafe {
        let icon = LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            APP_ICON as usize as *const u16,
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_SHARED,
        );
        if icon.is_null() {
            LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
        } else {
            icon
        }
    }
}

/// Adds the icon, or updates it when it is there already. `callback_message`
/// is sent to `window` for mouse events. False when Explorer did not take it,
/// which happens while it is busy starting up.
pub fn add(window: HWND, callback_message: u32, tip: &str) -> bool {
    let mut data = data(window);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = callback_message;
    copy_into(&mut data.szTip, tip);
    data.hIcon = app_icon();
    // SAFETY: the structure is fully initialised.
    unsafe { Shell_NotifyIconW(NIM_ADD, &data) != 0 || Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
}

pub fn remove(window: HWND) {
    // SAFETY: removing our own icon.
    unsafe { Shell_NotifyIconW(NIM_DELETE, &data(window)) };
}

pub fn notify(window: HWND, title: &str, text: &str) {
    let mut data = data(window);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_INFO;
    copy_into(&mut data.szInfoTitle, title);
    copy_into(&mut data.szInfo, text);
    // SAFETY: modifying our own icon with initialised data.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) };
}

/// Shows the menu at the mouse position and returns the chosen command.
/// `version` heads the menu; `start_with_windows` ticks that item.
pub fn show_menu(window: HWND, version: &str, start_with_windows: bool) -> Option<usize> {
    let title = format!("Zirkshot {version}");
    let tick = if start_with_windows { MF_CHECKED } else { 0 };
    // SAFETY: the menu is created, shown and destroyed here; `window` is ours.
    unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, wide(&title).as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, COMMAND_CAPTURE, wide("Capture").as_ptr());
        AppendMenuW(
            menu,
            MF_STRING | tick,
            COMMAND_START_WITH_WINDOWS,
            wide("Start with Windows").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, COMMAND_QUIT, wide("Quit").as_ptr());
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        // Needed so the menu closes when the user clicks elsewhere.
        SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            point.x,
            point.y,
            0,
            window,
            std::ptr::null(),
        );
        // Without this the menu can close at once the next time it is shown
        // (see the remarks on TrackPopupMenu).
        PostMessageW(window, WM_NULL, 0, 0);
        DestroyMenu(menu);
        (chosen > 0).then_some(chosen as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::copy_into;

    #[test]
    fn copy_into_truncates_and_terminates() {
        let mut field = [0xFFFFu16; 4];
        copy_into(&mut field, "abcdef");
        assert_eq!(field, [97, 98, 99, 0]);
        copy_into(&mut field, "x");
        assert_eq!(&field[..2], &[120, 0]);
    }
}
