//! Values under `HKEY_CURRENT_USER`, the only hive Zirkshot touches.

use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_DWORD, RegDeleteKeyValueW, RegDeleteTreeW, RegGetValueW,
    RegSetKeyValueW,
};

use crate::wide;

/// What Zirkshot remembers for itself; deleted when it is uninstalled.
pub const APP_KEY: &str = r"Software\Zirkshot";

/// Reads a value whose type is one of `kinds` into `data`; with an empty
/// `data` it only checks that the value exists. Returns the value's size in
/// bytes, or `None` when it is missing, of another type or larger than `data`.
pub fn read(key: &str, name: &str, kinds: u32, data: &mut [u8]) -> Option<usize> {
    // A buffer of zero bytes would fail with ERROR_MORE_DATA; a null one asks
    // for the size only.
    let buffer = if data.is_empty() {
        std::ptr::null_mut()
    } else {
        data.as_mut_ptr().cast()
    };
    let mut size = data.len() as u32;
    // SAFETY: `buffer` is null or holds `size` bytes.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            kinds,
            std::ptr::null_mut(),
            buffer,
            &mut size,
        )
    };
    (status == 0).then_some(size as usize)
}

/// Reads a DWORD value.
pub fn read_u32(key: &str, name: &str) -> Option<u32> {
    let mut data = [0u8; 4];
    read(key, name, RRF_RT_REG_DWORD, &mut data)?;
    Some(u32::from_le_bytes(data))
}

/// Writes a value of type `kind`, creating the key if it is missing.
pub fn write(key: &str, name: &str, kind: u32, data: &[u8]) -> Result<(), String> {
    // SAFETY: `data` is valid for its length.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(key).as_ptr(),
            wide(name).as_ptr(),
            kind,
            data.as_ptr().cast(),
            data.len() as u32,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(format!(r"Cannot write HKCU\{key}\{name} (error {status})"))
    }
}

pub fn write_string(key: &str, name: &str, value: &str) -> Result<(), String> {
    let bytes: Vec<u8> = wide(value)
        .iter()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    write(key, name, REG_SZ, &bytes)
}

/// Deletes a value; a missing one is not an error worth reporting.
pub fn delete(key: &str, name: &str) {
    // SAFETY: plain strings.
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(key).as_ptr(), wide(name).as_ptr()) };
}

/// Deletes `key` with all its values and subkeys.
pub fn delete_key(key: &str) {
    // SAFETY: plain strings.
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, wide(key).as_ptr()) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Registry::{
        REG_BINARY, REG_DWORD, RRF_RT_ANY, RRF_RT_REG_BINARY,
    };

    /// Deletes the scratch key even when an assertion fails.
    struct ScratchKey(String);

    impl Drop for ScratchKey {
        fn drop(&mut self) {
            delete_key(&self.0);
        }
    }

    #[test]
    fn values_round_trip_under_a_scratch_key() {
        let scratch = ScratchKey(format!(r"Software\Zirkshot-test-{}", std::process::id()));
        let key = scratch.0.as_str();
        let text = "a value longer than any small buffer";
        write_string(key, "text", text).unwrap();
        write(
            key,
            "flags",
            REG_BINARY,
            &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        )
        .unwrap();

        // An empty buffer only checks that the value exists, however long it
        // is; a buffer too small for it reads nothing.
        assert!(read(key, "text", RRF_RT_ANY, &mut []).is_some());
        assert_eq!(read(key, "text", RRF_RT_ANY, &mut [0; 16]), None);
        let mut flags = [0u8; 16];
        assert_eq!(read(key, "flags", RRF_RT_REG_BINARY, &mut flags), Some(12));
        assert_eq!(flags[0], 3);
        assert_eq!(read(key, "text", RRF_RT_REG_BINARY, &mut flags), None);

        write(key, "number", REG_DWORD, &7u32.to_le_bytes()).unwrap();
        assert_eq!(read_u32(key, "number"), Some(7));
        assert_eq!(read_u32(key, "text"), None);

        delete(key, "flags");
        assert_eq!(read(key, "flags", RRF_RT_ANY, &mut []), None);
        delete_key(key);
        assert_eq!(read(key, "text", RRF_RT_ANY, &mut []), None);
    }
}
