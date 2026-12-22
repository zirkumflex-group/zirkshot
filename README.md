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
it from where it is. The exe is not code-signed, so SmartScreen may warn the
first time: **More info → Run anyway**.

Uninstall it from Settings → Apps → Installed apps. That closes Zirkshot and
removes the program, its shortcut and its login entry.

## Updates

Every push to `main` that changes more than Markdown publishes a release,
`v{version}-build.{N}`, with `zirkshot.exe` and `SHA256SUMS.txt`
(`.github/workflows/release.yml`). Zirkshot checks for a newer build 30 seconds
after it starts and then every six hours, in a short-lived
`zirkshot.exe --update-check` process. It downloads the new exe, checks it
against `SHA256SUMS.txt`, puts it in place of the running one and restarts into
it once no capture or pin is open. The checksum catches a broken download, not
a tampered release, since the builds are not signed. Builds made locally with
`cargo` have no build number and never install or update themselves.

## Use

Zirkshot sits in the tray. Press PrintScreen (Ctrl+PrintScreen when another
program holds PrintScreen) or click the tray icon, then drag over the frozen
screen. The selection stays when you let go:

- drag inside it to move it, drag an edge or corner to resize it, drag
  elsewhere to start a new one. The arrow keys move it by a pixel (ten with
  Ctrl) and with Shift they resize it; Ctrl+A selects the whole monitor;
- the **pencil** turns drawing on: the toolbar opens pen colours and widths,
  and dragging draws on the selection. The mouse wheel makes the pen wider or
  thinner, and the cursor is a ring as wide as the pen. Ctrl+Z undoes a
  stroke, Ctrl+Y (or Ctrl+Shift+Z) redoes it. Click the pencil again to move or resize the
  selection. The drawing is part of whatever you copy, save or pin;
- the **pin** keeps the selection on top of all windows where it is, as a
  small window you can drag anywhere. Esc closes it (click it first if you
  have switched to another window since);
- **Copy** or Ctrl+C (or Enter) copies it and closes;
- **Save** or Ctrl+S asks where to save it as PNG;
- **✕**, Esc or a right-click closes without doing anything.

## Build

```sh
cargo run
```

The icon is drawn by `assets/icon/make_icon.py` (needs Pillow), which writes
`zirkshot.ico` and SVG copies next to it; `build.rs` embeds the .ico, the
version information and `assets/zirkshot.manifest` in the executable. `.cargo/config.toml` links the C runtime statically, so the exe
needs no Visual C++ redistributable. The release workflow sets
`ZIRKSHOT_BUILD` to its run number; `cargo test -- --ignored` also runs a test
that reads a real GitHub release.
