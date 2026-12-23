//! The toolbar under the selection: its buttons, where it, its tooltip and the
//! selection's size label go, and the hint shown before there is a selection.
//! Everything is in physical pixels of the virtual desktop; sizes are given in
//! DIPs and scaled by the DPI of the monitor they appear on.

use crate::geometry::{Rect, px};
use crate::theme::{BAR_SHADOW, TIP_SHADOW};

/// Pen colours (0xRRGGBB) and their tooltips, in toolbar order.
pub const PEN_COLOURS: [(u32, &str); COLOURS] = [
    (0xE53935, "Red (1)"),
    (0xFDD835, "Yellow (2)"),
    (0x43A047, "Green (3)"),
    (0x1E88E5, "Blue (4)"),
    (0x000000, "Black (5)"),
    (0xFFFFFF, "White (6)"),
];
/// Preset pen widths in DIPs and their tooltips. The mouse wheel sets the
/// widths in between and beyond.
pub const PEN_WIDTHS: [(f32, &str); WIDTHS] = [
    (2.0, "Thin (or scroll)"),
    (4.0, "Medium (or scroll)"),
    (8.0, "Thick (or scroll)"),
];

/// The preset, as an index into `PEN_WIDTHS`, that stands for a pen `width`
/// DIPs wide.
pub fn nearest_width(width: f32) -> usize {
    match width {
        ..3.0 => 0,
        ..6.0 => 1,
        _ => 2,
    }
}

/// Icon glyph (Segoe Fluent Icons / Segoe MDL2 Assets) and label of the
/// buttons that have one; pen colours and widths are drawn as dots instead.
pub fn face(button: Button) -> Option<(u16, &'static str)> {
    match button {
        Button::Draw => Some((0xE70F, "")),
        Button::Pin => Some((0xE718, "")),
        Button::Copy => Some((0xE8C8, "Copy")),
        Button::Save => Some((0xE74E, "Save")),
        Button::Close => Some((0xE711, "")),
        Button::Colour(_) | Button::Width(_) => None,
    }
}

/// The tooltip of `button`; `drawing` is whether the pencil is on.
pub fn tip(button: Button, drawing: bool) -> &'static str {
    match button {
        Button::Draw if drawing => "Stop drawing (D). Ctrl+Z undoes, Shift draws straight",
        Button::Draw => "Draw (D)",
        Button::Colour(i) => PEN_COLOURS[i].1,
        Button::Width(i) => PEN_WIDTHS[i].1,
        Button::Pin => "Pin on top (P). Right-click a pin for its menu",
        Button::Copy => "Copy (Ctrl+C or double-click)",
        Button::Save => "Save as PNG (Ctrl+S)",
        // Esc turns the pencil off first.
        Button::Close if drawing => "Close",
        Button::Close => "Close (Esc)",
    }
}

/// Shown at the Copy button when copying failed.
pub const COPY_FAILED: &str = "The clipboard is in use. Try again.";

// Sizes in DIPs.
const SPACING: f32 = 10.0;
/// Between the toolbar and the bottom edge of a selection it is inside of,
/// clear of the handle there.
const INSIDE_SPACING: f32 = 20.0;
const MARGIN: f32 = 8.0;
const BAR_PADDING: f32 = 4.0;
const BUTTON_GAP: f32 = 2.0;
const BUTTON_HEIGHT: f32 = 32.0;
const LABELLED_BUTTON_WIDTH: f32 = 80.0;
const ICON_BUTTON_WIDTH: f32 = 36.0;
const OPTION_BUTTON_WIDTH: f32 = 28.0;
/// Room between two groups of buttons, with a thin line in the middle.
const SEPARATOR_SPACE: f32 = 11.0;
/// How much shorter than a button the separator line is at each end.
const SEPARATOR_INSET: f32 = 7.0;
const TIP_HEIGHT: f32 = 26.0;
const TIP_GAP: f32 = 6.0;
const TIP_PADDING: f32 = 10.0;
/// How far a tooltip may reach past the side of the toolbar.
const TIP_OVERHANG: f32 = 90.0;
const LABEL_WIDTH: f32 = 120.0;
const LABEL_HEIGHT: f32 = 22.0;
const LABEL_GAP: f32 = 6.0;
const LABEL_PADDING: f32 = 8.0;
/// How far right of the selection's corner a label inside it starts, clear of
/// the handle there.
const LABEL_INSET: f32 = 16.0;
const HINT_TOP: f32 = 24.0;
const HINT_HEIGHT: f32 = 36.0;
/// The widest the hint may get.
const HINT_WIDTH: f32 = 640.0;

/// How many pen colours and pen widths the toolbar offers.
pub const COLOURS: usize = 6;
pub const WIDTHS: usize = 3;
const BUTTON_COUNT: usize = 1 + COLOURS + WIDTHS + 4;
const SEPARATORS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    /// Turns drawing on and off. While it is on, the pen colours and widths
    /// show next to it.
    Draw,
    Colour(usize),
    Width(usize),
    Pin,
    Copy,
    Save,
    Close,
}

impl Button {
    /// In toolbar order.
    pub const ALL: [Button; BUTTON_COUNT] = [
        Button::Draw,
        Button::Colour(0),
        Button::Colour(1),
        Button::Colour(2),
        Button::Colour(3),
        Button::Colour(4),
        Button::Colour(5),
        Button::Width(0),
        Button::Width(1),
        Button::Width(2),
        Button::Pin,
        Button::Copy,
        Button::Save,
        Button::Close,
    ];

    /// Position in `ALL`.
    fn index(self) -> usize {
        Button::ALL
            .iter()
            .position(|&button| button == self)
            .expect("every button is in ALL")
    }

    /// Pen colours and widths only show while drawing is on.
    fn is_pen_option(self) -> bool {
        matches!(self, Button::Colour(_) | Button::Width(_))
    }

    /// Buttons of different groups have a separator between them.
    fn group(self) -> u8 {
        match self {
            Button::Draw | Button::Colour(_) => 0,
            Button::Width(_) => 1,
            Button::Pin | Button::Copy | Button::Save => 2,
            // Apart from the others: it throws the selection away.
            Button::Close => 3,
        }
    }

    fn width(self) -> f32 {
        match self {
            Button::Copy | Button::Save => LABELLED_BUTTON_WIDTH,
            Button::Colour(_) | Button::Width(_) => OPTION_BUTTON_WIDTH,
            _ => ICON_BUTTON_WIDTH,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Toolbar {
    pub frame: Rect,
    /// Indexed like `Button::ALL`; empty for buttons that are not shown.
    buttons: [Rect; BUTTON_COUNT],
    /// Lines between groups of buttons; empty when unused.
    pub separators: [Rect; SEPARATORS],
    scale: f32,
    /// Whether the selection is not above the toolbar but under it or around
    /// it. The tooltip then goes above, where it does not cover anything.
    above: bool,
}

/// The buttons and separators laid out from (0, 0), and the toolbar width.
fn layout(scale: f32, expanded: bool) -> ([Rect; BUTTON_COUNT], [Rect; SEPARATORS], i32) {
    let padding = px(BAR_PADDING, scale);
    let gap = px(BUTTON_GAP, scale);
    let height = px(BUTTON_HEIGHT, scale);
    let space = px(SEPARATOR_SPACE, scale);
    let line = px(1.0, scale).max(1);
    let inset = px(SEPARATOR_INSET, scale);
    let mut buttons = [Rect::default(); BUTTON_COUNT];
    let mut separators = [Rect::default(); SEPARATORS];
    let mut used_separators = 0;
    let mut x = padding;
    let mut previous: Option<Button> = None;
    for button in Button::ALL {
        if button.is_pen_option() && !expanded {
            continue;
        }
        match previous {
            Some(previous) if previous.group() != button.group() => {
                let left = x + (space - line) / 2;
                separators[used_separators] = Rect {
                    left,
                    top: padding + inset,
                    right: left + line,
                    bottom: padding + height - inset,
                };
                used_separators += 1;
                x += space;
            }
            Some(_) => x += gap,
            None => {}
        }
        let width = px(button.width(), scale);
        buttons[button.index()] = Rect {
            left: x,
            top: padding,
            right: x + width,
            bottom: padding + height,
        };
        x += width;
        previous = Some(button);
    }
    (buttons, separators, x + padding)
}

impl Toolbar {
    /// Centred under the selection; above it (and above its size label, if
    /// they would overlap) when `monitor` has no room below, and just inside
    /// its bottom edge when there is room neither below nor above (a
    /// full-screen selection). `expanded` shows the pen colours
    /// and widths: the bar then grows to the right from where the collapsed bar
    /// starts, so the Draw button stays under the mouse, and moves left only
    /// as far as the monitor edge requires.
    pub fn place(selection: &Rect, monitor: &Rect, scale: f32, expanded: bool) -> Toolbar {
        let (buttons, separators, width) = layout(scale, expanded);
        let collapsed_width = layout(scale, false).2;
        let height = 2 * px(BAR_PADDING, scale) + px(BUTTON_HEIGHT, scale);
        let (spacing, margin) = (px(SPACING, scale), px(MARGIN, scale));
        let centre = (selection.left + selection.right) / 2;
        let left = (centre - collapsed_width / 2)
            .min(monitor.right - margin - collapsed_width)
            .max(monitor.left + margin)
            .min(monitor.right - margin - width)
            .max(monitor.left + margin);
        let label = Label::place(selection, monitor, scale).zone;
        let label_gap = px(LABEL_GAP, scale);
        let mut below = selection.bottom + spacing;
        let mut above = selection.top - spacing - height;
        if label.left < left + width && left < label.right {
            if label.top < selection.top {
                above = label.top - label_gap - height;
            } else {
                // The label is inside, and reaches below a flat selection.
                below = below.max(label.bottom + label_gap);
            }
        }
        let top = if below + height <= monitor.bottom - margin {
            below
        } else if above >= monitor.top + margin {
            above
        } else {
            (selection.bottom - px(INSIDE_SPACING, scale) - height)
                .min(monitor.bottom - margin - height)
                .max(monitor.top + margin)
        };
        Toolbar {
            frame: Rect {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            buttons: buttons.map(|button| button.offset(left, top)),
            separators: separators.map(|line| line.offset(left, top)),
            scale,
            above: top != below,
        }
    }

    /// Where `button` is; empty when it is not shown.
    pub fn rect(&self, button: Button) -> Rect {
        self.buttons[button.index()]
    }

    /// The DPI scale it was laid out for.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The buttons shown, in toolbar order, and where they are.
    pub fn buttons(&self) -> impl Iterator<Item = (Button, Rect)> {
        Button::ALL
            .into_iter()
            .zip(self.buttons)
            .filter(|(_, rect)| !rect.is_empty())
    }

    pub fn button_at(&self, point: (i32, i32)) -> Option<Button> {
        self.buttons()
            .find(|(_, rect)| rect.contains(point))
            .map(|(button, _)| button)
    }

    /// Where tooltips may be.
    fn tip_zone(&self) -> Rect {
        let side = px(TIP_OVERHANG, self.scale);
        // Rounded one by one, as in `tip_rect`.
        let room = px(TIP_GAP, self.scale) + px(TIP_HEIGHT, self.scale);
        Rect {
            left: self.frame.left - side,
            top: self.frame.top - room,
            right: self.frame.right + side,
            bottom: self.frame.bottom + room,
        }
    }

    /// Everything the toolbar, its tooltip and their shadows can cover.
    pub fn zone(&self) -> Rect {
        self.tip_zone()
            .inflate(TIP_SHADOW.reach(self.scale))
            .union(&self.frame.inflate(BAR_SHADOW.reach(self.scale)))
    }

    /// Where the tooltip for `button` goes, given its text width: on the side
    /// of the toolbar away from the selection, as far as `monitor` has room.
    /// Always inside `zone`, with its shadow.
    pub fn tip_rect(&self, button: Button, text_width: i32, monitor: &Rect) -> Rect {
        let zone = self.tip_zone();
        let height = px(TIP_HEIGHT, self.scale);
        let gap = px(TIP_GAP, self.scale);
        let margin = px(MARGIN, self.scale);
        let width = (text_width + 2 * px(TIP_PADDING, self.scale)).min(zone.width());
        let anchor = self.rect(button);
        let left = ((anchor.left + anchor.right) / 2 - width / 2)
            .min(monitor.right - margin - width)
            .max(monitor.left + margin)
            .min(zone.right - width)
            .max(zone.left);
        let below = self.frame.bottom + gap;
        let over = self.frame.top - gap - height;
        let no_room_below = below + height > monitor.bottom - margin;
        let top = if no_room_below || (self.above && over >= monitor.top) {
            over
        } else {
            below
        };
        Rect {
            left,
            top,
            right: left + width,
            bottom: top + height,
        }
    }

    /// The same toolbar relative to `origin`'s top-left corner.
    pub fn relative_to(&self, origin: &Rect) -> Toolbar {
        Toolbar {
            frame: self.frame.relative_to(origin),
            buttons: self.buttons.map(|button| button.relative_to(origin)),
            separators: self.separators.map(|line| line.relative_to(origin)),
            ..*self
        }
    }
}

/// The selection's size, above its top-left corner, or just inside it when the
/// monitor has no room above.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Label {
    /// The area it may use; the label is only as wide as its text.
    pub zone: Rect,
    /// Where it starts if the monitor does not end before its end.
    left: i32,
    /// The width and height it shows.
    pub size: (i32, i32),
}

impl Label {
    pub fn place(selection: &Rect, monitor: &Rect, scale: f32) -> Label {
        let width = px(LABEL_WIDTH, scale);
        let height = px(LABEL_HEIGHT, scale);
        let gap = px(LABEL_GAP, scale);
        let above = selection.top - gap - height;
        let (left, top) = if above >= monitor.top {
            (selection.left, above)
        } else {
            // The corner may lie off every monitor, above a lower one.
            let top = selection.top.max(monitor.top) + gap;
            (selection.left + px(LABEL_INSET, scale), top)
        };
        let start = left.min(monitor.right - width).max(monitor.left);
        Label {
            zone: Rect {
                left: start,
                top,
                right: start + width,
                bottom: top + height,
            },
            left,
            size: (selection.width(), selection.height()),
        }
    }

    /// The label itself, given its text width.
    pub fn rect(&self, text_width: i32, scale: f32) -> Rect {
        let width = (text_width + 2 * px(LABEL_PADDING, scale)).min(self.zone.width());
        let left = self.left.min(self.zone.right - width).max(self.zone.left);
        Rect {
            left,
            right: left + width,
            ..self.zone
        }
    }

    /// The same label relative to `origin`'s top-left corner.
    pub fn relative_to(&self, origin: &Rect) -> Label {
        Label {
            zone: self.zone.relative_to(origin),
            left: self.left - origin.left,
            ..*self
        }
    }
}

/// Where the hint goes on `monitor`, given its width: at the top, in the middle.
pub fn hint_rect(monitor: &Rect, width: i32, scale: f32) -> Rect {
    let left = monitor.left + (monitor.width() - width) / 2;
    let top = monitor.top + px(HINT_TOP, scale);
    Rect {
        left,
        top,
        right: left + width,
        bottom: top + px(HINT_HEIGHT, scale),
    }
}

/// The widest the hint may be on `monitor`.
pub fn hint_room(monitor: &Rect, scale: f32) -> i32 {
    px(HINT_WIDTH, scale).min(monitor.width() - 2 * px(MARGIN, scale))
}

/// Everything the hint and its shadow can cover.
pub fn hint_zone(monitor: &Rect, scale: f32) -> Rect {
    hint_rect(monitor, hint_room(monitor, scale), scale).inflate(BAR_SHADOW.reach(scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    const MONITOR: Rect = Rect {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };

    #[test]
    fn toolbar_sits_under_the_selection_when_there_is_room() {
        let toolbar = Toolbar::place(&rect(500, 300, 900, 600), &MONITOR, 1.0, false);
        assert_eq!(toolbar.frame.top, 610);
        assert_eq!((toolbar.frame.left + toolbar.frame.right) / 2, 700);
        let copy = toolbar.rect(Button::Copy);
        assert_eq!(
            toolbar.button_at((copy.left + 1, copy.top + 1)),
            Some(Button::Copy)
        );
        assert_eq!(toolbar.button_at((0, 0)), None);
    }

    #[test]
    fn toolbar_moves_above_then_inside_when_the_monitor_ends() {
        let low = Toolbar::place(&rect(500, 300, 900, 1070), &MONITOR, 1.0, false);
        // Clear of the size label, which is 22 pixels high.
        assert_eq!(low.frame.bottom, 300 - 6 - 22 - 6);
        // A wide selection has its label far to the left of the toolbar.
        let wide = Toolbar::place(&rect(100, 300, 1800, 1070), &MONITOR, 1.0, false);
        assert_eq!(wide.frame.bottom, 290);
        let full = Toolbar::place(&MONITOR, &MONITOR, 1.0, false);
        assert_eq!(full.frame.bottom, MONITOR.bottom - 20);
        assert!(full.frame.top > MONITOR.top);
    }

    #[test]
    fn toolbar_stays_on_its_monitor_and_scales() {
        let monitor = rect(-1920, 0, 0, 1080);
        let toolbar = Toolbar::place(&rect(-1910, 100, -1900, 110), &monitor, 1.5, false);
        assert_eq!(toolbar.frame.left, -1920 + 12);
        assert_eq!(toolbar.frame.height(), px(40.0, 1.5));
    }

    const SCALES: [f32; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.25];

    #[test]
    fn toolbar_stays_clear_of_a_label_inside_a_flat_selection() {
        for scale in SCALES {
            let selection = rect(800, 0, 1000, 10);
            let label = Label::place(&selection, &MONITOR, scale).zone;
            let toolbar = Toolbar::place(&selection, &MONITOR, scale, false);
            assert!(toolbar.frame.top > label.bottom, "{scale}");
        }
        // Beside the label it stays close to the selection.
        let toolbar = Toolbar::place(&rect(0, 0, 1900, 10), &MONITOR, 1.0, false);
        assert_eq!(toolbar.frame.top, 20);
    }

    #[test]
    fn close_stands_apart_from_save() {
        let toolbar = Toolbar::place(&rect(500, 300, 900, 600), &MONITOR, 1.0, true);
        let gap = |a, b| toolbar.rect(b).left - toolbar.rect(a).right;
        assert_eq!(gap(Button::Copy, Button::Save), 2);
        assert_eq!(gap(Button::Save, Button::Close), 11);
        assert!(toolbar.separators.iter().all(|line| !line.is_empty()));
    }

    /// Whether all of `inner` is inside `outer`.
    fn holds(outer: &Rect, inner: &Rect) -> bool {
        outer.union(inner) == *outer
    }

    #[test]
    fn toolbar_zone_holds_the_bar_and_every_tooltip_with_their_shadows() {
        for scale in SCALES {
            for selection in [rect(0, 100, 40, 300), rect(900, 100, 1100, 300), MONITOR] {
                let toolbar = Toolbar::place(&selection, &MONITOR, scale, true);
                let zone = toolbar.zone();
                let bar = toolbar.frame.inflate(px(20.0, scale));
                assert!(holds(&zone, &bar), "{scale}");
                for (button, _) in toolbar.buttons() {
                    for text_width in [30, 150, 400] {
                        let tip = toolbar.tip_rect(button, text_width, &MONITOR);
                        assert!(holds(&zone, &tip.inflate(px(10.0, scale))), "{scale}");
                        assert!(holds(&MONITOR, &tip), "{scale}");
                    }
                }
            }
        }
    }

    #[test]
    fn tooltip_goes_on_the_side_away_from_the_selection() {
        for scale in SCALES {
            // Room below; only above; neither.
            for selection in [
                rect(400, 300, 900, 600),
                rect(1830, 1010, 1920, 1080),
                MONITOR,
            ] {
                let toolbar = Toolbar::place(&selection, &MONITOR, scale, false);
                let label = Label::place(&selection, &MONITOR, scale).zone;
                for (button, _) in toolbar.buttons() {
                    let tip = toolbar.tip_rect(button, 150, &MONITOR);
                    assert!(tip.intersect(&toolbar.frame).is_empty());
                    assert!(tip.intersect(&label).is_empty(), "{scale}");
                    if selection == MONITOR {
                        assert!(tip.bottom < toolbar.frame.top);
                    } else {
                        assert!(tip.intersect(&selection).is_empty(), "{scale}");
                    }
                }
            }
        }
    }

    #[test]
    fn label_goes_above_or_inside() {
        let label = Label::place(&rect(100, 300, 400, 500), &MONITOR, 1.0);
        assert_eq!((label.zone.left, label.zone.bottom), (100, 294));
        // Inside it starts clear of the handle at the corner.
        let label = Label::place(&rect(100, 0, 400, 500), &MONITOR, 1.0);
        assert_eq!((label.zone.left, label.zone.top), (116, 6));
        let label = Label::place(&rect(1900, 300, 1910, 500), &MONITOR, 1.0);
        assert_eq!(label.zone.right, 1920);
        // Drawn from a lower monitor up into a higher one beside it.
        let label = Label::place(&rect(500, -200, 2500, 900), &MONITOR, 1.0);
        assert_eq!((label.zone.left, label.zone.top), (516, 6));
    }

    #[test]
    fn label_starts_at_the_selection_unless_the_monitor_ends() {
        let label_at = |left| Label::place(&rect(left, 300, left + 9, 500), &MONITOR, 1.0);
        let width = 50 + 2 * 8;
        assert_eq!(label_at(100).rect(50, 1.0).left, 100);
        assert_eq!(label_at(1840).rect(50, 1.0).left, 1840);
        assert_eq!(label_at(1900).rect(50, 1.0).right, 1920);
        assert_eq!(label_at(1900).rect(50, 1.0).width(), width);
        // A text too long for it is cut rather than let out of the zone.
        assert_eq!(label_at(100).rect(500, 1.0), label_at(100).zone);
    }

    #[test]
    fn hint_is_centred_at_the_top_and_fits_the_monitor() {
        let hint = hint_rect(&MONITOR, 500, 1.0);
        assert_eq!(hint, rect(710, 24, 1210, 60));
        for scale in SCALES {
            for monitor in [MONITOR, rect(-1080, 200, 0, 2120), rect(0, 0, 800, 600)] {
                let widest = hint_rect(&monitor, hint_room(&monitor, scale), scale);
                assert!(holds(&monitor, &widest));
                assert!(holds(&hint_zone(&monitor, scale), &widest.inflate(20)));
            }
        }
    }

    #[test]
    fn every_pen_width_has_a_button() {
        for (i, (width, _)) in PEN_WIDTHS.into_iter().enumerate() {
            assert_eq!(nearest_width(width), i);
        }
        assert_eq!(
            [1.0, 3.0, 5.0, 6.0, 48.0].map(nearest_width),
            [0, 1, 1, 2, 2]
        );
    }
}
