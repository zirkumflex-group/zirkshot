//! Works the overlay without a window: clicks, drags and keys, and what gets
//! repainted after them. Also renders it to look at (`previews`) and to time
//! (`timings`): `cargo test --release -- --ignored --nocapture`.

use std::path::PathBuf;
use std::time::Instant;

use super::paint::{canvas, draw_text, font, gdi_flush};
use super::session::{Parts, Pen};
use super::*;
use crate::capture::{Shot, Surface, darken};
use crate::ink::{Ink, WIDTH_STEPS};
use crate::selection::{self, Edges};
use crate::toolbar::{COLOURS, PEN_COLOURS};

const SELECTION: Rect = Rect {
    left: 260,
    top: 150,
    right: 900,
    bottom: 480,
};

/// A made-up desktop: a light and a dark window with text on a gradient.
fn desktop(width: i32, height: i32) -> Surface {
    let mut surface = Surface::new(width, height).expect("a surface");
    let whole = Rect::from_points((0, 0), (width, height));
    for (i, pixel) in surface.pixels_mut().iter_mut().enumerate() {
        let (x, y) = (i as i32 % width, i as i32 / width);
        let blue = 0x60 + (x * 0x60 / width) as u32;
        let green = 0x30 + (y * 0x50 / height) as u32;
        *pixel = 0x20_0000 | green << 8 | blue;
    }
    let light = Rect::from_points((width / 12, height / 12), (width / 2, height * 5 / 6));
    let dark = Rect::from_points((width / 2, height / 6), (width * 11 / 12, height * 9 / 10));
    let mut canvas = canvas(&mut surface, whole);
    canvas.fill_rounded(light, 8.0, 0xFA_FAFA);
    canvas.fill_rounded(dark, 8.0, 0x1E_1E1E);
    let text = font(15.0, 1.0, "Segoe UI", CLEARTYPE_QUALITY);
    let line: Vec<u16> = "The quick brown fox jumps over the lazy dog 0123456789"
        .encode_utf16()
        .collect();
    for (window, colour) in [(light, 0x20_2020), (dark, 0xD4_D4D4)] {
        for row in 0..(window.height() / 26 - 1) {
            let place = Rect {
                left: window.left + 16,
                top: window.top + 12 + row * 26,
                right: window.right - 16,
                bottom: window.top + 38 + row * 26,
            };
            draw_text(surface.dc, text, &line, &place, colour);
        }
    }
    gdi_flush();
    // SAFETY: the font is ours; the stock font replaces it in the DC first.
    unsafe {
        SelectObject(surface.dc, GetStockObject(DEFAULT_GUI_FONT));
        DeleteObject(text);
    }
    surface
}

/// A monitor with nothing to see on it. Its number, counted from 1, stands in
/// for its window.
fn blank_screen(number: usize, rect: Rect, scale: f32) -> Screen {
    let surface = || Surface::new(rect.width(), rect.height()).expect("a surface");
    Screen {
        window: number as HWND,
        shot: Shot {
            rect,
            bright: surface(),
            frame: surface(),
        },
        scale,
        composed: false,
        fonts: None,
    }
}

/// The same with the made-up desktop.
fn screen(number: usize, rect: Rect, scale: f32) -> Screen {
    let mut screen = blank_screen(number, rect, scale);
    let shot = &mut screen.shot;
    shot.bright = desktop(rect.width(), rect.height());
    darken(shot.frame.pixels_mut(), shot.bright.pixels());
    screen
}

fn session(width: i32, height: i32, scale: f32) -> Session {
    let rect = Rect::from_points((0, 0), (width, height));
    session_on(vec![screen(1, rect, scale)])
}

fn session_on(screens: Vec<Screen>) -> Session {
    Session::new(std::ptr::null_mut(), None, screens, &[])
}

fn scribble(session: &mut Session, strokes: usize, points: i32) {
    for stroke in 0..strokes {
        let colour = PEN_COLOURS[stroke % COLOURS].0;
        let at = |i: i32| {
            let along = i as f32 / points as f32;
            let wave = (along * 20.0 + stroke as f32).sin() * 40.0;
            let x = session.selection.left as f32 + along * session.selection.width() as f32;
            let y = session.selection.top + 60 + (stroke as i32 * 37) % 200;
            (x as i32, y + wave as i32)
        };
        session.ink.begin(at(0), 4.0, colour);
        for i in 1..points {
            session.ink.extend(at(i));
        }
        session.ink.finish(&session.selection);
    }
}

fn whole(session: &Session) -> Rect {
    session.screens[0].shot.rect
}

fn render(session: &mut Session) -> Surface {
    render_screen(session, 0)
}

fn render_screen(session: &mut Session, index: usize) -> Surface {
    let screen = &session.screens[index];
    let (window, size) = (screen.window, screen.shot.rect);
    let target = Surface::new(size.width(), size.height()).expect("a surface");
    let area = Rect::from_points((0, 0), (size.width(), size.height()));
    session.paint(window, target.dc, area);
    gdi_flush();
    target
}

/// The rectangles of a region made of `parts`.
fn areas_of_region(parts: &[Rect]) -> Vec<Rect> {
    // SAFETY: the regions are ours and deleted here.
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        for part in parts {
            let part = CreateRectRgn(part.left, part.top, part.right, part.bottom);
            CombineRgn(region, region, part, RGN_OR);
            DeleteObject(part);
        }
        let areas = region_areas(region);
        DeleteObject(region);
        areas
    }
}

/// Paints what `update` would have repainted after a change to the session,
/// through an update region like the one a window collects.
fn repaint(session: &mut Session, before: &Parts, shown: &[Surface]) {
    let dirty = session.dirty(before);
    for (index, surface) in shown.iter().enumerate() {
        let window = session.screens[index].window;
        let areas: Vec<Rect> = dirty
            .iter()
            .filter(|(at, _)| *at == window)
            .map(|&(_, area)| area)
            .collect();
        let mut rects = areas_of_region(&areas);
        if rects.is_empty() {
            let around = areas.iter().fold(Rect::default(), |all, a| all.union(a));
            rects.push(around);
        }
        for area in rects {
            session.paint(window, surface.dc, area);
        }
    }
    gdi_flush();
}

/// Checks that `shown` looks as if everything had been painted anew.
fn assert_up_to_date(session: &mut Session, shown: &[Surface], what: &str) {
    for (index, surface) in shown.iter().enumerate() {
        let full = render_screen(session, index);
        let pairs = surface.pixels().iter().zip(full.pixels());
        let wrong: Vec<usize> = pairs
            .enumerate()
            .filter(|(_, (a, b))| (*a ^ *b) & 0xFF_FFFF != 0)
            .map(|(i, _)| i)
            .collect();
        if let Some(first) = wrong.first() {
            let width = surface.width as usize;
            panic!(
                "{what}: {} wrong pixels on monitor {index}, the first at {},{}",
                wrong.len(),
                first % width,
                first / width
            );
        }
    }
}

/// Numbers that look random and are the same on every run.
struct Random(u32);

impl Random {
    fn below(&mut self, end: i32) -> i32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((self.0 >> 8) % end as u32) as i32
    }

    fn chance(&mut self) -> bool {
        self.below(2) == 0
    }

    fn point(&mut self, area: &Rect) -> (i32, i32) {
        (
            area.left + self.below(area.width() + 1),
            area.top + self.below(area.height() + 1),
        )
    }

    fn button(&mut self) -> Button {
        Button::ALL[self.below(Button::ALL.len() as i32) as usize]
    }
}

/// One change of the kind the mouse and the keyboard make.
fn change_something(session: &mut Session, random: &mut Random) {
    let desktop = session.desktop;
    let scale = session.screens[random.below(2) as usize].scale;
    match random.below(28) {
        0 => {
            session.selection = Rect::from_points(random.point(&desktop), random.point(&desktop));
        }
        1 => session.selection = session.screens[random.below(2) as usize].shot.rect,
        2 => session.selection = Rect::default(),
        3 => session.drawing = !session.drawing,
        4 => session.hover = random.chance().then(|| random.button()),
        5 => {
            session.drag = Drag::Create {
                anchor: (0, 0),
                original: Rect::default(),
                started: true,
            };
        }
        6 => session.drag = Drag::Press(random.button()),
        7 => session.drag = Drag::Idle,
        8 => session.undo(random.chance()),
        9 => {
            session.pen.width = WIDTH_STEPS[random.below(17) as usize];
            session.pen.colour = random.below(COLOURS as i32) as usize;
        }
        10 => {
            session.candidate = Rect::from_points(random.point(&desktop), random.point(&desktop));
        }
        11 => session.candidate = Rect::default(),
        12 => {
            session.hint = random.chance().then(|| random.below(2) as usize);
            session.last_area = if random.chance() {
                desktop
            } else {
                Rect::default()
            };
        }
        13 => session.copy_failed = !session.copy_failed,
        14 => session.show_hint(random.point(&desktop)),
        15 => {
            session.step_back(random.chance());
        }
        16 => {
            session.release(Some((random.point(&desktop), scale)), random.chance());
        }
        17 => session.press_again(random.point(&desktop), scale),
        18 => session.bar_covered = session.drag == Drag::Draw,
        _ if session.selection.is_empty() => session.look(random.point(&desktop), scale),
        // A pen stroke, or a drag of whatever is there.
        19..=21 => {
            session.drawing = random.chance();
            session.press(random.point(&desktop), scale);
        }
        22..=25 if session.drag != Drag::Idle => {
            session.drag_to(random.point(&desktop), scale, random.chance());
        }
        22 | 23 => {
            let (dx, dy) = (random.below(25) - 12, random.below(25) - 12);
            session.selection = selection::moved(&session.selection, dx, dy, &desktop);
        }
        _ => {
            let edges = Edges {
                left: random.chance(),
                top: random.chance(),
                right: random.chance(),
                bottom: random.chance(),
            };
            let (dx, dy) = (random.below(25) - 12, random.below(25) - 12);
            session.selection =
                selection::resized(&session.selection, edges, dx, dy).intersect(&desktop);
        }
    }
}

/// Changes a session at random, repaints only what changed each time and
/// compares that with painting everything.
fn try_repainting(scale: f32) {
    let screens = vec![
        screen(1, Rect::from_points((-301, -40), (259, 300)), scale),
        // Lower and shorter, so an edge can end on one and go on beside it.
        screen(2, Rect::from_points((259, 20), (539, 240)), 1.0),
    ];
    let windows = [
        Rect::from_points((-200, 0), (-20, 160)),
        Rect::from_points((-120, 60), (400, 220)),
    ];
    let mut session = Session::new(std::ptr::null_mut(), None, screens, &windows);
    session.selection = Rect::from_points((-251, -10), (499, 280));
    scribble(&mut session, 8, 60);
    session.ink.take_changed();
    session.selection = Rect::default();
    let shown = [0, 1].map(|index| render_screen(&mut session, index));
    let mut random = Random(7);
    for step in 0..400 {
        let before = session.parts();
        change_something(&mut session, &mut random);
        repaint(&mut session, &before, &shown);
        let what = format!("scale {scale}, step {step}, from {:?}", before.shown);
        assert_up_to_date(&mut session, &shown, &what);
    }
}

#[test]
fn repainting_what_changed_matches_painting_everything() {
    // A failure in a thread fails the test.
    std::thread::scope(|threads| {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.25] {
            threads.spawn(move || try_repainting(scale));
        }
    });
}

#[test]
fn tooltips_leave_nothing_behind() {
    for scale in [1.0, 1.25, 1.5] {
        for drawing in [false, true] {
            let mut session = session(900, 420, scale);
            session.selection = Rect::from_points((300, 60), (600, 200));
            session.drawing = drawing;
            let shown = [render(&mut session)];
            for button in Button::ALL {
                for hover in [Some(button), None] {
                    let before = session.parts();
                    session.hover = hover;
                    repaint(&mut session, &before, &shown);
                    let what = format!("{hover:?} of {button:?} at {scale}");
                    assert_up_to_date(&mut session, &shown, &what);
                }
            }
        }
    }
}

#[test]
fn handles_and_the_hint_show_only_when_they_are_of_use() {
    let mut session = session(300, 200, 1.0);
    session.hint = Some(0);
    session.candidate = Rect::from_points((10, 10), (90, 90));
    let parts = session.parts();
    assert_eq!(parts.shown, session.candidate);
    assert!(parts.hint.is_some() && parts.label.is_some());
    assert!(!parts.handles && parts.toolbar.is_none());
    session.drag = Drag::Create {
        anchor: (0, 0),
        original: Rect::default(),
        started: true,
    };
    assert!(session.parts().hint.is_none());
    session.selection = Rect::from_points((20, 20), (60, 60));
    let parts = session.parts();
    assert_eq!(parts.shown, session.selection);
    assert!(!parts.handles && parts.toolbar.is_none());
    session.drag = Drag::Idle;
    let parts = session.parts();
    assert!(parts.handles && parts.toolbar.is_some() && parts.hint.is_none());
    session.drawing = true;
    assert!(!session.parts().handles);
}

#[test]
fn edges_are_cut_where_the_desktop_ends() {
    let session = session_on(vec![
        screen(1, Rect::from_points((0, 0), (100, 100)), 1.0),
        screen(2, Rect::from_points((100, 0), (200, 60)), 1.0),
    ]);
    let cut = |a, b| session.cut(&Rect::from_points(a, b));
    let all = Edges {
        left: true,
        top: true,
        right: true,
        bottom: true,
    };
    assert_eq!(cut((0, 0), (200, 100)), all);
    assert_eq!(cut((1, 1), (99, 99)), Edges::default());
    // The second monitor goes on beside the upper half of the first only.
    assert!(!cut((0, 0), (100, 100)).right);
    assert!(cut((0, 60), (100, 100)).right);
}

#[test]
fn a_region_gives_its_rectangles() {
    let hole = Rect::from_points((10, 10), (90, 90));
    let whole = Rect::from_points((0, 0), (100, 100));
    assert!(areas_of_region(&[]).is_empty());
    let areas = areas_of_region(&whole.without(&hole));
    assert_eq!(areas.len(), 4);
    assert!(areas.iter().all(|area| area.intersect(&hole).is_empty()));
    let size: i32 = areas.iter().map(|area| area.width() * area.height()).sum();
    assert_eq!(size, 100 * 100 - 80 * 80);
    // Too many: the caller paints everything around them instead.
    let many: Vec<Rect> = (0..MAX_AREAS as i32 + 1)
        .map(|i| Rect::from_points((i * 20, i * 20), (i * 20 + 9, i * 20 + 9)))
        .collect();
    assert_eq!(areas_of_region(&many[1..]).len(), MAX_AREAS);
    assert!(areas_of_region(&many).is_empty());
}

const MONITOR: Rect = Rect {
    left: 0,
    top: 0,
    right: 1000,
    bottom: 700,
};

/// A capture of one monitor with these windows, topmost first.
fn capture_of(windows: &[Rect]) -> Session {
    let screens = vec![blank_screen(1, MONITOR, 1.0)];
    Session::new(std::ptr::null_mut(), None, screens, windows)
}

/// The same with `SELECTION` selected.
fn selected() -> Session {
    let mut session = capture_of(&[]);
    session.selection = SELECTION;
    session
}

fn press(session: &mut Session, at: (i32, i32)) {
    session.press(at, 1.0);
}

fn drag(session: &mut Session, to: (i32, i32)) {
    session.drag_to(to, 1.0, false);
}

fn release(session: &mut Session, at: (i32, i32)) -> Option<Button> {
    session.release(Some((at, 1.0)), false)
}

/// Drags from one point to the other and lets go.
fn swipe(session: &mut Session, from: (i32, i32), to: (i32, i32)) {
    press(session, from);
    drag(session, to);
    release(session, to);
}

fn click(session: &mut Session, at: (i32, i32)) -> Option<Button> {
    press(session, at);
    release(session, at)
}

/// The second click of a double-click.
fn click_again(session: &mut Session, at: (i32, i32)) -> Option<Button> {
    session.press_again(at, 1.0);
    release(session, at)
}

/// The middle of a toolbar button.
fn middle_of(session: &Session, button: Button) -> (i32, i32) {
    let rect = session.toolbar().expect("a toolbar").1.rect(button);
    ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2)
}

#[test]
fn a_slip_beside_the_selection_keeps_it() {
    // Too flat to be a selection, or too small to be meant.
    for to in [(104, 600), (100, 604), (104, 604), (106, 594)] {
        let mut session = selected();
        swipe(&mut session, (100, 600), to);
        assert_eq!(session.selection, SELECTION, "{to:?}");
        assert!(session.toolbar().is_some());
    }
    let mut session = selected();
    swipe(&mut session, (100, 600), (107, 602));
    assert_eq!(
        session.selection,
        Rect::from_points((100, 600), (107, 602)),
        "a small one can still be made"
    );
}

#[test]
fn a_slip_with_nothing_selected_selects_no_speck() {
    let window = Rect::from_points((50, 50), (400, 400));
    let mut session = capture_of(&[window]);
    swipe(&mut session, (100, 100), (101, 101));
    assert_eq!(session.selection, window, "that is a click");
    let mut session = capture_of(&[window]);
    swipe(&mut session, (100, 100), (106, 100));
    assert!(session.selection.is_empty());
    assert_eq!(session.candidate, window);
    let mut session = capture_of(&[window]);
    swipe(&mut session, (100, 100), (104, 104));
    assert_eq!(session.selection, Rect::from_points((100, 100), (104, 104)));
}

#[test]
fn an_edge_dragged_onto_the_opposite_one_goes_back() {
    let mut session = selected();
    swipe(&mut session, (900, 300), (260, 300));
    assert_eq!(session.selection, SELECTION);
    // It also goes back when the mouse is taken away.
    press(&mut session, (900, 300));
    drag(&mut session, (260, 300));
    assert!(session.selection.is_empty());
    session.lose_mouse();
    assert_eq!(session.selection, SELECTION);
}

#[test]
fn a_click_selects_the_topmost_window_under_the_mouse() {
    let (upper, lower) = (
        Rect::from_points((100, 100), (400, 300)),
        Rect::from_points((50, 50), (600, 500)),
    );
    let speck = Rect::from_points((110, 110), (133, 300));
    let mut session = capture_of(&[speck, upper, lower]);
    drag(&mut session, (120, 120));
    assert_eq!(session.candidate, upper);
    drag(&mut session, (500, 400));
    assert_eq!(session.candidate, lower);
    drag(&mut session, (900, 600));
    assert_eq!(session.candidate, MONITOR, "no window there");
    // A press can come without any movement before it.
    assert_eq!(click(&mut session, (120, 120)), None);
    assert_eq!(session.selection, upper);
    assert!(session.candidate.is_empty());
    // With a selection a click elsewhere does nothing.
    click(&mut session, (550, 450));
    assert_eq!(session.selection, upper);
}

#[test]
fn a_window_is_cut_to_the_monitors_but_not_to_one_of_them() {
    let screens = vec![
        blank_screen(1, MONITOR, 1.0),
        blank_screen(2, Rect::from_points((1000, 100), (1600, 500)), 1.0),
    ];
    let windows = [
        // Beyond every monitor, and next to nothing of it on one.
        Rect::from_points((-900, 0), (-100, 500)),
        Rect::from_points((-900, 0), (10, 500)),
        // On both monitors, and below the second.
        Rect::from_points((800, 200), (1300, 650)),
        // On the second one, reaching below it.
        Rect::from_points((1400, 300), (1700, 900)),
    ];
    let mut session = Session::new(std::ptr::null_mut(), None, screens, &windows);
    drag(&mut session, (5, 5));
    assert_eq!(session.candidate, MONITOR);
    drag(&mut session, (1100, 300));
    assert_eq!(session.candidate, windows[2]);
    drag(&mut session, (1500, 400));
    assert_eq!(
        session.candidate,
        Rect::from_points((1400, 300), (1600, 500))
    );
}

#[test]
fn the_candidate_gives_way_to_a_drag() {
    let mut session = capture_of(&[]);
    press(&mut session, (100, 100));
    assert_eq!(session.parts().shown, MONITOR);
    drag(&mut session, (150, 150));
    drag(&mut session, (100, 150));
    assert!(session.parts().shown.is_empty());
}

#[test]
fn stepping_back_undoes_the_drag_going_on() {
    for right_click in [false, true] {
        // Moving, resizing, and replacing the selection.
        for (from, to) in [
            ((500, 300), (550, 350)),
            ((900, 300), (700, 300)),
            ((100, 600), (300, 690)),
        ] {
            let mut session = selected();
            press(&mut session, from);
            drag(&mut session, to);
            assert_ne!(session.selection, SELECTION);
            assert!(!session.step_back(right_click));
            assert_eq!(session.selection, SELECTION);
            assert!(session.drag == Drag::Idle);
            // Losing the mouse and letting go of the button come later.
            session.lose_mouse();
            assert_eq!(release(&mut session, to), None);
            assert_eq!(session.selection, SELECTION);
        }
        let mut session = capture_of(&[]);
        press(&mut session, (100, 100));
        drag(&mut session, (300, 300));
        assert!(!session.step_back(right_click));
        release(&mut session, (300, 300));
        assert!(
            session.selection.is_empty(),
            "nor does that select a window"
        );
        // A button that is held down is let go without acting.
        let mut session = selected();
        let copy = middle_of(&session, Button::Copy);
        press(&mut session, copy);
        assert!(!session.step_back(right_click));
        assert_eq!(release(&mut session, copy), None);
    }
}

#[test]
fn stepping_back_drops_the_unfinished_stroke_then_stops_drawing() {
    for right_click in [false, true] {
        let mut session = selected();
        session.drawing = true;
        swipe(&mut session, (300, 200), (400, 200));
        swipe(&mut session, (300, 300), (400, 300));
        session.undo(false);
        session.ink.take_changed();
        press(&mut session, (300, 400));
        drag(&mut session, (400, 400));
        assert!(!session.step_back(right_click));
        assert!(session.drawing);
        // The stroke before it is there, and the one undone can come back.
        session.ink.take_changed();
        session.undo(true);
        assert!(session.ink.take_changed().contains((350, 300)));
        assert!(!session.step_back(right_click));
        assert!(!session.drawing);
        assert_eq!(session.selection, SELECTION);
        session.undo(false);
        session.undo(false);
        assert!(session.ink.take_changed().contains((350, 200)));
    }
}

#[test]
fn a_right_click_clears_the_selection_first_and_esc_closes_at_once() {
    assert!(selected().step_back(false));
    let mut session = selected();
    assert!(!session.step_back(true));
    assert!(session.selection.is_empty());
    session.look((5, 5), 1.0);
    assert_eq!(session.candidate, MONITOR);
    assert!(session.step_back(true));
    assert!(capture_of(&[]).step_back(false));
}

#[test]
fn a_double_click_copies() {
    let window = Rect::from_points((100, 100), (600, 500));
    let mut session = capture_of(&[window]);
    // On a window: the first click selects it.
    assert_eq!(click(&mut session, (300, 300)), None);
    assert_eq!(click_again(&mut session, (301, 300)), Some(Button::Copy));
    assert_eq!(session.selection, window);
    // On a selection made before.
    let mut session = selected();
    assert_eq!(click(&mut session, (500, 300)), None);
    assert_eq!(click_again(&mut session, (500, 300)), Some(Button::Copy));
    // Beside it, nothing happens.
    assert_eq!(click(&mut session, (100, 600)), None);
    assert_eq!(click_again(&mut session, (100, 600)), None);
    assert_eq!(session.selection, SELECTION);
}

#[test]
fn a_double_click_copies_where_the_toolbar_has_appeared() {
    let mut session = selected();
    session.selection = MONITOR;
    let close = middle_of(&session, Button::Close);
    session.selection = Rect::default();
    click(&mut session, close);
    assert_eq!(session.selection, MONITOR);
    assert_eq!(session.hover, Some(Button::Close));
    assert_eq!(click_again(&mut session, close), Some(Button::Copy));
    // Clicks after that are for the toolbar again.
    assert_eq!(click(&mut session, close), Some(Button::Close));
    assert_eq!(click_again(&mut session, close), Some(Button::Close));
}

#[test]
fn dragging_with_the_second_click_moves_the_selection() {
    let mut session = selected();
    click(&mut session, (500, 300));
    session.press_again((500, 300), 1.0);
    drag(&mut session, (520, 310));
    assert_eq!(release(&mut session, (520, 310)), None);
    assert_eq!(session.selection, SELECTION.offset(20, 10));
}

#[test]
fn every_quick_click_on_the_toolbar_and_with_the_pen_counts() {
    let mut session = selected();
    // The toolbar has room to grow here, so its buttons stay where they are.
    session.selection = SELECTION.offset(-200, 0);
    let draw = middle_of(&session, Button::Draw);
    click(&mut session, draw);
    assert!(session.drawing);
    click_again(&mut session, draw);
    assert!(!session.drawing);
    click(&mut session, draw);
    for at in [(200, 200), (210, 200)] {
        session.ink.take_changed();
        click_again(&mut session, at);
        assert!(session.ink.take_changed().contains(at));
    }
}

#[test]
fn a_held_button_looks_pressed_only_under_the_mouse() {
    let mut session = selected();
    // The toolbar has room to grow here, so its buttons stay where they are.
    session.selection = SELECTION.offset(-200, 0);
    let copy = middle_of(&session, Button::Copy);
    press(&mut session, copy);
    let state = session.toolbar_state();
    assert_eq!([state.hover, state.pressed], [Some(Button::Copy); 2]);
    drag(&mut session, (10, 10));
    assert_eq!(session.toolbar_state().hover, None);
    assert_eq!(session.toolbar_state().pressed, Some(Button::Copy));
    drag(&mut session, copy);
    assert_eq!(session.hover, Some(Button::Copy));
    session.lose_mouse();
    assert_eq!(session.hover, None);
    // The message after every ordinary release changes nothing.
    let draw = middle_of(&session, Button::Draw);
    click(&mut session, draw);
    session.lose_mouse();
    assert_eq!(session.hover, Some(Button::Draw));
}

#[test]
fn keys_choose_the_pen_only_when_there_is_something_to_draw_on() {
    let mut session = capture_of(&[]);
    session.choose_by_key(Button::Draw);
    session.choose_by_key(Button::Colour(3));
    assert!(!session.drawing);
    let mut session = selected();
    session.choose_by_key(Button::Colour(3));
    assert!(session.drawing);
    assert_eq!(session.pen.colour, 3);
    let width = session.pen.width;
    session.step_pen(true);
    assert!(session.pen.width > width);
    session.step_pen(false);
    assert_eq!(session.pen.width, width);
    session.choose_by_key(Button::Draw);
    assert!(!session.drawing);
    // Not in the middle of a drag.
    press(&mut session, (500, 300));
    session.choose_by_key(Button::Draw);
    session.step_pen(true);
    assert!(!session.drawing && session.pen.width == width);
}

#[test]
fn keys_stand_for_buttons() {
    assert_eq!(button_for(u16::from(b'1')), Some(Button::Colour(0)));
    assert_eq!(button_for(u16::from(b'6')), Some(Button::Colour(5)));
    assert_eq!(button_for(VK_NUMPAD6), Some(Button::Colour(5)));
    assert_eq!(button_for(u16::from(b'D')), Some(Button::Draw));
    assert_eq!(button_for(u16::from(b'7')), None);
}

#[test]
fn enter_takes_the_window_under_the_mouse_only_without_a_selection() {
    let window = Rect::from_points((100, 100), (600, 500));
    let mut session = capture_of(&[window]);
    session.look((300, 300), 1.0);
    session.take_candidate();
    assert_eq!(session.selection, window);
    let mut session = selected();
    session.take_candidate();
    assert_eq!(session.selection, SELECTION);
}

#[test]
fn the_last_area_comes_back_as_far_as_a_monitor_shows_it() {
    let mut session = capture_of(&[]);
    session.select_last();
    assert!(session.selection.is_empty(), "there is none yet");
    LAST_AREA.set(SELECTION);
    let mut session = capture_of(&[]);
    session.select_last();
    assert_eq!(session.selection, SELECTION);
    // It was partly on a monitor that has gone.
    LAST_AREA.set(Rect::from_points((900, 100), (1500, 400)));
    assert_eq!(
        capture_of(&[]).last_area,
        Rect::from_points((900, 100), (1000, 400))
    );
    // It was only there. The gap is inside the box around the other two.
    LAST_AREA.set(Rect::from_points((1100, 100), (1500, 400)));
    let screens = vec![
        blank_screen(1, MONITOR, 1.0),
        blank_screen(2, Rect::from_points((1000, 700), (2000, 900)), 1.0),
    ];
    let mut session = Session::new(std::ptr::null_mut(), None, screens, &[]);
    assert!(session.last_area.is_empty());
    session.select_last();
    assert!(session.selection.is_empty());
}

#[test]
fn the_hint_never_comes_back_after_a_selection() {
    let mut session = capture_of(&[]);
    session.show_hint((5, 5));
    assert!(session.parts().hint.is_some());
    click(&mut session, (5, 5));
    session.step_back(true);
    assert!(session.selection.is_empty() && session.parts().hint.is_none());
    session.show_hint((5, 5));
    assert!(session.parts().hint.is_none());
}

#[test]
fn a_stroke_under_the_toolbar_hides_it_until_it_ends() {
    let mut session = selected();
    session.selection = MONITOR;
    session.drawing = true;
    let bar = session.toolbar().unwrap().1.frame;
    let y = (bar.top + bar.bottom) / 2;
    press(&mut session, (bar.left - 60, y));
    drag(&mut session, (bar.left - 30, y));
    assert!(session.toolbar().is_some());
    // Fast enough to jump over it.
    drag(&mut session, (bar.right + 30, y));
    assert!(session.toolbar().is_none());
    drag(&mut session, (bar.right + 30, 100));
    assert!(session.toolbar().is_none());
    release(&mut session, (bar.right + 30, 100));
    assert!(session.toolbar().is_some());
    // Beside the selection the toolbar hides no ink.
    session.selection = SELECTION;
    let below = session.toolbar().unwrap().1.frame;
    press(&mut session, (500, 400));
    drag(&mut session, (below.left + 20, below.top + 5));
    assert!(session.toolbar().is_some());
}

#[test]
fn a_press_and_a_step_back_clear_the_copy_failure() {
    let mut session = selected();
    session.copy_failed = true;
    press(&mut session, (500, 300));
    assert!(!session.copy_failed);
    session.lose_mouse();
    session.copy_failed = true;
    session.step_back(true);
    assert!(!session.copy_failed);
}

#[test]
fn only_a_quick_click_at_the_same_place_makes_a_double_click() {
    let click = |time, x, y| Click {
        time,
        point: (x, y),
    };
    let first = click(i32::MAX - 100, -500, 700);
    let doubled = |next| first.is_doubled_by(&next, 500, 8);
    // The time wraps around after 25 days.
    assert!(doubled(click(i32::MIN + 100, -492, 692)));
    assert!(!doubled(click(i32::MIN + 500, -500, 700)));
    assert!(!doubled(click(i32::MAX, -491, 700)));
    assert!(!doubled(click(i32::MAX, -500, 709)));
}

fn write(name: &str, surface: &Surface) {
    let folder = std::env::var_os("ZIRKSHOT_PREVIEWS").map_or_else(
        || std::env::temp_dir().join("zirkshot-previews"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&folder).unwrap();
    let image = Image {
        width: surface.width as usize,
        height: surface.height as usize,
        pixels: surface.pixels().to_vec(),
    };
    let path = folder.join(format!("{name}.png"));
    std::fs::write(&path, save::encode_png(&image).unwrap()).unwrap();
    println!("{}", path.display());
}

#[test]
#[ignore = "writes images to look at"]
fn previews() {
    for (scale, suffix) in [(1.0, ""), (1.5, "@150")] {
        let size = |value: i32| (value as f32 * scale) as i32;
        let (width, height) = (size(1200), size(680));
        let scaled = |rect: Rect| Rect {
            left: size(rect.left),
            top: size(rect.top),
            right: size(rect.right),
            bottom: size(rect.bottom),
        };
        let show = |name: &str, change: &dyn Fn(&mut Session)| {
            let mut session = session(width, height, scale);
            session.selection = scaled(SELECTION);
            change(&mut session);
            write(&format!("{name}{suffix}"), &render(&mut session));
        };
        show("1-start", &|session| session.selection = Rect::default());
        show("2-dragging", &|session| {
            session.drag = Drag::Create {
                anchor: (0, 0),
                original: Rect::default(),
                started: true,
            };
        });
        show("3-selected", &|_| {});
        show("4-hover-copy", &|session| {
            session.hover = Some(Button::Copy)
        });
        show("5-pressed-close", &|session| {
            session.hover = Some(Button::Close);
            session.drag = Drag::Press(Button::Close);
        });
        show("6-drawing", &|session| {
            session.drawing = true;
            session.hover = Some(Button::Draw);
            scribble(session, 5, 200);
        });
        show("7-whole-monitor", &|session| {
            session.selection = whole(session);
            session.hover = Some(Button::Pin);
        });
        show("8-tiny", &|session| {
            session.selection = scaled(Rect {
                left: 600,
                top: 300,
                right: 616,
                bottom: 312,
            });
        });
        show("9-corner", &|session| {
            session.selection = Rect {
                left: width - size(90),
                top: height - size(70),
                right: width,
                bottom: height,
            };
            session.drawing = true;
            session.hover = Some(Button::Save);
        });
        show("10-corner-top", &|session| {
            session.selection = scaled(Rect::from_points((0, 0), (420, 260)));
            session.hover = Some(Button::Draw);
        });
        show("11-flat-at-the-top", &|session| {
            session.selection = scaled(Rect::from_points((500, 0), (640, 10)));
        });
        show("12-small", &|session| {
            session.selection = scaled(Rect::from_points((585, 300), (615, 330)));
        });
        show("13-hint", &|session| {
            session.selection = Rect::default();
            session.hint = Some(0);
        });
        show("14-window", &|session| {
            session.selection = Rect::default();
            session.candidate = scaled(Rect::from_points((100, 56), (600, 566)));
            session.hint = Some(0);
            session.last_area = scaled(SELECTION);
        });
        show("15-maximised-window", &|session| {
            session.selection = Rect::default();
            session.candidate = whole(session);
        });
        show("16-copy-failed", &|session| {
            session.hover = Some(Button::Save);
            session.copy_failed = true;
        });
        show("17-wide-pen", &|session| {
            session.drawing = true;
            session.pen = Pen {
                colour: 4,
                width: 28.0,
            };
            session.hover = Some(Button::Width(2));
        });
        show("18-stop-drawing", &|session| {
            session.selection = scaled(Rect::from_points((640, 250), (1080, 420)));
            session.drawing = true;
            session.pen.colour = 5;
            session.hover = Some(Button::Draw);
        });
        show("19-pressed-draw", &|session| {
            session.drawing = true;
            session.pen.width = 1.0;
            session.hover = Some(Button::Draw);
            session.drag = Drag::Press(Button::Draw);
        });
        show("20-left-edge", &|session| {
            session.selection = scaled(Rect::from_points((0, 200), (260, 420)));
            session.hover = Some(Button::Draw);
        });
        show("21-hover-draw", &|session| {
            session.selection = scaled(Rect::from_points((640, 250), (1080, 420)));
            session.hover = Some(Button::Draw);
        });
    }
}

fn time(what: &str, runs: u32, work: &mut dyn FnMut()) {
    work();
    let started = Instant::now();
    (0..runs).for_each(|_| work());
    let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(runs);
    println!("{each:8.2} ms  {what}");
}

/// Times what small changes to a large selection repaint.
fn time_changes(session: &mut Session, target: &Surface, how: &str) {
    let shown = std::slice::from_ref(target);
    let mut by = 5;
    session.drag = Drag::Move {
        grab: (0, 0),
        original: session.selection,
    };
    let step = format!("one step of moving a large selection, {how}");
    time(&step, 50, &mut || {
        by = -by;
        let before = session.parts();
        session.selection = session.selection.offset(by, by);
        repaint(session, &before, shown);
    });
    session.drag = Drag::Idle;
    let hover = format!("the mouse going on and off a button, {how}");
    time(&hover, 50, &mut || {
        let before = session.parts();
        session.hover = match session.hover {
            None => Some(Button::Copy),
            Some(_) => None,
        };
        repaint(session, &before, shown);
    });
    let pencil = format!("turning drawing on or off, {how}");
    time(&pencil, 50, &mut || {
        let before = session.parts();
        session.drawing = !session.drawing;
        repaint(session, &before, shown);
    });
    (session.hover, session.drawing) = (None, false);
}

#[test]
#[ignore = "measures, checks nothing"]
fn timings() {
    let mut session = session(2560, 1440, 1.0);
    let area = whole(&session);
    let target = Surface::new(2560, 1440).expect("a surface");
    let window = 1 as HWND;
    time("first paint, whole 2560x1440 monitor", 20, &mut || {
        session.paint(window, target.dc, area);
        gdi_flush();
    });
    session.selection = area.inflate(-100);
    time("paint with a large selection", 20, &mut || {
        session.paint(window, target.dc, area);
        gdi_flush();
    });
    scribble(&mut session, 40, 600);
    time("the same with 40 strokes of 600 points", 5, &mut || {
        session.paint(window, target.dc, area);
        gdi_flush();
    });
    let small = Rect::from_points((1200, 300), (1230, 330));
    time("a 30x30 piece of that (one pen move)", 50, &mut || {
        session.paint(window, target.dc, small);
        gdi_flush();
    });
    time_changes(&mut session, &target, "with those strokes");
    session.ink = Ink::default();
    time_changes(&mut session, &target, "without strokes");
    let sources = [Source {
        rect: area,
        pixels: session.screens[0].shot.bright.pixels(),
    }];
    time("compose the whole monitor", 10, &mut || {
        compose(&area, &sources).unwrap();
    });
    let image = compose(&area, &sources).unwrap();
    time("to_dib", 10, &mut || drop(image.to_dib()));
    time("to_rgb", 10, &mut || drop(image.to_rgb()));
    time("encode_png", 3, &mut || {
        drop(save::encode_png(&image).unwrap())
    });
    println!("{} KB PNG", save::encode_png(&image).unwrap().len() / 1024);
}
