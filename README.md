# sticky-note

Fast, safe sticky notes for macOS, Windows and Linux, written in Rust. Your notes are plain
Markdown files, saved as you type and never overwritten by accident.

![A sticky note](docs/screenshot.png)

Status: early. One note window for now. The plan is in the
[issues](https://github.com/issamarida/sticky-note/issues).

## Why it's fast

- **Native code.** No browser engine inside, unlike Electron or Tauri apps.
- **Opens with a bundled font.** Loading every system font can take half a second; that runs in
  the background after the note is already on screen.
- **Sleeps when idle.** Nothing runs until you type, click or a save is due, so it uses 0% CPU.
- **Draws on the processor.** A note is small, so a full repaint takes well under a millisecond.

Measured on a KDE Plasma (Wayland) laptop with a 2048×1280 screen:

| | |
|---|---|
| Note on screen after launch | 22–46 ms |
| Handling a key press and drawing the new frame | 0.07–0.43 ms |
| Memory | about 11 MB |
| CPU while idle | 0 |

## Why it's safe

- Saves 0.3 s after you stop typing, on a background thread.
- Each save writes its own temporary file, flushes it to disk and then swaps it in, so a crash
  or power cut leaves the old note or the new one, never an empty or half-written file. Saves to
  the same folder take turns, so two at once can't mix.
- A save never replaces a note that was changed somewhere else since it was opened (another
  window, a sync tool, an editor). Your version goes to a new file next to it,
  `<name> (conflict <time>).md`, and the note says so.
- If a save fails, the note turns red and says why, then keeps retrying.

  ![A note showing a failed save](docs/save-failed.png)

- Closing the app saves first. If that save fails, the note stays open and says why; closing
  again quits without saving.
- Cut only removes text once it is on the clipboard.

## Where notes are stored

| System | Folder |
|---|---|
| Linux | `~/.local/share/sticky-note/notes/` |
| macOS | `~/Library/Application Support/sticky-note/notes/` |
| Windows | `%APPDATA%\sticky-note\notes\` |

## KDE Plasma widget

On KDE Plasma the note also comes as a real desktop widget, like the built-in Sticky Note, for the desktop or a panel.

```sh
./widget/install.sh
```

The script needs no sudo. It builds the program into `~/.local/bin/sticky-note` and installs the widget for your user. Then right-click the desktop, choose **Add Widgets** and search for "Sticky Note (never loses text)". Run the script again after pulling to update.

The widget uses the program for every read and save, so it gets the same crash-safe saving as the app, 0.3 s after you stop typing. Each widget keeps its note in `notes/widgets/`. **Removing the widget doesn't delete its note**: the file stays there. If a save fails, a red bar says why and it retries every 2 s. Edits made to the file elsewhere show up when you click back into the widget, and a save never replaces them: if the file changed while you were typing, your text goes to a conflict copy and the widget says so. Opening a note never rewrites it; only your edits do.

macOS and Windows have no desktop widgets you can type into, so there the app's own window is the note.

## Keys

Ctrl (⌘ on macOS) plus: Z undo, Shift+Z or Y redo, A select all, C/X/V copy, cut, paste,
Q quit. Ctrl+Backspace/Delete (⌥ on macOS) deletes a word. Drag the top bar to move the note
and the bottom-right corner to resize it.

## Build

```sh
cargo build --release
./target/release/sticky-note
```

`--measure-startup` opens the note, prints the time to the first frame (and memory on Linux),
then quits. `STICKY_NOTE_TIMING=1` also prints the time from each key press to the screen.
`STICKY_NOTE_DATA_DIR` points the app at another notes folder.

## Licence

MIT. The bundled Inter font is under the SIL Open Font License
(`assets/fonts/Inter-LICENSE.txt`).
