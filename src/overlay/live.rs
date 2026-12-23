//! Drives the real overlay windows with real messages, on a Windows desktop
//! of its own that nobody sees, so it neither shows anything nor takes the
//! mouse or keyboard: `cargo test --release live -- --ignored --nocapture`.
//! Stay away from the clipboard here: every desktop shares it.

use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, CreateDesktopW, SetThreadDesktop,
};

use super::paint::gdi_flush;
use super::*;
use crate::capture::Surface;

const GENERIC_ALL: u32 = 0x1000_0000;

/// Runs `work` on a thread whose windows are on a desktop of their own.
fn on_own_desktop(work: impl FnOnce() + Send + 'static) {
    let worker = std::thread::spawn(|| {
        // SAFETY: the desktop is made for this thread, which has no windows
        // yet, and lives until the thread is done with it.
        unsafe {
            let name = wide(&format!("ZirkshotTest{}", std::process::id()));
            use std::ptr::null;
            let desktop = CreateDesktopW(name.as_ptr(), null(), null(), 0, GENERIC_ALL, null());
            assert!(!desktop.is_null(), "a desktop");
            assert_ne!(SetThreadDesktop(desktop), 0);
            work();
            CloseDesktop(desktop);
        }
    });
    worker.join().unwrap();
}

/// Sends a mouse message as Windows does: to the window with the capture, or
/// else the one under `point`, in its own coordinates.
fn mouse_message(message: u32, point: (i32, i32)) {
    let (window, origin) = SESSION.with_borrow(|session| {
        let session = session.as_ref().expect("an open overlay");
        let screen = &session.screens[session.screen_for(point)];
        (screen.window, screen.shot.rect)
    });
    let (x, y) = (point.0 - origin.left, point.1 - origin.top);
    let place = (y as u16 as LPARAM) << 16 | x as u16 as LPARAM;
    // SAFETY: a message to our own window on this thread.
    unsafe { SendMessageW(window, message, 0, place) };
}

fn drag(from: (i32, i32), to: (i32, i32)) {
    mouse_message(WM_MOUSEMOVE, from);
    mouse_message(WM_LBUTTONDOWN, from);
    for step in 1..=12 {
        let along = |a: i32, b: i32| a + (b - a) * step / 12;
        mouse_message(WM_MOUSEMOVE, (along(from.0, to.0), along(from.1, to.1)));
        assert_shown("while dragging");
    }
    mouse_message(WM_LBUTTONUP, to);
    assert_shown("after dragging");
}

fn key(key: u16) {
    let window = windows()[0];
    // SAFETY: as in `mouse_message`.
    unsafe { SendMessageW(window, WM_KEYDOWN, key as WPARAM, 0) };
}

fn windows() -> Vec<HWND> {
    SESSION.with_borrow(|session| {
        let screens = session.iter().flat_map(|session| &session.screens);
        screens.map(|screen| screen.window).collect()
    })
}

fn state<R>(read: impl FnOnce(&Session) -> R) -> R {
    SESSION.with_borrow(|session| read(session.as_ref().expect("an open overlay")))
}

/// Lets the windows repaint what they were told to, and checks that each shows
/// what painting everything gives.
fn assert_shown(when: &str) {
    for window in windows() {
        let size = state(|session| session.screens[session.index_of(window).unwrap()].shot.rect);
        let shown = Surface::new(size.width(), size.height()).expect("a surface");
        let full = Surface::new(size.width(), size.height()).expect("a surface");
        let area = Rect::from_points((0, 0), (size.width(), size.height()));
        // SAFETY: our own window, whose DC is given back.
        unsafe {
            UpdateWindow(window);
            let dc = GetDC(window);
            BitBlt(shown.dc, 0, 0, area.right, area.bottom, dc, 0, 0, SRCCOPY);
            ReleaseDC(window, dc);
        }
        SESSION.with_borrow_mut(|session| session.as_mut().unwrap().paint(window, full.dc, area));
        gdi_flush();
        let pairs = shown.pixels().iter().zip(full.pixels());
        let wrong = pairs.filter(|(a, b)| (*a ^ *b) & 0xFF_FFFF != 0).count();
        assert_eq!(wrong, 0, "wrong pixels {when}, on the monitor at {size:?}");
    }
}

#[test]
#[ignore = "captures the screen, though it shows nothing"]
fn live() {
    on_own_desktop(|| {
        register_class();
        pin::register_class();
        let none = std::ptr::null_mut();
        // Only the first two are worth timing: from the third on, Windows takes
        // two seconds to refuse the foreground on a desktop that is not shown.
        for round in 0..2 {
            let timing = open(none, None, None).expect("a capture");
            println!(
                "round {round}: captured {:.1} ms, shown {:.1} ms",
                timing.captured_ms, timing.shown_ms
            );
            if round == 0 {
                close();
            }
        }
        assert_shown("at first");
        let monitor = state(|session| session.screens[0].shot.rect);
        let at = |x: i32, y: i32| (monitor.left + x, monitor.top + y);

        // No window is on this desktop, so a click takes the whole monitor.
        mouse_message(WM_MOUSEMOVE, at(500, 400));
        assert_shown("with the monitor highlighted");
        mouse_message(WM_LBUTTONDOWN, at(500, 400));
        mouse_message(WM_LBUTTONUP, at(500, 400));
        assert_eq!(state(|session| session.selection), monitor);
        assert_shown("with the monitor selected");
        mouse_message(WM_RBUTTONUP, at(500, 400));
        assert!(state(|session| session.selection.is_empty()));
        assert_shown("after a right-click");

        // The second click of a double-click on the tray icon does nothing.
        opened_by_click();
        let icon = Click::current().point;
        mouse_message(WM_LBUTTONDOWN, icon);
        mouse_message(WM_LBUTTONUP, icon);
        assert!(state(|session| session.selection.is_empty()));

        // Select, slip beside it, move it, then resize it.
        drag(at(200, 200), at(900, 700));
        let first = Rect::from_points(at(200, 200), at(900, 700));
        assert_eq!(state(|session| session.selection), first);
        mouse_message(WM_LBUTTONDOWN, at(1200, 300));
        mouse_message(WM_MOUSEMOVE, at(1204, 300));
        mouse_message(WM_LBUTTONUP, at(1204, 300));
        assert_eq!(state(|session| session.selection), first, "after a slip");
        drag(at(500, 400), at(560, 430));
        assert_eq!(state(|session| session.selection), first.offset(60, 30));
        drag(at(960, 730), at(1100, 800));
        assert_shown("after resizing");

        // Draw, take a stroke back, and stop with Esc: nothing gets lost.
        key(u16::from(b'D'));
        assert!(state(|session| session.drawing));
        drag(at(300, 300), at(800, 600));
        drag(at(300, 600), at(800, 300));
        assert_shown("with two strokes");
        update(|session| session.undo(false));
        assert_shown("after undoing one");
        key(VK_ESCAPE);
        assert!(is_open() && state(|session| !session.drawing));
        assert_shown("after drawing");

        // Pinning closes the overlay and leaves one pin.
        key(u16::from(b'P'));
        assert!(!is_open());
        assert_eq!(pin::count(), 1);
        pin::close_all();
        assert_eq!(pin::count(), 0);

        // The area is offered again, and Esc closes at once without a drag.
        open(none, None, None).expect("a capture");
        key(u16::from(b'R'));
        assert!(state(|session| !session.selection.is_empty()));
        assert_shown("with the last area");
        key(VK_ESCAPE);
        assert!(!is_open());
    });
}
