//! Antialiased fills and lines on a 32-bit top-down pixel buffer of
//! `0x00RRGGBB`, for the overlay's border, handles, size label, toolbar and
//! pen strokes. Text is left to GDI.

use crate::geometry::Rect;

pub struct Canvas<'a> {
    pixels: &'a mut [u32],
    width: i32,
    /// Only pixels inside this are touched.
    clip: Rect,
}

impl<'a> Canvas<'a> {
    pub fn new(pixels: &'a mut [u32], width: i32, height: i32, clip: Rect) -> Canvas<'a> {
        assert!(pixels.len() >= (width.max(0) as usize) * (height.max(0) as usize));
        let bounds = Rect {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        Canvas {
            pixels,
            width,
            clip: clip.intersect(&bounds),
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, colour: u32) {
        let area = rect.intersect(&self.clip);
        if area.is_empty() {
            return;
        }
        for y in area.top..area.bottom {
            let row = (y * self.width) as usize;
            self.pixels[row + area.left as usize..row + area.right as usize].fill(colour);
        }
    }

    /// Fills `rect` with rounded corners of `radius` pixels; a radius of half
    /// the shorter side gives a pill or a circle. Edges are antialiased.
    pub fn fill_rounded(&mut self, rect: Rect, radius: f32, colour: u32) {
        let area = rect.intersect(&self.clip);
        if area.is_empty() {
            return;
        }
        let (w, h) = (rect.width() as f32, rect.height() as f32);
        let radius = radius.clamp(0.0, w.min(h) / 2.0);
        let centre_x = (rect.left + rect.right) as f32 / 2.0;
        let centre_y = (rect.top + rect.bottom) as f32 / 2.0;
        let (half_x, half_y) = (w / 2.0 - radius, h / 2.0 - radius);
        for y in area.top..area.bottom {
            let dy = (y as f32 + 0.5 - centre_y).abs() - half_y;
            let row = (y * self.width) as usize;
            for x in area.left..area.right {
                let dx = (x as f32 + 0.5 - centre_x).abs() - half_x;
                // Signed distance from the pixel centre to the rounded outline.
                let outside = dx.max(0.0).hypot(dy.max(0.0));
                let distance = outside + dx.max(dy).min(0.0) - radius;
                let coverage = (0.5 - distance).clamp(0.0, 1.0);
                let pixel = &mut self.pixels[row + x as usize];
                if coverage >= 1.0 {
                    *pixel = colour;
                } else if coverage > 0.0 {
                    *pixel = blend(*pixel, colour, coverage);
                }
            }
        }
    }

    /// Draws a line `width` pixels wide with round ends and joins through the
    /// centres of the pixels at `points`, which are counted from `origin`
    /// rather than from the canvas corner. A single point gives a dot. Edges
    /// are antialiased, and where the line crosses itself it is still laid
    /// down once, so its edges do not get darker there.
    pub fn polyline(&mut self, points: &[(i32, i32)], origin: (i32, i32), width: f32, colour: u32) {
        let Some(&first) = points.first() else {
            return;
        };
        let radius = width.max(1.0) / 2.0;
        let local = |(x, y): (i32, i32)| (x - origin.0, y - origin.1);
        let area = polyline_area(points, width)
            .offset(-origin.0, -origin.1)
            .intersect(&self.clip);
        if area.is_empty() {
            return;
        }
        // Coverage per pixel of `area`, the most any segment gives it.
        let stride = area.width() as usize;
        let mut coverage = vec![0u8; stride * area.height() as usize];
        let segments = points
            .windows(2)
            .map(|pair| (pair[0], pair[1]))
            .chain((points.len() == 1).then_some((first, first)));
        for (a, b) in segments {
            let (a, b) = (local(a), local(b));
            let part = line_area(a, b, width).intersect(&area);
            if part.is_empty() {
                continue;
            }
            let (ax, ay) = (a.0 as f32 + 0.5, a.1 as f32 + 0.5);
            let (dx, dy) = ((b.0 - a.0) as f32, (b.1 - a.1) as f32);
            let length_squared = dx * dx + dy * dy;
            let per_length_squared = if length_squared > 0.0 {
                1.0 / length_squared
            } else {
                0.0
            };
            for y in part.top..part.bottom {
                let py = y as f32 + 0.5 - ay;
                let start = (y - area.top) as usize * stride + (part.left - area.left) as usize;
                let cells = &mut coverage[start..][..part.width() as usize];
                // Plain arithmetic without branches or calls (`hypot`,
                // `round`), so the compiler can do several pixels at once.
                for (x, cell) in (part.left..part.right).zip(cells) {
                    let px = x as f32 + 0.5 - ax;
                    // The nearest point of the segment, as a fraction of its length.
                    let along = ((px * dx + py * dy) * per_length_squared).clamp(0.0, 1.0);
                    let (off_x, off_y) = (px - along * dx, py - along * dy);
                    let distance = (off_x * off_x + off_y * off_y).sqrt();
                    let cover = (radius + 0.5 - distance).clamp(0.0, 1.0);
                    *cell = (*cell).max((cover * 255.0 + 0.5) as u8);
                }
            }
        }
        for y in area.top..area.bottom {
            let row = (y * self.width) as usize;
            let cells = &coverage[(y - area.top) as usize * stride..][..stride];
            for (x, &cover) in (area.left..area.right).zip(cells) {
                let pixel = &mut self.pixels[row + x as usize];
                match cover {
                    0 => {}
                    255 => *pixel = colour,
                    _ => *pixel = blend(*pixel, colour, f32::from(cover) / 255.0),
                }
            }
        }
    }
}

/// The pixels a line `width` pixels wide from `a` to `b` can touch when
/// `Canvas::polyline` draws it.
pub fn line_area(a: (i32, i32), b: (i32, i32), width: f32) -> Rect {
    Rect::from_points(a, b).inflate((width.max(1.0) / 2.0).ceil() as i32 + 2)
}

/// The pixels a line `width` pixels wide through `points` can touch.
pub fn polyline_area(points: &[(i32, i32)], width: f32) -> Rect {
    points.iter().fold(Rect::default(), |all, &point| {
        all.union(&line_area(point, point, width))
    })
}

/// `over` laid on `under` with the given opacity (0 to 1).
fn blend(under: u32, over: u32, opacity: f32) -> u32 {
    let alpha = (opacity * 256.0) as u32;
    let channel = |shift: u32| {
        let (u, o) = ((under >> shift) & 0xFF, (over >> shift) & 0xFF);
        ((o * alpha + u * (256 - alpha)) >> 8) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// `0xRRGGBB` as a GDI `COLORREF` (`0x00BBGGRR`).
pub fn colorref(rgb: u32) -> u32 {
    ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BACKGROUND: u32 = 0x00_0000;
    const INK: u32 = 0xFF_FFFF;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
        Rect {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn fill_rect_stays_inside_the_clip() {
        let mut pixels = vec![BACKGROUND; 16];
        let mut canvas = Canvas::new(&mut pixels, 4, 4, rect(1, 1, 3, 3));
        canvas.fill_rect(rect(-5, -5, 10, 10), INK);
        let filled: Vec<usize> = (0..16).filter(|&i| pixels[i] == INK).collect();
        assert_eq!(filled, [5, 6, 9, 10]);
    }

    #[test]
    fn rounded_fill_is_solid_inside_and_clear_beyond_the_corners() {
        let mut pixels = vec![BACKGROUND; 20 * 20];
        let mut canvas = Canvas::new(&mut pixels, 20, 20, rect(0, 0, 20, 20));
        canvas.fill_rounded(rect(2, 2, 18, 18), 6.0, INK);
        let at = |x: usize, y: usize| pixels[y * 20 + x];
        assert_eq!(at(10, 10), INK);
        // Straight edges are crisp: the first column of the rectangle is solid.
        assert_eq!(at(2, 10), INK);
        assert_eq!(at(1, 10), BACKGROUND);
        // The corner pixel lies outside the arc.
        assert_eq!(at(2, 2), BACKGROUND);
        // Somewhere along the arc a pixel is only partly covered.
        let partial = (2..8).any(|i| at(i, i) != INK && at(i, i) != BACKGROUND);
        assert!(partial);
    }

    #[test]
    fn polyline_is_round_ended_and_as_wide_as_asked() {
        let mut pixels = vec![BACKGROUND; 40 * 20];
        let mut canvas = Canvas::new(&mut pixels, 40, 20, rect(0, 0, 40, 20));
        // Counted from (100, 100): a line from (10, 10) to (30, 10) and back.
        canvas.polyline(&[(110, 110), (130, 110), (110, 110)], (100, 100), 5.0, INK);
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        for x in 10..=30 {
            let filled = (0..20).filter(|&y| at(x, y) == INK).count();
            assert_eq!(filled, 5, "column {x}");
        }
        assert_eq!(at(8, 10), INK, "the round end");
        assert_eq!(at(7, 10), BACKGROUND);
        assert_ne!(at(8, 8), INK, "the corner is rounded off");
    }

    #[test]
    fn polyline_of_one_point_is_a_dot() {
        let mut pixels = vec![BACKGROUND; 11 * 11];
        let mut canvas = Canvas::new(&mut pixels, 11, 11, rect(0, 0, 11, 11));
        canvas.polyline(&[(5, 5)], (0, 0), 3.0, INK);
        let at = |x: usize, y: usize| pixels[y * 11 + x];
        assert!([at(5, 5), at(4, 5), at(6, 5), at(5, 4), at(5, 6)] == [INK; 5]);
        assert_eq!(at(5, 8), BACKGROUND);
    }

    #[test]
    fn blend_mixes_each_channel() {
        assert_eq!(blend(0x000000, 0xFF8040, 0.5), 0x7F4020);
        assert_eq!(blend(0x123456, 0xABCDEF, 0.0), 0x123456);
    }

    #[test]
    fn colorref_swaps_red_and_blue() {
        assert_eq!(colorref(0x00A0FF), 0xFFA000);
    }
}
