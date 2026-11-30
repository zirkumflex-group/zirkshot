# Zirkshot

A lightweight screenshot tool for Windows, written from scratch in Rust: press a
hotkey, select an area, then copy it or save it as PNG. It waits in the tray
with a few MB of memory and shows the frozen screen in well under 100 ms.

## Status

Early. Capture, selection, freehand drawing, copy, save and pinning work; more
annotation tools, settings and uploads to Zirkumflex Files are planned.

## Use

Zirkshot sits in the tray. Press PrintScreen (Ctrl+PrintScreen when another
program holds PrintScreen) or click the tray icon, then drag over the frozen
screen. The selection stays when you let go:

- drag inside it to move it, drag an edge or corner to resize it, drag
  elsewhere to start a new one;
- the **pencil** turns drawing on: the toolbar opens pen colours and widths,
  and dragging draws on the selection. Ctrl+Z undoes a stroke, Ctrl+Y (or
  Ctrl+Shift+Z) redoes it. Click the pencil again to move or resize the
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
