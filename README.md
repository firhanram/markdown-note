<img src="assets/icon.svg" width="64" height="64" alt="">

# markdown-note

A small, floating Markdown notes app for the desktop, built with
[Rune](https://github.com/anomalyco/rune). It ships with [Catppuccin](https://catppuccin.com),
[Rosé Pine](https://rosepinetheme.com), [Tokyo Night](https://github.com/folke/tokyonight.nvim),
[Dracula](https://draculatheme.com), [Nord](https://www.nordtheme.com),
[Solarized](https://ethanschoonover.com/solarized/),
[Tomorrow](https://github.com/chriskempson/tomorrow-theme),
[Iceberg](https://github.com/cocopon/iceberg.vim) and [One Half](https://github.com/sonph/onehalf)
themes. The default is Catppuccin, Mocha in dark mode and Latte in light mode, following the
system.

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
- **Runnable code.** Code blocks in JavaScript, TypeScript, shell (`sh`, `bash`, `zsh`),
  Python, Ruby, PHP, Perl, Lua, Go, Rust, Swift, C, C++ and Java get a Run button underneath;
  ⌘↵ runs the block under the caret. What the program prints (output, errors, exit code) shows
  below it and is never written into the note. Each block runs with the tools already installed:
  Bun, Node or Deno for JavaScript/TypeScript (Node needs 22.6+ for TypeScript), `python3`,
  `go run`, `rustc`, `cc`/`c++` and so on. Rust snippets without `fn main` run as its body, and
  Go snippets without a `package` line get `package main`. Code runs from your home folder with
  full access to your machine, like anything you run in a terminal, and only when you press Run.
- **Floating.** "Float on Top" (⇧⌘F, or the layers button in the titlebar) keeps the window
  above other apps, on every Space and over full-screen apps. The setting is remembered.
- **Settings.** ⌘, opens the settings window beside the note: pick a theme (every variant of
  each family, or "Auto" to switch between a family's light and dark versions with the system),
  turn floating on or off, and find the notes folder. Changes apply to the note and save
  immediately; Esc or ⌘W closes the window.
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

### In a browser

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --locked   # must match wasm-bindgen in Cargo.lock
scripts/build-web.sh                                         # writes target/web
python3 -m http.server 8000 -d target/web                    # then open http://localhost:8000
```

To put it on Cloudflare as a static-assets Worker named `markdown-note` (needs the `cf` CLI,
signed in with `cf auth login`):

```sh
scripts/deploy-web.sh
```

The browser version keeps notes in IndexedDB, encrypted with a passphrase you choose on first
visit and enter on every visit after (XChaCha20-Poly1305, with the key stretched by Argon2id).
It also gives you a recovery key, shown once. Without the passphrase or the recovery key the
notes can't be read, by anyone. Floating, Reveal in Finder, the notes folder and running code
blocks are desktop-only.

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
| ⌘, | Settings (theme, floating, notes folder) |
| ⌘P | Browse notes (search, pin, delete) |
| ⌘N | New note |
| ⌘D | Duplicate note |
| ⌘E | Cycle Live → Source → Read (⌘1, ⌘2, ⌘3 pick one) |
| ⌘B / ⌘I | Bold / italic |
| ⇧⌘X / ⇧⌘H | Strikethrough / highlight |
| ⌘-click | Open a link (Live) |
| ⌘↵ | Run the code block under the caret, or stop it (Live) |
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
| `src/ui.rs` | Views: titlebar, editor, preview, slash menu, actions palette, note browser, settings window |
| `src/live.rs` | Live mode: which Markdown to hide, replace, style or render as a block |
| `src/rules.rs` | Notion-like editing: list continuation, Backspace, Tab, inline toggles |
| `src/widgets.rs` | Rendered tables, diagrams, math and dividers inside the editor |
| `src/highlight.rs` | Markdown syntax colouring for Source mode |
| `src/slash.rs` | The `/` block catalog, filtering and expansion |
| `src/runner.rs` | Runs code blocks with the interpreter or compiler installed and collects their output |
| `src/store.rs` | Notes on disk, written on a background thread |
| `src/crypto.rs` | End-to-end encryption: the vault key, passphrase and recovery key, sealing notes |
| `src/idb.rs` | The browser build's notes store, encrypted in IndexedDB |
| `src/vault.rs` | Unlocking the browser's notes, and encrypting ones saved before encryption |
| `src/sync.rs` | Syncing notes between devices: revisions and three-way merge (not wired up yet) |
| `src/theme.rs` | Theme palettes (in Catppuccin's 26 roles) mapped onto Rune and rune-kit |
| `src/demo.rs` | Headless scenes used for screenshots |
