# Zirkshot

A lightweight screenshot tool for Windows, written from scratch in Rust: press a
hotkey, select an area, then copy it or save it as PNG. It waits in the tray
with a few MB of memory and shows the frozen screen in well under 100 ms.

## Status

Early. Capture, selection, freehand drawing, copy, save and pinning work; more
annotation tools, settings and uploads to Zirkumflex Files are planned.

## Install

Download `zirkshot.exe` from the
[latest release](https://github.com/zirkumflex-group/zirkshot/releases/latest)
and run it. It offers to install itself for your Windows account, without
administrator rights: it goes to `%LOCALAPPDATA%\Programs\Zirkshot`, gets a
Start menu entry and an entry in Installed apps, and starts with Windows
(untick **Start with Windows** in the tray menu to stop that). Choose No to run
it from where it is. Running a downloaded exe while Zirkshot is already running
offers the same, and replaces the installed copy; your Start with Windows choice
stays. The exe is not code-signed, so SmartScreen may warn the
first time: **More info → Run anyway**.

Uninstall it from Settings → Apps → Installed apps. That closes Zirkshot and
removes the program, its shortcut and its login entry.

## Updates

Every push to `main` that changes more than Markdown publishes a release,
`v{version}-build.{N}`, with `zirkshot.exe` and `SHA256SUMS.txt`
(`.github/workflows/release.yml`). Zirkshot checks for a newer build 30 seconds
after it starts and then every six hours, in a short-lived
`zirkshot.exe --update-check` process. It downloads the new exe, checks it
against `SHA256SUMS.txt`, starts it once to see that it runs on this PC
(`zirkshot.exe --self-test`, which shows nothing), puts it in place of the
running one and restarts into it once no capture or pin is open. A check that
fails, for example while offline, is repeated after 15 minutes, up to four
times. The checksum catches a broken download, not
a tampered release, since the builds are not signed. Builds made locally with
`cargo` have no build number and never install or update themselves.

## Use

Zirkshot sits in the tray. Press PrintScreen or click the tray icon, and the
screen freezes. When another program holds PrintScreen, the hotkey is
Ctrl+PrintScreen and Zirkshot says so once; click that notification to open the
Windows setting that gives PrintScreen to Snipping Tool. Zirkshot takes
PrintScreen as soon as it is free. The tray menu shows the hotkey in use.

**Select.** The window under the mouse is highlighted. Click to select it, click
the empty desktop to select the whole monitor, or drag over any area.
Double-click to copy a window straight away. The selection stays when you let
go: drag inside it to move it, drag an edge or corner to resize it, drag
elsewhere to start a new one.

**Draw.** The pencil opens pen colours and widths, and dragging draws on the
selection. The mouse wheel makes the pen wider or thinner, and the cursor is a
ring as wide as the pen. Hold Shift for a straight line, which snaps to level,
upright and diagonal. Click the pencil again to move or resize the selection.
The drawing is part of whatever you copy, save or pin.

**Copy, save or pin.** Copy closes the overlay and gives the keyboard back to the
window you came from. Save asks where to put the PNG; if that place cannot be
written, the picture goes to Pictures, or else to the temp folder, and Zirkshot
says where. Pin keeps the selection on top of all windows where it is.

| Key | What it does |
| --- | --- |
| Enter, Ctrl+C, double-click | copy the selection, or else the highlighted window |
| Ctrl+S | save as PNG |
| P | pin |
| D | drawing on or off |
| 1 to 6, + and − | pen colour, pen width |
| Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z | undo or redo a stroke |
| Arrow keys | move the selection by a pixel, by ten with Ctrl, resize it with Shift |
| Ctrl+A | select the whole monitor |
| R | select the same area as last time (until Zirkshot restarts) |
| Esc | one step back: the drag or stroke, then drawing, then close |
| Right-click | one step back, clearing the selection before it closes |
| ✕, Alt+F4 | close |

A **pin** is a small window you can drag anywhere; it has a blue frame while it
has the keyboard. Right-click it to copy, save or close it, or to close all pins,
which the tray menu can do too. On a focused pin Ctrl+C copies, Ctrl+S saves and
Esc closes.

## Build

```sh
cargo run
```

The icon is drawn by `assets/icon/make_icon.py` (needs Pillow), which writes
`zirkshot.ico` and SVG copies next to it; `build.rs` embeds the .ico, the
version information and `assets/zirkshot.manifest` in the executable. `.cargo/config.toml` links the C runtime statically, so the exe
needs no Visual C++ redistributable. The release workflow sets
`ZIRKSHOT_BUILD` to its run number.

`cargo test` shows nothing and needs no network. These tests run only when
named, each with `-- --ignored --nocapture`:

- `cargo test previews` writes pictures of the overlay in many states to
  `%TEMP%\zirkshot-previews`;
- `cargo test --release timings` times painting, copying and encoding;
- `cargo test --release live` runs the real overlay windows on a hidden desktop;
- `cargo test reads_the_latest_release` reads the latest GitHub release.

Every version must keep accepting `--self-test` and exit with 0: an installed
copy only updates to a build that does.
