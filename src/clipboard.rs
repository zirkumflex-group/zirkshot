//! Puts a `CF_DIB` image on the clipboard.

use windows_sys::Win32::Foundation::{GlobalFree, HWND};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

const CF_DIB: u32 = 8;

/// Returns false when the clipboard could not be opened or filled.
pub fn set_dib(owner: HWND, dib: &[u8]) -> bool {
    // Another program may hold the clipboard for a moment; try a few times.
    let opened = (0..10).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        // SAFETY: `owner` is our own message window.
        unsafe { OpenClipboard(owner) != 0 }
    });
    if !opened {
        return false;
    }
    // SAFETY: the clipboard is open; the allocation is `dib.len()` bytes and is
    // handed to the system on success, freed by us on failure.
    unsafe {
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, dib.len());
        let mut stored = false;
        if !memory.is_null() {
            let target = GlobalLock(memory) as *mut u8;
            if !target.is_null() {
                std::ptr::copy_nonoverlapping(dib.as_ptr(), target, dib.len());
                GlobalUnlock(memory);
                stored = !SetClipboardData(CF_DIB, memory).is_null();
            }
            if !stored {
                GlobalFree(memory);
            }
        }
        CloseClipboard();
        stored
    }
}
