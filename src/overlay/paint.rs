//! Painting the overlay. Each area that changed is composed off-screen and
//! reaches the window finished, in one blit, so nothing half-drawn (the dimmed
//! image over the border, say) is ever visible.

use windows_sys::Win32::Foundation::{HWND, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;

use super::session::{BORDER, HANDLE, HANDLE_RING_WIDTH, Session, ToolbarState};
use crate::capture::{Shot, Surface, darken};
use crate::draw::{Canvas, colorref};
use crate::geometry::{Rect, px};
use crate::selection::{self, Edges};
use crate::theme::*;
use crate::toolbar::{
    Button, COPY_FAILED, Label, PEN_COLOURS, PEN_WIDTHS, Toolbar, face, hint_rect, hint_room,
    nearest_width, tip,
};
use crate::wide;

// Sizes, in DIPs.
const PANEL_RADIUS: f32 = 8.0;
/// The radius of the panel less the padding between its edge and a button.
const BUTTON_RADIUS: f32 = 4.0;
const ICON_GAP: f32 = 8.0;
const TEXT_SIZE: f32 = 14.0;
const SMALL_TEXT_SIZE: f32 = 12.0;
const ICON_SIZE: f32 = 16.0;
const SWATCH_SIZE: f32 = 16.0;
/// Around the chosen colour: a gap, then a ring.
const SWATCH_GAP: f32 = 2.0;
const SWATCH_RING: f32 = 2.0;
/// The bar under the pencil showing the pen colour.
const PEN_BAR_WIDTH: f32 = 14.0;
const PEN_BAR_HEIGHT: f32 = 3.0;
const PEN_BAR_BOTTOM: f32 = 3.0;
/// How much larger the dot on a width button is than the pen, to be seen.
const DOT_EXTRA: f32 = 3.0;
const DOT_MAX: f32 = 20.0;
const HINT_PADDING: f32 = 16.0;
/// Room between two parts of the hint, with a thin line in the middle.
const HINT_SPACE: f32 = 25.0;
/// How much shorter than the hint that line is at each end.
const HINT_LINE_INSET: f32 = 11.0;

pub struct Fonts {
    text: HFONT,
    small: HFONT,
    icons: HFONT,
}

impl Fonts {
    fn new(dc: HDC, scale: f32) -> Fonts {
        // ClearType would give the thin lines of the icons coloured fringes.
        let icon_font = |face| font(ICON_SIZE, scale, face, ANTIALIASED_QUALITY);
        let text_font = |size| font(size, scale, "Segoe UI", CLEARTYPE_QUALITY);
        let icons = icon_font("Segoe Fluent Icons");
        // Windows 10 has the same glyphs under an older name.
        let icons = if face_name(dc, icons) == "Segoe Fluent Icons" {
            icons
        } else {
            // SAFETY: the font was created above and is not selected anywhere.
            unsafe { DeleteObject(icons) };
            icon_font("Segoe MDL2 Assets")
        };
        Fonts {
            text: text_font(TEXT_SIZE),
            small: text_font(SMALL_TEXT_SIZE),
            icons,
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for font in [self.text, self.small, self.icons] {
            // SAFETY: our own fonts; the DC they were selected into is gone or
            // holds the stock font again.
            unsafe { DeleteObject(font) };
        }
    }
}

impl Session {
    /// Paints `area` of a window, both in the window's coordinates.
    pub fn paint(&mut self, window: HWND, dc: HDC, area: Rect) {
        let Some(index) = self.index_of(window) else {
            return;
        };
        let parts = self.parts();
        let cut = self.cut(&parts.shown);
        let ink = &self.ink;
        let screen = &mut self.screens[index];
        let origin = screen.shot.rect;
        let bounds = Rect::from_points((0, 0), (origin.width(), origin.height()));
        let area = area.intersect(&bounds);
        if area.is_empty() {
            return;
        }
        let scale = screen.scale;
        // Whatever does not reach into the area is left out: its text would be
        // drawn in full all the same.
        let here = |at: usize, zone: Rect| {
            at == index && !zone.relative_to(&origin).intersect(&area).is_empty()
        };
        let framed = here(index, parts.frame_zone());
        let label = parts.label.filter(|(at, label)| here(*at, label.zone));
        let toolbar = parts.toolbar.filter(|(at, bar)| here(*at, bar.zone()));
        let hint = parts.hint.filter(|(at, hint)| here(*at, hint.zone));
        let decorated = framed || label.is_some() || toolbar.is_some() || hint.is_some();
        if !decorated && !screen.composed {
            blit(dc, &area, screen.shot.frame.dc);
            return;
        }
        screen.composed = true;
        let Shot { bright, frame, .. } = &mut screen.shot;
        let fonts = screen
            .fonts
            .get_or_insert_with(|| Fonts::new(frame.dc, scale));
        let shown = parts.shown.relative_to(&origin);
        let visible = shown.intersect(&area);
        gdi_flush();
        compose_frame(frame, bright, &area, &visible);
        ink.draw(&mut canvas(frame, visible), (origin.left, origin.top));
        if framed {
            let mut canvas = canvas(frame, area);
            draw_border(&mut canvas, &shown, cut, scale);
            if parts.handles {
                draw_handles(&mut canvas, &shown, cut, scale);
            }
        }
        if let Some((_, label)) = label {
            draw_label(frame, fonts, &label.relative_to(&origin), scale, area);
        }
        if let Some((_, toolbar)) = toolbar {
            let toolbar = toolbar.relative_to(&origin);
            draw_toolbar(frame, fonts, &toolbar, parts.tools, &bounds, area);
        }
        if let Some((_, hint)) = hint {
            draw_hint(frame, fonts, hint.last_area, &bounds, scale, area);
        }
        // SAFETY: the frame's DC is ours; the stock font needs no cleanup.
        unsafe { SelectObject(frame.dc, GetStockObject(DEFAULT_GUI_FONT)) };
        blit(dc, &area, frame.dc);
    }
}

/// Puts the captured image into `area` of `frame`: as it is in `visible`, which
/// is inside `area` or empty, and darkened around it.
fn compose_frame(frame: &mut Surface, bright: &Surface, area: &Rect, visible: &Rect) {
    let width = frame.width as usize;
    let row = |y: i32, left: i32, right: i32| {
        let start = y as usize * width;
        start + left as usize..start + right as usize
    };
    let (target, source) = (frame.pixels_mut(), bright.pixels());
    for y in area.top..area.bottom {
        if visible.is_empty() || y < visible.top || y >= visible.bottom {
            let all = row(y, area.left, area.right);
            darken(&mut target[all.clone()], &source[all]);
            continue;
        }
        let left = row(y, area.left, visible.left);
        darken(&mut target[left.clone()], &source[left]);
        let middle = row(y, visible.left, visible.right);
        target[middle.clone()].copy_from_slice(&source[middle]);
        let right = row(y, visible.right, area.right);
        darken(&mut target[right.clone()], &source[right]);
    }
}

/// Copies `rect` from `source` to the same place in `target`.
fn blit(target: HDC, rect: &Rect, source: HDC) {
    if rect.is_empty() {
        return;
    }
    // SAFETY: both DCs are valid for the current paint; GDI clips the copy.
    unsafe {
        BitBlt(
            target,
            rect.left,
            rect.top,
            rect.width(),
            rect.height(),
            source,
            rect.left,
            rect.top,
            SRCCOPY,
        )
    };
}

/// Lets GDI finish drawing before pixels are written directly.
pub fn gdi_flush() {
    // SAFETY: no arguments, no preconditions.
    unsafe { GdiFlush() };
}

pub fn canvas(surface: &mut Surface, clip: Rect) -> Canvas<'_> {
    let (width, height) = (surface.width, surface.height);
    Canvas::new(surface.pixels_mut(), width, height, clip)
}

pub fn font(size: f32, scale: f32, face: &str, quality: FONT_QUALITY) -> HFONT {
    // SAFETY: creates a font from plain values; the name outlives the call.
    unsafe {
        CreateFontW(
            -px(size, scale),
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            quality as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            wide(face).as_ptr(),
        )
    }
}

/// The name of the font GDI actually picked for `font`.
fn face_name(dc: HDC, font: HFONT) -> String {
    let mut name = [0u16; 64];
    // SAFETY: selects the font only for the query and restores the previous one.
    unsafe {
        let previous = SelectObject(dc, font);
        GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr());
        SelectObject(dc, previous);
    }
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    String::from_utf16_lossy(&name[..end])
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn text_width(dc: HDC, font: HFONT, text: &[u16]) -> i32 {
    let mut size = SIZE { cx: 0, cy: 0 };
    // SAFETY: measures `text` with our font in our DC.
    unsafe {
        SelectObject(dc, font);
        GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
    }
    size.cx
}

/// Draws one line of text centred in `rect`.
pub fn draw_text(dc: HDC, font: HFONT, text: &[u16], rect: &Rect, colour: u32) {
    let mut place = rect.to_win32();
    // SAFETY: draws with our font into our DC; `text` and `place` outlive the call.
    unsafe {
        SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, colorref(colour));
        DrawTextW(
            dc,
            text.as_ptr(),
            text.len() as i32,
            &mut place,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
        );
    }
}

/// The border just outside `shown`, with a dark line beside it that keeps it
/// visible on content of its own colour. On the sides that are `cut` nothing
/// outside would show, so there both are inside.
fn draw_border(canvas: &mut Canvas, shown: &Rect, cut: Edges, scale: f32) {
    let border = px(BORDER, scale).max(1);
    let inwards = |cut: bool| if cut { border } else { 0 };
    let inside = Rect {
        left: shown.left + inwards(cut.left),
        top: shown.top + inwards(cut.top),
        right: shown.right - inwards(cut.right),
        bottom: shown.bottom - inwards(cut.bottom),
    };
    let sides = [cut.top, cut.bottom, cut.left, cut.right];
    let outer = inside.inflate(border).outline(border);
    let inner = inside.inflate(-border).outline(border);
    for ((outer, inner), cut) in outer.into_iter().zip(inner).zip(sides) {
        canvas.blend_rect(if cut { inner } else { outer }, 0, KEYLINE);
    }
    for side in inside.outline(border) {
        canvas.fill_rect(side, ACCENT);
    }
}

/// The resize handles on the edges of `selection`, moved inside the border on
/// the sides that are `cut`. A small selection has none: they would cover it,
/// and its edges can be dragged without them.
fn draw_handles(canvas: &mut Canvas, selection: &Rect, cut: Edges, scale: f32) {
    let size = px(HANDLE, scale);
    if selection.width() < 3 * size || selection.height() < 3 * size {
        return;
    }
    let border = px(BORDER, scale).max(1);
    let ring = px(HANDLE_RING_WIDTH, scale).max(1);
    let (before, after) = (size / 2, size - size / 2);
    let inwards = |cut: bool, by: i32| if cut { border + by } else { 0 };
    let edges = Rect {
        left: selection.left + inwards(cut.left, before),
        top: selection.top + inwards(cut.top, before),
        right: selection.right - inwards(cut.right, after),
        bottom: selection.bottom - inwards(cut.bottom, after),
    };
    for (x, y) in selection::handle_points(&edges, size) {
        let handle = Rect {
            left: x - before,
            top: y - before,
            right: x + after,
            bottom: y + after,
        };
        let radius = size as f32 / 2.0;
        draw_shadow(canvas, handle, radius, &HANDLE_SHADOW, scale);
        canvas.fill_rounded(handle, radius, HANDLE_RING);
        let dot = handle.inflate(-ring);
        canvas.fill_rounded(dot, dot.width() as f32 / 2.0, ACCENT);
    }
}

fn draw_shadow(canvas: &mut Canvas, rect: Rect, radius: f32, shadow: &Shadow, scale: f32) {
    let (drop, blur) = (px(shadow.drop, scale), shadow.blur * scale);
    canvas.shadow(rect, radius, drop, blur, shadow.opacity);
}

/// A dark rounded panel with a thin lighter edge. `radius` is in DIPs.
fn draw_panel(canvas: &mut Canvas, rect: Rect, radius: f32, shadow: Option<&Shadow>, scale: f32) {
    let edge = px(1.0, scale).max(1);
    let radius = px(radius, scale) as f32;
    if let Some(shadow) = shadow {
        draw_shadow(canvas, rect, radius, shadow, scale);
    }
    canvas.fill_rounded(rect, radius, PANEL_EDGE);
    canvas.fill_rounded(rect.inflate(-edge), radius - edge as f32, PANEL);
}

/// The size in a small panel.
fn draw_label(back: &mut Surface, fonts: &Fonts, label: &Label, scale: f32, area: Rect) {
    let (width, height) = label.size;
    let text = utf16(&format!("{width} \u{D7} {height}"));
    let rect = label.rect(text_width(back.dc, fonts.small, &text), scale);
    gdi_flush();
    draw_panel(&mut canvas(back, area), rect, BUTTON_RADIUS, None, scale);
    draw_text(back.dc, fonts.small, &text, &rect, TEXT);
}

/// What the hint says, one thing per part.
fn hint_parts(last_area: bool) -> Vec<&'static str> {
    let mut parts = vec!["Drag to select", "Click a window", "Ctrl+A whole monitor"];
    if last_area {
        parts.push("R last area");
    }
    parts.push("Esc close");
    parts
}

/// The hint at the top of `monitor`.
fn draw_hint(
    back: &mut Surface,
    fonts: &Fonts,
    last_area: bool,
    monitor: &Rect,
    scale: f32,
    area: Rect,
) {
    let (padding, space) = (px(HINT_PADDING, scale), px(HINT_SPACE, scale));
    // Each with the room it takes, including that after it.
    let mut parts: Vec<(Vec<u16>, i32)> = hint_parts(last_area)
        .into_iter()
        .map(|part| {
            let text = utf16(part);
            let width = text_width(back.dc, fonts.text, &text);
            (text, width + space)
        })
        .collect();
    let total = |parts: &[(Vec<u16>, i32)]| {
        parts.iter().map(|(_, width)| width).sum::<i32>() - space + 2 * padding
    };
    // A narrow monitor gets the first and as many of the others as fit.
    while parts.len() > 1 && total(&parts) > hint_room(monitor, scale) {
        parts.remove(1);
    }
    let rect = hint_rect(monitor, total(&parts), scale);
    let line = px(1.0, scale).max(1);
    let inset = px(HINT_LINE_INSET, scale);
    gdi_flush();
    {
        let mut canvas = canvas(back, area);
        draw_panel(&mut canvas, rect, PANEL_RADIUS, Some(&BAR_SHADOW), scale);
        let mut x = rect.left + padding;
        for (_, width) in &parts[..parts.len() - 1] {
            x += width;
            let left = x - (space + line) / 2;
            let separator = Rect {
                left,
                top: rect.top + inset,
                right: left + line,
                bottom: rect.bottom - inset,
            };
            canvas.fill_rect(separator, PANEL_EDGE);
        }
    }
    let mut left = rect.left + padding;
    for (text, width) in &parts {
        let place = Rect {
            left,
            right: left + width - space,
            ..rect
        };
        draw_text(back.dc, fonts.text, text, &place, TEXT);
        left += width;
    }
}

/// The background of a toolbar button, when it has one.
fn button_fill(button: Button, state: ToolbarState) -> Option<u32> {
    let hover = state.hover == Some(button);
    // While a button is held down the others do not react, and it looks
    // pressed only while letting go would trigger it.
    let pressed = hover && state.pressed == Some(button);
    let hover = hover && state.pressed.is_none();
    let fill = |normal, hovered, down| {
        if pressed {
            down
        } else if hover {
            hovered
        } else {
            normal
        }
    };
    match button {
        Button::Draw if state.drawing => {
            fill(Some(ACTIVE), Some(ACTIVE_HOVER), Some(ACTIVE_PRESSED))
        }
        Button::Width(i) if i == nearest_width(state.pen.width) => {
            fill(Some(SELECTED), Some(SELECTED_HOVER), Some(SELECTED))
        }
        Button::Close => fill(None, Some(CLOSE_HOVER), Some(CLOSE_PRESSED)),
        _ => fill(None, Some(BUTTON_HOVER), Some(BUTTON_PRESSED)),
    }
}

/// A circle `diameter` pixels across, centred in `rect`.
fn circle(rect: &Rect, diameter: i32) -> Rect {
    let left = (rect.left + rect.right - diameter) / 2;
    let top = (rect.top + rect.bottom - diameter) / 2;
    Rect {
        left,
        top,
        right: left + diameter,
        bottom: top + diameter,
    }
}

fn fill_circle(canvas: &mut Canvas, rect: &Rect, diameter: i32, colour: u32) {
    canvas.fill_rounded(circle(rect, diameter), diameter as f32 / 2.0, colour);
}

/// The dots and bars on the pencil, colour and width buttons.
fn draw_pen_marks(
    canvas: &mut Canvas,
    button: Button,
    rect: &Rect,
    background: u32,
    state: ToolbarState,
    scale: f32,
) {
    let edge = px(1.0, scale).max(1);
    match button {
        Button::Colour(i) => {
            let size = px(SWATCH_SIZE, scale);
            if i == state.pen.colour {
                let gap = px(SWATCH_GAP, scale).max(1);
                let ring = px(SWATCH_RING, scale).max(1);
                fill_circle(canvas, rect, size + 2 * (gap + ring), TEXT);
                fill_circle(canvas, rect, size + 2 * gap, background);
            } else {
                fill_circle(canvas, rect, size + 2 * edge, SWATCH_EDGE);
            }
            fill_circle(canvas, rect, size, PEN_COLOURS[i].0);
        }
        Button::Width(i) => {
            // The one standing for the pen shows its width, whatever that is.
            let width = if i == nearest_width(state.pen.width) {
                state.pen.width
            } else {
                PEN_WIDTHS[i].0
            };
            let size = px((width + DOT_EXTRA).min(DOT_MAX), scale);
            fill_circle(canvas, rect, size, TEXT);
        }
        // While drawing is on, the ring around a colour shows it.
        Button::Draw if !state.drawing => {
            let width = px(PEN_BAR_WIDTH, scale);
            let height = px(PEN_BAR_HEIGHT, scale).max(2);
            let left = (rect.left + rect.right - width) / 2;
            let bottom = rect.bottom - px(PEN_BAR_BOTTOM, scale);
            let bar = Rect {
                left,
                top: bottom - height,
                right: left + width,
                bottom,
            };
            let outline = bar.inflate(edge);
            canvas.fill_rounded(outline, outline.height() as f32 / 2.0, SWATCH_EDGE);
            canvas.fill_rounded(
                bar,
                bar.height() as f32 / 2.0,
                PEN_COLOURS[state.pen.colour].0,
            );
        }
        _ => {}
    }
}

/// The tooltip to show and the button it belongs to.
fn tooltip(state: ToolbarState) -> Option<(Button, &'static str)> {
    if state.copy_failed {
        return Some((Button::Copy, COPY_FAILED));
    }
    let button = state.hover.filter(|_| state.pressed.is_none())?;
    Some((button, tip(button, state.drawing)))
}

fn draw_toolbar(
    back: &mut Surface,
    fonts: &Fonts,
    toolbar: &Toolbar,
    state: ToolbarState,
    monitor: &Rect,
    area: Rect,
) {
    let dc = back.dc;
    let scale = toolbar.scale();
    let button_radius = px(BUTTON_RADIUS, scale) as f32;
    gdi_flush();
    {
        let mut canvas = canvas(back, area);
        draw_panel(
            &mut canvas,
            toolbar.frame,
            PANEL_RADIUS,
            Some(&BAR_SHADOW),
            scale,
        );
        for line in toolbar.separators {
            canvas.fill_rect(line, PANEL_EDGE);
        }
        for (button, rect) in toolbar.buttons() {
            let fill = button_fill(button, state);
            if let Some(fill) = fill {
                canvas.fill_rounded(rect, button_radius, fill);
            }
            let background = fill.unwrap_or(PANEL);
            draw_pen_marks(&mut canvas, button, &rect, background, state, scale);
        }
    }
    let icon_width = px(ICON_SIZE, scale);
    for (button, rect) in toolbar.buttons() {
        let Some((glyph, label)) = face(button) else {
            continue;
        };
        let label = utf16(label);
        let label_width = if label.is_empty() {
            0
        } else {
            px(ICON_GAP, scale) + text_width(dc, fonts.text, &label)
        };
        let left = (rect.left + rect.right - icon_width - label_width) / 2;
        // The pencil sits a little higher, clear of the pen colour bar.
        let lift = if button == Button::Draw && !state.drawing {
            px(PEN_BAR_HEIGHT + PEN_BAR_BOTTOM, scale) / 2
        } else {
            0
        };
        let icon = Rect {
            left,
            right: left + icon_width,
            ..rect
        }
        .offset(0, -lift);
        draw_text(dc, fonts.icons, &[glyph], &icon, TEXT);
        if !label.is_empty() {
            let text = Rect {
                left: icon.right + px(ICON_GAP, scale),
                right: icon.right + label_width,
                ..rect
            };
            draw_text(dc, fonts.text, &label, &text, TEXT);
        }
    }
    if let Some((button, tip)) = tooltip(state) {
        let tip = utf16(tip);
        let rect = toolbar.tip_rect(button, text_width(dc, fonts.small, &tip), monitor);
        gdi_flush();
        draw_panel(
            &mut canvas(back, area),
            rect,
            BUTTON_RADIUS,
            Some(&TIP_SHADOW),
            scale,
        );
        draw_text(dc, fonts.small, &tip, &rect, TEXT);
    }
}

#[cfg(test)]
mod tests {
    use super::super::session::Pen;
    use super::*;
    use crate::toolbar::hint_zone;

    const STATE: ToolbarState = ToolbarState {
        hover: None,
        pressed: None,
        drawing: false,
        pen: Pen {
            colour: 0,
            width: 4.0,
        },
        copy_failed: false,
    };

    #[test]
    fn a_button_looks_pressed_only_while_letting_go_would_trigger_it() {
        let held = |hover, button| {
            let state = ToolbarState {
                hover,
                pressed: Some(Button::Copy),
                ..STATE
            };
            button_fill(button, state)
        };
        let (copy, save) = (Button::Copy, Button::Save);
        assert_eq!(held(Some(copy), copy), Some(BUTTON_PRESSED));
        assert_eq!(held(None, copy), None);
        assert_eq!(held(Some(save), copy), None);
        assert_eq!(held(Some(save), save), None, "the others do not react");
    }

    #[test]
    fn buttons_that_are_on_stay_filled_while_the_mouse_is_away() {
        let state = ToolbarState {
            drawing: true,
            pressed: Some(Button::Draw),
            ..STATE
        };
        assert_eq!(button_fill(Button::Draw, state), Some(ACTIVE));
        assert_eq!(button_fill(Button::Width(1), state), Some(SELECTED));
        assert_eq!(button_fill(Button::Width(0), state), None);
        let state = ToolbarState {
            hover: Some(Button::Draw),
            ..state
        };
        assert_eq!(button_fill(Button::Draw, state), Some(ACTIVE_PRESSED));
    }

    #[test]
    fn the_copy_failure_replaces_other_tooltips() {
        let state = ToolbarState {
            hover: Some(Button::Save),
            ..STATE
        };
        assert_eq!(tooltip(state).unwrap().0, Button::Save);
        let failed = ToolbarState {
            copy_failed: true,
            ..state
        };
        assert_eq!(tooltip(failed), Some((Button::Copy, COPY_FAILED)));
    }

    #[test]
    fn every_text_fits_the_room_kept_for_it() {
        let surface = Surface::new(8, 8).expect("a surface");
        let monitor = Rect::from_points((0, 0), (1920, 1080));
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 3.0] {
            let fonts = Fonts::new(surface.dc, scale);
            let measure = |font, text: &str| text_width(surface.dc, font, &utf16(text));
            for drawing in [false, true] {
                let toolbar = Toolbar::place(&monitor, &monitor, scale, drawing);
                let buttons = toolbar.buttons().map(|(button, _)| button);
                let mut tips: Vec<_> = buttons.map(|b| (b, tip(b, drawing))).collect();
                tips.push((Button::Copy, COPY_FAILED));
                for (button, tip) in tips {
                    let width = measure(fonts.small, tip);
                    let rect = toolbar.tip_rect(button, width, &monitor);
                    let padding = rect.width() - width;
                    assert!(padding >= px(20.0, scale), "{tip} at {scale}");
                }
            }
            let widest = Label::place(&monitor, &monitor, scale);
            let text = measure(fonts.small, "28888 \u{D7} 28888");
            let label = widest.rect(text, scale);
            assert!(label.width() - text >= px(16.0, scale), "label at {scale}");
            let gaps = 4 * px(HINT_SPACE, scale) + 2 * px(HINT_PADDING, scale);
            let parts = hint_parts(true);
            let text: i32 = parts.iter().map(|part| measure(fonts.text, part)).sum();
            let shadow = 2 * BAR_SHADOW.reach(scale);
            let zone = hint_zone(&monitor.inflate(2000), scale);
            assert!(text + gaps <= zone.width() - shadow, "hint at {scale}");
            // SAFETY: frees the fonts from the DC before they are deleted.
            unsafe { SelectObject(surface.dc, GetStockObject(DEFAULT_GUI_FONT)) };
        }
    }
}
