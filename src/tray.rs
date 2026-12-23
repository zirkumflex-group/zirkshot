//! Notification-area icon, its menu and balloon notifications.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
use windows_sys::Win32::Foundation::{HWND, POINT};
use windows_sys::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows_sys::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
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
pub const COMMAND_CLOSE_PINS: usize = 4;
/// The first Windows build whose menus can be dark (Windows 10, 1903).
const DARK_MENU_BUILD: u32 = 18362;

/// Whether a click on the last notification leads somewhere.
static CLICKABLE: AtomicBool = AtomicBool::new(false);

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

/// The app icon at the size the taskbar shows icons, or the generic one when
/// the executable has none.
pub fn app_icon() -> HICON {
    // SAFETY: loads an icon of our own module by ID (MAKEINTRESOURCE). Shared
    // icons are kept by the system and never freed. Without a taskbar its
    // window is null, and the DPI 0.
    unsafe {
        // The taskbar's scale can change at any time; the size the system
        // gives without a DPI is that of the sign-in.
        let taskbar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
        let dpi = match GetDpiForWindow(taskbar) {
            0 => GetDpiForSystem(),
            dpi => dpi,
        };
        let icon = LoadImageW(
            GetModuleHandleW(std::ptr::null()),
            APP_ICON as usize as *const u16,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXSMICON, dpi),
            GetSystemMetricsForDpi(SM_CYSMICON, dpi),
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
    show_notification(window, title, text, false);
}

/// Shows a notification. With `clickable`, [`take_click`] then tells that a
/// click was on this one. False when Explorer did not take it.
pub fn show_notification(window: HWND, title: &str, text: &str, clickable: bool) -> bool {
    CLICKABLE.store(clickable, Relaxed);
    let mut data = data(window);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_INFO;
    copy_into(&mut data.szInfoTitle, title);
    copy_into(&mut data.szInfo, text);
    // SAFETY: modifying our own icon with initialised data.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) != 0 }
}

/// Whether the click the user just made on a notification leads somewhere.
pub fn take_click() -> bool {
    CLICKABLE.swap(false, Relaxed)
}

/// An entry of a popup menu.
pub enum Item<'a> {
    /// Its number, text (a tab sets the shortcut apart) and `MF_` flags.
    /// `MF_DEFAULT` makes it bold.
    Command(usize, &'a str, MENU_ITEM_FLAGS),
    Separator,
}

fn build_menu(items: &[Item]) -> HMENU {
    // SAFETY: the menu is ours; the strings outlive their call, which copies
    // them.
    unsafe {
        let menu = CreatePopupMenu();
        for item in items {
            match item {
                Item::Command(id, text, flags) => {
                    AppendMenuW(menu, MF_STRING | flags, *id, wide(text).as_ptr());
                    if flags & MF_DEFAULT != 0 {
                        SetMenuDefaultItem(menu, *id as u32, 0);
                    }
                }
                Item::Separator => {
                    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                }
            }
        }
        menu
    }
}

fn windows_build() -> u32 {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: fills in the structure, whose size is set.
    unsafe { RtlGetVersion(&mut version) };
    version.dwBuildNumber
}

/// Lets this process's menus be dark when Windows is. uxtheme.dll has no
/// documented call for that; these two, known only by number, are what
/// Explorer and many programs use. Without them the menu stays light. Done
/// when a menu opens rather than at start, so they cannot get in the way of
/// starting.
fn follow_dark_mode() {
    if windows_build() < DARK_MENU_BUILD {
        return;
    }
    const SET_PREFERRED_APP_MODE: usize = 135;
    const FLUSH_MENU_THEMES: usize = 136;
    const ALLOW_DARK: i32 = 1;
    // SAFETY: from build 18362 on, these numbers are SetPreferredAppMode,
    // which takes and returns an enum, and FlushMenuThemes, which takes
    // nothing. The library is a system one and stays loaded.
    unsafe {
        let uxtheme = LoadLibraryExW(
            wide("uxtheme.dll").as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if uxtheme.is_null() {
            return;
        }
        let set_mode = GetProcAddress(uxtheme, SET_PREFERRED_APP_MODE as *const u8);
        let flush = GetProcAddress(uxtheme, FLUSH_MENU_THEMES as *const u8);
        if let (Some(set_mode), Some(flush)) = (set_mode, flush) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(set_mode);
            let flush: unsafe extern "system" fn() = std::mem::transmute(flush);
            set_mode(ALLOW_DARK);
            // Menus keep the theme they were first shown with otherwise.
            flush();
        }
    }
}

/// Shows a popup menu at `at`, or at the mouse, and returns the chosen
/// command. Runs its own message loop until then: hold no borrow of anything
/// a window procedure uses.
pub fn popup(window: HWND, items: &[Item], at: Option<(i32, i32)>) -> Option<usize> {
    follow_dark_mode();
    let menu = build_menu(items);
    // SAFETY: the menu is shown and destroyed here; `window` is ours.
    unsafe {
        let mut point = POINT { x: 0, y: 0 };
        match at {
            Some((x, y)) => point = POINT { x, y },
            None => {
                GetCursorPos(&mut point);
            }
        }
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

/// Shows the menu at the mouse position and returns the chosen command.
/// `version` heads the menu; `hotkey` is shown beside Capture, which a click
/// on the icon does too; `start_with_windows` ticks that item.
pub fn show_menu(
    window: HWND,
    version: &str,
    hotkey: Option<&str>,
    pins_open: bool,
    start_with_windows: bool,
) -> Option<usize> {
    let title = format!("Zirkshot {version}");
    let capture = match hotkey {
        Some(hotkey) => format!("Capture\t{hotkey}"),
        None => "Capture".to_owned(),
    };
    let tick = if start_with_windows { MF_CHECKED } else { 0 };
    let mut items = vec![
        Item::Command(0, &title, MF_GRAYED),
        Item::Separator,
        Item::Command(COMMAND_CAPTURE, &capture, MF_DEFAULT),
    ];
    if pins_open {
        items.push(Item::Command(COMMAND_CLOSE_PINS, "Close all pins", 0));
    }
    items.extend([
        Item::Command(COMMAND_START_WITH_WINDOWS, "Start with Windows", tick),
        Item::Separator,
        Item::Command(COMMAND_QUIT, "Quit", 0),
    ]);
    popup(window, &items, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_into_truncates_and_terminates() {
        let mut field = [0xFFFFu16; 4];
        copy_into(&mut field, "abcdef");
        assert_eq!(field, [97, 98, 99, 0]);
        copy_into(&mut field, "x");
        assert_eq!(&field[..2], &[120, 0]);
    }

    #[test]
    fn the_default_item_is_marked_in_the_menu() {
        let items = [
            Item::Command(5, "Other", MF_GRAYED),
            Item::Separator,
            Item::Command(7, "Capture\tPrintScreen", MF_DEFAULT),
        ];
        let menu = build_menu(&items);
        let mut text = [0u16; 32];
        // SAFETY: reads from the menu made above, which is then destroyed.
        let (count, default, length) = unsafe {
            let count = GetMenuItemCount(menu);
            let default = GetMenuDefaultItem(menu, 0, 0);
            let length = GetMenuStringW(menu, 7, text.as_mut_ptr(), 32, MF_BYCOMMAND);
            DestroyMenu(menu);
            (count, default, length)
        };
        assert_eq!((count, default), (3, 7));
        let text = String::from_utf16_lossy(&text[..length as usize]);
        assert_eq!(text, "Capture\tPrintScreen");
    }

    #[test]
    fn dark_menus_can_be_switched_on_without_a_window() {
        assert!(windows_build() > 10_000);
        follow_dark_mode();
    }
}
