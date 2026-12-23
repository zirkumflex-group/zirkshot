//! Puts a `CF_DIB` image on the clipboard.

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};

use crate::geometry::Image;

const CF_DIB: u32 = 8;

/// Returns false when the clipboard could not be opened or filled.
pub fn set_image(owner: HWND, image: &Image) -> bool {
    // Made before the clipboard is opened: that keeps other programs out for
    // less time, and what is on it stays there when the memory runs out.
    let Some(memory) = global_dib(image) else {
        return false;
    };
    // Another program may hold the clipboard for a moment; try a few times.
    let opened = (0..10).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // SAFETY: `owner` is our own main window.
        unsafe { OpenClipboard(owner) != 0 }
    });
    // SAFETY: the clipboard is only used while it is open; the memory is
    // handed to the system on success and freed by us on failure.
    unsafe {
        let mut stored = false;
        if opened {
            EmptyClipboard();
            stored = !SetClipboardData(CF_DIB, memory).is_null();
            CloseClipboard();
        }
        if !stored {
            GlobalFree(memory);
        }
        stored
    }
}

/// `image` as a `CF_DIB` payload in global memory, as the clipboard takes it.
fn global_dib(image: &Image) -> Option<HGLOBAL> {
    let len = image.dib_len();
    // SAFETY: the memory is `len` bytes, zeroed, and stays locked while the
    // slice over it is in use.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, len);
        if memory.is_null() {
            return None;
        }
        let target = GlobalLock(memory) as *mut u8;
        if target.is_null() {
            GlobalFree(memory);
            return None;
        }
        image.write_dib(std::slice::from_raw_parts_mut(target, len));
        GlobalUnlock(memory);
        Some(memory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_memory_holds_the_whole_dib() {
        // Three pixels a row, so each row ends in padding.
        let image = Image {
            width: 3,
            height: 2,
            pixels: vec![0x112233, 0x445566, 0x778899, 0xAABBCC, 0xDDEEFF, 0x010203],
        };
        let expected = image.to_dib();
        let memory = global_dib(&image).unwrap();
        // SAFETY: `global_dib` made at least `dib_len` bytes, freed afterwards.
        unsafe {
            let bytes = GlobalLock(memory) as *const u8;
            assert_eq!(
                std::slice::from_raw_parts(bytes, expected.len()),
                &expected[..]
            );
            GlobalUnlock(memory);
            GlobalFree(memory);
        }
    }
}
