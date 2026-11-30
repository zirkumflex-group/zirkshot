//! Antialiased fills on a 32-bit top-down pixel buffer of `0x00RRGGBB`, for
//! the overlay's border, handles, size label and toolbar. Text is left to GDI.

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
    fn blend_mixes_each_channel() {
        assert_eq!(blend(0x000000, 0xFF8040, 0.5), 0x7F4020);
        assert_eq!(blend(0x123456, 0xABCDEF, 0.0), 0x123456);
    }

    #[test]
    fn colorref_swaps_red_and_blue() {
        assert_eq!(colorref(0x00A0FF), 0xFFA000);
    }
}
