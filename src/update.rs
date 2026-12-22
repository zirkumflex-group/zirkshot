//! Updates from GitHub Releases. Every push to `main` publishes a release
//! tagged `v{version}-build.{N}` with `zirkshot.exe` and `SHA256SUMS.txt`
//! (see `.github/workflows/release.yml`). The tray process starts
//! `zirkshot.exe --update-check` now and then; that short-lived process asks
//! GitHub which release is latest, downloads a newer exe, checks it against
//! the release's checksums and swaps it in beside the running one. The tray
//! process restarts into it once no capture or pin is open.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};

use crate::http;

const HOST: &str = "github.com";
const REPO: &str = "/zirkumflex-group/zirkshot";
const ASSET: &str = "zirkshot.exe";
const CHECKSUMS: &str = "SHA256SUMS.txt";

/// The build number the release workflow compiles in. Builds without one
/// (local `cargo` builds) never install or update themselves.
const BUILD: Option<&str> = option_env!("ZIRKSHOT_BUILD");

/// `(major, minor, patch)` and the build number.
type Version = ((u64, u64, u64), u64);

pub fn is_release() -> bool {
    BUILD.is_some()
}

/// The running version for people, e.g. "0.1.0 (build 12)".
pub fn version_label() -> String {
    match BUILD {
        Some(build) => format!("{} (build {build})", env!("CARGO_PKG_VERSION")),
        None => format!("{} (development build)", env!("CARGO_PKG_VERSION")),
    }
}

fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.split('.').map(|part| part.parse().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

fn current() -> Option<Version> {
    Some((
        parse_version(env!("CARGO_PKG_VERSION"))?,
        BUILD?.parse().ok()?,
    ))
}

/// Reads a release tag such as `v0.1.0-build.12`.
fn parse_tag(tag: &str) -> Option<Version> {
    let (version, build) = tag.strip_prefix('v')?.split_once("-build.")?;
    Some((parse_version(version)?, build.parse().ok()?))
}

/// The checksum `sums` lists for `name`, in `sha256sum` format (`<hex>  name`,
/// or `<hex> *name` in binary mode).
fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hex, file) = line.split_once(' ')?;
        let file = file.trim_start_matches([' ', '*']).trim_end();
        let valid = hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit());
        (file == name && valid).then(|| hex.to_ascii_lowercase())
    })
}

fn sha256_hex(data: &[u8]) -> Result<String, String> {
    let mut digest = [0u8; 32];
    // SAFETY: hashes `data` with the built-in SHA-256 provider into the
    // 32-byte `digest`; no key is used.
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            data.len() as u32,
            digest.as_mut_ptr(),
            digest.len() as u32,
        )
    };
    if status != 0 {
        return Err(format!("Hashing failed (status {status:#x})"));
    }
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The tag of the release GitHub marks as latest, read from the redirect of
/// `/releases/latest` (no API call, so no API rate limit).
fn latest_tag(repo: &str) -> Result<Option<String>, String> {
    let response = http::get(HOST, &format!("{repo}/releases/latest"), false, 1 << 20)?;
    Ok(response
        .location
        .and_then(|location| Some(location.rsplit_once("/releases/tag/")?.1.to_owned())))
}

fn download(repo: &str, tag: &str, name: &str, limit: usize) -> Result<Vec<u8>, String> {
    let path = format!("{repo}/releases/download/{tag}/{name}");
    let response = http::get(HOST, &path, true, limit)?;
    if response.status != 200 {
        return Err(format!("{name}: HTTP {}", response.status));
    }
    Ok(response.body)
}

pub fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Replaces `exe` with `new`. Windows lets a running executable be renamed but
/// not overwritten, so the running one steps aside to `.old`, which the next
/// start removes ([`clean_up`]).
fn swap(exe: &Path, new: &[u8]) -> Result<(), String> {
    let incoming = sibling(exe, ".new");
    let old = sibling(exe, ".old");
    let failed = |error: std::io::Error| format!("Cannot replace {}: {error}", exe.display());
    // On disk before it takes the exe's place: a power cut could otherwise
    // leave an installed Zirkshot that no longer starts.
    fs::File::create(&incoming)
        .and_then(|mut file| file.write_all(new).and_then(|()| file.sync_all()))
        .map_err(failed)?;
    let _ = fs::remove_file(&old);
    if let Err(error) = fs::rename(exe, &old) {
        let _ = fs::remove_file(&incoming);
        return Err(failed(error));
    }
    if let Err(error) = fs::rename(&incoming, exe) {
        let _ = fs::rename(&old, exe);
        let _ = fs::remove_file(&incoming);
        return Err(failed(error));
    }
    Ok(())
}

/// `--update-check`: installs a newer release over `exe`. Returns true when
/// one was installed and the running app should restart into it.
pub fn check_and_install(exe: &Path) -> Result<bool, String> {
    let Some(current) = current() else {
        return Ok(false);
    };
    let Some(tag) = latest_tag(REPO)? else {
        return Ok(false);
    };
    match parse_tag(&tag) {
        Some(latest) if latest > current => {}
        _ => return Ok(false),
    }
    let sums = download(REPO, &tag, CHECKSUMS, 64 * 1024)?;
    let expected = checksum_for(&String::from_utf8_lossy(&sums), ASSET)
        .ok_or_else(|| format!("{CHECKSUMS} of {tag} lists no {ASSET}"))?;
    // Already that release (say, one built with a stale build number): an
    // update would only restart into the same exe, again and again.
    let running =
        fs::read(exe).map_err(|error| format!("Cannot read {}: {error}", exe.display()))?;
    if sha256_hex(&running)? == expected {
        return Ok(false);
    }
    let new = download(REPO, &tag, ASSET, 64 << 20)?;
    if sha256_hex(&new)? != expected || !new.starts_with(b"MZ") {
        return Err(format!("{ASSET} of {tag} does not match its checksum"));
    }
    swap(exe, &new)?;
    Ok(true)
}

/// Removes the executable an update replaced, once it no longer runs.
pub fn clean_up(exe: &Path) {
    let _ = fs::remove_file(sibling(exe, ".old"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_read_and_ordered_by_version_then_build() {
        assert_eq!(parse_tag("v0.1.0-build.12"), Some(((0, 1, 0), 12)));
        assert_eq!(parse_tag("0.1.0-build.12"), None);
        assert_eq!(parse_tag("v0.1-build.12"), None);
        assert_eq!(parse_tag("v0.1.0"), None);
        let build = |tag| parse_tag(tag).unwrap();
        assert!(build("v0.1.0-build.10") > build("v0.1.0-build.9"));
        assert!(build("v0.2.0-build.1") > build("v0.1.0-build.99"));
    }

    #[test]
    fn checksums_are_found_in_text_and_binary_mode() {
        let hex = "fc6b89059c11f31d94b53ea42cc4a89a30c1a6cc22b49ebfb4a5cdcd7eb76f49";
        let binary = format!("{hex} *zirkshot.exe\n");
        let text = format!("{}  other.txt\r\n{hex}  zirkshot.exe\r\n", "0".repeat(64));
        assert_eq!(checksum_for(&binary, "zirkshot.exe").as_deref(), Some(hex));
        assert_eq!(checksum_for(&text, "zirkshot.exe").as_deref(), Some(hex));
        assert_eq!(checksum_for(&text, "zirkshot"), None);
        assert_eq!(checksum_for("abc *zirkshot.exe", "zirkshot.exe"), None);
    }

    #[test]
    fn sha256_matches_the_standard_test_vector() {
        assert_eq!(
            sha256_hex(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn swap_moves_the_old_file_aside_and_clean_up_removes_it() {
        let dir = std::env::temp_dir().join(format!("zirkshot-swap-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("zirkshot.exe");
        fs::write(&exe, b"old").unwrap();
        swap(&exe, b"new").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(sibling(&exe, ".old")).unwrap(), b"old");
        assert!(!sibling(&exe, ".new").exists());
        clean_up(&exe);
        assert!(!sibling(&exe, ".old").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Reads a real public release (Flexspeak's, which uses the same tag and
    /// checksum format): `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs the network"]
    fn reads_the_latest_release_from_github() {
        let repo = "/zirkumflex-group/flexspeak";
        let tag = latest_tag(repo).unwrap().expect("a latest release");
        assert!(parse_tag(&tag).is_some(), "{tag}");
        let sums = download(repo, &tag, CHECKSUMS, 64 * 1024).unwrap();
        let sums = String::from_utf8(sums).unwrap();
        let name = "THIRD-PARTY-LICENSES.txt";
        let expected = checksum_for(&sums, name).expect(name);
        let file = download(repo, &tag, name, 64 << 20).unwrap();
        assert_eq!(sha256_hex(&file).unwrap(), expected);
    }
}
