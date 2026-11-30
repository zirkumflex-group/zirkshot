# Zirkshot

A lightweight screenshot tool for Windows, written from scratch in Rust: press a
hotkey, select an area, then copy it or save it as PNG. It waits in the tray
with a few MB of memory and shows the frozen screen in well under 100 ms.

## Status

Early. Capture, selection, copy and save work; annotations, settings and
uploads to Zirkumflex Files are planned.

## Use

Zirkshot sits in the tray. Press PrintScreen (Ctrl+PrintScreen when another
program holds PrintScreen) or click the tray icon, then drag over the frozen
screen. The selection stays when you let go:

- drag inside it to move it, drag an edge or corner to resize it, drag
  elsewhere to start a new one;
- **Copy** or Ctrl+C (or Enter) copies it and closes;
- **Save** or Ctrl+S asks where to save it as PNG;
- **✕**, Esc or a right-click closes without doing anything.

## Build

```sh
cargo run
```
