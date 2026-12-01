//! The pen cursor shows the pen's width where the next stroke will go: a ring
//! as wide as the pen, or for thin pens a dot as wide as the pen.

use std::cell::Cell;
use std::ffi::c_void;

use windows_sys::Win32::Graphics::Gdi::{
    BI_BITFIELDS, BITMAPINFO, BITMAPV5HEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyCursor, GetCursor, HCURSOR, ICONINFO, IDC_ARROW, IDC_CROSS,
    LoadCursorW, SetCursor,
};

// In DIPs.
/// The white lines and the dark edge on each side of them, so the cursor
/// shows on light and dark pixels alike.
const LINE: f32 = 1.0;
const EDGE: f32 = 1.0;
/// Pens at least this wide show as a ring, thinner ones as a filled dot.
const RING_FROM: f32 = 6.0;
/// Rings at least this wide get a dot in the middle to aim with; smaller
/// cursors get four ticks around them instead, so they are easy to find.
const CENTRE_FROM: f32 = 12.0;
const TICK_GAP: f32 = 2.0;
const TICK_LENGTH: f32 = 4.0;
const EDGE_OPACITY: f32 = 0.6;

thread_local! {
    /// The pen cursor last shown, with the pen width in pixels and the DPI
    /// scale it was made for; freed by `free_pen`.
    static PEN: Cell<Option<((f32, f32), HCURSOR)>> = const { Cell::new(None) };
}

/// Shows the cursor for a pen `diameter` pixels wide on a monitor with DPI
/// `scale`, made again only when the width or the scale changes.
pub fn show_pen(diameter: f32, scale: f32) {
    let previous = PEN.get();
    if let Some((made_for, cursor)) = previous
        && made_for == (diameter, scale)
    {
        // SAFETY: our own cursor, alive until `free_pen`.
        unsafe { SetCursor(cursor) };
        return;
    }
    let cursor = pen(diameter, scale);
    if cursor.is_null() {
        // SAFETY: loading a shared system cursor; it is never freed.
        unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_CROSS)) };
        return;
    }
    PEN.set(Some(((diameter, scale), cursor)));
    // SAFETY: the new cursor is shown before the one it replaces is freed.
    unsafe {
        SetCursor(cursor);
        if let Some((_, old)) = previous {
            DestroyCursor(old);
        }
    }
}

/// Frees the pen cursor, putting the arrow back first if it is showing.
pub fn free_pen() {
    let Some((_, cursor)) = PEN.take() else {
        return;
    };
    // SAFETY: our own cursor; it is swapped out first if it is still shown.
    unsafe {
        if GetCursor() == cursor {
            SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_ARROW));
        }
        DestroyCursor(cursor);
    }
}

/// A square cursor image: straight-alpha ARGB pixels, top row first.
struct Bitmap {
    size: i32,
    /// The pixel the stroke is centred on, in both directions.
    hotspot: i32,
    pixels: Vec<u32>,
}

/// The cursor for a pen `diameter` pixels wide, centred on the middle of the
/// hotspot pixel, where strokes are centred too.
fn draw(diameter: f32, scale: f32) -> Bitmap {
    let line = (LINE * scale).max(1.0);
    let edge = (EDGE * scale).max(1.0);
    let radius = diameter.max(1.0) / 2.0;
    let ring = diameter >= RING_FROM * scale;
    let centre = diameter >= CENTRE_FROM * scale;
    // The ticks run along the axes, from `near` to `far` from the middle.
    let near = radius + line / 2.0 + TICK_GAP * scale;
    let far = if centre {
        0.0
    } else {
        near + TICK_LENGTH * scale
    };
    let hotspot = (radius.max(far) + line / 2.0 + edge + 1.0).ceil() as i32;
    let size = 2 * hotspot + 1;
    let mut pixels = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = ((x - hotspot) as f32, (y - hotspot) as f32);
            let distance = dx.hypot(dy);
            // How far the pixel is from the middle of a line; a filled dot
            // counts as a line along its rim, filled inside.
            let mut off = if ring {
                (distance - radius).abs()
            } else {
                distance - radius + line / 2.0
            };
            if centre {
                off = off.min(distance);
            } else {
                let tick = |along: f32, across: f32| {
                    (along.abs() - along.abs().clamp(near, far)).hypot(across)
                };
                off = off.min(tick(dx, dy)).min(tick(dy, dx));
            }
            let white = (line / 2.0 + 0.5 - off).clamp(0.0, 1.0);
            let dark = (line / 2.0 + edge + 0.5 - off).clamp(0.0, 1.0) * EDGE_OPACITY;
            let alpha = white + (1.0 - white) * dark;
            let pixel = if alpha > 0.0 {
                let grey = (white / alpha * 255.0).round() as u32;
                ((alpha * 255.0).round() as u32) << 24 | grey << 16 | grey << 8 | grey
            } else {
                0
            };
            pixels.push(pixel);
        }
    }
    Bitmap {
        size,
        hotspot,
        pixels,
    }
}

/// The cursor for a pen `diameter` pixels wide on a monitor with DPI `scale`;
/// null when it cannot be made. Free it with `DestroyCursor`.
fn pen(diameter: f32, scale: f32) -> HCURSOR {
    let Bitmap {
        size,
        hotspot,
        pixels,
    } = draw(diameter, scale);
    // The monochrome mask, for whatever ignores the alpha: rows padded to 16
    // bits, a set bit where the cursor is fully transparent.
    let stride = ((size + 15) / 16 * 2) as usize;
    let mut mask = vec![0u8; stride * size as usize];
    for (i, &pixel) in pixels.iter().enumerate() {
        if pixel >> 24 == 0 {
            let (x, y) = (i % size as usize, i / size as usize);
            mask[y * stride + x / 8] |= 0x80 >> (x % 8);
        }
    }
    // SAFETY: BITMAPV5HEADER is plain data; zero is a valid starting value.
    let mut header: BITMAPV5HEADER = unsafe { std::mem::zeroed() };
    header.bV5Size = size_of::<BITMAPV5HEADER>() as u32;
    header.bV5Width = size;
    header.bV5Height = -size; // top-down
    header.bV5Planes = 1;
    header.bV5BitCount = 32;
    header.bV5Compression = BI_BITFIELDS;
    header.bV5RedMask = 0x00FF_0000;
    header.bV5GreenMask = 0x0000_FF00;
    header.bV5BlueMask = 0x0000_00FF;
    header.bV5AlphaMask = 0xFF00_0000;
    let mut bits: *mut c_void = std::ptr::null_mut();
    // SAFETY: the header describes a 32-bit top-down bitmap of `size` by
    // `size` pixels, which is what is copied into `bits`; the mask holds
    // `stride` bytes per row. CreateIconIndirect copies both bitmaps, so they
    // are deleted afterwards.
    unsafe {
        let colour = CreateDIBSection(
            std::ptr::null_mut(),
            &header as *const BITMAPV5HEADER as *const BITMAPINFO,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        let mask = CreateBitmap(size, size, 1, 1, mask.as_ptr().cast());
        let mut cursor = std::ptr::null_mut();
        if !colour.is_null() && !bits.is_null() && !mask.is_null() {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());
            let info = ICONINFO {
                fIcon: 0,
                xHotspot: hotspot as u32,
                yHotspot: hotspot as u32,
                hbmMask: mask,
                hbmColor: colour,
            };
            cursor = CreateIconIndirect(&info);
        }
        for bitmap in [colour, mask] {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
        }
        cursor
    }
}

#[cfg(test)]
mod tests {
    use windows_sys::Win32::Graphics::Gdi::GdiFlush;
    use windows_sys::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyCursor, DrawIconEx};

    use super::{Bitmap, draw, pen};
    use crate::capture::Surface;
    use crate::ink::WIDTH_STEPS;

    fn at(bitmap: &Bitmap, dx: i32, dy: i32) -> u32 {
        let (x, y) = (bitmap.hotspot + dx, bitmap.hotspot + dy);
        bitmap.pixels[(y * bitmap.size + x) as usize]
    }

    #[test]
    fn wide_pens_get_a_ring_of_their_width_and_a_centre_dot() {
        let ring = draw(20.0, 1.0);
        assert_eq!(ring.size, 2 * ring.hotspot + 1);
        assert_eq!(ring.pixels.len(), (ring.size * ring.size) as usize);
        for (dx, dy) in [(10, 0), (-10, 0), (0, 10), (0, -10), (0, 0)] {
            assert_eq!(at(&ring, dx, dy), 0xFFFF_FFFF);
        }
        // Clear between the dot and the ring, and in the corners.
        assert_eq!(at(&ring, 5, 0), 0);
        assert_eq!(at(&ring, -ring.hotspot, -ring.hotspot), 0);
        // A dark edge just outside the white line.
        let edge = at(&ring, 11, 0);
        assert!(edge >> 24 > 0 && edge & 0xFF == 0);
    }

    #[test]
    fn thin_pens_get_a_dot_of_their_width_and_ticks() {
        let dot = draw(3.0, 1.0);
        assert_eq!(at(&dot, 0, 0), 0xFFFF_FFFF);
        assert_eq!(at(&dot, 1, 0), 0xFFFF_FFFF);
        assert_eq!(at(&dot, 2, 0) & 0xFF, 0, "dark edge");
        // A tick a few pixels out on each side, clear before it.
        assert_eq!(at(&dot, 6, 0), 0xFFFF_FFFF);
        assert_eq!(at(&dot, 0, -6), 0xFFFF_FFFF);
        assert_eq!(at(&dot, 3, 3), 0);
    }

    #[test]
    fn every_wheel_step_looks_different() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for pair in WIDTH_STEPS.windows(2) {
                let (a, b) = (draw(pair[0] * scale, scale), draw(pair[1] * scale, scale));
                assert!(
                    a.size != b.size || a.pixels != b.pixels,
                    "{} and {} DIPs at {scale}",
                    pair[0],
                    pair[1]
                );
            }
        }
    }

    #[test]
    fn cursor_scales_with_dpi() {
        assert!(draw(2.0, 2.0).size > draw(2.0, 1.0).size);
    }

    #[test]
    fn pen_cursor_draws_over_the_screen() {
        let cursor = pen(20.0, 1.0);
        assert!(!cursor.is_null());
        let bitmap = draw(20.0, 1.0);
        let (size, h) = (bitmap.size, bitmap.hotspot);
        let mut surface = Surface::new(size, size).expect("a surface");
        surface.pixels_mut().fill(0x80_8080);
        // SAFETY: draws our cursor into our own surface, then frees it.
        unsafe {
            DrawIconEx(
                surface.dc,
                0,
                0,
                cursor,
                0,
                0,
                0,
                std::ptr::null_mut(),
                DI_NORMAL,
            );
            GdiFlush();
            DestroyCursor(cursor);
        }
        let at = |x: i32, y: i32| surface.pixels()[(y * size + x) as usize] & 0xFF_FFFF;
        assert_eq!(at(h + 10, h), 0xFF_FFFF, "white on the ring");
        assert_eq!(at(h + 5, h), 0x80_8080, "untouched inside it");
        assert!(at(h + 11, h) & 0xFF < 0x80, "darker at its edge");
    }
}
