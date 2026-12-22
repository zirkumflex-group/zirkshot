//! The frozen-screen overlay: one borderless topmost window per monitor showing
//! that monitor's captured image, darkened outside the selection.
//!
//! The selection stays when the mouse button is released. It can then be
//! moved, resized by its edges and corners, or replaced by dragging outside
//! it, or from the keyboard: the arrow keys move it, with Shift they resize
//! it, and Ctrl+A selects the whole monitor. It is copied or saved with the
//! toolbar under it or with Ctrl+C (or Enter) and Ctrl+S, or pinned to the
//! screen.
//!
//! The pencil in the toolbar turns drawing on: the bar then shows pen colours
//! and widths, and dragging draws freehand strokes, clipped to the selection
//! (Ctrl+Z undoes, Ctrl+Y redoes). The mouse wheel makes the pen wider or
//! thinner, and the cursor is a ring as wide as the pen. The strokes are part
//! of what is copied, saved or pinned.
//!
//! Each frame is composed off-screen and reaches the window in one blit, so a
//! half-drawn frame (the dimmed image over the border, say) is never visible.

use std::cell::{Cell, RefCell};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_DOWN,
    VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::PCWSTR;

use crate::capture::{self, Shot, Surface};
use crate::draw::{Canvas, colorref};
use crate::geometry::{Image, Rect, Source, compose};
use crate::ink::{self, Ink};
use crate::selection::{self, Button, COLOURS, Edges, Hit, Toolbar, WIDTHS, px};
use crate::{clipboard, cursor, disable_transitions, pin, save, tray, wide};

const CLASS_NAME: &str = "ZirkshotOverlay";
const AUTO_CLOSE_TIMER: usize = 1;
/// How many pixels an arrow key moves the selection by, alone and with Ctrl.
const STEP: i32 = 1;
const CTRL_STEP: i32 = 10;

// Colours, as 0xRRGGBB.
const ACCENT: u32 = 0x00A0FF;
const HANDLE_RING: u32 = 0xFFFFFF;
const PANEL: u32 = 0x202020;
const PANEL_EDGE: u32 = 0x3D3D3D;
const BUTTON_HOVER: u32 = 0x383838;
const BUTTON_PRESSED: u32 = 0x474747;
const CLOSE_HOVER: u32 = 0xC42B1C;
const CLOSE_PRESSED: u32 = 0xA8241A;
/// The pencil while drawing is on.
const ACTIVE: u32 = 0x0067C0;
const ACTIVE_HOVER: u32 = 0x1975C5;
/// The width button matching the pen width.
const SELECTED: u32 = 0x4A4A4A;
const SELECTED_HOVER: u32 = 0x555555;
/// The thin ring that keeps dark pen colours visible on the panel.
const SWATCH_EDGE: u32 = 0x6E6E6E;
const TEXT: u32 = 0xF3F3F3;

/// Pen colours (0xRRGGBB) and their names, in toolbar order.
const PEN_COLOURS: [(u32, &str); COLOURS] = [
    (0xE53935, "Red"),
    (0xFDD835, "Yellow"),
    (0x43A047, "Green"),
    (0x1E88E5, "Blue"),
    (0x000000, "Black"),
    (0xFFFFFF, "White"),
];
/// Preset pen widths in DIPs, their names, and the size of the dot showing
/// each. The mouse wheel sets the widths in between and beyond.
const PEN_WIDTHS: [(f32, &str, f32); WIDTHS] = [
    (2.0, "Thin", 4.0),
    (4.0, "Medium", 7.0),
    (8.0, "Thick", 11.0),
];

// Sizes, in DIPs.
const BORDER: f32 = 1.0;
const HANDLE: f32 = 9.0;
const HANDLE_RING_WIDTH: f32 = 1.5;
/// How far outside the border an edge can still be grabbed.
const GRIP: f32 = 8.0;
/// How far the mouse must move before a drag outside the selection replaces it.
const DRAG_THRESHOLD: f32 = 3.0;
const PANEL_RADIUS: f32 = 8.0;
const BUTTON_RADIUS: f32 = 5.0;
const ICON_GAP: f32 = 8.0;
const LABEL_PADDING: f32 = 8.0;
const TEXT_SIZE: f32 = 14.0;
const SMALL_TEXT_SIZE: f32 = 12.0;
const ICON_SIZE: f32 = 16.0;
const SWATCH_SIZE: f32 = 16.0;
/// Around the chosen colour: a gap, then a ring.
const SWATCH_GAP: f32 = 2.0;
const SWATCH_RING: f32 = 2.0;
/// The bar under the pencil showing the pen colour.
const PEN_BAR_WIDTH: f32 = 14.0;
const PEN_BAR_HEIGHT: f32 = 3.0;
const PEN_BAR_BOTTOM: f32 = 3.0;

/// Icon glyph (Segoe Fluent Icons / Segoe MDL2 Assets) and label of the
/// buttons that have one; pen colours and widths are drawn as dots instead.
fn face(button: Button) -> Option<(u16, &'static str)> {
    match button {
        Button::Draw => Some((0xE70F, "")),
        Button::Pin => Some((0xE718, "")),
        Button::Copy => Some((0xE8C8, "Copy")),
        Button::Save => Some((0xE74E, "Save")),
        Button::Close => Some((0xE711, "")),
        Button::Colour(_) | Button::Width(_) => None,
    }
}

fn tip(button: Button) -> &'static str {
    match button {
        Button::Draw => "Draw (scroll to change the width, Ctrl+Z undoes)",
        Button::Colour(i) => PEN_COLOURS[i].1,
        Button::Width(i) => PEN_WIDTHS[i].1,
        Button::Pin => "Pin to the screen (Esc closes it)",
        Button::Copy => "Copy to clipboard (Ctrl+C)",
        Button::Save => "Save as PNG (Ctrl+S)",
        Button::Close => "Close (Esc)",
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Pen {
    /// Index into `PEN_COLOURS`.
    colour: usize,
    /// In DIPs.
    width: f32,
}

thread_local! {
    /// The pen last chosen, for the next capture; red and medium at first.
    static PEN: Cell<Pen> = const {
        Cell::new(Pen {
            colour: 0,
            width: PEN_WIDTHS[1].0,
        })
    };
}

/// The cursor to show: a system one, or the ring for a pen this many pixels
/// wide on a monitor with this DPI scale.
#[derive(Clone, Copy, PartialEq)]
enum Pointer {
    System(PCWSTR),
    Pen(f32, f32),
}

/// What the toolbar shows besides its layout.
#[derive(Clone, Copy, PartialEq)]
struct ToolbarState {
    hover: Option<Button>,
    pressed: Option<Button>,
    drawing: bool,
    pen: Pen,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Idle,
    /// The button went down outside the selection. A new selection replaces
    /// the old one only once the mouse has moved, so a stray click keeps it.
    Create {
        anchor: (i32, i32),
        started: bool,
    },
    Move {
        grab: (i32, i32),
        original: Rect,
    },
    Resize {
        edges: Edges,
        grab: (i32, i32),
        original: Rect,
    },
    /// A toolbar button is held down; it acts if released over it.
    Press(Button),
    /// A pen stroke is being drawn.
    Draw,
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    Button(Button),
    /// The toolbar between its buttons.
    Toolbar,
    Selection(Hit),
    /// Anywhere off the toolbar while drawing is on.
    Ink,
}

struct Fonts {
    text: HFONT,
    small: HFONT,
    icons: HFONT,
}

impl Fonts {
    fn new(dc: HDC, scale: f32) -> Fonts {
        let icons = font(ICON_SIZE, scale, "Segoe Fluent Icons");
        // Windows 10 has the same glyphs under an older name.
        let icons = if face_name(dc, icons) == "Segoe Fluent Icons" {
            icons
        } else {
            // SAFETY: the font was created above and is not selected anywhere.
            unsafe { DeleteObject(icons) };
            font(ICON_SIZE, scale, "Segoe MDL2 Assets")
        };
        Fonts {
            text: font(TEXT_SIZE, scale, "Segoe UI"),
            small: font(SMALL_TEXT_SIZE, scale, "Segoe UI"),
            icons,
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.text, self.small, self.icons] {
            // SAFETY: our own fonts; the DC they were selected into is gone or
            // holds the stock font again.
            unsafe { DeleteObject(font) };
        }
    }
}

struct Screen {
    window: HWND,
    shot: Shot,
    /// DPI scale of this monitor (1.0 at 96 DPI).
    scale: f32,
    /// Off-screen frame, made on the first paint that has more than the dimmed
    /// image, so the first paint stays a single blit. Declared before `fonts`
    /// so its DC goes first when dropped.
    back: Option<Surface>,
    fonts: Option<Fonts>,
}

struct Session {
    owner: HWND,
    screens: Vec<Screen>,
    /// Bounding box of all monitors; a moved selection stays inside it.
    desktop: Rect,
    max_scale: f32,
    /// In virtual-desktop pixels; empty until the first drag.
    selection: Rect,
    drag: Drag,
    hover: Option<Button>,
    /// Whether dragging draws (the pencil is on).
    drawing: bool,
    pen: Pen,
    /// The Save dialog is opening or open. It comes from another process, so
    /// until it is there the overlay would still take clicks and keys.
    saving: bool,
    /// Mouse wheel movement short of a whole notch, from precise wheels and
    /// touchpads.
    wheel: i32,
    ink: Ink,
}

/// The areas a frame's decorations cover and what they show, to repaint
/// whatever a change moved or altered.
struct Parts {
    frame: Rect,
    label: Rect,
    /// The label's text: it changes while the label stays put, e.g. when a
    /// selection grows from a fixed top-left corner.
    size: (i32, i32),
    toolbar: Rect,
    tools: ToolbarState,
}

impl Session {
    fn index_of(&self, window: HWND) -> Option<usize> {
        self.screens
            .iter()
            .position(|screen| screen.window == window)
    }

    /// The monitor holding `point`, or else (in a gap between monitors) the one
    /// sharing most of the selection.
    fn screen_for(&self, point: (i32, i32)) -> usize {
        self.screens
            .iter()
            .position(|screen| screen.shot.rect.contains(point))
            .unwrap_or_else(|| {
                (0..self.screens.len())
                    .max_by_key(|&i| {
                        let shared = self.selection.intersect(&self.screens[i].shot.rect);
                        shared.width() as i64 * shared.height() as i64
                    })
                    .unwrap_or(0)
            })
    }

    /// The sides on which the mouse at `point` cannot go further.
    fn stops(&self, point: (i32, i32)) -> Edges {
        selection::stops(point, |point| {
            self.screens
                .iter()
                .any(|screen| screen.shot.rect.contains(point))
        })
    }

    fn pressed(&self) -> Option<Button> {
        match self.drag {
            Drag::Press(button) => Some(button),
            _ => None,
        }
    }

    fn toolbar_state(&self) -> ToolbarState {
        ToolbarState {
            hover: self.hover,
            pressed: self.pressed(),
            drawing: self.drawing,
            pen: self.pen,
        }
    }

    /// The toolbar and the monitor it is on, while the selection is at rest
    /// (including while drawing, and a click outside it that has not become a
    /// drag yet).
    fn toolbar(&self) -> Option<(usize, Toolbar)> {
        let selection = &self.selection;
        let at_rest = matches!(
            self.drag,
            Drag::Idle | Drag::Press(_) | Drag::Draw | Drag::Create { started: false, .. }
        );
        if selection.is_empty() || !at_rest {
            return None;
        }
        let index = self.screen_for(((selection.left + selection.right) / 2, selection.bottom - 1));
        let screen = &self.screens[index];
        Some((
            index,
            Toolbar::place(selection, &screen.shot.rect, screen.scale, self.drawing),
        ))
    }

    fn label(&self) -> Option<(usize, Rect)> {
        if self.selection.is_empty() {
            return None;
        }
        let index = self.screen_for((self.selection.left, self.selection.top));
        let screen = &self.screens[index];
        let zone = selection::label_zone(&self.selection, &screen.shot.rect, screen.scale);
        Some((index, zone))
    }

    /// What the border and the handles can cover.
    fn frame_zone(&self) -> Rect {
        if self.selection.is_empty() {
            return Rect::default();
        }
        let reach = HANDLE / 2.0 + HANDLE_RING_WIDTH + BORDER;
        self.selection.inflate(px(reach, self.max_scale) + 1)
    }

    fn parts(&self) -> Parts {
        Parts {
            frame: self.frame_zone(),
            label: self.label().map_or(Rect::default(), |(_, zone)| zone),
            size: (self.selection.width(), self.selection.height()),
            toolbar: self
                .toolbar()
                .map_or(Rect::default(), |(_, toolbar)| toolbar.zone()),
            tools: self.toolbar_state(),
        }
    }

    fn target(&self, point: (i32, i32), scale: f32) -> Target {
        if let Some((_, toolbar)) = self.toolbar() {
            if let Some(button) = toolbar.button_at(point) {
                return Target::Button(button);
            }
            if toolbar.frame.contains(point) {
                return Target::Toolbar;
            }
        }
        if self.drawing {
            return Target::Ink;
        }
        Target::Selection(selection::hit_test(&self.selection, point, px(GRIP, scale)))
    }

    fn hovered(&self, point: (i32, i32), scale: f32) -> Option<Button> {
        match self.target(point, scale) {
            Target::Button(button) => Some(button),
            _ => None,
        }
    }

    fn press(&mut self, point: (i32, i32), scale: f32) {
        self.hover = None;
        self.drag = match self.target(point, scale) {
            Target::Button(button) => Drag::Press(button),
            Target::Toolbar => Drag::Idle,
            Target::Selection(Hit::Inside) => Drag::Move {
                grab: point,
                original: self.selection,
            },
            Target::Selection(Hit::Edges(edges)) => Drag::Resize {
                edges,
                grab: point,
                original: self.selection,
            },
            Target::Selection(Hit::Outside) => Drag::Create {
                anchor: point,
                started: self.selection.is_empty(),
            },
            Target::Ink => {
                let colour = PEN_COLOURS[self.pen.colour].0;
                let width = self.pen.width * scale;
                self.ink.begin(point, width, colour);
                Drag::Draw
            }
        };
    }

    fn drag_to(&mut self, point: (i32, i32), scale: f32) {
        let (x, y) = point;
        match self.drag {
            Drag::Idle => self.hover = self.hovered(point, scale),
            Drag::Create { anchor, started } => {
                let threshold = px(DRAG_THRESHOLD, scale);
                let moved = (x - anchor.0).abs() > threshold || (y - anchor.1).abs() > threshold;
                if started || moved {
                    self.drag = Drag::Create {
                        anchor,
                        started: true,
                    };
                    self.selection = Rect::from_points(
                        selection::corner(anchor, self.stops(anchor)),
                        selection::corner(point, self.stops(point)),
                    );
                }
            }
            Drag::Move { grab, original } => {
                self.selection = selection::moved(&original, x - grab.0, y - grab.1, &self.desktop);
            }
            Drag::Resize {
                edges,
                grab,
                original,
            } => {
                let (dx, dy) =
                    selection::edge_shift(&original, edges, grab, point, self.stops(point));
                self.selection =
                    selection::resized(&original, edges, dx, dy).intersect(&self.desktop);
            }
            Drag::Press(_) => {}
            Drag::Draw => self.ink.extend(point),
        }
    }

    /// Ends the drag at the release point. A toolbar button pressed and
    /// released over it either changes the drawing settings here or is
    /// returned for the caller to act on.
    fn release(&mut self, at: Option<((i32, i32), f32)>) -> Option<Button> {
        if let Some((point, scale)) = at {
            self.drag_to(point, scale);
        }
        let drag = self.end_drag();
        let (point, scale) = at?;
        self.hover = self.hovered(point, scale);
        match drag {
            Drag::Press(button) if self.hover == Some(button) => {
                if !self.choose(button) {
                    return Some(button);
                }
                // The toolbar may have grown or shrunk under the mouse.
                self.hover = self.hovered(point, scale);
                None
            }
            _ => None,
        }
    }

    /// Stops the drag where it is and returns what it was.
    fn end_drag(&mut self) -> Drag {
        let drag = std::mem::replace(&mut self.drag, Drag::Idle);
        if drag == Drag::Draw {
            self.ink.finish(&self.selection);
        }
        drag
    }

    /// Moves the selection by (dx, dy), or with `resize` only its right and
    /// bottom edges. Not while the mouse is dragging.
    fn nudge(&mut self, (dx, dy): (i32, i32), resize: bool) {
        if self.drag != Drag::Idle || self.selection.is_empty() {
            return;
        }
        let change = if resize {
            selection::grown
        } else {
            selection::moved
        };
        self.selection = change(&self.selection, dx, dy, &self.desktop);
    }

    /// Selects the whole monitor at `point`. Not while the mouse is dragging.
    fn select_monitor(&mut self, point: (i32, i32)) {
        if self.drag == Drag::Idle {
            self.selection = self.screens[self.screen_for(point)].shot.rect;
        }
    }

    /// Applies a drawing setting from the toolbar; false for other buttons.
    fn choose(&mut self, button: Button) -> bool {
        match button {
            Button::Draw => self.drawing = !self.drawing,
            Button::Colour(i) => self.pen.colour = i,
            Button::Width(i) => self.pen.width = PEN_WIDTHS[i].0,
            _ => return false,
        }
        PEN.set(self.pen);
        true
    }

    /// Makes the pen wider (`delta` > 0) or thinner by whole wheel notches
    /// while drawing is on and no stroke is going on. True when the width
    /// changed.
    fn scroll(&mut self, delta: i32) -> bool {
        if !self.drawing || self.drag == Drag::Draw {
            self.wheel = 0;
            return false;
        }
        // Turning the other way starts a new notch.
        if self.wheel.signum() * delta.signum() < 0 {
            self.wheel = 0;
        }
        self.wheel = self.wheel.saturating_add(delta);
        let notch = WHEEL_DELTA as i32;
        let notches = self.wheel / notch;
        self.wheel %= notch;
        let width = ink::step_width(self.pen.width, notches);
        if width == self.pen.width {
            return false;
        }
        self.pen.width = width;
        PEN.set(self.pen);
        true
    }

    /// Takes back the latest stroke, or with `redo` brings back the stroke
    /// taken back last. Not while a stroke is being drawn.
    fn undo(&mut self, redo: bool) {
        if self.drag == Drag::Draw {
            return;
        }
        if redo {
            self.ink.redo();
        } else {
            self.ink.undo();
        }
    }

    fn cursor(&self, point: (i32, i32), scale: f32) -> Pointer {
        if self.saving {
            return Pointer::System(IDC_WAIT);
        }
        let pen = Pointer::Pen(self.pen.width * scale, scale);
        let hit = match self.drag {
            Drag::Create { .. } => return Pointer::System(IDC_CROSS),
            Drag::Draw => return pen,
            Drag::Move { .. } => return Pointer::System(IDC_SIZEALL),
            Drag::Resize { edges, .. } => Hit::Edges(edges),
            Drag::Press(_) => return Pointer::System(IDC_HAND),
            Drag::Idle => match self.target(point, scale) {
                Target::Button(_) => return Pointer::System(IDC_HAND),
                Target::Toolbar => return Pointer::System(IDC_ARROW),
                Target::Ink => return pen,
                Target::Selection(hit) => hit,
            },
        };
        Pointer::System(match hit {
            Hit::Outside => IDC_CROSS,
            Hit::Inside => IDC_SIZEALL,
            Hit::Edges(edges) => match (edges.left || edges.right, edges.top || edges.bottom) {
                (true, true) if edges.left == edges.top => IDC_SIZENWSE,
                (true, true) => IDC_SIZENESW,
                (true, false) => IDC_SIZEWE,
                _ => IDC_SIZENS,
            },
        })
    }

    fn paint(&mut self, window: HWND, dc: HDC, area: Rect) {
        let Some(index) = self.index_of(window) else {
            return;
        };
        let selection = self.selection;
        let frame = self.frame_zone();
        let label = self
            .label()
            .filter(|&(at, _)| at == index)
            .map(|(_, zone)| zone);
        let toolbar = self
            .toolbar()
            .filter(|&(at, _)| at == index)
            .map(|(_, toolbar)| toolbar);
        let state = self.toolbar_state();
        let ink = &self.ink;
        let screen = &mut self.screens[index];
        let origin = screen.shot.rect;
        let bounds = Rect {
            left: 0,
            top: 0,
            right: origin.width(),
            bottom: origin.height(),
        };
        let area = area.intersect(&bounds);
        if area.is_empty() {
            return;
        }
        let scale = screen.scale;
        let decorated = [Some(frame), label, toolbar.map(|toolbar| toolbar.zone())]
            .into_iter()
            .flatten()
            .any(|zone| !zone.relative_to(&origin).intersect(&area).is_empty());
        let visible = selection.relative_to(&origin).intersect(&area);
        if !decorated {
            blit(dc, &area, screen.shot.dim.dc);
            return;
        }
        if screen.back.is_none() {
            screen.back = Surface::new(bounds.width(), bounds.height());
        }
        let Some(back) = screen.back.as_mut() else {
            // No memory for an off-screen frame: draw straight to the window.
            blit(dc, &area, screen.shot.dim.dc);
            blit(dc, &visible, screen.shot.bright.dc);
            return;
        };
        let fonts = screen
            .fonts
            .get_or_insert_with(|| Fonts::new(back.dc, scale));
        blit(back.dc, &area, screen.shot.dim.dc);
        blit(back.dc, &visible, screen.shot.bright.dc);
        gdi_flush();
        ink.draw(&mut canvas(back, visible), (origin.left, origin.top));
        draw_frame(
            &mut canvas(back, area),
            &selection.relative_to(&origin),
            scale,
        );
        if let Some(zone) = label {
            let zone = zone.relative_to(&origin);
            draw_label(back, fonts, &zone, &selection, scale, area);
        }
        if let Some(toolbar) = toolbar {
            let toolbar = toolbar.relative_to(&origin);
            draw_toolbar(back, fonts, &toolbar, state, &bounds, area);
        }
        // SAFETY: the back DC is ours; the stock font needs no cleanup.
        unsafe { SelectObject(back.dc, GetStockObject(DEFAULT_GUI_FONT)) };
        blit(dc, &area, back.dc);
    }
}

thread_local! {
    static SESSION: RefCell<Option<Session>> = const { RefCell::new(None) };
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

/// Captures every monitor and shows the overlay, or tells the user when that
/// fails. `owner` receives the clipboard and shows notifications.
/// `auto_close_ms` closes the overlay by itself (used for measurements).
pub fn open(owner: HWND, auto_close_ms: Option<u32>) -> Option<Timing> {
    if is_open() {
        return None;
    }
    let started = std::time::Instant::now();
    let shots = capture::capture_all();
    let captured_ms = started.elapsed().as_secs_f64() * 1000.0;
    let class = wide(CLASS_NAME);
    let mut screens = Vec::with_capacity(shots.len());
    for shot in shots {
        // SAFETY: the class is registered; the window is created hidden.
        let (window, dpi) = unsafe {
            let window = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                class.as_ptr(),
                WS_POPUP,
                shot.rect.left,
                shot.rect.top,
                shot.rect.width(),
                shot.rect.height(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                GetModuleHandleW(std::ptr::null()),
                std::ptr::null(),
            );
            if window.is_null() {
                continue;
            }
            // No fade-in: the first thing visible must be the frozen image.
            disable_transitions(window);
            (window, GetDpiForWindow(window))
        };
        screens.push(Screen {
            window,
            shot,
            scale: dpi.max(96) as f32 / 96.0,
            back: None,
            fonts: None,
        });
    }
    if screens.is_empty() {
        tray::notify(owner, "Zirkshot", "The screen could not be captured.");
        return None;
    }
    let windows: Vec<HWND> = screens.iter().map(|screen| screen.window).collect();
    let desktop = screens
        .iter()
        .fold(Rect::default(), |all, screen| all.union(&screen.shot.rect));
    let max_scale = screens
        .iter()
        .map(|screen| screen.scale)
        .fold(1.0, f32::max);
    SESSION.set(Some(Session {
        owner,
        screens,
        desktop,
        max_scale,
        selection: Rect::default(),
        drag: Drag::Idle,
        hover: None,
        drawing: false,
        pen: PEN.get(),
        saving: false,
        wheel: 0,
        ink: Ink::default(),
    }));
    // SAFETY: the windows were created above on this thread.
    unsafe {
        for &window in &windows {
            ShowWindow(window, SW_SHOWNA);
            UpdateWindow(window); // paints synchronously, before anything else is shown
        }
        GdiFlush();
        SetForegroundWindow(windows[0]);
        SetFocus(windows[0]);
        if let Some(delay) = auto_close_ms {
            SetTimer(windows[0], AUTO_CLOSE_TIMER, delay, None);
        }
    }
    Some(Timing {
        captured_ms,
        shown_ms: started.elapsed().as_secs_f64() * 1000.0,
    })
}

pub fn close() {
    // Take the session first: DestroyWindow re-enters the window procedure.
    let Some(session) = SESSION.take() else {
        return;
    };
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
        let after = session.parts();
        let mut areas = Vec::new();
        let inked = session.ink.take_changed();
        if !inked.is_empty() {
            areas.push(inked);
        }
        if before.frame != after.frame {
            areas.push(before.frame.union(&after.frame));
        }
        if (before.label, before.size) != (after.label, after.size) {
            areas.push(before.label.union(&after.label));
        }
        if (before.toolbar, before.tools) != (after.toolbar, after.tools) {
            areas.push(before.toolbar.union(&after.toolbar));
        }
        let mut dirty = Vec::new();
        for screen in &session.screens {
            let origin = screen.shot.rect;
            for area in &areas {
                let part = area.intersect(&origin);
                if !part.is_empty() {
                    dirty.push((screen.window, part.relative_to(&origin).to_win32()));
                }
            }
        }
        Some((result, dirty))
    })?;
    for (window, area) in dirty {
        // SAFETY: `window` is one of our overlay windows.
        unsafe { InvalidateRect(window, &area, 0) };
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

fn on_press(window: HWND, lparam: LPARAM) {
    let Some((point, scale)) = mouse(window, lparam) else {
        return;
    };
    let dragging = update(|session| {
        session.press(point, scale);
        session.drag != Drag::Idle
    });
    if dragging == Some(true) {
        // SAFETY: `window` is the window receiving this message.
        unsafe { SetCapture(window) };
    }
}

fn on_release(window: HWND, lparam: LPARAM) {
    let at = mouse(window, lparam);
    // Finish the drag before releasing the capture: that sends
    // WM_CAPTURECHANGED, which would cancel it.
    let action = update(|session| session.release(at)).flatten();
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

/// Changes the selection from the keyboard. That can put the toolbar under a
/// mouse that has not moved, or take it away, so what it points at is looked
/// up again. `change` also gets the mouse position.
fn change_selection(change: impl FnOnce(&mut Session, (i32, i32))) {
    let point = mouse_position();
    update(|session| {
        change(session, point);
        if session.drag == Drag::Idle {
            let scale = session.screens[session.screen_for(point)].scale;
            session.hover = session.hovered(point, scale);
        }
    });
    set_cursor();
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

/// Returns true when the key was handled.
fn on_key(window: HWND, wparam: WPARAM, lparam: LPARAM) -> bool {
    let repeat = (lparam >> 30) & 1 != 0;
    // SAFETY: reads this thread's keyboard state.
    let (ctrl, shift) = unsafe {
        (
            GetKeyState(VK_CONTROL as i32) < 0,
            GetKeyState(VK_SHIFT as i32) < 0,
        )
    };
    let key = wparam as u16;
    if let Some((dx, dy)) = arrow(key) {
        let step = if ctrl { CTRL_STEP } else { STEP };
        change_selection(|session, _| session.nudge((dx * step, dy * step), shift));
        return true;
    }
    match key {
        VK_ESCAPE => close(),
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

/// Copies the selection to the clipboard and closes the overlay. When the
/// clipboard cannot be used it stays open, so the capture is not lost.
fn copy() {
    let Some(Finished { owner, image, .. }) = finished() else {
        return;
    };
    if clipboard::set_dib(owner, &image.to_dib()) {
        close();
    } else {
        tray::notify(
            owner,
            "Zirkshot could not copy the selection",
            "The clipboard is in use by another program. Try again in a moment.",
        );
    }
}

/// Asks where to save the selection; on OK closes the overlay and writes the
/// PNG in the background, on Cancel returns to the selection.
fn save(window: HWND) {
    let Some(Finished { owner, image, .. }) = finished() else {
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
    close();
    save::save_in_background(owner, path, image);
}

/// Pins the selection to the screen where it is and closes the overlay.
fn pin() {
    let Some(Finished {
        selection,
        scale,
        image,
        ..
    }) = finished()
    else {
        return;
    };
    // Shown and focused while the overlay still holds the foreground, so the
    // pin may take it over and Esc reaches it straight away.
    pin::open(image, (selection.left, selection.top), scale);
    close();
}

fn paint(window: HWND) {
    // SAFETY: standard BeginPaint/EndPaint pairing on our window. The session
    // is borrowed only in between: BeginPaint can send WM_ERASEBKGND.
    unsafe {
        let mut paint: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(window, &mut paint);
        let area = Rect {
            left: paint.rcPaint.left,
            top: paint.rcPaint.top,
            right: paint.rcPaint.right,
            bottom: paint.rcPaint.bottom,
        };
        SESSION.with_borrow_mut(|session| {
            if let Some(session) = session {
                session.paint(window, dc, area);
            }
        });
        EndPaint(window, &paint);
    }
}

/// Copies `rect` from `source` to the same place in `target`.
fn blit(target: HDC, rect: &Rect, source: HDC) {
    if rect.is_empty() {
        return;
    }
    // SAFETY: both DCs are valid for the current paint; GDI clips the copy.
    unsafe {
        BitBlt(
            target,
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            source,
            rect.left,
            rect.top,
            SRCCOPY,
        )
    };
}

/// Lets GDI finish drawing before pixels are written directly.
fn gdi_flush() {
    // SAFETY: no arguments, no preconditions.
    unsafe { GdiFlush() };
}

fn canvas(surface: &mut Surface, clip: Rect) -> Canvas<'_> {
    let (width, height) = (surface.width, surface.height);
    Canvas::new(surface.pixels_mut(), width, height, clip)
}

fn font(size: f32, scale: f32, face: &str) -> HFONT {
    // SAFETY: creates a font from plain values; the name outlives the call.
    unsafe {
        CreateFontW(
            -px(size, scale),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            wide(face).as_ptr(),
        )
    }
}

/// The name of the font GDI actually picked for `font`.
fn face_name(dc: HDC, font: HFONT) -> String {
    let mut name = [0u16; 64];
    // SAFETY: selects the font only for the query and restores the previous one.
    unsafe {
        let previous = SelectObject(dc, font);
        GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr());
        SelectObject(dc, previous);
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

fn text_width(dc: HDC, font: HFONT, text: &[u16]) -> i32 {
    let mut size = SIZE { cx: 0, cy: 0 };
    // SAFETY: measures `text` with our font in our DC.
    unsafe {
        SelectObject(dc, font);
        GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
    }
    size.cx
}

/// Draws one line of text centred in `rect`.
fn draw_text(dc: HDC, font: HFONT, text: &[u16], rect: &Rect, colour: u32) {
    let mut place = rect.to_win32();
    // SAFETY: draws with our font into our DC; `text` and `place` outlive the call.
    unsafe {
        SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, colorref(colour));
        DrawTextW(
            dc,
            text.as_ptr(),
            text.len() as i32,
            &mut place,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

/// The border just outside the selection and the resize handles.
fn draw_frame(canvas: &mut Canvas, selection: &Rect, scale: f32) {
    if selection.is_empty() {
        return;
    }
    for side in selection.outline(px(BORDER, scale).max(1)) {
        canvas.fill_rect(side, ACCENT);
    }
    let size = px(HANDLE, scale).max(5);
    let ring = px(HANDLE_RING_WIDTH, scale).max(1);
    for (x, y) in selection::handle_points(selection, size) {
        let handle = Rect {
            left: x - size / 2,
            top: y - size / 2,
            right: x - size / 2 + size,
            bottom: y - size / 2 + size,
        };
        canvas.fill_rounded(handle, size as f32 / 2.0, HANDLE_RING);
        let dot = handle.inflate(-ring);
        canvas.fill_rounded(dot, dot.width() as f32 / 2.0, ACCENT);
    }
}

/// The selection's size in a pill at the left of `zone`.
fn draw_label(
    back: &mut Surface,
    fonts: &Fonts,
    zone: &Rect,
    selection: &Rect,
    scale: f32,
    area: Rect,
) {
    let text = format!("{} \u{D7} {}", selection.width(), selection.height());
    let text: Vec<u16> = text.encode_utf16().collect();
    let padding = px(LABEL_PADDING, scale);
    let width = (text_width(back.dc, fonts.small, &text) + 2 * padding).min(zone.width());
    let pill = Rect {
        right: zone.left + width,
        ..*zone
    };
    gdi_flush();
    canvas(back, area).fill_rounded(pill, pill.height() as f32 / 2.0, PANEL);
    draw_text(back.dc, fonts.small, &text, &pill, TEXT);
}

/// The background of a toolbar button, when it has one.
fn button_fill(button: Button, state: ToolbarState) -> Option<u32> {
    let close = button == Button::Close;
    if state.pressed == Some(button) {
        return Some(if close { CLOSE_PRESSED } else { BUTTON_PRESSED });
    }
    let hover = state.hover == Some(button);
    match button {
        Button::Draw if state.drawing => Some(if hover { ACTIVE_HOVER } else { ACTIVE }),
        Button::Width(i) if PEN_WIDTHS[i].0 == state.pen.width => {
            Some(if hover { SELECTED_HOVER } else { SELECTED })
        }
        _ if hover => Some(if close { CLOSE_HOVER } else { BUTTON_HOVER }),
        _ => None,
    }
}

/// A circle `diameter` pixels across, centred in `rect`.
fn circle(rect: &Rect, diameter: i32) -> Rect {
    let left = (rect.left + rect.right - diameter) / 2;
    let top = (rect.top + rect.bottom - diameter) / 2;
    Rect {
        left,
        top,
        right: left + diameter,
        bottom: top + diameter,
    }
}

fn fill_circle(canvas: &mut Canvas, rect: &Rect, diameter: i32, colour: u32) {
    canvas.fill_rounded(circle(rect, diameter), diameter as f32 / 2.0, colour);
}

/// The dots and bars on the pencil, colour and width buttons.
fn draw_pen_marks(
    canvas: &mut Canvas,
    button: Button,
    rect: &Rect,
    background: u32,
    state: ToolbarState,
    scale: f32,
) {
    let edge = px(1.0, scale).max(1);
    match button {
        Button::Colour(i) => {
            let size = px(SWATCH_SIZE, scale);
            if i == state.pen.colour {
                let gap = px(SWATCH_GAP, scale).max(1);
                let ring = px(SWATCH_RING, scale).max(1);
                fill_circle(canvas, rect, size + 2 * (gap + ring), TEXT);
                fill_circle(canvas, rect, size + 2 * gap, background);
            } else {
                fill_circle(canvas, rect, size + 2 * edge, SWATCH_EDGE);
            }
            fill_circle(canvas, rect, size, PEN_COLOURS[i].0);
        }
        Button::Width(i) => fill_circle(canvas, rect, px(PEN_WIDTHS[i].2, scale).max(2), TEXT),
        Button::Draw => {
            let width = px(PEN_BAR_WIDTH, scale);
            let height = px(PEN_BAR_HEIGHT, scale).max(2);
            let left = (rect.left + rect.right - width) / 2;
            let bottom = rect.bottom - px(PEN_BAR_BOTTOM, scale);
            let bar = Rect {
                left,
                top: bottom - height,
                right: left + width,
                bottom,
            };
            let outline = bar.inflate(edge);
            canvas.fill_rounded(outline, outline.height() as f32 / 2.0, SWATCH_EDGE);
            canvas.fill_rounded(
                bar,
                bar.height() as f32 / 2.0,
                PEN_COLOURS[state.pen.colour].0,
            );
        }
        _ => {}
    }
}

fn draw_toolbar(
    back: &mut Surface,
    fonts: &Fonts,
    toolbar: &Toolbar,
    state: ToolbarState,
    monitor: &Rect,
    area: Rect,
) {
    let dc = back.dc;
    let scale = toolbar.scale();
    let edge = px(1.0, scale).max(1);
    let panel_radius = px(PANEL_RADIUS, scale) as f32;
    let button_radius = px(BUTTON_RADIUS, scale) as f32;
    gdi_flush();
    {
        let mut canvas = canvas(back, area);
        canvas.fill_rounded(toolbar.frame, panel_radius, PANEL_EDGE);
        canvas.fill_rounded(
            toolbar.frame.inflate(-edge),
            panel_radius - edge as f32,
            PANEL,
        );
        for line in toolbar.separators {
            canvas.fill_rect(line, PANEL_EDGE);
        }
        for (button, rect) in toolbar.buttons() {
            let fill = button_fill(button, state);
            if let Some(fill) = fill {
                canvas.fill_rounded(rect, button_radius, fill);
            }
            let background = fill.unwrap_or(PANEL);
            draw_pen_marks(&mut canvas, button, &rect, background, state, scale);
        }
    }
    let icon_width = px(ICON_SIZE, scale);
    for (button, rect) in toolbar.buttons() {
        let Some((glyph, label)) = face(button) else {
            continue;
        };
        let label: Vec<u16> = label.encode_utf16().collect();
        let label_width = if label.is_empty() {
            0
        } else {
            px(ICON_GAP, scale) + text_width(dc, fonts.text, &label)
        };
        let left = (rect.left + rect.right - icon_width - label_width) / 2;
        // The pencil sits a little higher, clear of the pen colour bar.
        let lift = if button == Button::Draw {
            px(PEN_BAR_HEIGHT + PEN_BAR_BOTTOM, scale) / 2
        } else {
            0
        };
        let icon = Rect {
            left,
            right: left + icon_width,
            ..rect
        }
        .offset(0, -lift);
        draw_text(dc, fonts.icons, &[glyph], &icon, TEXT);
        if !label.is_empty() {
            let text = Rect {
                left: icon.right + px(ICON_GAP, scale),
                right: icon.right + label_width,
                ..rect
            };
            draw_text(dc, fonts.text, &label, &text, TEXT);
        }
    }
    if let Some(button) = state.hover.filter(|_| state.pressed.is_none()) {
        let tip: Vec<u16> = tip(button).encode_utf16().collect();
        let rect = toolbar.tip_rect(button, text_width(dc, fonts.small, &tip), monitor);
        gdi_flush();
        {
            let mut canvas = canvas(back, area);
            canvas.fill_rounded(rect, button_radius, PANEL_EDGE);
            canvas.fill_rounded(rect.inflate(-edge), button_radius - edge as f32, PANEL);
        }
        draw_text(dc, fonts.small, &tip, &rect, TEXT);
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
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONUP | WM_MOUSEMOVE | WM_MOUSEWHEEL
        | WM_KEYDOWN
            if is_saving() =>
        {
            return 0;
        }
        WM_LBUTTONDOWN => {
            on_press(window, lparam);
            return 0;
        }
        WM_MOUSEMOVE => {
            if let Some((point, scale)) = mouse(window, lparam) {
                update(|session| session.drag_to(point, scale));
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
            // Capture taken away mid-drag (e.g. by a system dialog): stop there.
            update(|session| session.end_drag());
            return 0;
        }
        WM_RBUTTONUP => {
            close();
            return 0;
        }
        WM_KEYDOWN if on_key(window, wparam, lparam) => return 0,
        WM_TIMER if wparam == AUTO_CLOSE_TIMER => {
            close();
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
