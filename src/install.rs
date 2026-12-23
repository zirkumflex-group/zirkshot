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

use crate::{instance, registry, update, wide, windows_dir};

const NAME: &str = "Zirkshot";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager's Startup apps page records that a `Run` entry is off.
const STARTUP_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Zirkshot";

/// Creates the shortcut; WScript.Shell is the simplest way to write a `.lnk`.
const SHORTCUT_SCRIPT: &str = "$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:ZIRKSHOT_LINK); $link.TargetPath = $env:ZIRKSHOT_EXE; $link.Save()";
/// Removes the installed exe, and what an update leaves beside it, once the
/// uninstalling process has exited, then the folder, only if it is empty. A
/// running exe cannot be deleted, and an update check or a Save dialog may
/// still run, so processes of exactly these files are stopped; for up to 10 s,
/// as a virus scanner may hold a file too.
const REMOVE_SCRIPT: &str = "
Wait-Process -Id $env:ZIRKSHOT_PID -ErrorAction SilentlyContinue
$files = @('', '.old', '.new') | ForEach-Object { $env:ZIRKSHOT_EXE + $_ }
foreach ($try in 1..20) {
    Get-Process -Name 'zirkshot*' -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $files -contains $_.Path } |
        Stop-Process -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $files -Force -ErrorAction SilentlyContinue
    if (-not ($files | Where-Object { Test-Path -LiteralPath $_ })) { break }
    Start-Sleep -Milliseconds 500
}
try { [IO.Directory]::Delete($env:ZIRKSHOT_DIR) } catch {}
";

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
    let program = windows_dir().join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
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

/// Tells the user something that cannot be a notification, as this process has
/// no tray icon.
pub fn report(text: &str) {
    message(text, MB_OK | MB_ICONERROR);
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

/// Copies `exe` to `target`, registers it, closes the running Zirkshot and
/// starts the new one, which waits for this process to exit before it takes
/// over. The running one is closed last, so it stays when something fails.
fn install(exe: &Path, target: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| error.to_string();
    fs::create_dir_all(target.parent().unwrap_or(target)).map_err(failed)?;
    let first = !target.exists();
    // Written, not copied: a copy would carry the download's Zone.Identifier
    // stream along, as an installer's extracted files do not.
    update::swap(target, &fs::read(exe).map_err(failed)?)?;
    register(target)?;
    // Installed again, it leaves the choice the user has made since.
    if first {
        set_start_with_windows(target, true)?;
    }
    // Zirkshot works without the shortcut, so a failure here is not fatal.
    let _ = create_shortcut(target);
    if !instance::close_running() {
        return Err(
            "The running Zirkshot does not close. Quit it from its tray icon and try again.".into(),
        );
    }
    instance::start_successor(target, "--installed").map_err(failed)
}

/// Asks whether to install a release started from somewhere else, while no
/// Zirkshot or `another` one is running. Returns true when the installed copy
/// was started and takes over.
pub fn offer(exe: &Path, another: bool) -> bool {
    let (Some(dir), Some(target)) = (install_dir(), installed_exe()) else {
        return false;
    };
    let folder = dir.display();
    let (question, otherwise) = if another {
        let version = update::version_label();
        (
            format!(
                "Zirkshot is already running. Install this copy, {version}, and replace it?\n\n\
                 It goes to {folder}. The running Zirkshot closes, with any pins that are open."
            ),
            "The Zirkshot that was running is left as it is.",
        )
    } else {
        (
            format!(
                "Install Zirkshot for your Windows account?\n\nIt goes to {folder}, starts with \
                 Windows and keeps itself up to date. No administrator rights are needed.\n\n\
                 Choose No to run it from here this time."
            ),
            "It runs from here this time.",
        )
    };
    if message(&question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return false;
    }
    match install(exe, &target) {
        Ok(()) => true,
        Err(error) => {
            report(&format!(
                "Zirkshot could not be installed:\n\n{error}\n\n{otherwise}"
            ));
            false
        }
    }
}

/// `--uninstall`, as Installed apps runs it: closes the running Zirkshot,
/// removes its registry entries and the shortcut, then the installed files.
/// Only the install folder is touched, never the folder this exe happens to
/// run from.
pub fn uninstall() {
    instance::close_running();
    registry::delete(RUN_KEY, NAME);
    registry::delete(STARTUP_APPROVED_KEY, NAME);
    registry::delete_key(UNINSTALL_KEY);
    registry::delete_key(registry::APP_KEY);
    if let Some(link) = shortcut() {
        let _ = fs::remove_file(link);
    }
    let (Some(dir), Some(exe)) = (install_dir(), installed_exe()) else {
        return;
    };
    let _ = remove_after(std::process::id(), &exe, &dir);
}

/// Starts the script that removes `exe` and `dir` once `process` has exited.
fn remove_after(process: u32, exe: &Path, dir: &Path) -> std::io::Result<Child> {
    let process = process.to_string();
    powershell(
        REMOVE_SCRIPT,
        &[
            ("ZIRKSHOT_PID", OsStr::new(&process)),
            ("ZIRKSHOT_EXE", exe.as_os_str()),
            ("ZIRKSHOT_DIR", dir.as_os_str()),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stops a process when dropped, also when an assertion fails.
    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Runs `exe`, a copy of ping, for a minute.
    fn run(exe: &Path) -> Running {
        let mut command = Command::new(exe);
        command.args(["-n", "60", "127.0.0.1"]);
        Running(command.stdout(Stdio::null()).spawn().unwrap())
    }

    #[test]
    fn uninstalling_stops_helpers_of_the_installed_copy_only() {
        let root = std::env::temp_dir().join(format!("zirkshot-remove-{}", std::process::id()));
        let (dir, other) = (root.join("installed"), root.join("other"));
        let ping = windows_dir().join(r"System32\ping.exe");
        let copy_to = |folder: &Path| {
            fs::create_dir_all(folder).unwrap();
            let exe = folder.join("zirkshot.exe");
            fs::copy(&ping, &exe).unwrap();
            exe
        };
        let (exe, elsewhere) = (copy_to(&dir), copy_to(&other));
        fs::copy(&ping, dir.join("zirkshot.exe.old")).unwrap();
        fs::write(dir.join("zirkshot.exe.new"), b"half a download").unwrap();
        let mut helper = run(&exe);
        let mut before_update = run(&dir.join("zirkshot.exe.old"));
        let mut unrelated = run(&elsewhere);
        // The process to wait for, already gone.
        let mut uninstaller = run(&elsewhere);
        uninstaller.0.kill().unwrap();
        uninstaller.0.wait().unwrap();

        let mut script = remove_after(uninstaller.0.id(), &exe, &dir).unwrap();
        assert!(script.wait().unwrap().success());
        assert!(!dir.exists());
        assert!(helper.0.try_wait().unwrap().is_some());
        assert!(before_update.0.try_wait().unwrap().is_some());
        assert!(unrelated.0.try_wait().unwrap().is_none());
        drop(unrelated);
        fs::remove_dir_all(&root).unwrap();
    }
}
