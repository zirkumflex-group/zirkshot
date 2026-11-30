//! Saving a capture as a PNG file chosen in the standard Save dialog.

use std::ffi::OsString;
use std::io::{BufWriter, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{HWND, SYSTEMTIME};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::UI::Controls::Dialogs::{
    GetSaveFileNameW, OFN_EXPLORER, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
    OPENFILENAMEW,
};
use windows_sys::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};

use crate::geometry::Image;
use crate::{tray, wide};

/// Room for paths longer than `MAX_PATH`.
const PATH_CAPACITY: usize = 32 * 1024;

/// `Zirkshot 2026-11-30 224539.png`, in the style Windows names its own
/// screenshots.
pub fn file_name(time: &SYSTEMTIME) -> String {
    let (year, month, day) = (time.wYear, time.wMonth, time.wDay);
    let (hour, minute, second) = (time.wHour, time.wMinute, time.wSecond);
    format!("Zirkshot {year:04}-{month:02}-{day:02} {hour:02}{minute:02}{second:02}.png")
}

/// The user's Pictures folder as a zero-terminated wide string.
fn pictures_folder() -> Option<Vec<u16>> {
    let mut path: *mut u16 = std::ptr::null_mut();
    // SAFETY: the shell allocates `path`, which must be freed whether or not
    // the call succeeded; it is read only up to its terminating zero.
    unsafe {
        let status = SHGetKnownFolderPath(
            &FOLDERID_Pictures,
            KF_FLAG_DEFAULT as u32,
            std::ptr::null_mut(),
            &mut path,
        );
        let folder = (status >= 0 && !path.is_null()).then(|| {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            let mut folder = std::slice::from_raw_parts(path, len).to_vec();
            folder.push(0);
            folder
        });
        CoTaskMemFree(path as *const _);
        folder
    }
}

/// Shows the Save dialog, modal to `owner`, starting in Pictures (Windows
/// then remembers the last folder used). `None` when the user cancels.
pub fn ask_path(owner: HWND) -> Option<PathBuf> {
    // SAFETY: SYSTEMTIME is plain data; GetLocalTime fills it in.
    let time = unsafe {
        let mut time: SYSTEMTIME = std::mem::zeroed();
        GetLocalTime(&mut time);
        time
    };
    let mut buffer = vec![0u16; PATH_CAPACITY];
    let name: Vec<u16> = file_name(&time).encode_utf16().collect();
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

/// Writes `image` as an 8-bit RGB PNG.
pub fn encode_png(out: impl Write, image: &Image) -> Result<(), png::EncodingError> {
    let mut encoder = png::Encoder::new(out, image.width as u32, image.height as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&image.to_rgb())?;
    writer.finish()
}

/// Writes the PNG file; a partly written file is removed again.
fn write_png(path: &Path, image: &Image) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|error| error.to_string())?;
    let mut out = BufWriter::new(file);
    let result = encode_png(&mut out, image)
        .map_err(|error| error.to_string())
        .and_then(|()| out.flush().map_err(|error| error.to_string()));
    if result.is_err() {
        drop(out);
        let _ = std::fs::remove_file(path);
    }
    result
}

/// Encodes and writes on a worker thread so the overlay can close at once.
/// A failure is reported as a tray notification through `owner`.
pub fn save_in_background(owner: HWND, path: PathBuf, image: Image) {
    let owner = owner as usize;
    std::thread::spawn(move || {
        if let Err(error) = write_png(&path, &image) {
            tray::notify(
                owner as HWND,
                "Zirkshot could not save the screenshot",
                &format!("{}: {error}", path.display()),
            );
        }
    });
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
    fn png_round_trip_keeps_every_pixel() {
        let image = Image {
            width: 3,
            height: 2,
            pixels: vec![0x112233, 0x445566, 0x778899, 0xAABBCC, 0xDDEEFF, 0x000000],
        };
        let mut bytes = Vec::new();
        encode_png(&mut bytes, &image).unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut decoded = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut decoded).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(info.color_type, png::ColorType::Rgb);
        assert_eq!(&decoded[..info.buffer_size()], &image.to_rgb()[..]);
        // Top-left pixel, red first.
        assert_eq!(&decoded[..3], &[0x11, 0x22, 0x33]);
        // First pixel of the second row.
        assert_eq!(&decoded[9..12], &[0xAA, 0xBB, 0xCC]);
    }
}
