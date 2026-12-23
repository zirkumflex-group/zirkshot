//! The state of an open capture: the selection, the drag going on, the pen and
//! its ink, and what is under the mouse. Nothing here paints or talks to a
//! window, so it can be tested without one.

use std::cell::Cell;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::PCWSTR;

use super::paint::Fonts;
use crate::capture::Shot;
use crate::geometry::{Rect, px};
use crate::ink::{self, Ink};
use crate::selection::{self, Edges, Hit};
use crate::theme::HANDLE_SHADOW;
use crate::toolbar::{self, Button, Label, PEN_COLOURS, PEN_WIDTHS, Toolbar};

// Sizes, in DIPs.
pub const BORDER: f32 = 1.0;
pub const HANDLE: f32 = 9.0;
pub const HANDLE_RING_WIDTH: f32 = 1.5;
/// How far outside the border an edge can still be grabbed.
pub const GRIP: f32 = 8.0;
/// How far the mouse must move before a press becomes a drag.
pub const DRAG_THRESHOLD: f32 = 3.0;

/// The smallest side, in physical pixels, of a window that can be picked:
/// anything below is a helper window nobody sees as one.
const SMALLEST_WINDOW: i32 = 24;

#[derive(Clone, Copy, PartialEq)]
pub struct Pen {
    /// Index into `PEN_COLOURS`.
    pub colour: usize,
    /// In DIPs.
    pub width: f32,
}

thread_local! {
    /// The pen last chosen, for the next capture; red and medium at first.
    pub static PEN: Cell<Pen> = const {
        Cell::new(Pen {
            colour: 0,
            width: PEN_WIDTHS[1].0,
        })
    };
    /// The area copied, saved or pinned last, for R in the next capture.
    pub static LAST_AREA: Cell<Rect> = const {
        Cell::new(Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        })
    };
}

/// The cursor to show: a system one, or the ring for a pen this many pixels
/// wide on a monitor with this DPI scale.
#[derive(Clone, Copy, PartialEq)]
pub enum Pointer {
    System(PCWSTR),
    Pen(f32, f32),
}

/// What the toolbar shows besides its layout.
#[derive(Clone, Copy, PartialEq)]
pub struct ToolbarState {
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
    pub drawing: bool,
    pub pen: Pen,
    /// Copying failed: a tooltip says so instead of the one for `hover`.
    pub copy_failed: bool,
}

/// The hint about what the mouse and the keys do.
#[derive(Clone, Copy, PartialEq)]
pub struct Hint {
    pub zone: Rect,
    /// Whether it offers the last area.
    pub last_area: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    Idle,
    /// The button went down outside the selection. A new selection replaces
    /// the old one only once the mouse has moved, so a stray click keeps it.
    Create {
        anchor: (i32, i32),
        original: Rect,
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
    /// The second press of a double-click on the selection, which copies it on
    /// release. Dragged on from here it moves the selection instead.
    DoubleClick {
        anchor: (i32, i32),
    },
    /// A pen stroke is being drawn.
    Draw,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Button(Button),
    /// The toolbar between its buttons.
    Toolbar,
    Selection(Hit),
    /// Anywhere off the toolbar while drawing is on.
    Ink,
}

pub struct Screen {
    pub window: HWND,
    pub shot: Shot,
    /// DPI scale of this monitor (1.0 at 96 DPI).
    pub scale: f32,
    /// Whether anything has been drawn into the shot's frame. Until then it is
    /// the dimmed image, so the first paint is a single blit.
    pub composed: bool,
    /// Declared after `shot`, so the DC they are used in goes first.
    pub fonts: Option<Fonts>,
}

pub struct Session {
    pub owner: HWND,
    /// The window that gets the keyboard back when the overlay closes.
    pub previous: Option<HWND>,
    pub screens: Vec<Screen>,
    /// Bounding box of all monitors; a moved selection stays inside it.
    pub desktop: Rect,
    pub max_scale: f32,
    /// The windows that were open, topmost first, as far as a monitor shows
    /// them.
    pub windows: Vec<Rect>,
    /// In virtual-desktop pixels; empty while nothing is selected.
    pub selection: Rect,
    /// The window under the mouse, or empty. It is what a click would select
    /// and shows only while nothing is selected.
    pub candidate: Rect,
    /// Whether the last click selected the candidate. If it was the first of a
    /// double-click, the second copies, even where the toolbar has appeared
    /// under the mouse.
    pub picked: bool,
    /// The area captured last, as far as a monitor shows it, or empty.
    pub last_area: Rect,
    /// The monitor (an index into `screens`) that shows the hint, until
    /// something is selected.
    pub hint: Option<usize>,
    /// Nothing has been selected yet, so the hint may still appear.
    pub hint_wanted: bool,
    /// The last attempt to copy failed, and a tooltip says so.
    pub copy_failed: bool,
    pub drag: Drag,
    pub hover: Option<Button>,
    /// Whether dragging draws (the pencil is on). Only with a selection.
    pub drawing: bool,
    /// The stroke being drawn has reached a toolbar that covers part of the
    /// selection, so the toolbar is hidden until the stroke ends.
    pub bar_covered: bool,
    pub pen: Pen,
    /// The Save dialog is opening or open. It comes from another process, so
    /// until it is there the overlay would still take clicks and keys.
    pub saving: bool,
    /// Mouse wheel movement short of a whole notch, from precise wheels and
    /// touchpads.
    pub wheel: i32,
    pub ink: Ink,
}

/// Everything a frame shows on top of the dimmed image, apart from the ink.
/// Painting draws exactly this, and comparing it before and after a change
/// tells what to repaint.
pub struct Parts {
    /// The bright area: the selection, or the candidate while there is none.
    pub shown: Rect,
    /// Whether it has handles.
    pub handles: bool,
    /// How far the border and the handles reach to each side of its edges.
    pub reach: i32,
    /// The size label, the toolbar and the hint, each with its monitor.
    pub label: Option<(usize, Label)>,
    pub toolbar: Option<(usize, Toolbar)>,
    pub tools: ToolbarState,
    pub hint: Option<(usize, Hint)>,
}

impl Parts {
    /// What the bright area, its border and its handles can cover.
    pub fn frame_zone(&self) -> Rect {
        if self.shown.is_empty() {
            Rect::default()
        } else {
            self.shown.inflate(self.reach)
        }
    }

    /// What looks different after a change from `self` to `after`.
    fn changes(&self, after: &Parts) -> Vec<Rect> {
        let mut areas = Vec::new();
        if (self.shown, self.handles) != (after.shown, after.handles) {
            // The screen and the ink stay where they are, so a pixel inside
            // both areas looks the same unless it is close to an edge.
            let same = self.shown.intersect(&after.shown).inflate(-after.reach);
            let (old, new) = (self.frame_zone(), after.frame_zone());
            if same.is_empty() {
                areas.extend([old, new]);
            } else {
                areas.extend(old.union(&new).without(&same));
            }
        }
        let both = [self, after];
        if self.label != after.label {
            let zones = both.map(|parts| parts.label.map(|(_, label)| label.zone));
            areas.extend(zones.into_iter().flatten());
        }
        if (self.toolbar, self.tools) != (after.toolbar, after.tools) {
            let zones = both.map(|parts| parts.toolbar.map(|(_, bar)| bar.zone()));
            areas.extend(zones.into_iter().flatten());
        }
        if self.hint != after.hint {
            let zones = both.map(|parts| parts.hint.map(|(_, hint)| hint.zone));
            areas.extend(zones.into_iter().flatten());
        }
        areas
    }
}

/// Whether the mouse has gone far enough from `anchor` for a drag.
fn has_moved(anchor: (i32, i32), (x, y): (i32, i32), scale: f32) -> bool {
    let threshold = px(DRAG_THRESHOLD, scale);
    (x - anchor.0).abs() > threshold || (y - anchor.1).abs() > threshold
}

impl Session {
    /// A capture shown on `screens`, with nothing selected yet. `windows` are
    /// the windows that were open, topmost first.
    pub fn new(
        owner: HWND,
        previous: Option<HWND>,
        screens: Vec<Screen>,
        windows: &[Rect],
    ) -> Session {
        let rects = screens.iter().map(|screen| &screen.shot.rect);
        let desktop = rects.fold(Rect::default(), |all, rect| all.union(rect));
        let scales = screens.iter().map(|screen| screen.scale);
        let mut session = Session {
            owner,
            previous,
            desktop,
            max_scale: scales.fold(1.0, f32::max),
            screens,
            windows: Vec::new(),
            selection: Rect::default(),
            candidate: Rect::default(),
            picked: false,
            last_area: Rect::default(),
            hint: None,
            hint_wanted: true,
            copy_failed: false,
            drag: Drag::Idle,
            hover: None,
            drawing: false,
            bar_covered: false,
            pen: PEN.get(),
            saving: false,
            wheel: 0,
            ink: Ink::default(),
        };
        session.windows = windows
            .iter()
            .map(|window| session.on_monitors(window))
            .filter(|area| area.width() >= SMALLEST_WINDOW && area.height() >= SMALLEST_WINDOW)
            .collect();
        session.last_area = session.on_monitors(&LAST_AREA.get());
        session
    }

    /// The box around what the monitors show of `area`; empty when none does.
    fn on_monitors(&self, area: &Rect) -> Rect {
        let parts = self.screens.iter();
        let parts = parts.map(|screen| area.intersect(&screen.shot.rect));
        parts.fold(Rect::default(), |all, part| all.union(&part))
    }

    /// The topmost window at `point`, or the whole monitor where there is none.
    fn candidate_at(&self, point: (i32, i32)) -> Rect {
        let window = self.windows.iter().find(|window| window.contains(point));
        window
            .copied()
            .unwrap_or_else(|| self.screens[self.screen_for(point)].shot.rect)
    }

    /// Updates what the mouse at `point` points at.
    pub fn look(&mut self, point: (i32, i32), scale: f32) {
        self.hover = self.hovered(point, scale);
        self.candidate = if self.selection.is_empty() {
            self.candidate_at(point)
        } else {
            Rect::default()
        };
    }

    /// Makes `area` the selection. The hint has done its part then.
    fn select(&mut self, area: Rect) {
        self.selection = area;
        self.hint = None;
        self.hint_wanted = false;
    }

    /// Shows the hint on the monitor at `point`, unless the user has already
    /// found out how to select.
    pub fn show_hint(&mut self, point: (i32, i32)) {
        if self.hint_wanted && self.drag == Drag::Idle {
            self.hint = Some(self.screen_for(point));
        }
    }

    pub fn index_of(&self, window: HWND) -> Option<usize> {
        self.screens
            .iter()
            .position(|screen| screen.window == window)
    }

    /// The monitor holding `point`, or else (in a gap between monitors) the one
    /// sharing most of the bright area.
    pub fn screen_for(&self, point: (i32, i32)) -> usize {
        self.screens
            .iter()
            .position(|screen| screen.shot.rect.contains(point))
            .unwrap_or_else(|| {
                (0..self.screens.len())
                    .max_by_key(|&i| {
                        let shared = self.shown().intersect(&self.screens[i].shot.rect);
                        shared.width() as i64 * shared.height() as i64
                    })
                    .unwrap_or(0)
            })
    }

    /// Whether a monitor shows the pixel at `point`.
    fn on_monitor(&self, point: (i32, i32)) -> bool {
        self.screens
            .iter()
            .any(|screen| screen.shot.rect.contains(point))
    }

    /// The sides on which the mouse at `point` cannot go further.
    pub fn stops(&self, point: (i32, i32)) -> Edges {
        selection::stops(point, |point| self.on_monitor(point))
    }

    /// The sides of `rect` with no monitor beyond them, judged by the middle of
    /// each: a border outside them would not show.
    pub fn cut(&self, rect: &Rect) -> Edges {
        let x = (rect.left + rect.right) / 2;
        let y = (rect.top + rect.bottom) / 2;
        Edges {
            left: !self.on_monitor((rect.left - 1, y)),
            top: !self.on_monitor((x, rect.top - 1)),
            right: !self.on_monitor((rect.right, y)),
            bottom: !self.on_monitor((x, rect.bottom)),
        }
    }

    pub fn pressed(&self) -> Option<Button> {
        match self.drag {
            Drag::Press(button) => Some(button),
            _ => None,
        }
    }

    pub fn toolbar_state(&self) -> ToolbarState {
        ToolbarState {
            hover: self.hover,
            pressed: self.pressed(),
            drawing: self.drawing,
            pen: self.pen,
            copy_failed: self.copy_failed,
        }
    }

    /// What is shown bright: the selection, or the candidate while there is
    /// none.
    fn shown(&self) -> Rect {
        if self.selection.is_empty() {
            self.candidate
        } else {
            self.selection
        }
    }

    /// Whether nothing is being drawn or changed: no button is held down, or it
    /// may still turn out to be a click.
    fn at_rest(&self) -> bool {
        matches!(
            self.drag,
            Drag::Idle
                | Drag::Press(_)
                | Drag::DoubleClick { .. }
                | Drag::Create { started: false, .. }
        )
    }

    /// Whether the edges can be dragged. While something is being dragged the
    /// handles would only be in the way, and while drawing they do nothing.
    fn has_handles(&self) -> bool {
        self.at_rest() && !self.drawing && !self.selection.is_empty()
    }

    /// The toolbar and the monitor it is on, while the selection is at rest
    /// (including while drawing, unless the stroke runs into the toolbar).
    pub fn toolbar(&self) -> Option<(usize, Toolbar)> {
        let selection = &self.selection;
        let drawing = self.drag == Drag::Draw && !self.bar_covered;
        if selection.is_empty() || !(self.at_rest() || drawing) {
            return None;
        }
        let index = self.screen_for(((selection.left + selection.right) / 2, selection.bottom - 1));
        let screen = &self.screens[index];
        Some((
            index,
            Toolbar::place(selection, &screen.shot.rect, screen.scale, self.drawing),
        ))
    }

    fn label(&self) -> Option<(usize, Label)> {
        let shown = self.shown();
        if shown.is_empty() {
            return None;
        }
        let index = self.screen_for((shown.left, shown.top));
        let screen = &self.screens[index];
        let label = Label::place(&shown, &screen.shot.rect, screen.scale);
        Some((index, label))
    }

    fn hint(&self) -> Option<(usize, Hint)> {
        let index = self.hint?;
        if self.drag != Drag::Idle || !self.selection.is_empty() {
            return None;
        }
        let screen = self.screens.get(index)?;
        let hint = Hint {
            zone: toolbar::hint_zone(&screen.shot.rect, screen.scale),
            last_area: !self.last_area.is_empty(),
        };
        Some((index, hint))
    }

    pub fn parts(&self) -> Parts {
        // Where the desktop ends, the border and the handles are inside the
        // edge, one after the other. That is as far as they get from it.
        let scale = self.max_scale;
        let reach = px(BORDER, scale) + px(HANDLE, scale) + HANDLE_SHADOW.reach(scale);
        Parts {
            shown: self.shown(),
            handles: self.has_handles(),
            reach,
            label: self.label(),
            toolbar: self.toolbar(),
            tools: self.toolbar_state(),
            hint: self.hint(),
        }
    }

    /// The windows, and the areas in them, that look different now that the
    /// session has changed from what it was at `before`.
    pub fn dirty(&mut self, before: &Parts) -> Vec<(HWND, Rect)> {
        let mut areas = before.changes(&self.parts());
        areas.push(self.ink.take_changed());
        let mut dirty = Vec::new();
        for screen in &self.screens {
            let origin = screen.shot.rect;
            for area in &areas {
                let part = area.intersect(&origin);
                if !part.is_empty() {
                    dirty.push((screen.window, part.relative_to(&origin)));
                }
            }
        }
        dirty
    }

    pub fn target(&self, point: (i32, i32), scale: f32) -> Target {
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

    pub fn hovered(&self, point: (i32, i32), scale: f32) -> Option<Button> {
        match self.target(point, scale) {
            Target::Button(button) => Some(button),
            _ => None,
        }
    }

    pub fn press(&mut self, point: (i32, i32), scale: f32) {
        self.hover = None;
        self.copy_failed = false;
        self.picked = false;
        self.bar_covered = false;
        self.drag = match self.target(point, scale) {
            Target::Button(button) => {
                self.hover = Some(button);
                Drag::Press(button)
            }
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
            Target::Selection(Hit::Outside) => {
                // The first press can come before any mouse movement.
                self.look(point, scale);
                Drag::Create {
                    anchor: point,
                    original: self.selection,
                    started: false,
                }
            }
            Target::Ink => {
                let colour = PEN_COLOURS[self.pen.colour].0;
                let width = self.pen.width * scale;
                self.ink.begin(point, width, colour);
                Drag::Draw
            }
        };
    }

    /// The second press of a double-click, which comes in place of a plain
    /// one. Anywhere but on the selection it is just that.
    pub fn press_again(&mut self, point: (i32, i32), scale: f32) {
        let picked = self.picked && !self.drawing && !self.selection.is_empty();
        let on_selection = self.target(point, scale) == Target::Selection(Hit::Inside);
        self.press(point, scale);
        if picked || on_selection {
            self.hover = None;
            self.drag = Drag::DoubleClick { anchor: point };
        }
    }

    /// The mouse is at `point`. `straight` (Shift) makes a pen stroke go on in
    /// a straight line.
    pub fn drag_to(&mut self, point: (i32, i32), scale: f32, straight: bool) {
        let (x, y) = point;
        match self.drag {
            Drag::Idle => self.look(point, scale),
            Drag::Create {
                anchor,
                original,
                started,
            } => {
                if started || has_moved(anchor, point, scale) {
                    self.drag = Drag::Create {
                        anchor,
                        original,
                        started: true,
                    };
                    // From here on this is not a click on it.
                    self.candidate = Rect::default();
                    self.select(Rect::from_points(
                        selection::corner(anchor, self.stops(anchor)),
                        selection::corner(point, self.stops(point)),
                    ));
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
            Drag::Press(_) => self.hover = self.hovered(point, scale),
            Drag::DoubleClick { anchor } => {
                if has_moved(anchor, point, scale) {
                    self.drag = Drag::Move {
                        grab: anchor,
                        original: self.selection,
                    };
                    self.drag_to(point, scale, straight);
                }
            }
            Drag::Draw => {
                let line = if straight {
                    self.ink.straighten(point)
                } else {
                    self.ink.extend(point)
                };
                self.uncover(&line);
            }
        }
    }

    /// Hides the toolbar for the rest of the stroke when `line`, its newest
    /// piece, goes under it. Beside the selection it hides no ink and stays.
    fn uncover(&mut self, line: &Rect) {
        if let Some((_, bar)) = self.toolbar() {
            let covers = |area: &Rect| !bar.frame.intersect(area).is_empty();
            self.bar_covered = covers(line) && covers(&self.selection);
        }
    }

    /// Ends the drag at the release point. A click with nothing selected
    /// selects the candidate. A toolbar button pressed and released over it
    /// either changes the drawing settings here or is returned for the caller
    /// to act on, as is Copy after a double-click.
    pub fn release(&mut self, at: Option<((i32, i32), f32)>, straight: bool) -> Option<Button> {
        if let Some((point, scale)) = at {
            self.drag_to(point, scale, straight);
        }
        let drag = self.end_drag();
        let (point, scale) = at?;
        if matches!(drag, Drag::Create { started: false, .. }) && self.selection.is_empty() {
            self.select(self.candidate);
            self.picked = true;
        }
        self.look(point, scale);
        match drag {
            Drag::DoubleClick { .. } => Some(Button::Copy),
            Drag::Press(button) if self.hover == Some(button) => {
                if !self.choose(button) {
                    return Some(button);
                }
                // The toolbar may have grown or shrunk under the mouse.
                self.look(point, scale);
                None
            }
            _ => None,
        }
    }

    /// Stops the drag where it is and returns what it was. A slip of the mouse
    /// that leaves next to nothing selected brings back what was there before.
    pub fn end_drag(&mut self) -> Drag {
        let drag = std::mem::replace(&mut self.drag, Drag::Idle);
        self.bar_covered = false;
        match drag {
            Drag::Create {
                original,
                started: true,
                ..
            } => {
                // More of a slip is forgiven when it would cost a selection.
                let slips = if original.is_empty() { 1 } else { 2 };
                let slip = slips * px(DRAG_THRESHOLD, self.max_scale);
                let made = self.selection;
                if made.is_empty() || (made.width() <= slip && made.height() <= slip) {
                    self.selection = original;
                }
            }
            Drag::Resize { original, .. } if self.selection.is_empty() => {
                self.selection = original;
            }
            Drag::Draw => self.ink.finish(&self.selection),
            _ => {}
        }
        drag
    }

    /// The mouse was taken away, by a system dialog, say. This also comes
    /// after every ordinary release, when there is no drag left to end.
    pub fn lose_mouse(&mut self) {
        if self.end_drag() != Drag::Idle {
            self.hover = None;
        }
    }

    /// Esc or, with `right_click`, the right mouse button: takes back the last
    /// thing that was started. True when nothing is left to take back and the
    /// overlay should close.
    pub fn step_back(&mut self, right_click: bool) -> bool {
        self.copy_failed = false;
        self.bar_covered = false;
        match std::mem::replace(&mut self.drag, Drag::Idle) {
            Drag::Create { original, .. }
            | Drag::Move { original, .. }
            | Drag::Resize { original, .. } => self.selection = original,
            Drag::Draw => self.ink.cancel(),
            Drag::Press(_) | Drag::DoubleClick { .. } => {}
            Drag::Idle if self.drawing => self.drawing = false,
            // To pick another window. Esc closes at once instead, as people who
            // capture all day expect.
            Drag::Idle if right_click && !self.selection.is_empty() => {
                self.selection = Rect::default();
            }
            Drag::Idle => return true,
        }
        false
    }

    /// Moves the selection by (dx, dy), or with `resize` only its right and
    /// bottom edges. Not while the mouse is dragging.
    pub fn nudge(&mut self, (dx, dy): (i32, i32), resize: bool) {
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
    pub fn select_monitor(&mut self, point: (i32, i32)) {
        if self.drag == Drag::Idle {
            self.select(self.screens[self.screen_for(point)].shot.rect);
        }
    }

    /// Selects the area captured last, if there is one. Not while the mouse is
    /// dragging.
    pub fn select_last(&mut self) {
        if self.drag == Drag::Idle && !self.last_area.is_empty() {
            self.select(self.last_area);
        }
    }

    /// Selects the window under the mouse if nothing is selected yet.
    pub fn take_candidate(&mut self) {
        if self.drag == Drag::Idle && self.selection.is_empty() {
            self.select(self.candidate);
        }
    }

    /// Applies a drawing setting from the keyboard. A colour also picks up the
    /// pencil. Not while the mouse is dragging or nothing is selected.
    pub fn choose_by_key(&mut self, button: Button) {
        if self.drag != Drag::Idle || self.selection.is_empty() {
            return;
        }
        if matches!(button, Button::Colour(_)) {
            self.drawing = true;
        }
        self.choose(button);
    }

    /// Applies a drawing setting from the toolbar; false for other buttons.
    pub fn choose(&mut self, button: Button) -> bool {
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
    pub fn scroll(&mut self, delta: i32) -> bool {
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

    /// Makes the pen one step wider or thinner from the keyboard. Not while the
    /// mouse is dragging.
    pub fn step_pen(&mut self, wider: bool) {
        if self.drag == Drag::Idle {
            let notch = WHEEL_DELTA as i32;
            self.scroll(if wider { notch } else { -notch });
        }
    }

    /// Takes back the latest stroke, or with `redo` brings back the stroke
    /// taken back last. Not while a stroke is being drawn.
    pub fn undo(&mut self, redo: bool) {
        if self.drag == Drag::Draw {
            return;
        }
        if redo {
            self.ink.redo();
        } else {
            self.ink.undo();
        }
    }

    pub fn cursor(&self, point: (i32, i32), scale: f32) -> Pointer {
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
            Drag::DoubleClick { .. } => return Pointer::System(IDC_SIZEALL),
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
}
