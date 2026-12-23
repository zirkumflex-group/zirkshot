//! Geometry of the interactive selection: grabbing its edges, moving and
//! resizing it. Everything is in physical pixels of the virtual desktop.

use crate::geometry::Rect;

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
    fn mid_edge_handles_only_on_long_edges() {
        assert_eq!(handle_points(&rect(0, 0, 20, 20), 9).len(), 4);
        assert_eq!(handle_points(&rect(0, 0, 100, 20), 9).len(), 6);
        assert_eq!(handle_points(&rect(0, 0, 100, 100), 9).len(), 8);
    }
}
