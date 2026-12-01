//! Installing for the current user, without administrator rights. A release
//! started from anywhere else (such as Downloads) offers to copy itself to
//! `%LOCALAPPDATA%\Programs\Zirkshot`, with a Start menu shortcut, an entry in
//! Installed apps (whose Uninstall runs `zirkshot.exe --uninstall`) and a
//! login entry under the `Run` key.

use std::ffi::OsStr;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use windows_sys::Win32::System::Registry::{REG_DWORD, RRF_RT_ANY, RRF_RT_REG_BINARY};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Programs, FOLDERID_UserProgramFiles, KF_FLAG_DONT_VERIFY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW,
};
use windows_sys::core::GUID;

use crate::{instance, registry, update, wide};

const NAME: &str = "Zirkshot";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager's Startup apps page records that a `Run` entry is off.
const STARTUP_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Zirkshot";

/// Creates the shortcut; WScript.Shell is the simplest way to write a `.lnk`.
const SHORTCUT_SCRIPT: &str = "$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:ZIRKSHOT_LINK); $link.TargetPath = $env:ZIRKSHOT_EXE; $link.Save()";
/// Removes the installed exe once the uninstalling process has exited (a
/// running exe cannot be deleted), then the folder, only if it is empty.
const REMOVE_SCRIPT: &str = "Wait-Process -Id $env:ZIRKSHOT_PID -ErrorAction SilentlyContinue; Remove-Item -LiteralPath $env:ZIRKSHOT_EXE -Force -ErrorAction SilentlyContinue; try { [IO.Directory]::Delete($env:ZIRKSHOT_DIR) } catch {}";

/// A known folder, whether or not it exists yet.
fn known_folder(id: &GUID) -> Option<PathBuf> {
    crate::known_folder(id, KF_FLAG_DONT_VERIFY)
}

fn install_dir() -> Option<PathBuf> {
    Some(known_folder(&FOLDERID_UserProgramFiles)?.join(NAME))
}

fn installed_exe() -> Option<PathBuf> {
    Some(install_dir()?.join("zirkshot.exe"))
}

fn shortcut() -> Option<PathBuf> {
    Some(known_folder(&FOLDERID_Programs)?.join("Zirkshot.lnk"))
}

/// True when `exe` is the installed copy (paths compare case-insensitively).
pub fn is_installed_copy(exe: &Path) -> bool {
    let lower = |path: &Path| path.as_os_str().to_string_lossy().to_lowercase();
    installed_exe().is_some_and(|installed| lower(&installed) == lower(exe))
}

/// True when Zirkshot starts at login: its `Run` entry exists and Task
/// Manager has not turned it off (an odd first byte means off).
pub fn starts_with_windows() -> bool {
    let exists = registry::read(RUN_KEY, NAME, RRF_RT_ANY, &mut []).is_some();
    // Task Manager writes 12 bytes.
    let mut approved = [0u8; 16];
    let turned_off = registry::read(STARTUP_APPROVED_KEY, NAME, RRF_RT_REG_BINARY, &mut approved)
        .is_some_and(|size| size > 0 && approved[0] & 1 == 1);
    exists && !turned_off
}

/// Adds or removes the login entry for `exe`. Turning it on also clears Task
/// Manager's "off" mark.
pub fn set_start_with_windows(exe: &Path, on: bool) -> Result<(), String> {
    if on {
        registry::write_string(RUN_KEY, NAME, &format!("\"{}\"", exe.display()))?;
        registry::delete(STARTUP_APPROVED_KEY, NAME);
    } else {
        registry::delete(RUN_KEY, NAME);
    }
    Ok(())
}

/// Writes the Installed apps entry for `exe`; run at every start of the
/// installed copy, so the version shown follows updates.
pub fn register(exe: &Path) -> Result<(), String> {
    let path = exe.display().to_string();
    let folder = exe.parent().unwrap_or(exe).display().to_string();
    let uninstall = format!("\"{path}\" --uninstall");
    for (name, value) in [
        ("DisplayName", NAME),
        ("DisplayVersion", &update::version_label()),
        ("DisplayIcon", &format!("{path},0")),
        ("Publisher", "Zirkumflex"),
        ("InstallLocation", &folder),
        ("UninstallString", &uninstall),
        ("QuietUninstallString", &uninstall),
    ] {
        registry::write_string(UNINSTALL_KEY, name, value)?;
    }
    for name in ["NoModify", "NoRepair"] {
        registry::write(UNINSTALL_KEY, name, REG_DWORD, &1u32.to_le_bytes())?;
    }
    Ok(())
}

/// Starts Windows PowerShell hidden with `script`; values reach it through
/// environment variables, so no quoting can break the script.
fn powershell(script: &str, values: &[(&str, &OsStr)]) -> std::io::Result<Child> {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let program = Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    Command::new(program)
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .envs(values.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

fn create_shortcut(exe: &Path) -> Result<(), String> {
    let link = shortcut().ok_or("The Start menu folder is unknown")?;
    let status = powershell(
        SHORTCUT_SCRIPT,
        &[
            ("ZIRKSHOT_LINK", link.as_os_str()),
            ("ZIRKSHOT_EXE", exe.as_os_str()),
        ],
    )
    .and_then(|mut child| child.wait())
    .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("PowerShell failed ({status})"))
    }
}

fn message(text: &str, style: u32) -> i32 {
    // SAFETY: plain strings; no owner window.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide(NAME).as_ptr(),
            style,
        )
    }
}

/// Copies `exe` to `target`, registers it and starts it. The new process
/// waits for this one to exit before it takes over.
fn install(exe: &Path, target: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    fs::create_dir_all(target.parent().unwrap_or(target)).map_err(failed)?;
    // Written, not copied: a copy would carry the download's Zone.Identifier
    // stream along, as an installer's extracted files do not.
    fs::write(target, fs::read(exe).map_err(failed)?).map_err(failed)?;
    register(target)?;
    set_start_with_windows(target, true)?;
    // Zirkshot works without the shortcut, so a failure here is not fatal.
    let _ = create_shortcut(target);
    instance::start_successor(target, "--installed").map_err(failed)
}

/// Asks whether to install a release started from somewhere else. Returns
/// true when the installed copy was started and takes over.
pub fn offer(exe: &Path) -> bool {
    let (Some(dir), Some(target)) = (install_dir(), installed_exe()) else {
        return false;
    };
    let question = format!(
        "Install Zirkshot for your Windows account?\n\nIt goes to {}, starts with Windows \
         and keeps itself up to date. No administrator rights are needed.\n\nChoose No to \
         run it from here this time.",
        dir.display()
    );
    if message(&question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return false;
    }
    match install(exe, &target) {
        Ok(()) => true,
        Err(error) => {
            let text = format!(
                "Zirkshot could not be installed:\n\n{error}\n\nIt runs from here this time."
            );
            message(&text, MB_OK | MB_ICONERROR);
            false
        }
    }
}

/// `--uninstall`, as Installed apps runs it: closes the running Zirkshot,
/// removes the login entry, the Installed apps entry and the shortcut, then
/// the installed files. Only the install folder is touched, never the folder
/// this exe happens to run from.
pub fn uninstall() {
    instance::close_running();
    registry::delete(RUN_KEY, NAME);
    registry::delete(STARTUP_APPROVED_KEY, NAME);
    registry::delete_key(UNINSTALL_KEY);
    if let Some(link) = shortcut() {
        let _ = fs::remove_file(link);
    }
    let (Some(dir), Some(exe)) = (install_dir(), installed_exe()) else {
        return;
    };
    for suffix in [".old", ".new"] {
        let _ = fs::remove_file(update::sibling(&exe, suffix));
    }
    let pid = std::process::id().to_string();
    let _ = powershell(
        REMOVE_SCRIPT,
        &[
            ("ZIRKSHOT_PID", OsStr::new(&pid)),
            ("ZIRKSHOT_EXE", exe.as_os_str()),
            ("ZIRKSHOT_DIR", dir.as_os_str()),
        ],
    );
}
