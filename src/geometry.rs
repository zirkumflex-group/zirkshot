//! Rectangles in physical pixels of the virtual desktop, and composing a
//! selection that may span several monitors into one image.

use windows_sys::Win32::Foundation::RECT;

/// A size in device-independent pixels as physical pixels.
pub fn px(dips: f32, scale: f32) -> i32 {
    (dips * scale).round() as i32
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn from_points(a: (i32, i32), b: (i32, i32)) -> Rect {
        Rect {
            left: a.0.min(b.0),
            top: a.1.min(b.1),
            right: a.0.max(b.0),
            bottom: a.1.max(b.1),
        }
    }

    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_empty(&self) -> bool {
        self.width() == 0 || self.height() == 0
    }

    pub fn intersect(&self, other: &Rect) -> Rect {
        Rect {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }

    /// The smallest rectangle holding both. An empty rectangle adds nothing.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        Rect {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    pub fn contains(&self, (x, y): (i32, i32)) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect {
            left: self.left + dx,
            top: self.top + dy,
            right: self.right + dx,
            bottom: self.bottom + dy,
        }
    }

    pub fn inflate(&self, by: i32) -> Rect {
        Rect {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    /// The same rectangle relative to `origin`'s top-left corner.
    pub fn relative_to(&self, origin: &Rect) -> Rect {
        Rect {
            left: self.left - origin.left,
            top: self.top - origin.top,
            right: self.right - origin.left,
            bottom: self.bottom - origin.top,
        }
    }

    /// The top, bottom, left and right sides of a band `width` pixels wide
    /// just outside this rectangle; they do not overlap.
    pub fn outline(&self, width: i32) -> [Rect; 4] {
        let outer = self.inflate(width);
        [
            Rect {
                bottom: self.top,
                ..outer
            },
            Rect {
                top: self.bottom,
                ..outer
            },
            Rect {
                left: outer.left,
                right: self.left,
                ..*self
            },
            Rect {
                left: self.right,
                right: outer.right,
                ..*self
            },
        ]
    }

    /// The parts of this rectangle outside `inner`; they do not overlap.
    pub fn without(&self, inner: &Rect) -> [Rect; 4] {
        let inner = inner.intersect(self);
        if inner.is_empty() {
            let none = Rect::default();
            return [*self, none, none, none];
        }
        [
            Rect {
                bottom: inner.top,
                ..*self
            },
            Rect {
                top: inner.bottom,
                ..*self
            },
            Rect {
                left: self.left,
                right: inner.left,
                ..inner
            },
            Rect {
                left: inner.right,
                right: self.right,
                ..inner
            },
        ]
    }

    pub fn from_win32(rect: &RECT) -> Rect {
        Rect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        }
    }

    pub fn to_win32(self) -> RECT {
        RECT {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }
}

/// One monitor's pixels: top-down rows of `0x00RRGGBB` (BGRX in memory).
pub struct Source<'a> {
    pub rect: Rect,
    pub pixels: &'a [u32],
}

pub const DIB_HEADER_LEN: usize = 40;

/// A captured area: `width * height` top-down pixels of `0x00RRGGBB`.
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u32>,
}

/// Copies `selection` out of the monitors into one image. Parts of the
/// selection that no monitor covers stay black.
pub fn compose(selection: &Rect, sources: &[Source]) -> Option<Image> {
    if selection.is_empty() {
        return None;
    }
    let (width, height) = (selection.width() as usize, selection.height() as usize);
    let mut pixels = vec![0u32; width * height];
    for source in sources {
        let part = selection.intersect(&source.rect);
        if part.is_empty() {
            continue;
        }
        let source_width = source.rect.width() as usize;
        let part_width = part.width() as usize;
        for y in part.top..part.bottom {
            let from = (y - source.rect.top) as usize * source_width
                + (part.left - source.rect.left) as usize;
            let to = (y - selection.top) as usize * width + (part.left - selection.left) as usize;
            pixels[to..to + part_width].copy_from_slice(&source.pixels[from..from + part_width]);
        }
    }
    Some(Image {
        width,
        height,
        pixels,
    })
}

impl Image {
    /// How many bytes `write_dib` fills.
    pub fn dib_len(&self) -> usize {
        DIB_HEADER_LEN + self.dib_stride() * self.height
    }

    /// Bytes per row: 24 bits a pixel, padded to four bytes.
    fn dib_stride(&self) -> usize {
        (self.width * 3).div_ceil(4) * 4
    }

    /// Writes a `CF_DIB` clipboard payload into `out`, which is `dib_len` zero
    /// bytes: BITMAPINFOHEADER + bottom-up 24-bit rows. 24 bits are used on
    /// purpose: GDI captures leave the fourth byte zero, which some programs
    /// read as "fully transparent".
    pub fn write_dib(&self, out: &mut [u8]) {
        let (w, h, stride) = (self.width, self.height, self.dib_stride());
        out[0..4].copy_from_slice(&(DIB_HEADER_LEN as u32).to_le_bytes());
        out[4..8].copy_from_slice(&(w as i32).to_le_bytes());
        out[8..12].copy_from_slice(&(h as i32).to_le_bytes());
        out[12..14].copy_from_slice(&1u16.to_le_bytes());
        out[14..16].copy_from_slice(&24u16.to_le_bytes());
        out[20..24].copy_from_slice(&((stride * h) as u32).to_le_bytes());
        for (y, row) in self.pixels.chunks_exact(w).enumerate() {
            let to = DIB_HEADER_LEN + (h - 1 - y) * stride;
            for (chunk, pixel) in out[to..to + w * 3]
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(row)
            {
                chunk.copy_from_slice(&pixel.to_le_bytes()[..3]);
            }
        }
    }

    #[cfg(test)]
    pub fn to_dib(&self) -> Vec<u8> {
        let mut out = vec![0u8; self.dib_len()];
        self.write_dib(&mut out);
        out
    }

    /// Top-down rows of red, green and blue bytes, as PNG stores them.
    pub fn to_rgb(&self) -> Vec<u8> {
        self.pixels
            .iter()
            .flat_map(|pixel| {
                let [blue, green, red, _] = pixel.to_le_bytes();
                [red, green, blue]
            })
            .collect()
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

    fn compose_dib(selection: &Rect, sources: &[Source]) -> Option<Vec<u8>> {
        compose(selection, sources).map(|image| image.to_dib())
    }

    /// Reads pixel (x, y), counted from the top-left, out of a DIB payload.
    fn pixel(dib: &[u8], x: usize, y: usize) -> [u8; 3] {
        let w = i32::from_le_bytes(dib[4..8].try_into().unwrap()) as usize;
        let h = i32::from_le_bytes(dib[8..12].try_into().unwrap()) as usize;
        let stride = (w * 3).div_ceil(4) * 4;
        let at = DIB_HEADER_LEN + (h - 1 - y) * stride + x * 3;
        dib[at..at + 3].try_into().unwrap()
    }

    #[test]
    fn outline_surrounds_the_rectangle_without_overlap() {
        let sides = rect(2, 2, 12, 7).outline(2);
        assert_eq!(
            sides,
            [
                rect(0, 0, 14, 2),
                rect(0, 7, 14, 9),
                rect(0, 2, 2, 7),
                rect(12, 2, 14, 7),
            ]
        );
    }

    #[test]
    fn without_gives_the_parts_around_the_inner_rectangle() {
        let outer = rect(0, 0, 10, 10);
        assert_eq!(
            outer.without(&rect(2, 3, 7, 8)),
            [
                rect(0, 0, 10, 3),
                rect(0, 8, 10, 10),
                rect(0, 3, 2, 8),
                rect(7, 3, 10, 8),
            ]
        );
        // Only the overlap counts, and without one everything is left.
        assert_eq!(outer.without(&rect(5, -5, 20, 20))[2], rect(0, 0, 5, 10));
        assert_eq!(outer.without(&rect(20, 0, 30, 10))[0], outer);
    }

    #[test]
    fn from_points_normalises_any_drag_direction() {
        assert_eq!(Rect::from_points((5, 9), (1, 2)), rect(1, 2, 5, 9));
        assert!(Rect::from_points((3, 3), (3, 8)).is_empty());
    }

    #[test]
    fn empty_selection_gives_nothing() {
        assert!(compose_dib(&rect(4, 4, 4, 9), &[]).is_none());
    }

    #[test]
    fn header_and_padding_are_correct() {
        let pixels = vec![0x00112233u32; 9];
        let source = Source {
            rect: rect(0, 0, 3, 3),
            pixels: &pixels,
        };
        let dib = compose_dib(&rect(0, 0, 3, 2), &[source]).unwrap();
        // 3 px * 3 bytes = 9, padded to 12 per row.
        assert_eq!(dib.len(), DIB_HEADER_LEN + 12 * 2);
        assert_eq!(&dib[0..4], &40u32.to_le_bytes());
        assert_eq!(&dib[14..16], &24u16.to_le_bytes());
        // Memory order is blue, green, red.
        assert_eq!(pixel(&dib, 2, 1), [0x33, 0x22, 0x11]);
    }

    #[test]
    fn selection_spanning_two_monitors_with_negative_origin() {
        // Left monitor at x = -4..0, right monitor at 0..4, both 2 rows high.
        let left: Vec<u32> = (0..8).map(|i| 0x000100 + i).collect();
        let right: Vec<u32> = (0..8).map(|i| 0x000200 + i).collect();
        let sources = [
            Source {
                rect: rect(-4, 0, 0, 2),
                pixels: &left,
            },
            Source {
                rect: rect(0, 0, 4, 2),
                pixels: &right,
            },
        ];
        let dib = compose_dib(&rect(-1, 1, 2, 2), &sources).unwrap();
        // Row 1 of the left monitor ends with pixel index 7; the right starts at 4.
        assert_eq!(pixel(&dib, 0, 0), [7, 1, 0]);
        assert_eq!(pixel(&dib, 1, 0), [4, 2, 0]);
        assert_eq!(pixel(&dib, 2, 0), [5, 2, 0]);
    }

    #[test]
    fn area_outside_every_monitor_stays_black() {
        let pixels = vec![0x00FFFFFFu32; 4];
        let source = Source {
            rect: rect(0, 0, 2, 2),
            pixels: &pixels,
        };
        let dib = compose_dib(&rect(1, 1, 3, 3), &[source]).unwrap();
        assert_eq!(pixel(&dib, 0, 0), [255, 255, 255]);
        assert_eq!(pixel(&dib, 1, 0), [0, 0, 0]);
        assert_eq!(pixel(&dib, 1, 1), [0, 0, 0]);
    }

    #[test]
    fn rgb_rows_are_top_down_red_first() {
        let pixels = [0x00112233u32, 0x00445566, 0x00778899, 0x00AABBCC];
        let source = Source {
            rect: rect(0, 0, 2, 2),
            pixels: &pixels,
        };
        let image = compose(&rect(0, 0, 2, 2), &[source]).unwrap();
        let expected = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC,
        ];
        assert_eq!(image.to_rgb(), expected);
    }

    #[test]
    fn union_ignores_empty_rectangles() {
        let a = rect(5, 5, 9, 9);
        assert_eq!(a.union(&Rect::default()), a);
        assert_eq!(Rect::default().union(&a), a);
        assert_eq!(a.union(&rect(0, 0, 2, 2)), rect(0, 0, 9, 9));
    }
}
