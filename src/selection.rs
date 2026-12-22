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

/// The sides on which the desktop ends right beside `point`, so that the mouse
/// cannot go further that way. `on_monitor` tells whether a monitor shows a
/// pixel.
pub fn stops(point: (i32, i32), on_monitor: impl Fn((i32, i32)) -> bool) -> Edges {
    let (x, y) = point;
    if !on_monitor(point) {
        return Edges::default();
    }
    Edges {
        left: !on_monitor((x - 1, y)),
        top: !on_monitor((x, y - 1)),
        right: !on_monitor((x + 1, y)),
        bottom: !on_monitor((x, y + 1)),
    }
}

/// `point` as a corner of a selection. A selection ends just before the pixel
/// at its right and bottom, so where the mouse cannot go further the corner is
/// put one pixel on; the last column and row could not be selected otherwise.
pub fn corner((x, y): (i32, i32), stops: Edges) -> (i32, i32) {
    (x + i32::from(stops.right), y + i32::from(stops.bottom))
}

/// How far a drag from `grab` to `point` moves the grabbed `edges` of
/// `original`. The mouse holds an edge some pixels beside it, but where the
/// mouse cannot go further the edge goes all the way to the end of the desktop.
pub fn edge_shift(
    original: &Rect,
    edges: Edges,
    grab: (i32, i32),
    point: (i32, i32),
    stops: Edges,
) -> (i32, i32) {
    let (x, y) = corner(point, stops);
    let edge_x = if edges.left {
        original.left
    } else {
        original.right
    };
    let edge_y = if edges.top {
        original.top
    } else {
        original.bottom
    };
    // Not moved is not moved, even when the edge was grabbed at the very end.
    let shift_x = match point.0 - grab.0 {
        0 => 0,
        _ if stops.left || stops.right => x - edge_x,
        moved => moved,
    };
    let shift_y = match point.1 - grab.1 {
        0 => 0,
        _ if stops.top || stops.bottom => y - edge_y,
        moved => moved,
    };
    (shift_x, shift_y)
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

/// `original` with its right and bottom edges moved by (dx, dy), at least one
/// pixel in size and inside `bounds`.
pub fn grown(original: &Rect, dx: i32, dy: i32, bounds: &Rect) -> Rect {
    Rect {
        right: (original.right + dx)
            .min(bounds.right)
            .max(original.left + 1),
        bottom: (original.bottom + dy)
            .min(bounds.bottom)
            .max(original.top + 1),
        ..*original
    }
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
        let below = selection.bottom + spacing;
        let label = label_zone(selection, monitor, scale);
        let above = if label.top < selection.top && label.left < left + width && left < label.right
        {
            label.top - px(LABEL_GAP, scale) - height
        } else {
            selection.top - spacing - height
        };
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
            buttons: buttons.map(|button| button.offset(left, top)),
            separators: separators.map(|line| line.offset(left, top)),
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
        Toolbar {
            frame: self.frame.relative_to(origin),
            buttons: self.buttons.map(|button| button.relative_to(origin)),
            separators: self.separators.map(|line| line.relative_to(origin)),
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

    /// Two monitors side by side, the right one shorter.
    fn on_monitor(point: (i32, i32)) -> bool {
        MONITOR.contains(point) || rect(1920, 0, 3200, 720).contains(point)
    }

    #[test]
    fn mouse_stops_only_where_no_monitor_goes_on() {
        assert_eq!(stops((500, 500), on_monitor), Edges::default());
        let ends = stops((0, 0), on_monitor);
        assert!(ends.left && ends.top && !ends.right && !ends.bottom);
        // The right monitor goes on beside the top of the left one only.
        assert_eq!(stops((1919, 500), on_monitor), Edges::default());
        assert!(stops((1919, 900), on_monitor).right);
        assert!(stops((2000, 719), on_monitor).bottom);
        assert_eq!(stops((2000, 900), on_monitor), Edges::default());
    }

    #[test]
    fn dragging_corner_to_corner_selects_the_whole_monitor() {
        let on_monitor = |point| MONITOR.contains(point);
        let at = |point| corner(point, stops(point, on_monitor));
        assert_eq!(Rect::from_points(at((0, 0)), at((1919, 1079))), MONITOR);
        assert_eq!(Rect::from_points(at((1919, 1079)), at((0, 0))), MONITOR);
        assert_eq!(at((1918, 1078)), (1918, 1078));
    }

    #[test]
    fn resizing_reaches_the_end_however_the_edge_was_grabbed() {
        let original = rect(100, 100, 300, 200);
        let right = Edges {
            right: true,
            ..Edges::default()
        };
        let shift = |grab, point| {
            let stops = stops(point, |point| MONITOR.contains(point));
            edge_shift(&original, right, grab, point, stops)
        };
        // Grabbed five pixels outside the edge, then inside it.
        assert_eq!(shift((305, 150), (405, 150)).0, 100);
        assert_eq!(shift((305, 150), (1919, 150)).0, 1920 - 300);
        assert_eq!(shift((295, 150), (1919, 150)).0, 1920 - 300);
        assert_eq!(shift((305, 150), (0, 150)).0, -300);
        // A click at the end of the desktop moves nothing.
        assert_eq!(shift((1919, 150), (1919, 150)), (0, 0));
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
    fn growing_keeps_a_pixel_and_stays_on_the_desktop() {
        let original = rect(100, 100, 105, 200);
        assert_eq!(grown(&original, 1, -1, &MONITOR), rect(100, 100, 106, 199));
        assert_eq!(grown(&original, -10, 0, &MONITOR), rect(100, 100, 101, 200));
        assert_eq!(
            grown(&original, 5000, 5000, &MONITOR),
            rect(100, 100, 1920, 1080)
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
        // Clear of the size label, which is 22 pixels high.
        assert_eq!(low.frame.bottom, 300 - 6 - 22 - 6);
        // A wide selection has its label far to the left of the toolbar.
        let wide = Toolbar::place(&rect(100, 300, 1800, 1070), &MONITOR, 1.0, false);
        assert_eq!(wide.frame.bottom, 290);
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
        for (button, _) in toolbar.buttons() {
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
