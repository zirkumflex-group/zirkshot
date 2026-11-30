//! Geometry of the interactive selection: grabbing its edges, moving and
//! resizing it, and where the toolbar, its tooltip and the size label go.
//! Everything is in physical pixels of the virtual desktop; sizes are given in
//! DIPs and scaled by the DPI of the monitor they appear on.

use crate::geometry::Rect;

/// A size in device-independent pixels as physical pixels.
pub fn px(dips: f32, scale: f32) -> i32 {
    (dips * scale).round() as i32
}

/// Which edges of the selection a drag moves; two for a corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Outside,
    Inside,
    Edges(Edges),
}

/// What of `selection` is under `point`. Edges can be grabbed up to `grip`
/// pixels outside the border; on the inside the band is narrower for small
/// selections, so that they can still be grabbed in the middle and moved.
pub fn hit_test(selection: &Rect, point: (i32, i32), grip: i32) -> Hit {
    if selection.is_empty() || !selection.inflate(grip).contains(point) {
        return Hit::Outside;
    }
    let (x, y) = point;
    let inner_x = grip.min(selection.width() / 4);
    let inner_y = grip.min(selection.height() / 4);
    let edges = Edges {
        left: x < selection.left + inner_x,
        top: y < selection.top + inner_y,
        right: x >= selection.right - inner_x,
        bottom: y >= selection.bottom - inner_y,
    };
    if edges == Edges::default() {
        Hit::Inside
    } else {
        Hit::Edges(edges)
    }
}

/// `original` with the grabbed edges moved by (dx, dy). Dragging an edge past
/// the opposite one flips the selection instead of collapsing it.
pub fn resized(original: &Rect, edges: Edges, dx: i32, dy: i32) -> Rect {
    let mut rect = *original;
    if edges.left {
        rect.left += dx;
    }
    if edges.right {
        rect.right += dx;
    }
    if edges.top {
        rect.top += dy;
    }
    if edges.bottom {
        rect.bottom += dy;
    }
    Rect::from_points((rect.left, rect.top), (rect.right, rect.bottom))
}

/// `original` moved by (dx, dy), stopping at the edges of `bounds`.
pub fn moved(original: &Rect, dx: i32, dy: i32, bounds: &Rect) -> Rect {
    let dx = dx
        .min(bounds.right - original.right)
        .max(bounds.left - original.left);
    let dy = dy
        .min(bounds.bottom - original.bottom)
        .max(bounds.top - original.top);
    original.offset(dx, dy)
}

/// Centres of the resize handles: the corners, plus the middle of each edge
/// when that edge is long enough for the handles not to crowd.
pub fn handle_points(selection: &Rect, handle: i32) -> Vec<(i32, i32)> {
    let Rect {
        left,
        top,
        right,
        bottom,
    } = *selection;
    let mut points = vec![(left, top), (right, top), (left, bottom), (right, bottom)];
    if selection.width() >= handle * 4 {
        let middle = (left + right) / 2;
        points.extend([(middle, top), (middle, bottom)]);
    }
    if selection.height() >= handle * 4 {
        let middle = (top + bottom) / 2;
        points.extend([(left, middle), (right, middle)]);
    }
    points
}

// Sizes in DIPs.
const SPACING: f32 = 10.0;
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

/// How many pen colours and pen widths the toolbar offers.
pub const COLOURS: usize = 6;
pub const WIDTHS: usize = 3;
const BUTTON_COUNT: usize = 1 + COLOURS + WIDTHS + 4;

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
        let actions = 1 + COLOURS + WIDTHS;
        match self {
            Button::Draw => 0,
            Button::Colour(i) => 1 + i,
            Button::Width(i) => 1 + COLOURS + i,
            Button::Pin => actions,
            Button::Copy => actions + 1,
            Button::Save => actions + 2,
            Button::Close => actions + 3,
        }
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
            _ => 2,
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
    pub separators: [Rect; 2],
    scale: f32,
}

/// The buttons and separators laid out from (0, 0), and the toolbar width.
fn layout(scale: f32, expanded: bool) -> ([Rect; BUTTON_COUNT], [Rect; 2], i32) {
    let padding = px(BAR_PADDING, scale);
    let gap = px(BUTTON_GAP, scale);
    let height = px(BUTTON_HEIGHT, scale);
    let space = px(SEPARATOR_SPACE, scale);
    let line = px(1.0, scale).max(1);
    let inset = px(SEPARATOR_INSET, scale);
    let mut buttons = [Rect::default(); BUTTON_COUNT];
    let mut separators = [Rect::default(); 2];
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

/// `rect` moved by (dx, dy); an empty rectangle stays empty at the origin.
fn shifted(rect: Rect, dx: i32, dy: i32) -> Rect {
    if rect.is_empty() {
        Rect::default()
    } else {
        rect.offset(dx, dy)
    }
}

impl Toolbar {
    /// Centred under the selection; above it when `monitor` has no room
    /// below, and just inside its bottom edge when there is room neither below
    /// nor above (a full-screen selection). `expanded` shows the pen colours
    /// and widths: the bar then grows to the right from where the collapsed bar
    /// starts, so the Draw button stays under the mouse, and moves left only
    /// as far as the monitor edge requires.
    pub fn place(selection: &Rect, monitor: &Rect, scale: f32, expanded: bool) -> Toolbar {
        let (buttons, separators, width) = layout(scale, expanded);
        let collapsed_width = if expanded {
            layout(scale, false).2
        } else {
            width
        };
        let height = 2 * px(BAR_PADDING, scale) + px(BUTTON_HEIGHT, scale);
        let (spacing, margin) = (px(SPACING, scale), px(MARGIN, scale));
        let centre = (selection.left + selection.right) / 2;
        let left = (centre - collapsed_width / 2)
            .min(monitor.right - margin - collapsed_width)
            .max(monitor.left + margin)
            .min(monitor.right - margin - width)
            .max(monitor.left + margin);
        let below = selection.bottom + spacing;
        let above = selection.top - spacing - height;
        let top = if below + height <= monitor.bottom - margin {
            below
        } else if above >= monitor.top + margin {
            above
        } else {
            (selection.bottom - spacing - height)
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
            buttons: buttons.map(|button| shifted(button, left, top)),
            separators: separators.map(|line| shifted(line, left, top)),
            scale,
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

    pub fn button_at(&self, point: (i32, i32)) -> Option<Button> {
        Button::ALL
            .into_iter()
            .find(|&button| self.rect(button).contains(point))
    }

    /// Everything the toolbar and its tooltip can cover.
    pub fn zone(&self) -> Rect {
        let side = px(TIP_OVERHANG, self.scale);
        let room = px(TIP_GAP + TIP_HEIGHT, self.scale);
        Rect {
            left: self.frame.left - side,
            top: self.frame.top - room,
            right: self.frame.right + side,
            bottom: self.frame.bottom + room,
        }
    }

    /// Where the tooltip for `button` goes, given its text width: under the
    /// toolbar, or above it at the bottom of `monitor`. Always inside `zone`.
    pub fn tip_rect(&self, button: Button, text_width: i32, monitor: &Rect) -> Rect {
        let zone = self.zone();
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
        let top = if below + height <= monitor.bottom - margin {
            below
        } else {
            self.frame.top - gap - height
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
        let (dx, dy) = (-origin.left, -origin.top);
        Toolbar {
            frame: self.frame.relative_to(origin),
            buttons: self.buttons.map(|button| shifted(button, dx, dy)),
            separators: self.separators.map(|line| shifted(line, dx, dy)),
            scale: self.scale,
        }
    }
}

/// The area the size label may use: above the selection's top-left corner, or
/// just inside it when `monitor` has no room above. The label itself is only
/// as wide as its text.
pub fn label_zone(selection: &Rect, monitor: &Rect, scale: f32) -> Rect {
    let (width, height, gap) = (
        px(LABEL_WIDTH, scale),
        px(LABEL_HEIGHT, scale),
        px(LABEL_GAP, scale),
    );
    let left = selection.left.min(monitor.right - width).max(monitor.left);
    let above = selection.top - gap - height;
    let top = if above >= monitor.top {
        above
    } else {
        selection.top + gap
    };
    Rect {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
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
    fn hit_test_finds_inside_edges_corners_and_outside() {
        let selection = rect(100, 100, 300, 200);
        assert_eq!(hit_test(&selection, (200, 150), 8), Hit::Inside);
        assert_eq!(hit_test(&selection, (50, 150), 8), Hit::Outside);
        let left = Edges {
            left: true,
            ..Edges::default()
        };
        assert_eq!(hit_test(&selection, (95, 150), 8), Hit::Edges(left));
        assert_eq!(hit_test(&selection, (104, 150), 8), Hit::Edges(left));
        let bottom_right = Edges {
            right: true,
            bottom: true,
            ..Edges::default()
        };
        assert_eq!(
            hit_test(&selection, (305, 205), 8),
            Hit::Edges(bottom_right)
        );
    }

    #[test]
    fn tiny_selection_can_still_be_grabbed_inside() {
        let selection = rect(100, 100, 106, 106);
        assert_eq!(hit_test(&selection, (103, 103), 8), Hit::Inside);
        assert!(matches!(
            hit_test(&selection, (98, 103), 8),
            Hit::Edges(Edges { left: true, .. })
        ));
    }

    #[test]
    fn resizing_past_the_opposite_edge_flips() {
        let original = rect(100, 100, 300, 200);
        let right = Edges {
            right: true,
            ..Edges::default()
        };
        assert_eq!(resized(&original, right, 50, 99), rect(100, 100, 350, 200));
        assert_eq!(resized(&original, right, -250, 0), rect(50, 100, 100, 200));
    }

    #[test]
    fn moving_stops_at_the_desktop_edge() {
        let original = rect(100, 100, 300, 200);
        assert_eq!(moved(&original, 10, -5, &MONITOR), rect(110, 95, 310, 195));
        assert_eq!(
            moved(&original, -500, 2000, &MONITOR),
            rect(0, 980, 200, 1080)
        );
    }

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
        assert_eq!(low.frame.bottom, 290);
        let full = Toolbar::place(&MONITOR, &MONITOR, 1.0, false);
        assert!(full.frame.bottom <= MONITOR.bottom - 8);
        assert!(full.frame.top > MONITOR.top);
    }

    #[test]
    fn toolbar_stays_on_its_monitor_and_scales() {
        let monitor = rect(-1920, 0, 0, 1080);
        let toolbar = Toolbar::place(&rect(-1910, 100, -1900, 110), &monitor, 1.5, false);
        assert_eq!(toolbar.frame.left, -1920 + 12);
        assert_eq!(toolbar.frame.height(), px(40.0, 1.5));
    }

    #[test]
    fn tooltip_stays_inside_the_toolbar_zone_and_monitor() {
        let toolbar = Toolbar::place(&rect(0, 300, 40, 600), &MONITOR, 1.0, false);
        for button in Button::ALL
            .into_iter()
            .filter(|&button| !toolbar.rect(button).is_empty())
        {
            let tip = toolbar.tip_rect(button, 150, &MONITOR);
            assert_eq!(tip.union(&toolbar.zone()), toolbar.zone());
            assert!(tip.left >= 8);
            assert!(tip.top > toolbar.frame.bottom);
        }
        let low = Toolbar::place(&MONITOR, &MONITOR, 1.0, false);
        let tip = low.tip_rect(Button::Save, 150, &MONITOR);
        assert!(tip.bottom < low.frame.top);
    }

    #[test]
    fn label_goes_above_or_inside() {
        let zone = label_zone(&rect(100, 300, 400, 500), &MONITOR, 1.0);
        assert_eq!(zone.bottom, 294);
        let zone = label_zone(&rect(100, 0, 400, 500), &MONITOR, 1.0);
        assert_eq!(zone.top, 6);
        let zone = label_zone(&rect(1900, 300, 1910, 500), &MONITOR, 1.0);
        assert_eq!(zone.right, 1920);
    }

    #[test]
    fn mid_edge_handles_only_on_long_edges() {
        assert_eq!(handle_points(&rect(0, 0, 20, 20), 9).len(), 4);
        assert_eq!(handle_points(&rect(0, 0, 100, 20), 9).len(), 6);
        assert_eq!(handle_points(&rect(0, 0, 100, 100), 9).len(), 8);
    }
}
