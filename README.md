<img src="assets/icon.svg" width="64" height="64" alt="">

# markdown-note

A small, floating Markdown notes app for the desktop, built with
[Rune](https://github.com/anomalyco/rune) and themed with [Catppuccin](https://catppuccin.com)
(Mocha in dark mode, Latte in light mode, following the system).

- **Formatted as you type, like Notion.** Type `## ` and the line becomes a heading; the
  marker disappears. `- ` becomes a bullet, `[] ` a checkbox you can click, `> ` a quote,
  `**bold**` turns bold once you leave it. Tables, Mermaid diagrams, math and dividers render in
  place; click one to edit its Markdown. Enter continues lists, Backspace at the start of a line
  turns it back into plain text, Tab indents.
- **Live, Source and Read.** Switch at the bottom left (⌘1, ⌘2, ⌘3): Live hides the Markdown,
  Source shows it with syntax colours, Read renders the note read-only. The file on disk is always
  plain Markdown.
- **Slash menu.** Type `/` at the start of a line or after a space to insert headings, quotes,
  callouts, lists, task lists, tables, code blocks, math, Mermaid diagrams (flowchart, sequence,
  class, state, ER, Gantt, pie, mindmap, timeline, git graph, quadrant, XY chart), links,
  images, footnotes and today's date. Each entry previews the Markdown it inserts and how it
  renders.
- **Floating.** "Float on Top" (⇧⌘F, or the layers button in the titlebar) keeps the window
  above other apps, on every Space and over full-screen apps. The setting is remembered.
- **Local files.** Every note is a plain `.md` file, saved as you type. Deleted notes go to a
  `.trash` folder, not away.

## Run

```sh
cargo run --release
```

Requires the Rust toolchain pinned in `rust-toolchain.toml` (rustup installs it automatically).

To install it as a regular macOS app, findable from Spotlight and Launchpad:

```sh
scripts/bundle-macos.sh               # builds and installs ~/Applications/Markdown Note.app
scripts/bundle-macos.sh /Applications # or install somewhere else
```

Run it again after pulling changes to update the installed app.

## Where notes live

| | Path |
| --- | --- |
| Notes | `~/Library/Application Support/dev.markdown-note/notes/*.md` (macOS) |
| Settings | `~/Library/Application Support/dev.markdown-note/settings.json` |
| Deleted notes | `…/notes/.trash/` |

Set `MARKDOWN_NOTE_DIR=/path/to/folder` to keep notes somewhere else, such as a synced folder.
Settings then go in that folder's `.settings.json`. On Linux and Windows, the default folder is
the platform's data directory (`~/.local/share`, `%APPDATA%`).

## Shortcuts

| Keys | Action |
| --- | --- |
| `/` | Insert a block (↑ ↓ to choose, ↵ or Tab to insert, Esc to close) |
| ⌘K | Actions |
| ⌘P | Browse notes (search, pin, delete) |
| ⌘N | New note |
| ⌘D | Duplicate note |
| ⌘E | Cycle Live → Source → Read (⌘1, ⌘2, ⌘3 pick one) |
| ⌘B / ⌘I | Bold / italic |
| ⇧⌘X / ⇧⌘H | Strikethrough / highlight |
| ⌘-click | Open a link (Live) |
| ⇧⌘F | Toggle floating (always on top) |
| ⇧⌘C | Copy note as Markdown |
| ⇧⌘R | Reveal note in Finder |
| ⇧⌘⌫ | Delete note |
| ⌘S | Save now (notes also save automatically) |

## Develop

```sh
cargo test                       # unit tests plus headless UI tests
cargo build && MARKDOWN_NOTE_DIR=/tmp/mn target/debug/markdown-note \
  --scene slash-table --snap slash.png --settle   # render a scene to PNG without a window
target/debug/markdown-note --list-scenes
```

| File | What it holds |
| --- | --- |
| `src/main.rs` | Window setup, titlebar, keyboard shortcuts |
| `src/app.rs` | App state and actions (notes, saving, floating, slash menu, overlays) |
| `src/ui.rs` | Views: titlebar, editor, preview, slash menu, actions palette, note browser |
| `src/live.rs` | Live mode: which Markdown to hide, replace, style or render as a block |
| `src/rules.rs` | Notion-like editing: list continuation, Backspace, Tab, inline toggles |
| `src/widgets.rs` | Rendered tables, diagrams, math and dividers inside the editor |
| `src/highlight.rs` | Markdown syntax colouring for Source mode |
| `src/slash.rs` | The `/` block catalog, filtering and expansion |
| `src/store.rs` | Notes on disk, written on a background thread |
| `src/theme.rs` | Catppuccin flavors mapped onto Rune and rune-kit |
| `src/demo.rs` | Headless scenes used for screenshots |
