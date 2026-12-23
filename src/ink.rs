//! Freehand pen strokes drawn on the frozen screen, with undo and redo.
//!
//! Points are physical pixels of the virtual desktop, so a stroke stays on
//! the screen content it was drawn over when the selection is moved or
//! resized. Only the part inside the selection is shown and exported. A
//! stroke can end in a straight line, drawn with Shift held.

use crate::draw::{Canvas, line_area};
use crate::geometry::Rect;

/// Pen widths in DIPs that the mouse wheel steps through, thinnest first.
pub const WIDTH_STEPS: [f32; 17] = [
    1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 14.0, 16.0, 20.0, 24.0, 28.0, 32.0, 40.0, 48.0,
];

/// The pen width `notches` wheel steps wider than `width` (thinner when
/// negative), stopping at the thinnest and the widest step.
pub fn step_width(width: f32, notches: i32) -> f32 {
    let mut width = width;
    for _ in 0..notches.unsigned_abs() {
        let next = if notches > 0 {
            WIDTH_STEPS.into_iter().find(|&step| step > width)
        } else {
            WIDTH_STEPS.into_iter().rev().find(|&step| step < width)
        };
        let Some(next) = next else {
            break;
        };
        width = next;
    }
    width
}

struct Stroke {
    points: Vec<(i32, i32)>,
    /// In physical pixels.
    width: f32,
    /// `0xRRGGBB`.
    colour: u32,
    /// Every pixel the stroke can touch.
    bounds: Rect,
    /// The straight line its last piece is, while Shift is held.
    line: Option<Line>,
}

/// A straight line at the end of a stroke, whose end follows the mouse.
#[derive(Clone, Copy)]
struct Line {
    /// Index of the point it starts at.
    start: usize,
    /// The bounds of the stroke up to that point.
    before: Rect,
    /// Where the mouse was last. The line ends beside it when it was put level,
    /// upright or diagonal.
    mouse: (i32, i32),
}

/// Lines closer than this to level, upright or diagonal become exactly that:
/// the tangent of 5 degrees.
const SNAP: f32 = 0.0875;

/// How far the mouse may move after Shift was let go before the stroke goes on
/// freehand from the end of its straight line.
const LET_GO: i32 = 8;

/// The end of a straight line from `from` to the mouse at `to`.
fn straight_end(from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let (width, height) = (dx.abs(), dy.abs());
    if height as f32 <= SNAP * width as f32 {
        (to.0, from.1)
    } else if width as f32 <= SNAP * height as f32 {
        (from.0, to.1)
    } else if (width - height).abs() as f32 <= SNAP * (width + height) as f32 {
        let side = (width + height) / 2;
        (from.0 + side * dx.signum(), from.1 + side * dy.signum())
    } else {
        to
    }
}

#[derive(Default)]
pub struct Ink {
    strokes: Vec<Stroke>,
    /// Undone strokes, the most recent last; cleared when a new stroke is kept.
    undone: Vec<Stroke>,
    /// Where the ink changed since `take_changed` was last called.
    changed: Rect,
}

impl Ink {
    /// The area to repaint for the changes since the last call.
    pub fn take_changed(&mut self) -> Rect {
        std::mem::take(&mut self.changed)
    }

    fn mark(&mut self, area: Rect) {
        self.changed = self.changed.union(&area);
    }

    /// Starts a stroke at `point`.
    pub fn begin(&mut self, point: (i32, i32), width: f32, colour: u32) {
        let stroke = Stroke {
            points: vec![point],
            width,
            colour,
            bounds: line_area(point, point, width),
            line: None,
        };
        self.mark(stroke.bounds);
        self.strokes.push(stroke);
    }

    /// Continues the stroke started last to `point`. Returns the area the new
    /// piece covers.
    pub fn extend(&mut self, point: (i32, i32)) -> Rect {
        let Some(stroke) = self.strokes.last_mut() else {
            return Rect::default();
        };
        // Shift is often let go just before the mouse button. That must not
        // add a hook from the end of the line to the mouse beside it.
        let beside = |mouse: (i32, i32)| {
            (mouse.0 - point.0).abs() <= LET_GO && (mouse.1 - point.1).abs() <= LET_GO
        };
        if stroke.line.is_some_and(|line| beside(line.mouse)) {
            return Rect::default();
        }
        stroke.line = None;
        let last = stroke.points[stroke.points.len() - 1];
        if last == point {
            return Rect::default();
        }
        stroke.points.push(point);
        let area = line_area(last, point, stroke.width);
        stroke.bounds = stroke.bounds.union(&area);
        self.mark(area);
        area
    }

    /// Continues the stroke started last with one straight line to `point`,
    /// which replaces the line of the call before. Returns the area it covers.
    pub fn straighten(&mut self, point: (i32, i32)) -> Rect {
        let Some(stroke) = self.strokes.last_mut() else {
            return Rect::default();
        };
        let last = stroke.points.len() - 1;
        let line = stroke.line.unwrap_or(Line {
            start: last,
            before: stroke.bounds,
            mouse: point,
        });
        stroke.line = Some(Line {
            mouse: point,
            ..line
        });
        let (start, old_end) = (stroke.points[line.start], stroke.points[last]);
        let end = straight_end(start, point);
        if end == old_end {
            return Rect::default();
        }
        stroke.points.truncate(line.start + 1);
        if end != start {
            stroke.points.push(end);
        }
        let removed = line_area(start, old_end, stroke.width);
        let area = line_area(start, end, stroke.width);
        stroke.bounds = line.before.union(&area);
        self.mark(removed.union(&area));
        area
    }

    /// Drops the stroke started last. What could be redone still can.
    pub fn cancel(&mut self) {
        if let Some(stroke) = self.strokes.pop() {
            self.mark(stroke.bounds);
        }
    }

    /// Ends the stroke started last. It is kept, and replaces whatever could
    /// be redone, when it reaches into `visible`; otherwise nothing of it
    /// shows, so it is dropped rather than taking an undo step.
    pub fn finish(&mut self, visible: &Rect) {
        let Some(stroke) = self.strokes.last() else {
            return;
        };
        if stroke.bounds.intersect(visible).is_empty() {
            self.strokes.pop();
        } else {
            self.undone.clear();
        }
    }

    /// Removes the latest stroke.
    pub fn undo(&mut self) {
        if let Some(stroke) = self.strokes.pop() {
            self.mark(stroke.bounds);
            self.undone.push(stroke);
        }
    }

    /// Brings back the stroke undone last.
    pub fn redo(&mut self) {
        if let Some(stroke) = self.undone.pop() {
            self.mark(stroke.bounds);
            self.strokes.push(stroke);
        }
    }

    /// Draws every stroke onto `canvas`, whose top-left pixel is at `origin`
    /// on the virtual desktop. The canvas clip limits what is touched.
    pub fn draw(&self, canvas: &mut Canvas, origin: (i32, i32)) {
        for stroke in &self.strokes {
            canvas.polyline(
                &stroke.points,
                stroke.bounds,
                origin,
                stroke.width,
                stroke.colour,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VISIBLE: Rect = Rect {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 1000,
    };

    fn started_at(point: (i32, i32)) -> Ink {
        let mut ink = Ink::default();
        ink.begin(point, 4.0, 0);
        ink
    }

    #[test]
    fn straight_lines_snap_when_nearly_level_upright_or_diagonal() {
        let end = |to| straight_end((100, 100), to);
        assert_eq!(end((300, 110)), (300, 100));
        assert_eq!(end((300, 130)), (300, 130));
        assert_eq!(end((95, 20)), (100, 20));
        assert_eq!(end((200, 190)), (195, 195));
        assert_eq!(end((10, 200)), (5, 195));
        assert_eq!(end((100, 100)), (100, 100));
    }

    #[test]
    fn a_straight_line_replaces_the_one_before_and_repaints_it() {
        let mut ink = started_at((100, 100));
        ink.extend((120, 140));
        ink.straighten((300, 145));
        ink.take_changed();
        ink.straighten((120, 400));
        assert_eq!(ink.strokes[0].points, [(100, 100), (120, 140), (120, 400)]);
        // The line taken away and the new one.
        let changed = ink.take_changed();
        assert!(changed.contains((300, 140)) && changed.contains((120, 400)));
        // The area drawn no longer has the line taken away in it.
        assert!(ink.strokes[0].bounds.right < 130);
        ink.straighten((120, 140));
        assert_eq!(ink.strokes[0].points, [(100, 100), (120, 140)]);
    }

    #[test]
    fn letting_go_of_shift_adds_no_hook_and_drawing_goes_on() {
        let mut ink = started_at((100, 100));
        ink.straighten((300, 105));
        for slip in [(300, 105), (301, 105), (303, 109), (308, 113)] {
            ink.extend(slip);
            assert_eq!(ink.strokes[0].points, [(100, 100), (300, 100)]);
        }
        ink.extend((309, 113));
        ink.straighten((309, 200));
        assert_eq!(
            ink.strokes[0].points,
            [(100, 100), (300, 100), (309, 113), (309, 200)]
        );
    }

    #[test]
    fn a_straight_stroke_is_undone_and_redone_whole() {
        let mut ink = started_at((100, 100));
        ink.extend((110, 130));
        ink.straighten((400, 130));
        ink.finish(&VISIBLE);
        ink.undo();
        assert!(ink.strokes.is_empty());
        ink.take_changed();
        ink.redo();
        assert_eq!(ink.strokes[0].points, [(100, 100), (110, 130), (400, 130)]);
        assert!(ink.take_changed().contains((399, 130)));
    }

    #[test]
    fn a_cancelled_stroke_keeps_what_can_be_redone() {
        let mut ink = started_at((100, 100));
        ink.finish(&VISIBLE);
        ink.undo();
        ink.begin((500, 500), 4.0, 0);
        ink.extend((600, 500));
        ink.take_changed();
        ink.cancel();
        assert!(ink.strokes.is_empty());
        assert!(ink.take_changed().contains((599, 500)));
        ink.redo();
        assert_eq!(ink.strokes[0].points, [(100, 100)]);
    }

    #[test]
    fn wheel_steps_through_the_widths() {
        assert_eq!(step_width(4.0, 1), 5.0);
        assert_eq!(step_width(4.0, -1), 3.0);
        assert_eq!(step_width(4.0, 3), 8.0);
        assert_eq!(step_width(8.0, 0), 8.0);
    }

    #[test]
    fn wheel_stops_at_the_ends() {
        assert_eq!(step_width(48.0, 1), 48.0);
        assert_eq!(step_width(1.0, -1), 1.0);
        assert_eq!(step_width(4.0, -100), 1.0);
        assert_eq!(step_width(4.0, i32::MIN), 1.0);
    }

    #[test]
    fn widths_between_steps_go_to_the_next_one() {
        assert_eq!(step_width(7.0, 1), 8.0);
        assert_eq!(step_width(7.0, -1), 6.0);
        assert_eq!(step_width(100.0, -1), 48.0);
    }
}
