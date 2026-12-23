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
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Networking::WinHttp::HTTP_STATUS_NOT_FOUND;
use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};

use crate::http;

const HOST: &str = "github.com";
const REPO: &str = "/zirkumflex-group/zirkshot";
const ASSET: &str = "zirkshot.exe";
const CHECKSUMS: &str = "SHA256SUMS.txt";

/// Starts the exe only to see that it starts: it exits with 0 at once, without
/// showing anything. The update check of every installed copy runs the new exe
/// with this first, so an exe that did not know it would never be installed.
pub const SELF_TEST: &str = "--self-test";
/// Long enough for a virus scanner to look at the new exe first.
const SELF_TEST_TIMEOUT: Duration = Duration::from_secs(20);

const CHECK_EVERY_MS: u32 = 6 * 60 * 60 * 1000;
const RETRY_MS: u32 = 15 * 60 * 1000;
/// How often a failed check is tried again before the usual interval applies.
const MAX_RETRIES: u32 = 4;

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
    tag_in(response.status, response.location.as_deref())
}

/// The tag GitHub's answer leads to, `None` when there is no release. Any
/// other answer, say from a proxy or a server in trouble, is an error.
fn tag_in(status: u32, location: Option<&str>) -> Result<Option<String>, String> {
    match (status, location) {
        (300..=399, Some(location)) => Ok(location
            .rsplit_once("/releases/tag/")
            .map(|(_, tag)| tag.to_owned())),
        (HTTP_STATUS_NOT_FOUND, _) => Ok(None),
        _ => Err(format!("The latest release: HTTP {status}")),
    }
}

fn download(repo: &str, tag: &str, name: &str, limit: usize) -> Result<Vec<u8>, String> {
    let path = format!("{repo}/releases/download/{tag}/{name}");
    let response = http::get(HOST, &path, true, limit)?;
    if response.status != 200 {
        return Err(format!("{name}: HTTP {}", response.status));
    }
    Ok(response.body)
}

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn cannot_replace(exe: &Path, error: &std::io::Error) -> String {
    format!("Cannot replace {}: {error}", exe.display())
}

/// Writes `new` beside `exe` and returns its path. It is on disk before it
/// takes the exe's place: a power cut could otherwise leave an installed
/// Zirkshot that no longer starts.
fn write_incoming(exe: &Path, new: &[u8]) -> Result<PathBuf, String> {
    let incoming = sibling(exe, ".new");
    let written = fs::File::create(&incoming)
        .and_then(|mut file| file.write_all(new).and_then(|()| file.sync_all()));
    if let Err(error) = written {
        let _ = fs::remove_file(&incoming);
        return Err(cannot_replace(exe, &error));
    }
    Ok(incoming)
}

/// Puts `incoming` in the place of `exe`, if there is one. Windows lets a
/// running executable be renamed but not overwritten, so the running one steps
/// aside to `.old`, which the next start removes ([`clean_up`]). An `.old` that
/// cannot be removed is the running one itself: it has been updated but not
/// restarted yet. Then nothing runs from `exe`, and it is simply overwritten.
fn replace(exe: &Path, incoming: &Path) -> Result<(), String> {
    let old = sibling(exe, ".old");
    let steps_aside = exe.exists() && {
        let _ = fs::remove_file(&old);
        !old.exists()
    };
    let replaced = if steps_aside {
        fs::rename(exe, &old).and_then(|()| {
            fs::rename(incoming, exe).inspect_err(|_| {
                let _ = fs::rename(&old, exe);
            })
        })
    } else {
        fs::rename(incoming, exe)
    };
    replaced.map_err(|error| {
        let _ = fs::remove_file(incoming);
        cannot_replace(exe, &error)
    })
}

/// Makes `new` the contents of `exe`, which may be running or not exist yet.
/// Whatever goes wrong, a working exe stays in place.
pub fn swap(exe: &Path, new: &[u8]) -> Result<(), String> {
    let incoming = write_incoming(exe, new)?;
    replace(exe, &incoming)
}

/// Like [`swap`], but only when the new exe starts on this PC: nothing could
/// bring the old one back once the running Zirkshot has restarted.
fn swap_if_it_starts(exe: &Path, new: &[u8]) -> Result<(), String> {
    let incoming = write_incoming(exe, new)?;
    if let Err(error) = succeeds(Command::new(&incoming).arg(SELF_TEST), SELF_TEST_TIMEOUT) {
        let _ = fs::remove_file(&incoming);
        return Err(format!("The new version does not start: {error}"));
    }
    replace(exe, &incoming)
}

/// Runs `command` and waits until it has ended with exit code 0. After
/// `timeout` it is stopped.
fn succeeds(command: &mut Command, timeout: Duration) -> Result<(), String> {
    // SAFETY: a process-wide setting, which the new process inherits: Windows
    // then shows no message when it cannot be started, say over a missing DLL.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX) };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => break status.to_string(),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Ok(None) => break "it does not end".to_owned(),
            Err(error) => break error.to_string(),
        }
    };
    let _ = child.kill();
    let _ = child.wait();
    Err(ended)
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
    swap_if_it_starts(exe, &new)?;
    Ok(true)
}

/// When the tray process starts the next update check. A check that failed is
/// tried again soon, a few times: the network may just not be up yet.
#[derive(Clone, Copy)]
pub struct Schedule {
    retries: u32,
    /// The next check is one of the retries.
    retrying: bool,
}

impl Schedule {
    pub const fn new() -> Self {
        Self {
            retries: 0,
            retrying: false,
        }
    }

    /// A check starts. Returns when the next one is due, in milliseconds,
    /// unless this one turns out to fail.
    pub fn started(&mut self) -> u32 {
        // The check before did not fail, or was the last retry.
        if !self.retrying {
            self.retries = 0;
        }
        self.retrying = false;
        CHECK_EVERY_MS
    }

    /// The check failed. Returns how long to wait before trying it again, or
    /// `None` to leave it at the usual interval.
    pub fn failed(&mut self) -> Option<u32> {
        if self.retries == MAX_RETRIES {
            return None;
        }
        self.retries += 1;
        self.retrying = true;
        Some(RETRY_MS)
    }
}

/// Removes the executable an update replaced, once it no longer runs.
pub fn clean_up(exe: &Path) {
    let _ = fs::remove_file(sibling(exe, ".old"));
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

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
    fn only_an_answer_from_github_counts_as_no_release() {
        let page = "https://github.com/o/r/releases";
        let tag = format!("{page}/tag/v0.1.0-build.12");
        assert_eq!(tag_in(302, Some(&tag)), Ok(Some("v0.1.0-build.12".into())));
        assert_eq!(tag_in(302, Some(page)), Ok(None));
        assert_eq!(tag_in(404, None), Ok(None));
        for status in [200, 302, 407, 503] {
            assert!(tag_in(status, None).is_err(), "{status}");
        }
    }

    #[test]
    fn a_failed_check_is_retried_four_times_and_then_waits() {
        let mut schedule = Schedule::new();
        for _ in 0..2 {
            for _ in 0..4 {
                assert_eq!(schedule.started(), CHECK_EVERY_MS);
                assert_eq!(schedule.failed(), Some(RETRY_MS));
            }
            schedule.started();
            assert_eq!(schedule.failed(), None);
        }
        // A check that worked, after one that did not, starts the count again.
        schedule.started();
        schedule.failed();
        schedule.started();
        for _ in 0..4 {
            schedule.started();
            assert_eq!(schedule.failed(), Some(RETRY_MS));
        }
    }

    /// A new folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zirkshot-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn swap_creates_an_exe_that_is_not_there_yet() {
        let dir = scratch("first");
        let exe = dir.join("zirkshot.exe");
        swap(&exe, b"new").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_exe_that_does_not_start_is_not_installed() {
        let dir = scratch("broken");
        let exe = dir.join("zirkshot.exe");
        fs::write(&exe, b"old").unwrap();
        assert!(swap_if_it_starts(&exe, b"not an exe").is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"old");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_exit_code_0_in_time_counts_as_started() {
        let run = |line: &str, timeout| {
            succeeds(
                Command::new("cmd").args(["/d", "/c", line]),
                Duration::from_millis(timeout),
            )
        };
        assert_eq!(run("exit 0", 20_000), Ok(()));
        assert!(run("exit 3", 20_000).is_err());
        let mut slow = Command::new("ping");
        let started = Instant::now();
        assert!(
            succeeds(
                slow.args(["-n", "30", "127.0.0.1"]),
                Duration::from_millis(200)
            )
            .is_err()
        );
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn swap_moves_the_old_file_aside_and_clean_up_removes_it() {
        let dir = scratch("swap");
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

    /// Opens a file as a running exe is: nobody can delete or rename it.
    fn hold(path: &Path) -> fs::File {
        fs::OpenOptions::new()
            .read(true)
            .share_mode(1) // FILE_SHARE_READ
            .open(path)
            .unwrap()
    }

    #[test]
    fn swap_works_while_the_updated_zirkshot_has_not_restarted() {
        let dir = scratch("pending");
        let exe = dir.join("zirkshot.exe");
        fs::write(&exe, b"updated").unwrap();
        fs::write(sibling(&exe, ".old"), b"running").unwrap();
        let running = hold(&sibling(&exe, ".old"));
        swap(&exe, b"new").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read(sibling(&exe, ".old")).unwrap(), b"running");
        drop(running);
        // An exe that cannot be touched at all stays, with nothing beside it.
        let held = hold(&exe);
        assert!(swap(&exe, b"newer").is_err());
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        drop(held);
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
