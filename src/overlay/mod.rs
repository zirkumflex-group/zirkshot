//! The frozen-screen overlay: one borderless topmost window per monitor showing
//! that monitor's captured image, darkened outside the selection.
//!
//! Until something is selected the window under the mouse shows bright, and a
//! click selects it, or the whole monitor where there is no window. Dragging
//! selects an area, Ctrl+A the monitor, and R the area captured last. A hint
//! says so when nothing has happened for a moment.
//!
//! The selection stays when the mouse button is released. It can then be
//! moved, resized by its edges and corners, or replaced by dragging outside
//! it, or from the keyboard: the arrow keys move it, and with Shift they
//! resize it. A double-click, Enter or Ctrl+C copies it, Ctrl+S saves it and P
//! pins it to the screen, as do the buttons of the toolbar under it. With
//! nothing selected Enter and Ctrl+C copy the window under the mouse.
//!
//! The pencil in the toolbar (or D) turns drawing on: the bar then shows pen
//! colours (1 to 6) and widths, and dragging draws freehand strokes, clipped to
//! the selection (Ctrl+Z undoes, Ctrl+Y redoes). Shift makes a stroke go on in
//! a straight line. The mouse wheel, + and - change the width of the pen, and
//! the cursor is a ring as wide as the pen. The strokes are part of what is
//! copied, saved or pinned.
//!
//! Esc and the right mouse button take back one step: the drag going on, then
//! drawing. After that Esc closes the overlay; the right button first clears
//! the selection. The keyboard belongs to the overlay while it is open: when
//! another window has taken it, the next mouse movement or another press of the
//! hotkey brings it back.
//!
//! This file has the windows, their messages and what the buttons do;
//! `session` the state behind them and `paint` how it looks.

#[cfg(test)]
mod live;
mod paint;
mod session;
#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetDoubleClickTime, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_1,
    VK_6, VK_ADD, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NUMPAD1, VK_NUMPAD6, VK_OEM_MINUS,
    VK_OEM_PLUS, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use self::session::{Drag, LAST_AREA, Pointer, Screen, Session};
use crate::capture;
use crate::draw::Canvas;
use crate::geometry::{Image, Rect, Source, compose, px};
use crate::toolbar::Button;
use crate::{clipboard, cursor, disable_transitions, pin, save, tray, wide};

const CLASS_NAME: &str = "ZirkshotOverlay";
const AUTO_CLOSE_TIMER: usize = 1;
const HINT_TIMER: usize = 2;
/// How long nothing has to happen before the hint appears. Whoever knows what
/// to do has started by then.
const HINT_DELAY_MS: u32 = 1500;
/// Windows asks with this message what touch and pen gestures do.
const WM_TABLET_QUERYSYSTEMGESTURESTATUS: u32 = WM_TABLET_FIRST + 12;
/// The answer: no press-and-hold for a right-click, which would take back a
/// step whenever a finger or pen rests, no rings around taps and no flicks.
const NO_GESTURES: LRESULT = 0x1 | 0x8 | 0x10 | 0x1_0000;
/// How many pixels an arrow key moves the selection by, alone and with Ctrl.
const STEP: i32 = 1;
const CTRL_STEP: i32 = 10;
/// How far from the click on the tray icon the second one of a double-click may
/// be, at 100 % scaling. Windows allows only about 2 pixels, but a hand that
/// slips a little further has not aimed at the taskbar either.
const SECOND_CLICK_REACH: f32 = 8.0;
/// The most rectangles of a window painted one by one; with more, everything
/// around them is painted at once.
const MAX_AREAS: usize = 32;

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
    /// The click that opened the overlay, until the first press on it.
    static OPENING_CLICK: Cell<Option<Click>> = const { Cell::new(None) };
}

/// When the capture finished and when every monitor showed its frozen image,
/// in milliseconds since `open` was called.
pub struct Timing {
    pub captured_ms: f64,
    pub shown_ms: f64,
}

pub fn register_class() {
    let class = wide(CLASS_NAME);
    // SAFETY: plain window class registration; the strings outlive the call.
    unsafe {
        let definition = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(std::ptr::null()),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_CROSS),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&definition);
    }
}

pub fn is_open() -> bool {
    SESSION.with_borrow(|session| session.is_some())
}

fn is_saving() -> bool {
    SESSION.with_borrow(|session| session.as_ref().is_some_and(|session| session.saving))
}

/// Creates the hidden window for the monitor at `monitor`. Also gives the DPI
/// scale of that monitor.
fn create_window(monitor: &Rect) -> Option<(HWND, f32)> {
    let class = wide(CLASS_NAME);
    // SAFETY: the class is registered and the string outlives the call.
    unsafe {
        let window = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class.as_ptr(),
            class.as_ptr(),
            WS_POPUP,
            monitor.left,
            monitor.top,
            monitor.width(),
            monitor.height(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        );
        if window.is_null() {
            return None;
        }
        // No fade-in: the first thing visible must be the frozen image.
        disable_transitions(window);
        Some((window, GetDpiForWindow(window).max(96) as f32 / 96.0))
    }
}

/// Captures every monitor and shows the overlay, or tells the user when that
/// fails. When it is open already it only gets the keyboard back. `owner`
/// receives the clipboard and shows notifications. `previous` is the window the
/// user was working in, which gets the keyboard back when the overlay closes.
/// `auto_close_ms` closes the overlay by itself (used for measurements).
pub fn open(owner: HWND, previous: Option<HWND>, auto_close_ms: Option<u32>) -> Option<Timing> {
    if is_open() {
        if let Some(window) = window_under_mouse() {
            take_keyboard(window);
        }
        return None;
    }
    let started = std::time::Instant::now();
    OPENING_CLICK.set(None);
    let monitors = capture::monitor_rects();
    let (shots, (others, overlays)) = capture::capture_all(&monitors, || {
        // First the windows that are open, while none of them is ours.
        let others = capture::window_rects();
        let overlays: Vec<_> = monitors.iter().map(create_window).collect();
        (others, overlays)
    });
    let captured_ms = started.elapsed().as_secs_f64() * 1000.0;
    let mut screens = Vec::with_capacity(shots.len());
    for (shot, overlay) in shots.into_iter().zip(overlays) {
        let Some((window, scale)) = overlay else {
            continue;
        };
        let Some(shot) = shot else {
            // SAFETY: our own window, created above.
            unsafe { DestroyWindow(window) };
            continue;
        };
        screens.push(Screen {
            window,
            shot,
            scale,
            composed: false,
            fonts: None,
        });
    }
    if screens.is_empty() {
        tray::notify(
            owner,
            "Zirkshot could not capture the screen",
            "Try again in a moment.",
        );
        return None;
    }
    let windows: Vec<HWND> = screens.iter().map(|screen| screen.window).collect();
    SESSION.set(Some(Session::new(owner, previous, screens, &others)));
    // SAFETY: the windows were created above on this thread.
    unsafe {
        for &window in &windows {
            ShowWindow(window, SW_SHOWNA);
            UpdateWindow(window); // paints synchronously, before anything else is shown
        }
        GdiFlush();
        SetTimer(windows[0], HINT_TIMER, HINT_DELAY_MS, None);
        if let Some(delay) = auto_close_ms {
            SetTimer(windows[0], AUTO_CLOSE_TIMER, delay, None);
        }
    }
    if let Some(window) = window_under_mouse() {
        take_keyboard(window);
    }
    let shown_ms = started.elapsed().as_secs_f64() * 1000.0;
    // Only now the window under the mouse, so the frozen image shows first.
    change_selection(|_, _| {});
    Some(Timing {
        captured_ms,
        shown_ms,
    })
}

/// The overlay window on the monitor with the mouse.
fn window_under_mouse() -> Option<HWND> {
    let point = mouse_position();
    SESSION.with_borrow(|session| {
        let session = session.as_ref()?;
        Some(session.screens[session.screen_for(point)].window)
    })
}

/// Gives `window`, one of ours, the keyboard unless the overlay has it already.
/// Otherwise keys would go to a window that nobody can see under the overlay.
/// Not while the Save dialog is opening or open: that has it then.
fn take_keyboard(window: HWND) {
    let is_ours = |other: HWND| {
        SESSION.with_borrow(|session| {
            let session = session.as_ref();
            session.is_some_and(|session| session.index_of(other).is_some())
        })
    };
    if !is_open() || is_saving() {
        return;
    }
    // SAFETY: plain window calls; `info` is plain data and says its size. No
    // borrow of the session is held while they send messages.
    unsafe {
        if is_ours(GetForegroundWindow()) {
            return;
        }
        SetForegroundWindow(window);
        SetFocus(window);
        if is_ours(GetForegroundWindow()) {
            return;
        }
        // An open menu keeps the keyboard. It is in the frozen image already, so
        // it can be closed; the next mouse movement tries again.
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let menu = GUI_INMENUMODE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE;
        if GetGUIThreadInfo(0, &mut info) != 0
            && info.flags & menu != 0
            && !info.hwndMenuOwner.is_null()
        {
            PostMessageW(info.hwndMenuOwner, WM_CANCELMODE, 0, 0);
        }
    }
}

pub fn close() {
    // Take the session first: DestroyWindow re-enters the window procedure.
    let Some(session) = SESSION.take() else {
        return;
    };
    // Windows would otherwise pick the next window itself, and an open pin is
    // first in line: the Ctrl+V after a copy would go to the pin. Only the
    // foreground process may pass the foreground on, so this comes first.
    // SAFETY: plain window calls; a window that is gone is not used.
    unsafe {
        let foreground = GetForegroundWindow();
        let ours = |window| session.screens.iter().any(|screen| screen.window == window);
        if let Some(previous) = session.previous
            && ours(foreground)
            && IsWindow(previous) != 0
            && IsWindowVisible(previous) != 0
        {
            SetForegroundWindow(previous);
        }
    }
    for screen in &session.screens {
        // SAFETY: these are our own windows.
        unsafe { DestroyWindow(screen.window) };
    }
    cursor::free_pen();
}

/// Closes the overlay when a monitor it covers has gone or changed its size or
/// place: its windows and image no longer fit the screen.
fn close_if_monitors_changed() {
    let monitors = capture::monitor_rects();
    let outdated = SESSION.with_borrow(|session| {
        session.as_ref().is_some_and(|session| {
            session
                .screens
                .iter()
                .any(|screen| !monitors.contains(&screen.shot.rect))
        })
    });
    if outdated {
        close();
    }
}

/// Changes the session and repaints whatever the change affected. Never call
/// anything that sends or pumps window messages from inside `change`.
fn update<R>(change: impl FnOnce(&mut Session) -> R) -> Option<R> {
    let (result, dirty) = SESSION.with_borrow_mut(|session| {
        let session = session.as_mut()?;
        let before = session.parts();
        let result = change(session);
        Some((result, session.dirty(&before)))
    })?;
    for (window, area) in dirty {
        // SAFETY: `window` is one of our overlay windows.
        unsafe { InvalidateRect(window, &area.to_win32(), 0) };
    }
    Some(result)
}

/// The position of a mouse message in virtual-desktop pixels and the DPI scale
/// of its monitor. Taken from the message itself: the cursor may have moved on
/// by the time it is handled.
fn mouse(window: HWND, lparam: LPARAM) -> Option<((i32, i32), f32)> {
    let x = (lparam & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as u16 as i16 as i32;
    SESSION.with_borrow(|session| {
        let session = session.as_ref()?;
        let screen = &session.screens[session.index_of(window)?];
        let origin = &screen.shot.rect;
        Some(((origin.left + x, origin.top + y), screen.scale))
    })
}

/// Where the mouse is now, in virtual-desktop pixels.
fn mouse_position() -> (i32, i32) {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: writes the cursor position into `point`.
    unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
}

fn set_cursor() {
    let point = mouse_position();
    let cursor = SESSION.with_borrow(|session| {
        let session = session.as_ref()?;
        let scale = session.screens[session.screen_for(point)].scale;
        Some(session.cursor(point, scale))
    });
    match cursor {
        // SAFETY: loading a shared system cursor; it is never freed.
        Some(Pointer::System(cursor)) => unsafe {
            SetCursor(LoadCursorW(std::ptr::null_mut(), cursor));
        },
        Some(Pointer::Pen(width, scale)) => cursor::show_pen(width, scale),
        None => {}
    }
}

/// Whether a key is held down, as of the message being handled.
fn is_down(key: u16) -> bool {
    // SAFETY: reads this thread's keyboard state.
    unsafe { GetKeyState(key as i32) < 0 }
}

/// A mouse click as its message tells it.
#[derive(Clone, Copy)]
struct Click {
    /// In milliseconds since Windows started; wraps around.
    time: i32,
    point: (i32, i32),
}

impl Click {
    /// The one whose message is being handled.
    fn current() -> Click {
        // SAFETY: no arguments, no preconditions.
        let (time, place) = unsafe { (GetMessageTime(), GetMessagePos()) };
        let point = (place as i16 as i32, (place >> 16) as i16 as i32);
        Click { time, point }
    }

    /// Whether `next` makes this one a double-click, given how long after and
    /// how far away it may be.
    fn is_doubled_by(&self, next: &Click, time: u32, reach: i32) -> bool {
        next.time.wrapping_sub(self.time) as u32 <= time
            && (next.point.0 - self.point.0).abs() <= reach
            && (next.point.1 - self.point.1).abs() <= reach
    }
}

/// To be called when a click on the tray icon has opened the overlay. Many
/// double-click such icons, and the second click would select the taskbar.
pub fn opened_by_click() {
    OPENING_CLICK.set(Some(Click::current()));
}

/// `again` is whether this is the second press of a double-click.
fn on_press(window: HWND, lparam: LPARAM, again: bool) {
    let Some((point, scale)) = mouse(window, lparam) else {
        return;
    };
    if let Some(first) = OPENING_CLICK.take() {
        // SAFETY: no arguments, no preconditions.
        let time = unsafe { GetDoubleClickTime() };
        if first.is_doubled_by(&Click::current(), time, px(SECOND_CLICK_REACH, scale)) {
            return;
        }
    }
    let dragging = update(|session| {
        if again {
            session.press_again(point, scale);
        } else {
            session.press(point, scale);
        }
        session.drag != Drag::Idle
    });
    if dragging == Some(true) {
        // SAFETY: `window` is the window receiving this message.
        unsafe { SetCapture(window) };
    }
}

fn on_release(window: HWND, lparam: LPARAM) {
    let at = mouse(window, lparam);
    let straight = is_down(VK_SHIFT);
    // Finish the drag before releasing the capture: that sends
    // WM_CAPTURECHANGED, which would cancel it.
    let action = update(|session| session.release(at, straight)).flatten();
    // SAFETY: releasing mouse capture has no preconditions.
    unsafe { ReleaseCapture() };
    match action {
        Some(Button::Copy) => copy(),
        Some(Button::Save) => save(window),
        Some(Button::Pin) => pin(),
        Some(Button::Close) => close(),
        _ => set_cursor(),
    }
}

/// Changes the selection or the toolbar other than with the left button. That
/// can put something else under a mouse that has not moved, so what it points
/// at is looked up again. `change` also gets the mouse position.
fn change_selection<R>(change: impl FnOnce(&mut Session, (i32, i32)) -> R) -> Option<R> {
    let point = mouse_position();
    let result = update(|session| {
        let result = change(session, point);
        if session.drag == Drag::Idle {
            let scale = session.screens[session.screen_for(point)].scale;
            session.look(point, scale);
        }
        result
    });
    set_cursor();
    result
}

/// Esc or the right mouse button.
fn step_back(right_click: bool) {
    let done = change_selection(|session, _| session.step_back(right_click));
    if done == Some(true) {
        close();
    } else {
        // The drag that held it, if any, has ended.
        // SAFETY: releasing mouse capture has no preconditions.
        unsafe { ReleaseCapture() };
    }
}

/// The direction of an arrow key.
fn arrow(key: u16) -> Option<(i32, i32)> {
    match key {
        VK_LEFT => Some((-1, 0)),
        VK_RIGHT => Some((1, 0)),
        VK_UP => Some((0, -1)),
        VK_DOWN => Some((0, 1)),
        _ => None,
    }
}

/// The toolbar button that a key stands for when Ctrl is not held.
fn button_for(key: u16) -> Option<Button> {
    match key {
        VK_1..=VK_6 => Some(Button::Colour((key - VK_1) as usize)),
        VK_NUMPAD1..=VK_NUMPAD6 => Some(Button::Colour((key - VK_NUMPAD1) as usize)),
        _ if key == u16::from(b'D') => Some(Button::Draw),
        _ => None,
    }
}

/// Returns true when the key was handled.
fn on_key(window: HWND, wparam: WPARAM, lparam: LPARAM) -> bool {
    let repeat = (lparam >> 30) & 1 != 0;
    let (ctrl, shift) = (is_down(VK_CONTROL), is_down(VK_SHIFT));
    let key = wparam as u16;
    if !repeat {
        update(|session| session.copy_failed = false);
    }
    if let Some((dx, dy)) = arrow(key) {
        let step = if ctrl { CTRL_STEP } else { STEP };
        change_selection(|session, _| session.nudge((dx * step, dy * step), shift));
        return true;
    }
    if !ctrl
        && !repeat
        && let Some(button) = button_for(key)
    {
        change_selection(|session, _| session.choose_by_key(button));
        return true;
    }
    match key {
        // Held down it would run through every step and close.
        VK_ESCAPE if !repeat => step_back(false),
        VK_OEM_PLUS | VK_ADD if !ctrl => {
            change_selection(|session, _| session.step_pen(true));
        }
        VK_OEM_MINUS | VK_SUBTRACT if !ctrl => {
            change_selection(|session, _| session.step_pen(false));
        }
        key if !ctrl && !repeat && key == u16::from(b'R') => {
            change_selection(|session, _| session.select_last());
        }
        key if !ctrl && !repeat && key == u16::from(b'P') => pin(),
        VK_RETURN if !repeat => copy(),
        key if ctrl && !repeat && key == u16::from(b'A') => {
            change_selection(|session, mouse| session.select_monitor(mouse));
        }
        key if ctrl && !repeat && key == u16::from(b'C') => copy(),
        key if ctrl && !repeat && key == u16::from(b'S') => save(window),
        key if ctrl && key == u16::from(b'Z') => {
            update(|session| session.undo(shift));
        }
        key if ctrl && key == u16::from(b'Y') => {
            update(|session| session.undo(true));
        }
        _ => return false,
    }
    true
}

/// The selection as an image with the ink on it, ready to copy, save or pin.
struct Finished {
    owner: HWND,
    selection: Rect,
    /// DPI scale of the monitor holding the selection's top-left corner.
    scale: f32,
    image: Image,
}

/// The finished selection, when there is one and no drag is going on.
fn finished() -> Option<Finished> {
    SESSION.with_borrow(|session| {
        let session = session.as_ref()?;
        if session.drag != Drag::Idle {
            return None;
        }
        let sources: Vec<Source> = session
            .screens
            .iter()
            .map(|screen| Source {
                rect: screen.shot.rect,
                pixels: screen.shot.bright.pixels(),
            })
            .collect();
        let selection = session.selection;
        let mut image = compose(&selection, &sources)?;
        let (width, height) = (image.width as i32, image.height as i32);
        let whole = Rect::from_points((0, 0), (width, height));
        session.ink.draw(
            &mut Canvas::new(&mut image.pixels, width, height, whole),
            (selection.left, selection.top),
        );
        let corner = session.screen_for((selection.left, selection.top));
        Some(Finished {
            owner: session.owner,
            selection,
            scale: session.screens[corner].scale,
            image,
        })
    })
}

/// Copies the selection, or the window under the mouse when nothing is
/// selected, to the clipboard and closes the overlay. When the clipboard cannot
/// be used it stays open, so the capture is not lost, and says so itself:
/// Windows may hold notifications back while it covers the screen.
fn copy() {
    change_selection(|session, _| session.take_candidate());
    let Some(finished) = finished() else {
        return;
    };
    if clipboard::set_image(finished.owner, &finished.image) {
        LAST_AREA.set(finished.selection);
        close();
    } else {
        update(|session| session.copy_failed = true);
    }
}

/// Asks where to save the selection; on OK closes the overlay and writes the
/// PNG in the background, on Cancel returns to the selection.
fn save(window: HWND) {
    let Some(Finished {
        owner,
        selection,
        image,
        ..
    }) = finished()
    else {
        return;
    };
    // The dialog goes on the monitor with the toolbar.
    let Some((dialog_owner, others)) = SESSION.with_borrow(|session| {
        let session = session.as_ref()?;
        let index = session
            .toolbar()
            .map(|(index, _)| index)
            .or_else(|| session.index_of(window))?;
        let dialog_owner = session.screens[index].window;
        let others: Vec<HWND> = session
            .screens
            .iter()
            .map(|screen| screen.window)
            .filter(|&other| other != dialog_owner)
            .collect();
        Some((dialog_owner, others))
    }) else {
        return;
    };
    update(|session| {
        session.hover = None;
        session.saving = true;
    });
    set_cursor();
    // The dialog disables only its owner; keep the other monitors' overlays
    // from taking the focus from it. The owner is left to the dialog, or it
    // would not get the focus back afterwards.
    for &other in &others {
        // SAFETY: our own overlay windows.
        unsafe { EnableWindow(other, 0) };
    }
    let path = save::ask_path(dialog_owner, is_saving);
    // The overlay may have been closed meanwhile (tray Quit destroys it).
    if !is_saving() {
        return;
    }
    let Some(path) = path else {
        update(|session| session.saving = false);
        // SAFETY: as above; the session still owns these windows.
        unsafe {
            for &other in &others {
                EnableWindow(other, 1);
            }
            // The dialog did both, unless its process ended unexpectedly.
            EnableWindow(dialog_owner, 1);
            SetForegroundWindow(dialog_owner);
        }
        set_cursor();
        return;
    };
    LAST_AREA.set(selection);
    close();
    save::save_in_background(owner, path, image);
}

/// Pins the selection to the screen where it is and closes the overlay.
fn pin() {
    let Some(Finished {
        owner,
        selection,
        scale,
        image,
    }) = finished()
    else {
        return;
    };
    // Shown and focused while the overlay still holds the foreground, so the
    // pin may take it over and Esc reaches it straight away.
    if pin::open(owner, image, (selection.left, selection.top), scale) {
        LAST_AREA.set(selection);
        close();
    } else {
        tray::notify(
            owner,
            "Zirkshot could not pin the selection",
            "Windows did not create the window. Copy or save it instead.",
        );
    }
}

/// The rectangles `region` consists of. None when it is empty, has more than
/// `MAX_AREAS` or cannot be read.
fn region_areas(region: HRGN) -> Vec<Rect> {
    #[repr(C)]
    struct Data {
        header: RGNDATAHEADER,
        areas: [RECT; MAX_AREAS],
    }
    // SAFETY: plain data, laid out like RGNDATA. GDI writes no more than the
    // size it is given, and returns 0 when the region does not fit.
    let data = unsafe {
        let mut data: Data = std::mem::zeroed();
        let size = size_of::<Data>() as u32;
        if GetRegionData(region, size, (&raw mut data).cast()) == 0 {
            return Vec::new();
        }
        data
    };
    data.areas
        .iter()
        .take(data.header.nCount as usize)
        .map(Rect::from_win32)
        .collect()
}

/// What of `window` has to be painted. Only before BeginPaint, which resets it.
fn update_areas(window: HWND) -> Vec<Rect> {
    // SAFETY: the region is ours; it is filled, read and deleted here.
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        GetUpdateRgn(window, region, 0);
        let areas = region_areas(region);
        DeleteObject(region);
        areas
    }
}

fn paint(window: HWND) {
    let mut areas = update_areas(window);
    // SAFETY: standard BeginPaint/EndPaint pairing on our window. The session
    // is borrowed only in between: BeginPaint can send WM_ERASEBKGND.
    unsafe {
        let mut paint: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(window, &mut paint);
        if areas.is_empty() {
            areas.push(Rect::from_win32(&paint.rcPaint));
        }
        SESSION.with_borrow_mut(|session| {
            if let Some(session) = session {
                for area in areas {
                    session.paint(window, dc, area);
                }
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
        WM_PAINT => {
            paint(window);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_SETCURSOR if (lparam & 0xFFFF) as u32 == HTCLIENT => {
            set_cursor();
            return 1;
        }
        WM_TABLET_QUERYSYSTEMGESTURESTATUS => return NO_GESTURES,
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE
        | WM_MOUSEWHEEL | WM_KEYDOWN
            if is_saving() =>
        {
            return 0;
        }
        // The second of two quick presses is a double-click message only.
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            on_press(window, lparam, message == WM_LBUTTONDBLCLK);
            return 0;
        }
        WM_MOUSEMOVE => {
            take_keyboard(window);
            if let Some((point, scale)) = mouse(window, lparam) {
                let straight = is_down(VK_SHIFT);
                update(|session| session.drag_to(point, scale, straight));
            }
            return 0;
        }
        WM_LBUTTONUP => {
            on_release(window, lparam);
            return 0;
        }
        WM_MOUSEWHEEL => {
            let delta = (wparam >> 16) as u16 as i16 as i32;
            if update(|session| session.scroll(delta)) == Some(true) {
                set_cursor();
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            update(|session| session.lose_mouse());
            return 0;
        }
        WM_RBUTTONUP => {
            step_back(true);
            return 0;
        }
        WM_KEYDOWN if on_key(window, wparam, lparam) => return 0,
        WM_TIMER if wparam == AUTO_CLOSE_TIMER => {
            close();
            return 0;
        }
        WM_TIMER if wparam == HINT_TIMER => {
            // SAFETY: a timer of this window.
            unsafe { KillTimer(window, HINT_TIMER) };
            let point = mouse_position();
            update(|session| session.show_hint(point));
            return 0;
        }
        // Alt+F4. By default only this window would go, and its session would
        // stay and block every later capture.
        WM_CLOSE => {
            close();
            return 0;
        }
        WM_DISPLAYCHANGE => {
            close_if_monitors_changed();
            return 0;
        }
        // The window covers its monitor in physical pixels at any scale; by
        // default it would be resized.
        WM_DPICHANGED => return 0,
        _ => {}
    }
    // SAFETY: forwarding unhandled messages unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}
