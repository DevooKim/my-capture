<p align="center">
  <img src="assets/icon.png" width="128" alt="my-capture icon">
</p>

# my-capture

[한국어](README.md) · English

A macOS menu bar app that captures the block you point at. Hover over a paragraph, a table,
a button or a window and all of it is selected; one click captures it. You can annotate the
picture, copy the text in it, record the screen, and capture pages longer than the screen.

The interface is in Korean only.

<p align="center">
  <img src="assets/screenshots/select.png" width="720" alt="Selecting a table to capture">
</p>

## Features

- **Block capture**: click to capture the block under the pointer, or drag to capture any
  area. The wheel widens the selection from a paragraph to the window to the whole screen. The
  capture goes straight to the clipboard; a setting opens it in the editor instead.
- **Text capture**: recognizes the text on the screen and copies it. Table cells are separated
  by tabs, and line breaks that only came from wrapping are removed. QR codes and barcodes are
  read too.
- **Screen recording**: records the selected area to a GIF or an MP4. You can trim both ends
  and include system audio and the microphone.
- **Scrolling capture**: scrolls through content longer than the screen and joins it into one
  picture.
- **Editing**: rectangles, arrows, speech bubbles, numbers, highlighter, spotlight, blur and
  backdrops. The original picture is kept, so you can change everything again later.
- **Color codes**: pick a pixel with the magnifier and copy it as HEX, RGB or OKLCH.
- **Library**: finds past captures by the text in them.
- **Pin to screen**: keeps a capture above your other windows.

Captures and recognized text stay on your Mac. The app does not use the network.

<p align="center">
  <img src="assets/screenshots/editor.png" width="640" alt="The editor with a speech bubble, numbers and a blur">
</p>

## Shortcuts

| Shortcut | Action |
| --- | --- |
| `⌥1` | Capture an image |
| `⌥2` | Capture text |
| `⌥3` | Record the screen |
| `⌥4` | Scrolling capture |
| `⌥5` | Copy a color code |
| `⌥0` | Capture the last area again |

**While selecting**

| Input | Action |
| --- | --- |
| Wheel, `↑` `↓` | Widen or narrow the selection |
| `⇧` + click | Join several blocks into one capture |
| `E`, `P`, `⌘S` | Open in the editor, pin to the screen, save as a file |
| `T` | Timer (3, 5 or 10 seconds) |
| `1`–`5` | Switch what to capture |

**In the editor**

| Key | Tool | Key | Tool |
| --- | --- | --- | --- |
| `V` | Select, crop | `H` | Highlighter |
| `Space` | Move the picture | `S` | Spotlight |
| `R` | Rectangle | `B` | Blur |
| `O` | Oval | `L` | Measure a distance |
| `A` | Arrow | `I` | Pick a color |
| `D` | Pen | `K` | Backdrop |
| `T` | Text | `G` | Recognize text |
| `N` | Number | | |

`⌘C` copies the result and closes the window. `⌘S` saves, `⌘Z` undoes, `Esc` or `⌘W` closes.
The shortcuts that start a capture and the tool keys can be changed in the settings.

## Install

There is no packaged app yet, so you have to build it from source.

- macOS 15 or later (tested on Apple silicon only)
- Rust (tested with 1.97)
- Xcode Command Line Tools: `xcode-select --install` (Xcode itself is not needed)

```sh
git clone https://github.com/DevooKim/my-capture.git
cd my-capture
make run    # builds dist/my-capture.app and opens it
```

On first launch a window asks for permissions.

- **Screen Recording** (required): to capture and record the screen. It takes effect after you
  reopen the app.
- **Accessibility** (optional): tells paragraphs, tables and code apart more precisely, and
  scrolls automatically during a scrolling capture. Without it you scroll yourself.

macOS ties these permissions to the app's signature. Without a signing certificate you have to
allow them again after every build. To keep them, create a certificate in Keychain Access >
Certificate Assistant > Create a Certificate, with the type "Code Signing" and the name
`my-capture Dev`.

## Where things are saved

| What | Where |
| --- | --- |
| Captures saved as files | `~/Pictures/my-capture` (can be changed in the settings) |
| Library and settings | `~/Library/Application Support/my-capture` |

## Development

```sh
make check    # formatting, clippy, tests
make app      # builds dist/my-capture.app
```

The interface is drawn with [GPUI](https://www.gpui.rs). `src/core` holds what needs no window
(finding blocks, arranging text, rendering, storage), and `src` holds the windows and input.
The tests use `tests/desk.png` instead of the real screen and open their windows off-screen, so
they never touch your screen or clipboard.

## License

[MIT](LICENSE). Most icons are from [Lucide](https://lucide.dev)
([license](Resources/lucide-license.txt)).
