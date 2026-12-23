//! Saving a capture as a PNG file chosen in the standard Save dialog.
//!
//! The dialog runs in a process of its own, `zirkshot.exe --save-dialog
//! <owner window>`, which writes the chosen path to its standard output. The
//! dialog loads the shell and other programs' extensions to it, which stay in
//! the process that showed it: about 11 MB the tray process would keep all day.

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::thread::JoinHandle;

use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME, WAIT_OBJECT_0};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, INFINITE, TerminateProcess};
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE,
    PeekMessageW, PostQuitMessage, QS_ALLINPUT, TranslateMessage, WM_QUIT,
};

use crate::geometry::Image;
use crate::{exe, known_folder, tray, wide};

/// Starts the process that shows the dialog, followed by the owner window. An
/// update can put a newer exe in place while this one runs, so what the
/// argument means and how the path comes back must stay the same.
pub const DIALOG_ARGUMENT: &str = "--save-dialog";

/// The saves still being written.
static SAVES: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

/// Room for paths longer than `MAX_PATH`.
const PATH_CAPACITY: usize = 32 * 1024;

/// `Zirkshot 2026-11-30 224539.png`, in the style Windows names its own
/// screenshots.
pub fn file_name(time: &SYSTEMTIME) -> String {
    let (year, month, day) = (time.wYear, time.wMonth, time.wDay);
    let (hour, minute, second) = (time.wHour, time.wMinute, time.wSecond);
    format!("Zirkshot {year:04}-{month:02}-{day:02} {hour:02}{minute:02}{second:02}.png")
}

fn now() -> SYSTEMTIME {
    let mut time = SYSTEMTIME::default();
    // SAFETY: fills in `time`.
    unsafe { GetLocalTime(&mut time) };
    time
}

/// The user's Pictures folder as a zero-terminated wide string.
fn pictures_folder() -> Option<Vec<u16>> {
    let folder = known_folder(&FOLDERID_Pictures, KF_FLAG_DEFAULT)?;
    Some(folder.as_os_str().encode_wide().chain(Some(0)).collect())
}

/// Asks where to save, with a dialog modal to `owner`, and keeps handling this
/// thread's messages meanwhile. `None` when the user cancels, or as soon as
/// `wanted` returns false.
pub fn ask_path(owner: HWND, wanted: impl Fn() -> bool) -> Option<PathBuf> {
    let helper = Command::new(exe())
        .args([DIALOG_ARGUMENT, &(owner as usize).to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut helper) = helper else {
        return show_dialog(owner);
    };
    if !wait_for(&helper, wanted) {
        let _ = helper.kill();
        let _ = helper.wait();
        return None;
    }
    let output = helper.wait_with_output().ok()?;
    if !output.status.success() {
        return None;
    }
    decode_path(&output.stdout)
}

/// Handles messages until `process` has ended. False when it should not be
/// waited for any longer: `wanted` returned false or this process is quitting.
fn wait_for(process: &Child, wanted: impl Fn() -> bool) -> bool {
    let handle = process.as_raw_handle();
    loop {
        // SAFETY: waits for one handle, which `process` keeps open, or for a
        // message; then the standard message loop, until the queue is empty.
        unsafe {
            let woken =
                MsgWaitForMultipleObjectsEx(1, &handle, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if woken != WAIT_OBJECT_0 + 1 {
                return true;
            }
            let mut message: MSG = std::mem::zeroed();
            while wanted() && PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0
            {
                if message.message == WM_QUIT {
                    // Meant for the main loop.
                    PostQuitMessage(message.wParam as i32);
                    return false;
                }
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if !wanted() {
            return false;
        }
    }
}

/// `--save-dialog`: shows the dialog and writes the chosen path to standard
/// output, or nothing when the user cancels.
pub fn run_dialog(owner: HWND) {
    if let Some(path) = show_dialog(owner) {
        let mut out = std::io::stdout();
        let _ = out.write_all(&encode_path(&path));
        let _ = out.flush();
    }
    // Ends here rather than by returning from `main`: that would first let
    // every shell extension the dialog loaded clean up, and the overlay waits
    // until this process is gone.
    // SAFETY: the pseudo handle of this process; nothing is left to clean up.
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

/// A path as UTF-16 bytes, which can hold every path Windows allows.
fn encode_path(path: &Path) -> Vec<u8> {
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The path `encode_path` made these bytes of; `None` for no bytes.
fn decode_path(bytes: &[u8]) -> Option<PathBuf> {
    let units: Vec<u16> = bytes
        .as_chunks()
        .0
        .iter()
        .map(|&unit| u16::from_le_bytes(unit))
        .collect();
    (!units.is_empty()).then(|| PathBuf::from(OsString::from_wide(&units)))
}

/// Shows the Save dialog, modal to `owner`, starting in Pictures (Windows
/// then remembers the last folder used). `None` when the user cancels.
fn show_dialog(owner: HWND) -> Option<PathBuf> {
    let mut buffer = vec![0u16; PATH_CAPACITY];
    let name: Vec<u16> = file_name(&now()).encode_utf16().collect();
    buffer[..name.len()].copy_from_slice(&name);
    let filter: Vec<u16> = "PNG image (*.png)\0*.png\0\0".encode_utf16().collect();
    let extension = wide("png");
    let folder = pictures_folder();
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        lpstrFile: buffer.as_mut_ptr(),
        nMaxFile: buffer.len() as u32,
        lpstrInitialDir: folder.as_ref().map_or(std::ptr::null(), |f| f.as_ptr()),
        lpstrDefExt: extension.as_ptr(),
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    // SAFETY: every pointer in `dialog` refers to a buffer that outlives the call.
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        return None;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    Some(PathBuf::from(OsString::from_wide(&buffer[..len])))
}

/// `image` as an 8-bit RGB PNG. Filtering the rows makes photos and gradients
/// smaller but text and flat windows about a quarter larger, so it is encoded
/// both ways, side by side, and the smaller result is used. For most captures
/// `Up` gives smaller files than choosing a filter for each row.
pub fn encode_png(image: &Image) -> Result<Vec<u8>, png::EncodingError> {
    let rgb = image.to_rgb();
    let encode = |filter| -> Result<Vec<u8>, png::EncodingError> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, image.width as u32, image.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_filter(filter);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgb)?;
        writer.finish()?;
        Ok(out)
    };
    let (filtered, plain) = std::thread::scope(|scope| {
        let plain = scope.spawn(|| encode(png::Filter::NoFilter));
        let filtered = encode(png::Filter::Up);
        (filtered, plain.join().expect("encoding does not panic"))
    });
    let (filtered, plain) = (filtered?, plain?);
    Ok(if plain.len() < filtered.len() {
        plain
    } else {
        filtered
    })
}

/// Writes `png` to `path`, over the file there if there is one. A disk that is
/// too full shows before anything of the old file is overwritten. After an
/// error a new file is removed again, an old one is never.
fn write_file(path: &Path, png: &[u8]) -> io::Result<()> {
    let existed = path.try_exists().unwrap_or(true);
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let old_length = file.metadata()?.len();
    let length = png.len() as u64;
    let mut write = || {
        if length > old_length {
            file.set_len(length)?;
        }
        file.write_all(png)?;
        file.set_len(length)
    };
    let result = write();
    if result.is_err() {
        if !existed {
            drop(file);
            let _ = std::fs::remove_file(path);
        } else if length > old_length {
            let _ = file.set_len(old_length);
        }
    }
    result
}

/// Writes the PNG file. When that fails it is written as `name` into the first
/// of `folders` that takes it, so the capture is not lost. The error says what
/// went wrong first, since a notification cuts off long texts, and then where
/// the picture is.
fn write_png(
    path: &Path,
    image: &Image,
    name: &str,
    folders: impl FnOnce() -> Vec<PathBuf>,
) -> Result<(), String> {
    let png = encode_png(image).map_err(|error| error.to_string())?;
    let Err(error) = write_file(path, &png) else {
        return Ok(());
    };
    let instead = folders()
        .into_iter()
        .map(|folder| folder.join(name))
        // Nobody was asked about replacing a file there.
        .find(|other| !other.exists() && write_file(other, &png).is_ok());
    Err(match instead {
        Some(other) => format!("{error}. Saved as {} instead.", other.display()),
        None => format!("{error}: {}", path.display()),
    })
}

/// Encodes and writes on a worker thread so the overlay can close at once.
/// When the file cannot be written the picture goes to the Pictures folder, or
/// the temporary one, and a tray notification through `owner` says so. Call
/// `finish` before the process exits.
pub fn save_in_background(owner: HWND, path: PathBuf, image: Image) {
    let owner = owner as usize;
    let save = std::thread::spawn(move || {
        // Asked for only when needed: it can load more of the shell, which
        // would stay in this process.
        let folders = || {
            let pictures = known_folder(&FOLDERID_Pictures, KF_FLAG_DEFAULT);
            pictures.into_iter().chain([std::env::temp_dir()]).collect()
        };
        if let Err(error) = write_png(&path, &image, &file_name(&now()), folders) {
            tray::notify(
                owner as HWND,
                "Zirkshot could not save the screenshot",
                &error,
            );
        }
    });
    let mut saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
    saves.retain(|save| !save.is_finished());
    saves.push(save);
}

/// Whether a save is still being written.
pub fn in_progress() -> bool {
    let saves = SAVES.lock().unwrap_or_else(PoisonError::into_inner);
    saves.iter().any(|save| !save.is_finished())
}

/// Waits for the saves still being written: when the process exits it takes
/// their threads with it, which would leave a missing or cut-off file.
pub fn finish() {
    let saves = std::mem::take(&mut *SAVES.lock().unwrap_or_else(PoisonError::into_inner));
    for save in saves {
        let _ = save.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_name_is_sortable_and_has_no_colons() {
        let time = SYSTEMTIME {
            wYear: 2026,
            wMonth: 11,
            wDayOfWeek: 1,
            wDay: 30,
            wHour: 22,
            wMinute: 5,
            wSecond: 9,
            wMilliseconds: 0,
        };
        assert_eq!(file_name(&time), "Zirkshot 2026-11-30 220509.png");
    }

    #[test]
    fn paths_survive_the_way_back_from_the_dialog_process() {
        // An umlaut, an emoji and half a surrogate pair, which NTFS allows.
        let mut name: Vec<u16> = r"C:\Bilder\Übersicht 😀 ".encode_utf16().collect();
        name.push(0xD800);
        let path = PathBuf::from(OsString::from_wide(&name));
        assert_eq!(decode_path(&encode_path(&path)), Some(path));
        assert_eq!(decode_path(&[]), None);
    }

    /// The RGB bytes of a PNG, checked to be `width` by `height`.
    fn decode(png: Vec<u8>, width: u32, height: u32) -> Vec<u8> {
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (width, height));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        decoded.truncate(info.buffer_size());
        decoded
    }

    #[test]
    fn png_round_trip_keeps_every_pixel() {
        let image = Image {
            width: 3,
            height: 2,
            pixels: vec![0x112233, 0x445566, 0x778899, 0xAABBCC, 0xDDEEFF, 0x000000],
        };
        let decoded = decode(encode_png(&image).unwrap(), 3, 2);
        assert_eq!(decoded, image.to_rgb());
        // Top-left pixel, red first.
        assert_eq!(&decoded[..3], &[0x11, 0x22, 0x33]);
        // First pixel of the second row.
        assert_eq!(&decoded[9..12], &[0xAA, 0xBB, 0xCC]);
    }

    #[test]
    fn gradients_and_flat_patterns_both_survive_encoding() {
        // One is smaller with filtered rows, the other without.
        let gradient = |x: usize, y: usize| ((x * 2 + y) as u32 & 0xFF) * 0x01_0101;
        let pattern = |x: usize, y: usize| [0x202020, 0xF3F3F3, 0x0067C0][(x * 7 + y * y) % 3];
        for pixel in [&gradient as &dyn Fn(usize, usize) -> u32, &pattern] {
            let (width, height) = (97, 61);
            let pixels = (0..width * height)
                .map(|at| pixel(at % width, at / width))
                .collect();
            let image = Image {
                width,
                height,
                pixels,
            };
            let decoded = decode(encode_png(&image).unwrap(), width as u32, height as u32);
            assert_eq!(decoded, image.to_rgb());
        }
    }

    #[test]
    fn finish_waits_until_the_file_is_complete() {
        let path = std::env::temp_dir().join(format!("zirkshot-save-{}.png", std::process::id()));
        let image = Image {
            width: 300,
            height: 200,
            pixels: (0..300 * 200u32)
                .map(|i| i.wrapping_mul(2_654_435_761) >> 8)
                .collect(),
        };
        let rgb = image.to_rgb();
        save_in_background(std::ptr::null_mut(), path.clone(), image);
        finish();
        let png = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(decode(png, 300, 200), rgb);
    }

    /// A folder of its own in the temporary folder, removed when dropped.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let name = format!("zirkshot-{name}-{}", std::process::id());
            let folder = Folder(std::env::temp_dir().join(name));
            std::fs::create_dir_all(&folder.0).unwrap();
            folder
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn small_image() -> Image {
        Image {
            width: 2,
            height: 1,
            pixels: vec![0x112233, 0x445566],
        }
    }

    #[test]
    fn a_failed_save_keeps_the_file_it_was_meant_to_replace() {
        let folder = Folder::new("keep");
        let path = folder.0.join("old.png");
        std::fs::write(&path, b"old").unwrap();
        // Another program has locked the content: opening works, writing fails.
        let other = std::fs::File::open(&path).unwrap();
        other.lock().unwrap();
        assert!(write_png(&path, &small_image(), "", Vec::new).is_err());
        other.unlock().unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
    }

    #[test]
    fn saving_over_a_longer_file_leaves_nothing_of_it() {
        let folder = Folder::new("over");
        let path = folder.0.join("old.png");
        std::fs::write(&path, vec![7; 10_000]).unwrap();
        write_png(&path, &small_image(), "", Vec::new).unwrap();
        let png = std::fs::read(&path).unwrap();
        assert!(png == encode_png(&small_image()).unwrap());
    }

    #[test]
    fn a_picture_that_cannot_be_saved_goes_to_the_next_folder() {
        let folder = Folder::new("next");
        let gone = folder.0.join("gone");
        let taken = folder.0.join("taken");
        let free = folder.0.join("free");
        for there in [&taken, &free] {
            std::fs::create_dir(there).unwrap();
        }
        std::fs::write(taken.join("shot.png"), b"old").unwrap();
        let folders = [gone.clone(), taken.clone(), free.clone()];
        let path = gone.join("chosen.png");
        let notice = write_png(&path, &small_image(), "shot.png", || folders.to_vec()).unwrap_err();
        let saved = free.join("shot.png");
        assert!(notice.ends_with(&format!(". Saved as {} instead.", saved.display())));
        assert_eq!(
            decode(std::fs::read(&saved).unwrap(), 2, 1),
            small_image().to_rgb()
        );
        assert_eq!(std::fs::read(taken.join("shot.png")).unwrap(), b"old");
        // Nowhere to put it: the notice names the file that was asked for.
        let notice =
            write_png(&path, &small_image(), "shot.png", || folders[..2].to_vec()).unwrap_err();
        assert!(notice.ends_with(&format!(": {}", path.display())));
    }
}
