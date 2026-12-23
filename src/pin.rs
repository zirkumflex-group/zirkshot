//! Pinned captures: borderless windows that keep a capture on top of every
//! other window, pixel for pixel, starting where it was taken. Dragging one
//! anywhere moves it; a right-click opens its menu; Ctrl+C, Ctrl+S and Esc copy,
//! save and close the one that has the keyboard focus, which the colour of its
//! frame shows.
//!
//! They are layered windows: Windows keeps their pixels and repaints them, so a
//! pin takes no memory here. Copying and saving read the picture back.

use std::cell::RefCell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::GdiFlush;
use windows_sys::Win32::Storage::Xps::PrintWindow;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, VK_CONTROL, VK_ESCAPE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::capture::Surface;
use crate::draw::Canvas;
use crate::geometry::{Image, Rect, px};
use crate::theme::ACCENT;
use crate::tray::Item;
use crate::{clipboard, disable_transitions, save, tray, wide};

const CLASS_NAME: &str = "ZirkshotPin";
/// The frame around the image, in DIPs.
const BORDER: f32 = 1.0;
/// The frame of a pin without the keyboard focus.
const INACTIVE: u32 = 0x6E6E6E;

/// What a pin can be told to do, by its menu or by a key.
const COPY: usize = 1;
const SAVE: usize = 2;
const CLOSE: usize = 3;
const CLOSE_ALL: usize = 4;

#[derive(Clone, Copy)]
struct Pin {
    window: HWND,
    /// Receives the clipboard and shows notifications.
    owner: HWND,
    /// The size of the window, frame included.
    size: SIZE,
    border: i32,
    /// Whether it has the keyboard focus, as its frame shows.
    active: bool,
    /// Whether its Save dialog is open.
    saving: bool,
}

thread_local! {
    static PINS: RefCell<Vec<Pin>> = const { RefCell::new(Vec::new()) };
}

pub fn register_class() {
    let class = wide(CLASS_NAME);
    // SAFETY: plain window class registration; the strings outlive the call.
    unsafe {
        let definition = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(std::ptr::null()),
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassW(&definition);
    }
}

/// Shows `image` on top of everything with its top-left pixel at `at` (in
/// virtual-desktop pixels), inside a thin frame sized for `scale`, and gives
/// it the keyboard focus so its keys work straight away. `owner` receives the
/// clipboard and shows notifications. False when the window cannot be made.
pub fn open(owner: HWND, image: Image, at: (i32, i32), scale: f32) -> bool {
    let Some(window) = make(owner, &image, at, scale) else {
        return false;
    };
    // SAFETY: our own window; no borrow of PINS is held while these calls send
    // messages to it.
    let focused = unsafe {
        ShowWindow(window, SW_SHOW);
        SetForegroundWindow(window);
        GetForegroundWindow() == window
    };
    // Windows can refuse the focus; the frame must not claim it then.
    set_active(window, focused);
    true
}

/// The window `open` shows, still hidden, with the frame of a focused pin.
fn make(owner: HWND, image: &Image, at: (i32, i32), scale: f32) -> Option<HWND> {
    let border = px(BORDER, scale).max(1);
    let size = SIZE {
        cx: image.width as i32 + 2 * border,
        cy: image.height as i32 + 2 * border,
    };
    let class = wide(CLASS_NAME);
    let title = wide("Zirkshot pin");
    // SAFETY: the class is registered; the strings outlive the call.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            at.0 - border,
            at.1 - border,
            size.cx,
            size.cy,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            GetModuleHandleW(std::ptr::null()),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return None;
    }
    let pin = Pin {
        window,
        owner,
        size,
        border,
        active: true,
        saving: false,
    };
    if !pin.show_picture(image) {
        // SAFETY: our own window, not shown yet.
        unsafe { DestroyWindow(window) };
        return None;
    }
    PINS.with_borrow_mut(|pins| pins.push(pin));
    // No fade-in: the pin replaces the overlay showing the same pixels.
    disable_transitions(window);
    Some(window)
}

/// How many pins are open.
pub fn count() -> usize {
    PINS.with_borrow(|pins| pins.len())
}

pub fn close_all() {
    let windows: Vec<HWND> = PINS.with_borrow(|pins| pins.iter().map(|pin| pin.window).collect());
    for window in windows {
        // SAFETY: our own windows; each removes itself from PINS when destroyed.
        unsafe { DestroyWindow(window) };
    }
}

impl Pin {
    /// A surface the size of the window with only the frame drawn, in the
    /// colour that goes with `active`. The rest of it is black.
    fn frame(&self) -> Option<Surface> {
        let SIZE { cx, cy } = self.size;
        let mut surface = Surface::new(cx, cy)?;
        let whole = Rect::from_points((0, 0), (cx, cy));
        let mut canvas = Canvas::new(surface.pixels_mut(), cx, cy, whole);
        for side in self.sides() {
            canvas.fill_rect(side, if self.active { ACCENT } else { INACTIVE });
        }
        Some(surface)
    }

    fn sides(&self) -> [Rect; 4] {
        let whole = Rect::from_points((0, 0), (self.size.cx, self.size.cy));
        whole.inflate(-self.border).outline(self.border)
    }

    /// Hands the image inside its frame to Windows, which keeps it from then on.
    fn show_picture(&self, image: &Image) -> bool {
        let Some(mut surface) = self.frame() else {
            return false;
        };
        let border = self.border as usize;
        let rows = surface
            .pixels_mut()
            .chunks_exact_mut(self.size.cx as usize)
            .skip(border);
        for (target, row) in rows.zip(image.pixels.chunks_exact(image.width)) {
            target[border..border + image.width].copy_from_slice(row);
        }
        self.update(&surface, None)
    }

    /// Draws the frame again and leaves the picture alone.
    fn show_frame(&self) {
        if let Some(surface) = self.frame() {
            for side in self.sides() {
                self.update(&surface, Some(side));
            }
        }
    }

    /// Replaces the window's pixels, all of them or those in `part`.
    fn update(&self, surface: &Surface, part: Option<Rect>) -> bool {
        let corner = POINT { x: 0, y: 0 };
        let part = part.map(Rect::to_win32);
        let update = UPDATELAYEREDWINDOWINFO {
            cbSize: size_of::<UPDATELAYEREDWINDOWINFO>() as u32,
            psize: &self.size,
            hdcSrc: surface.dc,
            pptSrc: &corner,
            dwFlags: ULW_OPAQUE,
            prcDirty: part.as_ref().map_or(std::ptr::null(), |part| part),
            ..Default::default()
        };
        // SAFETY: our own layered window and a surface of its size; everything
        // `update` points at outlives the call.
        unsafe { UpdateLayeredWindowIndirect(self.window, &update) != 0 }
    }

    /// The picture without its frame, as Windows keeps it for the window.
    fn picture(&self) -> Option<Image> {
        let surface = Surface::new(self.size.cx, self.size.cy)?;
        // Only this flag asks the desktop compositor, which has the pixels of a
        // layered window; without it they come back black.
        // SAFETY: our own window and a surface of its size.
        let printed = unsafe {
            let printed = PrintWindow(self.window, surface.dc, PW_RENDERFULLCONTENT) != 0;
            GdiFlush();
            printed
        };
        let colour = |pixel: u32| pixel & 0xFF_FFFF;
        let pixels = surface.pixels();
        // The corner belongs to the frame, which is never black.
        if !printed || colour(pixels[0]) == 0 {
            return None;
        }
        let border = self.border as usize;
        let stride = self.size.cx as usize;
        let (width, height) = (stride - 2 * border, self.size.cy as usize - 2 * border);
        let mut picture = Vec::with_capacity(width * height);
        for row in pixels.chunks_exact(stride).skip(border).take(height) {
            picture.extend(row[border..border + width].iter().copied().map(colour));
        }
        Some(Image {
            width,
            height,
            pixels: picture,
        })
    }
}

/// The pin shown by `window`, as long as it is open.
fn find(window: HWND) -> Option<Pin> {
    PINS.with_borrow(|pins| pins.iter().find(|pin| pin.window == window).copied())
}

/// Colours the frame for a pin that got or lost the keyboard focus.
fn set_active(window: HWND, active: bool) {
    let changed = PINS.with_borrow_mut(|pins| {
        let pin = pins.iter_mut().find(|pin| pin.window == window)?;
        (std::mem::replace(&mut pin.active, active) != active).then_some(*pin)
    });
    if let Some(pin) = changed {
        pin.show_frame();
    }
}

/// Marks whether the pin's Save dialog is open.
fn set_saving(window: HWND, saving: bool) {
    PINS.with_borrow_mut(|pins| {
        if let Some(pin) = pins.iter_mut().find(|pin| pin.window == window) {
            pin.saving = saving;
        }
    });
}

/// Copies the picture to the clipboard. The pin stays.
fn copy(window: HWND) {
    let Some(pin) = find(window) else {
        return;
    };
    let reason = match pin.picture() {
        Some(image) if clipboard::set_image(pin.owner, &image) => return,
        Some(_) => "The clipboard is in use by another program. Try again in a moment.",
        None => "Windows did not hand its picture back. Try again in a moment.",
    };
    tray::notify(pin.owner, "Zirkshot could not copy the pin", reason);
}

/// Asks where to save the picture and writes the PNG in the background. The
/// pin stays. "Close all pins" closes it even while the dialog is open, which
/// ends that.
fn save(window: HWND) {
    let Some(pin) = find(window) else {
        return;
    };
    // One dialog at a time: this one's answer would wait until a second one
    // has ended, and be lost if the pin is closed before that.
    if PINS.with_borrow(|pins| pins.iter().any(|pin| pin.saving)) {
        if !pin.saving {
            tray::notify(
                pin.owner,
                "Another pin is being saved",
                "Finish that first, then save this one.",
            );
        }
        return;
    }
    set_saving(window, true);
    let path = save::ask_path(window, || find(window).is_some());
    let Some(pin) = find(window) else {
        return;
    };
    set_saving(window, false);
    // The dialog did this, unless its process ended unexpectedly.
    // SAFETY: our own window, still open.
    unsafe { EnableWindow(window, 1) };
    let Some(path) = path else {
        return;
    };
    // Read only now, so that it takes no memory while the dialog is open.
    match pin.picture() {
        Some(image) => save::save_in_background(pin.owner, path, image),
        None => tray::notify(
            pin.owner,
            "Zirkshot could not save the pin",
            "Windows did not hand its picture back. Try again in a moment.",
        ),
    }
}

fn run(window: HWND, command: usize) {
    match command {
        COPY => copy(window),
        SAVE => save(window),
        // An Esc meant for the dialog, which takes a moment to open and to end.
        CLOSE if find(window).is_some_and(|pin| pin.saving) => {}
        CLOSE => {
            // SAFETY: a window of this thread; when it was closed meanwhile
            // the call fails and does nothing.
            unsafe { DestroyWindow(window) };
        }
        CLOSE_ALL => close_all(),
        _ => {}
    }
}

/// What a key press does. Holding a key counts once: Esc would otherwise close
/// the pins one after another.
fn command_for_key(key: u16, ctrl: bool, repeat: bool) -> Option<usize> {
    const C: u16 = b'C' as u16;
    const S: u16 = b'S' as u16;
    match key {
        _ if repeat => None,
        VK_ESCAPE => Some(CLOSE),
        C if ctrl => Some(COPY),
        S if ctrl => Some(SAVE),
        _ => None,
    }
}

/// The menu of a pin while `open` pins are open.
fn menu_items(open: usize) -> Vec<Item<'static>> {
    let mut items = vec![
        Item::Command(COPY, "Copy\tCtrl+C", 0),
        Item::Command(SAVE, "Save as PNG...\tCtrl+S", 0),
        Item::Separator,
        Item::Command(CLOSE, "Close\tEsc", 0),
    ];
    if open > 1 {
        items.push(Item::Command(CLOSE_ALL, "Close all pins", 0));
    }
    items
}

/// Where on the screen the menu was asked for; `None` when that was done with
/// the keyboard.
fn menu_position(lparam: LPARAM) -> Option<(i32, i32)> {
    let at = (lparam as i16 as i32, (lparam >> 16) as i16 as i32);
    (at != (-1, -1)).then_some(at)
}

fn show_menu(window: HWND, lparam: LPARAM) {
    let at = menu_position(lparam).unwrap_or_else(|| {
        let mut rect = RECT::default();
        // SAFETY: our own window; fills in `rect`.
        unsafe { GetWindowRect(window, &mut rect) };
        (rect.left, rect.top)
    });
    if let Some(command) = tray::popup(window, &menu_items(count()), Some(at)) {
        run(window, command);
    }
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The whole pin is a caption: dragging anywhere moves it.
        WM_NCHITTEST => return HTCAPTION as LRESULT,
        WM_SETCURSOR => {
            // SAFETY: loading a shared system cursor; it is never freed.
            unsafe { SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_SIZEALL)) };
            return 1;
        }
        // Double-clicking a caption would maximise the window.
        WM_NCLBUTTONDBLCLK => return 0,
        // The right mouse button, or the menu key and Shift+F10. DefWindowProc
        // does not make a WM_CONTEXTMENU of the first, as the whole pin is a
        // caption. Both carry the place in screen coordinates.
        WM_NCRBUTTONUP | WM_CONTEXTMENU => {
            show_menu(window, lparam);
            return 0;
        }
        // DefWindowProc below then sets the keyboard focus.
        WM_ACTIVATE => set_active(window, wparam & 0xFFFF != 0),
        // Keep the capture pixel for pixel on a monitor with another scale.
        WM_DPICHANGED => return 0,
        WM_KEYDOWN => {
            // SAFETY: reads this thread's keyboard state.
            let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) < 0 };
            let repeat = (lparam >> 30) & 1 != 0;
            if let Some(command) = command_for_key(wparam as u16, ctrl, repeat) {
                run(window, command);
                return 0;
            }
        }
        WM_NCDESTROY => {
            PINS.with_borrow_mut(|pins| pins.retain(|pin| pin.window != window));
        }
        _ => {}
    }
    // SAFETY: forwarding unhandled messages unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The private memory of this process, in MB.
    fn private_mb() -> f64 {
        use windows_sys::Win32::System::ProcessStatus::*;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        // SAFETY: plain data, filled in by the call; its size is passed along.
        let counters = unsafe {
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size);
            counters
        };
        counters.PagefileUsage as f64 / (1024.0 * 1024.0)
    }

    /// A picture in which every pixel differs from its neighbours.
    fn picture(width: usize, height: usize) -> Image {
        let pixels = (0..(width * height) as u32)
            .map(|at| at.wrapping_mul(2_654_435_761) >> 8)
            .collect();
        Image {
            width,
            height,
            pixels,
        }
    }

    /// A pin left of every monitor, shown without taking the focus.
    fn pin_out_of_sight(image: &Image, scale: f32) -> HWND {
        register_class();
        let window = make(std::ptr::null_mut(), image, (-20_000, -20_000), scale).unwrap();
        // SAFETY: our own window, created above.
        unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        window
    }

    /// The colours of the four corners and the middle of the four sides.
    fn frame_colours(window: HWND) -> Vec<u32> {
        let pin = find(window).unwrap();
        let (w, h) = (pin.size.cx, pin.size.cy);
        let surface = Surface::new(w, h).unwrap();
        // SAFETY: our own window and a surface of its size.
        unsafe {
            assert_ne!(PrintWindow(window, surface.dc, PW_RENDERFULLCONTENT), 0);
            GdiFlush();
        }
        let (right, bottom) = (w - 1, h - 1);
        [
            (0, 0),
            (right, 0),
            (0, bottom),
            (right, bottom),
            (w / 2, pin.border - 1),
            (w / 2, h - pin.border),
            (pin.border - 1, h / 2),
            (w - pin.border, h / 2),
        ]
        .map(|(x, y)| surface.pixels()[(y * w + x) as usize] & 0xFF_FFFF)
        .to_vec()
    }

    #[test]
    fn windows_gives_the_picture_back_and_the_focus_changes_only_the_frame() {
        for (width, height, scale) in [(301, 97, 1.0), (640, 480, 2.0), (1, 1, 1.5)] {
            let image = picture(width, height);
            let window = pin_out_of_sight(&image, scale);
            let read_back = || {
                let back = find(window).unwrap().picture().unwrap();
                assert_eq!((back.width, back.height), (width, height));
                assert!(back.pixels == image.pixels, "{width}x{height}");
            };
            assert_eq!(frame_colours(window), [ACCENT; 8]);
            read_back();
            for (state, colour) in [(WA_INACTIVE, INACTIVE), (WA_ACTIVE, ACCENT)] {
                // The part of WM_ACTIVATE that does not take the focus.
                set_active(window, state != WA_INACTIVE);
                assert_eq!(frame_colours(window), [colour; 8]);
                read_back();
            }
            close_all();
            assert_eq!(count(), 0);
        }
    }

    #[test]
    fn holding_escape_closes_one_pin_only() {
        assert_eq!(command_for_key(VK_ESCAPE, false, false), Some(CLOSE));
        assert_eq!(command_for_key(VK_ESCAPE, false, true), None);

        let image = picture(20, 20);
        let (first, second) = (pin_out_of_sight(&image, 1.0), pin_out_of_sight(&image, 1.0));
        // SAFETY: our own windows; the message is handled during the call.
        unsafe {
            SendMessageW(first, WM_KEYDOWN, VK_ESCAPE as usize, 1);
            SendMessageW(second, WM_KEYDOWN, VK_ESCAPE as usize, 1 | 1 << 30);
        }
        assert!(find(first).is_none());
        assert!(find(second).is_some());
        close_all();
    }

    #[test]
    fn copying_and_saving_need_ctrl_and_a_new_key_press() {
        for (letter, command) in [(b'C', COPY), (b'S', SAVE)] {
            let key = u16::from(letter);
            assert_eq!(command_for_key(key, true, false), Some(command));
            assert_eq!(command_for_key(key, false, false), None);
            assert_eq!(command_for_key(key, true, true), None);
        }
    }

    #[test]
    fn close_all_is_offered_for_several_pins() {
        assert_eq!(menu_items(1).len(), 4);
        let items = menu_items(2);
        assert!(matches!(items[4], Item::Command(CLOSE_ALL, _, 0)));
    }

    #[test]
    fn menu_position_knows_the_keyboard_and_monitors_left_of_the_first() {
        assert_eq!(menu_position(-1), None);
        assert_eq!(menu_position(0xFFFF_FFFF), None);
        assert_eq!(menu_position(0x0010_FFF0), Some((-16, 16)));
    }

    #[test]
    fn while_a_pin_is_saved_it_stays_and_no_second_dialog_opens() {
        let first = pin_out_of_sight(&picture(4, 4), 1.0);
        let second = pin_out_of_sight(&picture(4, 4), 1.0);
        set_saving(first, true);
        run(first, CLOSE);
        run(second, SAVE);
        assert_eq!(count(), 2);
        assert!(!find(second).unwrap().saving);
        run(second, CLOSE);
        assert_eq!(count(), 1);
        run(first, CLOSE_ALL);
        assert_eq!(count(), 0);
    }

    #[test]
    #[ignore = "a measurement"]
    fn memory_and_time_per_pin() {
        let start = private_mb();
        for open in 1..=3 {
            let window = pin_out_of_sight(&picture(2560, 1440), 1.0);
            println!("{open} pins: {:.2} MB", private_mb() - start);
            for (what, run) in [
                ("frame", &(|| set_active(window, false)) as &dyn Fn()),
                ("read back", &|| drop(find(window).unwrap().picture())),
            ] {
                let started = std::time::Instant::now();
                run();
                println!("  {what}: {:.1} ms", started.elapsed().as_secs_f64() * 1e3);
            }
        }
        println!("after using them: {:.2} MB", private_mb() - start);
        close_all();
    }
}
