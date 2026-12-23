//! The capture hotkey: PrintScreen, or Ctrl+PrintScreen while something else
//! holds PrintScreen. Without PrintScreen it is tried again whenever the user
//! turns to Zirkshot. Also what the user is told about it at start.

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::Registry::REG_DWORD;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_CONTROL, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey, VK_SNAPSHOT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::{registry, windows_dir};

/// Which hotkey the user was last told about, so it is not repeated at every
/// sign-in. A `Hotkey` as a number.
const EXPLAINED: &str = "ExplainedHotkey";

/// The active hotkey, as a number.
static ACTIVE: AtomicU32 = AtomicU32::new(Hotkey::None as u32);

/// The numbers are kept in the registry, and are the IDs the hotkeys are
/// registered under.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hotkey {
    None = 0,
    PrintScreen = 1,
    CtrlPrintScreen = 2,
}

impl Hotkey {
    fn from_number(number: u32) -> Option<Self> {
        [Self::None, Self::PrintScreen, Self::CtrlPrintScreen]
            .into_iter()
            .find(|&hotkey| hotkey as u32 == number)
    }

    pub fn name(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::PrintScreen => Some("PrintScreen"),
            Self::CtrlPrintScreen => Some("Ctrl+PrintScreen"),
        }
    }

    /// A sentence for notifications.
    pub fn how_to_capture(self) -> &'static str {
        match self {
            Self::None => "Click the tray icon to capture.",
            Self::PrintScreen => "Press PrintScreen, or click the tray icon, to capture.",
            Self::CtrlPrintScreen => "Press Ctrl+PrintScreen, or click the tray icon, to capture.",
        }
    }
}

pub fn active() -> Hotkey {
    Hotkey::from_number(ACTIVE.load(Relaxed)).unwrap_or(Hotkey::None)
}

/// True when Windows itself opens the Snipping Tool on PrintScreen.
fn snipping_tool_owns_print_screen() -> bool {
    let key = "Control Panel\\Keyboard";
    registry::read_u32(key, "PrintScreenKeyForSnippingEnabled") == Some(1)
}

fn try_register(window: HWND, hotkey: Hotkey) -> bool {
    let modifiers = match hotkey {
        Hotkey::None => return false,
        Hotkey::PrintScreen => MOD_NOREPEAT,
        Hotkey::CtrlPrintScreen => MOD_CONTROL | MOD_NOREPEAT,
    };
    // SAFETY: `window` is our main window.
    unsafe { RegisterHotKey(window, hotkey as i32, modifiers, VK_SNAPSHOT as u32) != 0 }
}

/// Registers PrintScreen, or Ctrl+PrintScreen when PrintScreen is taken.
pub fn register(window: HWND) -> Hotkey {
    let hotkey = [Hotkey::PrintScreen, Hotkey::CtrlPrintScreen]
        .into_iter()
        .find(|&hotkey| try_register(window, hotkey))
        .unwrap_or(Hotkey::None);
    ACTIVE.store(hotkey as u32, Relaxed);
    hotkey
}

pub fn unregister(window: HWND) {
    for hotkey in [Hotkey::PrintScreen, Hotkey::CtrlPrintScreen] {
        // SAFETY: our own hotkeys; one that is not registered does no harm.
        unsafe { UnregisterHotKey(window, hotkey as i32) };
    }
}

/// The hotkeys worth trying while `active` is all there is. PrintScreen is
/// left alone while Windows is set to use it.
fn better_than(active: Hotkey, windows_owns_it: bool) -> &'static [Hotkey] {
    match (active, windows_owns_it) {
        (Hotkey::PrintScreen, _) | (Hotkey::CtrlPrintScreen, true) => &[],
        (Hotkey::CtrlPrintScreen, false) => &[Hotkey::PrintScreen],
        (Hotkey::None, true) => &[Hotkey::CtrlPrintScreen],
        (Hotkey::None, false) => &[Hotkey::PrintScreen, Hotkey::CtrlPrintScreen],
    }
}

fn in_foreground() -> bool {
    let mut pid = 0;
    // SAFETY: writes the owner of the foreground window, if any, into `pid`.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
    pid == std::process::id()
}

/// Tries for a better hotkey, as whatever held it may have let go by now.
/// True when the active hotkey changed. Ctrl+PrintScreen stays registered
/// beside PrintScreen, for those who got used to it.
pub fn upgrade(window: HWND) -> bool {
    // While one of our windows is in the foreground, Windows can grant
    // PrintScreen although it still uses the key itself, and take it back
    // afterwards.
    if active() == Hotkey::PrintScreen || in_foreground() {
        return false;
    }
    let better = better_than(active(), snipping_tool_owns_print_screen())
        .iter()
        .copied()
        .find(|&hotkey| try_register(window, hotkey));
    let Some(hotkey) = better else {
        return false;
    };
    ACTIVE.store(hotkey as u32, Relaxed);
    if hotkey == Hotkey::PrintScreen {
        forget_explained();
    }
    true
}

fn explained() -> Option<Hotkey> {
    Hotkey::from_number(registry::read_u32(registry::APP_KEY, EXPLAINED)?)
}

/// The next time PrintScreen is taken is news again.
fn forget_explained() {
    registry::delete(registry::APP_KEY, EXPLAINED);
}

/// Opens the page of the Windows settings that gives PrintScreen to the
/// Snipping Tool. Explorer opens it, so none of the shell is loaded here.
pub fn open_windows_setting() {
    let _ = Command::new(windows_dir().join("explorer.exe"))
        .arg("ms-settings:easeofaccess-keyboard")
        .spawn();
}

/// Why this process was started, as far as the user is told something.
#[derive(Clone, Copy, PartialEq)]
pub enum Start {
    /// At sign-in, for example.
    Quiet,
    /// By the user, who chose not to install it.
    NotInstalled,
    Installed {
        starts_with_windows: bool,
    },
    Updated,
}

/// A notification shown at start.
#[derive(Debug, PartialEq)]
pub struct Notice {
    pub title: &'static str,
    pub text: String,
    /// The hotkey it explains. Clicking it then opens the Windows setting.
    pub explains: Option<Hotkey>,
}

impl Notice {
    /// To be called once it was shown.
    pub fn shown(&self) {
        if let Some(hotkey) = self.explains {
            let number = (hotkey as u32).to_le_bytes();
            let _ = registry::write(registry::APP_KEY, EXPLAINED, REG_DWORD, &number);
        }
    }
}

/// What to tell the user at start, now that `hotkey` is the active one.
pub fn start_notice(start: Start, hotkey: Hotkey, version: &str) -> Option<Notice> {
    if hotkey == Hotkey::PrintScreen {
        forget_explained();
    }
    let windows_owns_it = snipping_tool_owns_print_screen();
    notice_for(start, hotkey, explained(), windows_owns_it, version)
}

/// Windows does not say who holds a hotkey, so the Snipping Tool is only named
/// when its setting is on.
fn notice_for(
    start: Start,
    hotkey: Hotkey,
    explained: Option<Hotkey>,
    windows_owns_it: bool,
    version: &str,
) -> Option<Notice> {
    let news = hotkey != Hotkey::PrintScreen && explained != Some(hotkey);
    let explains = news.then_some(hotkey);
    let tell = |title, text| {
        Some(Notice {
            title,
            text,
            explains,
        })
    };
    if start == Start::Updated {
        let change = match hotkey {
            _ if !news => "",
            Hotkey::None => {
                " PrintScreen is taken now, so capture from the tray icon. Click here for the Windows setting."
            }
            _ => {
                " PrintScreen is taken now, so the hotkey is Ctrl+PrintScreen. Click here for the Windows setting."
            }
        };
        return tell(
            "Zirkshot was updated",
            format!("Now running {version}.{change}"),
        );
    }
    if news {
        let holder = if windows_owns_it {
            "Windows uses PrintScreen for the Snipping Tool. Click here to turn that off."
        } else {
            "Windows or another program uses PrintScreen. Click here for the Windows setting."
        };
        return if hotkey == Hotkey::None {
            tell(
                "Zirkshot has no hotkey",
                format!("{holder} Ctrl+PrintScreen is taken too, so capture from the tray icon."),
            )
        } else {
            tell(
                "Zirkshot uses Ctrl+PrintScreen",
                format!("{holder} PrintScreen is tried again at the next capture."),
            )
        };
    }
    let how = hotkey.how_to_capture();
    match start {
        Start::Installed {
            starts_with_windows,
        } => {
            let habits = if starts_with_windows {
                "It starts with Windows and keeps itself up to date."
            } else {
                "It keeps itself up to date."
            };
            tell("Zirkshot is installed", format!("{habits} {how}"))
        }
        Start::NotInstalled => tell("Zirkshot is running", how.to_owned()),
        Start::Quiet | Start::Updated => None,
    }
}

#[cfg(test)]
mod tests {
    use super::Hotkey::{CtrlPrintScreen, None as NoHotkey, PrintScreen};
    use super::*;

    const INSTALLED: Start = Start::Installed {
        starts_with_windows: true,
    };

    fn notice(start: Start, hotkey: Hotkey, explained: Option<Hotkey>) -> Option<Notice> {
        notice_for(start, hotkey, explained, false, "0.1.0 (build 12)")
    }

    #[test]
    fn a_fallback_hotkey_is_only_replaced_by_a_better_one() {
        assert!(better_than(PrintScreen, false).is_empty());
        assert_eq!(better_than(CtrlPrintScreen, false), [PrintScreen]);
        assert_eq!(better_than(NoHotkey, false), [PrintScreen, CtrlPrintScreen]);
        // Windows keeps its key; Ctrl+PrintScreen is still worth a try.
        assert!(better_than(CtrlPrintScreen, true).is_empty());
        assert_eq!(better_than(NoHotkey, true), [CtrlPrintScreen]);
    }

    #[test]
    fn a_taken_hotkey_is_explained_once() {
        let first = notice(Start::Quiet, CtrlPrintScreen, None).unwrap();
        assert_eq!(first.explains, Some(CtrlPrintScreen));
        assert_eq!(
            notice(Start::Quiet, CtrlPrintScreen, Some(CtrlPrintScreen)),
            None
        );
        // Losing the second hotkey as well is news again.
        let lost = notice(Start::Quiet, NoHotkey, Some(CtrlPrintScreen)).unwrap();
        assert_eq!(lost.explains, Some(NoHotkey));
        assert_eq!(notice(Start::Quiet, PrintScreen, None), None);
    }

    #[test]
    fn an_update_names_the_hotkey_only_when_it_changed() {
        let text = |hotkey, explained| notice(Start::Updated, hotkey, explained).unwrap().text;
        assert_eq!(text(PrintScreen, None), "Now running 0.1.0 (build 12).");
        assert_eq!(
            text(CtrlPrintScreen, Some(CtrlPrintScreen)),
            "Now running 0.1.0 (build 12)."
        );
        assert!(text(CtrlPrintScreen, None).contains("the hotkey is Ctrl+PrintScreen"));
        assert!(text(NoHotkey, None).contains("capture from the tray icon"));
    }

    #[test]
    fn a_start_by_the_user_says_how_to_capture() {
        let running = notice(Start::NotInstalled, PrintScreen, None).unwrap();
        assert!(running.text.starts_with("Press PrintScreen"));
        let installed = notice(INSTALLED, CtrlPrintScreen, Some(CtrlPrintScreen)).unwrap();
        assert!(installed.text.contains("starts with Windows"));
        assert!(installed.text.contains("Press Ctrl+PrintScreen"));
        let start = Start::Installed {
            starts_with_windows: false,
        };
        let manual = notice(start, PrintScreen, None).unwrap();
        assert!(!manual.text.contains("starts with Windows"));
    }

    /// A notification has room for 63 characters of title and 255 of text.
    #[test]
    fn every_notice_fits_into_a_notification() {
        for start in [Start::Quiet, Start::NotInstalled, INSTALLED, Start::Updated] {
            for hotkey in [NoHotkey, PrintScreen, CtrlPrintScreen] {
                for (explained, windows) in [(None, true), (None, false), (Some(hotkey), false)] {
                    let version = "10.10.10 (build 12345)";
                    if let Some(notice) = notice_for(start, hotkey, explained, windows, version) {
                        assert!(notice.title.len() <= 63, "{notice:?}");
                        assert!(notice.text.len() <= 255, "{notice:?}");
                    }
                }
            }
        }
    }
}
