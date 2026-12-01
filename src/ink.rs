//! Freehand pen strokes drawn on the frozen screen, with undo and redo.
//!
//! Points are physical pixels of the virtual desktop, so a stroke stays on
//! the screen content it was drawn over when the selection is moved or
//! resized. Only the part inside the selection is shown and exported.

use crate::draw::Canvas;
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
}

impl Stroke {
    /// The pixels a line from `a` to `b` in this width can touch.
    fn reach(&self, a: (i32, i32), b: (i32, i32)) -> Rect {
        Rect::from_points(a, b).inflate((self.width / 2.0).ceil() as i32 + 2)
    }

    fn bounds(&self) -> Rect {
        self.points.iter().fold(Rect::default(), |all, &point| {
            all.union(&self.reach(point, point))
        })
    }
}

#[derive(Default)]
pub struct Ink {
    strokes: Vec<Stroke>,
    /// Undone strokes, the most recent last; cleared when a new stroke is kept.
    undone: Vec<Stroke>,
}

impl Ink {
    /// Starts a stroke at `point`; returns the area to repaint.
    pub fn begin(&mut self, point: (i32, i32), width: f32, colour: u32) -> Rect {
        let stroke = Stroke {
            points: vec![point],
            width,
            colour,
        };
        let area = stroke.bounds();
        self.strokes.push(stroke);
        area
    }

    /// Continues the stroke started last to `point`; returns the area to
    /// repaint, empty when the point is where the stroke already ends.
    pub fn extend(&mut self, point: (i32, i32)) -> Rect {
        let Some(stroke) = self.strokes.last_mut() else {
            return Rect::default();
        };
        let Some(&last) = stroke.points.last() else {
            return Rect::default();
        };
        if last == point {
            return Rect::default();
        }
        stroke.points.push(point);
        stroke.reach(last, point)
    }

    /// Ends the stroke started last. It is kept, and replaces whatever could
    /// be redone, when it reaches into `visible`; otherwise nothing of it
    /// shows, so it is dropped rather than taking an undo step.
    pub fn finish(&mut self, visible: &Rect) {
        let Some(stroke) = self.strokes.last() else {
            return;
        };
        if stroke.bounds().intersect(visible).is_empty() {
            self.strokes.pop();
        } else {
            self.undone.clear();
        }
    }

    /// Removes the latest stroke; returns the area to repaint.
    pub fn undo(&mut self) -> Rect {
        let Some(stroke) = self.strokes.pop() else {
            return Rect::default();
        };
        let area = stroke.bounds();
        self.undone.push(stroke);
        area
    }

    /// Brings back the stroke undone last; returns the area to repaint.
    pub fn redo(&mut self) -> Rect {
        let Some(stroke) = self.undone.pop() else {
            return Rect::default();
        };
        let area = stroke.bounds();
        self.strokes.push(stroke);
        area
    }

    /// Draws every stroke onto `canvas`, whose top-left pixel is at `origin`
    /// on the virtual desktop. The canvas clip limits what is touched.
    pub fn draw(&self, canvas: &mut Canvas, origin: (i32, i32)) {
        for stroke in &self.strokes {
            canvas.polyline(&stroke.points, origin, stroke.width, stroke.colour);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::step_width;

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
