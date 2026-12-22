//! Embeds resources in the executable: the app icon, which Explorer and Task
//! Manager show and the tray loads; the version information, which gives the
//! name shown in Task Manager and its Startup apps; and the manifest. They are
//! turned into a compiled resource file (.res) here and given to the MSVC
//! linker, which takes .res files as input, so no resource compiler is needed.

use std::path::PathBuf;
use std::{env, fs};

const ICON: &str = "assets/icon/zirkshot.ico";
const MANIFEST: &str = "assets/zirkshot.manifest";
/// Resource types, and the ID the app loads its icon by (see `tray.rs`).
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const ICON_ID: u16 = 1;
/// The IDs Windows looks for in an executable.
const VERSION_ID: u16 = 1;
const MANIFEST_ID: u16 = 1;
// Memory flags resource compilers give icons and icon groups.
const ICON_FLAGS: u16 = 0x1010;
const GROUP_FLAGS: u16 = 0x1030;
/// And the other resources.
const PLAIN_FLAGS: u16 = 0x0030;

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    println!("cargo:rerun-if-changed={MANIFEST}");
    println!("cargo:rerun-if-env-changed=ZIRKSHOT_BUILD");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=icon, version and manifest need the MSVC toolchain");
        return;
    }
    let read = |path| fs::read(path).unwrap_or_else(|error| panic!("cannot read {path}: {error}"));
    // A .res file starts with an empty resource.
    let mut resources = Vec::new();
    push(&mut resources, 0, 0, 0, &[]);
    push_icon(&mut resources, &read(ICON));
    let version = version_info();
    push(
        &mut resources,
        RT_VERSION,
        VERSION_ID,
        PLAIN_FLAGS,
        &version,
    );
    let manifest = read(MANIFEST);
    push(
        &mut resources,
        RT_MANIFEST,
        MANIFEST_ID,
        PLAIN_FLAGS,
        &manifest,
    );
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let path = out.join("zirkshot.res");
    fs::write(&path, resources).expect("cannot write the resource file");
    println!("cargo:rustc-link-arg-bins={}", path.display());
    // Load DLLs only from System32 (LOAD_LIBRARY_SEARCH_SYSTEM32). By default
    // the exe's own folder comes first, and Zirkshot is first started from
    // Downloads, where any website may have put a dwmapi.dll.
    println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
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

/// `text` in UTF-16 with a terminating zero.
fn utf16(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().chain(Some(0));
    units.flat_map(u16::to_le_bytes).collect()
}

/// One node of the version resource: its size, the length of its value (in
/// UTF-16 units for text, in bytes otherwise), whether that is text, its name,
/// the value and the child nodes, each part starting at a multiple of four.
fn version_node(name: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let length = if text { value.len() / 2 } else { value.len() };
    let mut node = vec![0, 0]; // the size, filled in below
    node.extend((length as u16).to_le_bytes());
    node.extend(u16::from(text).to_le_bytes());
    node.extend(utf16(name));
    for part in [value]
        .into_iter()
        .chain(children.iter().map(Vec::as_slice))
    {
        if !part.is_empty() {
            node.resize(node.len().next_multiple_of(4), 0);
            node.extend(part);
        }
    }
    let size = node.len() as u16;
    node[..2].copy_from_slice(&size.to_le_bytes());
    node
}

/// The version resource: the version from Cargo.toml plus the build number the
/// release workflow sets, once as numbers and once as text (US English,
/// Unicode).
fn version_info() -> Vec<u8> {
    let number = |name: &str| -> u16 {
        env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0)
    };
    let [major, minor, patch, build] = [
        "CARGO_PKG_VERSION_MAJOR",
        "CARGO_PKG_VERSION_MINOR",
        "CARGO_PKG_VERSION_PATCH",
        "ZIRKSHOT_BUILD",
    ]
    .map(number);
    // VS_FIXEDFILEINFO. The version is there twice, for the file and the
    // product, each as two 32-bit numbers with the major part first.
    let version = [
        u32::from(major) << 16 | u32::from(minor),
        u32::from(patch) << 16 | u32::from(build),
    ];
    let fixed: Vec<u8> = [0xFEEF_04BD, 0x0001_0000] // signature, structure version
        .into_iter()
        .chain(version)
        .chain(version)
        .chain([0x3F, 0]) // which flags are valid, flags
        .chain([0x0004_0004, 1, 0]) // Windows NT, an application
        .chain([0, 0]) // date
        .flat_map(u32::to_le_bytes)
        .collect();
    let version = format!("{major}.{minor}.{patch}.{build}");
    let strings = [
        ("CompanyName", "Zirkumflex"),
        ("FileDescription", "Zirkshot"),
        ("FileVersion", &version),
        ("InternalName", "zirkshot"),
        ("OriginalFilename", "zirkshot.exe"),
        ("ProductName", "Zirkshot"),
        ("ProductVersion", &version),
    ]
    .map(|(name, value)| version_node(name, true, &utf16(value), &[]));
    let table = version_node("040904B0", true, &[], &strings);
    let translation = [0x0409u16, 0x04B0].map(u16::to_le_bytes).concat();
    let translation = version_node("Translation", false, &translation, &[]);
    version_node(
        "VS_VERSION_INFO",
        false,
        &fixed,
        &[
            version_node("StringFileInfo", true, &[], &[table]),
            version_node("VarFileInfo", true, &[], &[translation]),
        ],
    )
}

/// Appends the images of an .ico file as RT_ICON resources plus the
/// RT_GROUP_ICON directory that lists them.
fn push_icon(out: &mut Vec<u8>, icon: &[u8]) {
    assert!(
        icon.len() >= 6 && u16_at(icon, 0) == 0 && u16_at(icon, 2) == 1,
        "{ICON} is not an icon file"
    );
    let count = u16_at(icon, 4);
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
        push(out, RT_ICON, id, ICON_FLAGS, &icon[offset..offset + size]);
        // The group entry is the file's entry with the image ID in place of
        // its offset.
        group.extend(&entry[..12]);
        group.extend(id.to_le_bytes());
    }
    push(out, RT_GROUP_ICON, ICON_ID, GROUP_FLAGS, &group);
}
