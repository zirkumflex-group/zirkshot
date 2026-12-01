//! Embeds the app icon, `assets/icon/zirkshot.ico`, in the executable so
//! Explorer and Task Manager show it and the tray can load it. The icon file
//! is turned into a compiled resource file (.res) here and given to the MSVC
//! linker, which takes .res files as input, so no resource compiler is needed.

use std::path::PathBuf;
use std::{env, fs};

const ICON: &str = "assets/icon/zirkshot.ico";
/// Resource types, and the ID the app loads its icon by (see `tray.rs`).
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const ICON_ID: u16 = 1;
// Memory flags resource compilers give icons and icon groups.
const ICON_FLAGS: u16 = 0x1010;
const GROUP_FLAGS: u16 = 0x1030;

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=the app icon is only embedded with the MSVC toolchain");
        return;
    }
    let icon = fs::read(ICON).unwrap_or_else(|error| panic!("cannot read {ICON}: {error}"));
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let path = out.join("zirkshot.res");
    fs::write(&path, resources(&icon)).expect("cannot write the resource file");
    println!("cargo:rustc-link-arg-bins={}", path.display());
}

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

/// Appends one resource: a header naming it by numeric type and ID, then its
/// data, padded to four bytes.
fn push(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    let header_size: u32 = 32;
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(header_size.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(kind.to_le_bytes());
    out.extend([0xFF, 0xFF]);
    out.extend(id.to_le_bytes());
    out.extend(0u32.to_le_bytes()); // data version
    out.extend(flags.to_le_bytes());
    out.extend(0u16.to_le_bytes()); // language: neutral
    out.extend(0u32.to_le_bytes()); // version
    out.extend(0u32.to_le_bytes()); // characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// The images of an .ico file as RT_ICON resources plus the RT_GROUP_ICON
/// directory that lists them.
fn resources(icon: &[u8]) -> Vec<u8> {
    assert!(
        icon.len() >= 6 && u16_at(icon, 0) == 0 && u16_at(icon, 2) == 1,
        "{ICON} is not an icon file"
    );
    let count = u16_at(icon, 4);
    let mut out = Vec::new();
    // A .res file starts with an empty resource.
    push(&mut out, 0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend(0u16.to_le_bytes());
    group.extend(1u16.to_le_bytes()); // icons, not cursors
    group.extend(count.to_le_bytes());
    for index in 0..count {
        let at = 6 + 16 * index as usize;
        let entry = &icon[at..at + 16];
        let size = u32_at(entry, 8) as usize;
        let offset = u32_at(entry, 12) as usize;
        let id = index + 1;
        push(
            &mut out,
            RT_ICON,
            id,
            ICON_FLAGS,
            &icon[offset..offset + size],
        );
        // The group entry is the file's entry with the image ID in place of
        // its offset.
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    push(&mut out, RT_GROUP_ICON, ICON_ID, GROUP_FLAGS, &group);
    out
}
