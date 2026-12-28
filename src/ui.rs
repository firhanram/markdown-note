//! Views: titlebar, editor, preview, slash menu, command palette, note browser, footer, and the
//! settings window.

use rune::{
    Align, Color, ColorScheme, Cx, El, Icon, InputPress, Key, KeyEvent, ScrollSpec, SharedWindowSpec, Side,
    TextEdit, TextStyle, Titlebar, Tx, col, el, icon, row, spacer, text, text_input,
};
use rune_kit::{Kit, Markdown, Switch};

use crate::app::{self, App, GateScreen, Mode, Overlay};
use crate::highlight::BODY_SIZE;
use crate::icons;
use crate::live::{self, BlockKind, Callout, Runnable};
use crate::pictures::Pictures;
use crate::rules;
use crate::runner::Status;
use crate::slash::{self, Group};
use crate::store;
use crate::theme::{self, Flavor};
use crate::widgets;

pub const TITLEBAR_H: f32 = 44.0;
const FOOTER_H: f32 = 34.0;

const UI: TextStyle = TextStyle::new(13.0, 450.0).lh(18.0);
const UI_MEDIUM: TextStyle = TextStyle::new(13.5, 550.0).lh(18.0);
const SMALL: TextStyle = TextStyle::new(11.5, 450.0).lh(15.0);
const CAPS: TextStyle = TextStyle::new(10.5, 600.0).lh(14.0).tracking(0.6);
const TITLE: TextStyle = TextStyle::new(13.0, 550.0).lh(18.0);
const ROW_TITLE: TextStyle = TextStyle::new(14.0, 500.0).lh(19.0);
const QUERY: TextStyle = TextStyle::new(15.0, 450.0).lh(22.0);
const EDITOR: TextStyle = TextStyle::new(BODY_SIZE, 420.0).lh(25.0);

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let f = s.flavor(cx.system_dark());
    app::sync_color_scheme(&s.settings.theme);
    if let Some(screen) = &s.gate.screen {
        let mut root = gate(s, screen, f);
        if let Some(msg) = &s.toast {
            root = root.child(toast(msg, f));
        }
        return root;
    }
    if !app::DESKTOP && !s.loaded {
        return col().key("root").w_full().h_full().fill(f.base);
    }
    let mut root = col()
        .key("root")
        .w_full()
        .h_full()
        .fill(f.base)
        .child(titlebar(s, cx, f))
        .child(body(s, cx, f))
        .child(footer(s, f));
    if s.slash.is_some()
        && s.overlay == Overlay::None
        && let Some(caret) = cx.caret("editor")
    {
        root = root.child(slash_menu(s, cx, f, caret));
    }
    match s.overlay {
        Overlay::None => {}
        Overlay::Palette => root = root.child(scrim(f, palette(s, f))),
        Overlay::Browse => root = root.child(scrim(f, browser(s, f))),
    }
    if let Some(msg) = &s.toast {
        root = root.child(toast(msg, f));
    }
    root
}

// ---- chrome -------------------------------------------------------------------------------

fn icon_button(key: &str, ic: &'static Icon, label: &str, keys: &[&str], active: bool, f: &Flavor) -> El {
    let ink = if active { f.mauve } else { f.overlay2 };
    let mut b = row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .size(30.0, 28.0)
        .radius(7.0)
        .center()
        .fill(if active { f.mauve.alpha(0.16) } else { Color::TRANSPARENT })
        .hover_fill(if active { f.mauve.alpha(0.24) } else { f.surface0 })
        .press_fill(f.surface1)
        .child(icon(ic, 17.0).color(ink))
        .help(label.to_owned());
    if !keys.is_empty() {
        b = b.help_keys(keys.iter().copied());
    }
    b
}

fn titlebar(s: &App, cx: &mut Cx<App>, f: &Flavor) -> El {
    let insets = cx.chrome_insets();
    let title = s.title();
    let floating = s.settings.floating;
    let title_layer = row()
        .key("title-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .window_drag()
        .child(
            row()
                .max_w(360.0)
                .gap(6.0)
                .center_y()
                .child(text(title).key("title").font(TITLE).color(f.subtext1).truncate())
                .child(if s.dirty { el().size(6.0, 6.0).radius(3.0).fill(f.overlay0) } else { el() }),
        );
    let mut buttons = row().key("title-buttons").gap(2.0).center_y();
    if app::DESKTOP {
        buttons = buttons.child(
            icon_button("float", &icons::FLOAT, if floating { "Stop Floating" } else { "Float on Top" }, &["⇧", "⌘", "F"], floating, f)
                .on_press(|s: &mut App, tx: &mut Tx| s.toggle_floating(tx)),
        );
    }
    let buttons = buttons
        .child(
            icon_button("open-palette", &icons::COMMAND, "Actions", &["⌘", "K"], s.overlay == Overlay::Palette, f)
                .on_press(|s: &mut App, tx: &mut Tx| s.open_overlay(Overlay::Palette, tx)),
        )
        .child(
            icon_button("open-browse", &icons::NOTES, "Browse Notes", &["⌘", "P"], s.overlay == Overlay::Browse, f)
                .on_press(|s: &mut App, tx: &mut Tx| s.open_overlay(Overlay::Browse, tx)),
        )
        .child(
            icon_button("new-note", &icons::PLUS, "New Note", &["⌘", "N"], false, f)
                .on_press(|s: &mut App, tx: &mut Tx| s.new_note(tx)),
        );
    row()
        .key("titlebar")
        .h(TITLEBAR_H)
        .w_full()
        .pl(insets.leading.max(12.0))
        .pr(insets.trailing.max(10.0))
        .center_y()
        .window_drag()
        .child(title_layer)
        .child(spacer())
        .child(buttons)
}

fn mode_switch(s: &App, f: &Flavor) -> El {
    let mut seg = row().key("mode-switch").h(24.0).padding(2.0).gap(2.0).radius(7.0).fill(f.surface0.alpha(0.6));
    for (i, mode) in Mode::ALL.into_iter().enumerate() {
        let on = s.mode == mode;
        seg = seg.child(
            row()
                .key(format!("mode-{}", mode.as_str()))
                .role("tab")
                .label(mode.label())
                .a11y_selected(on)
                .h(20.0)
                .px(9.0)
                .radius(5.0)
                .center()
                .fill(if on { f.base } else { Color::TRANSPARENT })
                .hover_fill(if on { f.base } else { f.surface0 })
                .shadow(0.0, if on { 3.0 } else { 0.0 }, Color::BLACK.alpha(if on { 0.18 } else { 0.0 }))
                .child(text(mode.label()).font(SMALL).color(if on { f.text } else { f.overlay1 }))
                .help(format!("{} view", mode.label()))
                .help_keys(["⌘", ["1", "2", "3"][i]])
                .on_press(move |s: &mut App, tx: &mut Tx| s.set_mode(mode, tx)),
        );
    }
    seg
}

fn footer(s: &App, f: &Flavor) -> El {
    let words = s.word_count();
    let label = if words == 1 { "1 word".to_owned() } else { format!("{words} words") };
    let mut right = row().gap(10.0).center_y();
    if app::DESKTOP && s.settings.floating {
        right = right.child(
            row()
                .key("floating-chip")
                .gap(5.0)
                .center_y()
                .child(icon(&icons::FLOAT, 12.0).color(f.mauve))
                .child(text("Floating").font(SMALL).color(f.mauve)),
        );
    }
    row()
        .key("footer")
        .h(FOOTER_H)
        .w_full()
        .px(12.0)
        .center_y()
        .child(mode_switch(s, f))
        .child(spacer())
        .child(right.child(text(label).key("word-count").font(SMALL).color(f.overlay1)))
}

fn toast(msg: &str, f: &Flavor) -> El {
    row()
        .key("toast")
        .pin(Some(0.0), None, Some(0.0), Some(FOOTER_H + 12.0))
        .justify_center()
        .child(
            row()
                .h(30.0)
                .px(14.0)
                .radius(15.0)
                .center_y()
                .fill(f.crust)
                .border(1.0, f.surface1)
                .shadow(6.0, 18.0, Color::BLACK.alpha(0.25))
                .child(text(msg.to_owned()).font(UI).color(f.text)),
        )
}

// ---- passphrase gate -----------------------------------------------------------------------

const GATE_TITLE: TextStyle = TextStyle::new(20.0, 650.0).lh(26.0);
const RECOVERY_KEY: TextStyle = TextStyle::new(14.5, 500.0).mono().lh(23.0);

fn gate(s: &App, screen: &GateScreen, f: &Flavor) -> El {
    let g = &s.gate;
    let (title, intro, action, working) = match screen {
        GateScreen::Create => (
            "Encrypt your notes",
            "Choose a passphrase. Notes are encrypted with it in this browser and when they sync, \
             so only you can read them.",
            "Encrypt notes",
            "Encrypting…",
        ),
        GateScreen::Unlock => (
            "Unlock your notes",
            "Enter your passphrase to decrypt the notes saved in this browser.",
            "Unlock",
            "Unlocking…",
        ),
        GateScreen::Recover => (
            "Use your recovery key",
            "Enter the recovery key you saved when you set up encryption, then choose a new \
             passphrase.",
            "Set new passphrase",
            "Unlocking…",
        ),
        GateScreen::RecoveryKey(_) => (
            "Save your recovery key",
            "If you forget your passphrase, this key is the only way back into your notes. Keep \
             it somewhere safe, like a password manager. It won't be shown again.",
            "I've saved it",
            "",
        ),
    };
    let intro = if *screen == GateScreen::Unlock && touch_id_offered(s) {
        "Use Touch ID or your passphrase to decrypt the notes saved in this browser."
    } else {
        intro
    };
    let mut card = col()
        .key("gate")
        .role("dialog")
        .label(title)
        .w_full()
        .max_w(400.0)
        .px(28.0)
        .py(28.0)
        .gap(14.0)
        .radius(14.0)
        .fill(f.mantle)
        .border(1.0, f.surface1)
        .child(text(title).font(GATE_TITLE).color(f.text))
        .child(text(intro).font(UI).color(f.subtext0).wrap());

    match screen {
        GateScreen::RecoveryKey(key) => card = card.child(recovery_key(key, f)),
        GateScreen::Unlock => {
            if let Some(button) = touch_id_button(s, f) {
                card = card.child(button);
            }
            card = card.child(gate_field("gate-pass", &g.pass, "Passphrase", f, |s| {
                &mut s.gate.pass
            }));
        }
        GateScreen::Create | GateScreen::Recover => {
            if *screen == GateScreen::Recover {
                card = card.child(gate_field(
                    "gate-recovery",
                    &g.recovery,
                    "Recovery key",
                    f,
                    |s| &mut s.gate.recovery,
                ));
            }
            card = card
                .child(gate_field("gate-pass", &g.pass, "New passphrase", f, |s| {
                    &mut s.gate.pass
                }))
                .child(gate_field(
                    "gate-confirm",
                    &g.confirm,
                    "Repeat passphrase",
                    f,
                    |s| &mut s.gate.confirm,
                ));
        }
    }
    if let Some(error) = &g.error {
        card = card.child(
            text(error.clone())
                .key("gate-error")
                .font(SMALL)
                .color(f.red)
                .wrap(),
        );
    }

    let busy = g.busy.is_some();
    let primary = !(*screen == GateScreen::Unlock && touch_id_offered(s));
    card = card.child(
        gate_button("gate-submit", if busy { working } else { action }, busy, primary, f)
            .label(action)
            .on_press(|s: &mut App, tx: &mut Tx| s.gate_submit(tx)),
    );
    let switch = match screen {
        GateScreen::Unlock => Some(("Forgot your passphrase?", GateScreen::Recover)),
        GateScreen::Recover => Some(("Back to unlocking", GateScreen::Unlock)),
        GateScreen::Create | GateScreen::RecoveryKey(_) => None,
    };
    if let Some((label, to)) = switch {
        card = card.child(
            row()
                .key("gate-switch")
                .role("button")
                .label(label)
                .focusable(true)
                .h(24.0)
                .center_y()
                .cursor(rune::Cursor::Pointer)
                .child(text(label).font(SMALL).color(f.overlay2))
                .on_press(move |s: &mut App, tx: &mut Tx| s.gate_switch(to.clone(), tx)),
        );
    }
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(f.base)
        .px(20.0)
        .center()
        .child(card)
}

fn gate_button(key: &str, label: &str, busy: bool, primary: bool, f: &Flavor) -> El {
    let (fill, hover, ink) = match (busy, primary) {
        (true, _) => (f.surface1, f.surface1, f.subtext0),
        (false, true) => (f.mauve, f.mauve.alpha(0.88), f.base),
        (false, false) => (f.surface0, f.surface1, f.text),
    };
    row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(!busy)
        .w_full()
        .h(38.0)
        .radius(8.0)
        .center()
        .fill(fill)
        .hover_fill(hover)
        .child(text(label.to_owned()).font(UI_MEDIUM).color(ink))
}

#[cfg(target_arch = "wasm32")]
fn touch_id_offered(s: &App) -> bool {
    s.store.as_ref().is_some_and(|store| store.passkey().is_some())
}

#[cfg(not(target_arch = "wasm32"))]
fn touch_id_offered(_: &App) -> bool {
    false
}

#[cfg(target_arch = "wasm32")]
fn touch_id_button(s: &App, f: &Flavor) -> Option<El> {
    if !touch_id_offered(s) {
        return None;
    }
    let waiting = s.passkey.busy() == Some(&crate::passkey::Purpose::Unlock);
    let label = if waiting { "Waiting for Touch ID…" } else { "Unlock with Touch ID" };
    Some(
        gate_button("gate-touch-id", label, waiting, true, f)
            .label("Unlock with Touch ID")
            .on_press(|s: &mut App, _: &mut Tx| s.passkey_unlock()),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn touch_id_button(_: &App, _: &Flavor) -> Option<El> {
    None
}

fn gate_field(
    key: &str,
    edit: &TextEdit,
    label: &str,
    f: &Flavor,
    access: impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit + 'static,
) -> El {
    let mut input = text_input(edit, QUERY)
        .key(key.to_owned())
        .label(label.to_owned())
        .single_line()
        .grow(1.0)
        .color(f.text)
        .caret_color(f.rosewater)
        .selection_color(f.overlay2.alpha(0.3))
        .placeholder(label.to_owned(), f.overlay0)
        .on_edit(access)
        .on_submit(|s: &mut App, tx: &mut Tx| s.gate_submit(tx));
    if edit.is_secure() {
        input = input.secure();
    }
    row()
        .w_full()
        .h(42.0)
        .px(12.0)
        .radius(8.0)
        .center_y()
        .fill(f.base)
        .border(1.0, f.surface1)
        .child(input)
}

fn recovery_key(key: &str, f: &Flavor) -> El {
    let copied = key.to_owned();
    col()
        .w_full()
        .gap(10.0)
        .px(14.0)
        .py(12.0)
        .radius(8.0)
        .fill(f.base)
        .border(1.0, f.surface1)
        .child(
            text(key.to_owned())
                .key("gate-recovery-key")
                .font(RECOVERY_KEY)
                .color(f.text)
                .selectable(true)
                .wrap(),
        )
        .child(
            row()
                .key("gate-copy")
                .role("button")
                .label("Copy recovery key")
                .focusable(true)
                .h(28.0)
                .px(12.0)
                .radius(7.0)
                .center()
                .fill(f.surface0)
                .hover_fill(f.surface1)
                .press_fill(f.surface2)
                .child(text("Copy").font(UI).color(f.text))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    tx.copy(copied.clone());
                    s.show_toast("Copied recovery key", tx);
                }),
        )
}

// ---- editor & preview ------------------------------------------------------------------------

fn body(s: &App, cx: &mut Cx<App>, f: &Flavor) -> El {
    let area = col().key("body").w_full().grow(1.0).min_h(0.0);
    match s.mode {
        Mode::Live | Mode::Source => area.child(editor(s, cx, f)),
        Mode::Read => area.child(preview(s, f)),
    }
}

fn editor_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.mode == Mode::Live
        && ev.key == Key::Backspace
        && (ev.mods.cmd || ev.mods.alt)
        && !ev.mods.ctrl
    {
        return delete_to_content_start(s, ev.mods.cmd, tx);
    }
    if ev.mods.cmd || ev.mods.alt || ev.mods.ctrl {
        return false;
    }
    if s.slash.is_some() {
        match ev.key {
            Key::Down => {
                s.slash_move(1);
                scroll_slash(s, tx);
            }
            Key::Up => {
                s.slash_move(-1);
                scroll_slash(s, tx);
            }
            Key::Enter | Key::Tab => {
                let i = s.slash.as_ref().map_or(0, |m| m.selected);
                s.slash_apply(i, tx);
            }
            Key::Escape => s.slash_dismiss(),
            _ => return false,
        }
        return true;
    }
    let text = &s.editor.text;
    let sel = s.editor.range();
    if s.mode == Mode::Live
        && sel.0 == sel.1
        && !(ev.key == Key::Backspace && blank_line_below_block(s, sel.0).is_some())
        && let Some(into) = hidden_block_edge(s, &ev.key, sel.0)
    {
        s.enter_block(into, tx);
        return true;
    }
    if s.mode == Mode::Live && sel.0 == sel.1 {
        let caret = sel.0;
        match ev.key {
            Key::Backspace if let Some(edit) = blank_line_below_block(s, caret) => {
                s.apply_edit(edit, tx);
                return true;
            }
            Key::Backspace if let Some(to) = hidden_line_tail(s, caret) => {
                s.editor.set_caret(to);
                return true;
            }
            Key::Delete if let Some(edit) = join_next_line(text, caret) => {
                s.apply_edit(edit, tx);
                return true;
            }
            _ => {}
        }
    }
    let edit = match &ev.key {
        Key::Enter if !ev.mods.shift => rules::on_enter(text, sel),
        Key::Backspace if s.mode == Mode::Live => rules::on_backspace(text, sel),
        Key::Tab => rules::on_tab(text, sel, ev.mods.shift),
        Key::Text(t) if t == " " => rules::on_space(text, sel),
        _ => None,
    };
    if let Some(edit) = edit {
        s.apply_edit(edit, tx);
        return true;
    }
    // Tab must never move focus out of the note.
    if ev.key == Key::Tab {
        if s.mode == Mode::Source && !ev.mods.shift {
            s.apply_edit(rules::Edit { replace: sel.0..sel.1, text: "\t".into(), selection: (sel.0 + 1, sel.0 + 1) }, tx);
        }
        return true;
    }
    false
}

fn newline_len_after(text: &str, at: usize) -> Option<usize> {
    let rest = &text.as_bytes()[at.min(text.len())..];
    match rest {
        [b'\r', b'\n', ..] => Some(2),
        [b'\n', ..] => Some(1),
        _ => None,
    }
}

/// The newline just before `caret` and its length, when `caret` starts a line.
fn newline_before(text: &str, caret: usize) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    if caret == 0 || b.get(caret - 1) != Some(&b'\n') {
        return None;
    }
    if caret >= 2 && b[caret - 2] == b'\r' { Some((caret - 2, 2)) } else { Some((caret - 1, 1)) }
}

/// Backspace at the start of a line whose previous line ends in hidden text (a closing code
/// fence, a setext underline, closing `#`s) would join onto text the user can't see: move to the
/// end of that line instead, which reveals it.
fn hidden_line_tail(s: &App, caret: usize) -> Option<usize> {
    let (nl, _) = newline_before(&s.editor.text, caret)?;
    s.live_now().conceal.iter().any(|r| r.end == nl && r.start < nl).then_some(nl)
}

/// Forward Delete at a line end joins the next line's content, not its hidden block prefix. On
/// an empty line the next line just moves up, prefix and all.
fn join_next_line(text: &str, caret: usize) -> Option<rules::Edit> {
    let n = newline_len_after(text, caret)?;
    if caret == 0 || text.as_bytes()[caret - 1] == b'\n' {
        return None;
    }
    let next = caret + n;
    let content = crate::live::snap_caret(text, next);
    (content > next).then(|| rules::Edit { replace: caret..content, text: String::new(), selection: (caret, caret) })
}

/// ⌘⌫ / ⌥⌫ in Live clear the line's text (or the word before the caret) but keep its hidden
/// block prefix, so a heading stays a heading. At the content start they fall back to removing
/// one prefix level, like Backspace.
fn delete_to_content_start(s: &mut App, whole_line: bool, tx: &mut Tx) -> bool {
    let text = &s.editor.text;
    let (a, b) = s.editor.range();
    if a != b {
        return false;
    }
    let line_start = text[..a].rfind('\n').map_or(0, |i| i + 1);
    let content = crate::live::snap_caret(text, line_start);
    if content == line_start {
        return false;
    }
    if a <= content {
        let Some(edit) = rules::on_backspace(text, (a, a)) else { return false };
        s.apply_edit(edit, tx);
        return true;
    }
    let from = if whole_line {
        content
    } else {
        let before = &text[content..a];
        let trimmed = before.trim_end_matches(|c: char| c.is_whitespace());
        let word = trimmed.rfind(|c: char| c.is_whitespace()).map_or(0, |i| i + trimmed[i..].chars().next().map_or(1, char::len_utf8));
        content + word
    };
    s.apply_edit(rules::Edit { replace: from..a, text: String::new(), selection: (from, from) }, tx);
    true
}

/// Backspace on an empty line right below a rendered block removes that line, so the space under
/// a table or diagram can be closed up without opening the block's source.
fn blank_line_below_block(s: &App, caret: usize) -> Option<rules::Edit> {
    let text = &s.editor.text;
    let (nl, _) = newline_before(text, caret)?;
    let next = newline_len_after(text, caret)?;
    s.live_now().blocks.iter().any(|b| !b.editing && b.source.end == nl).then(|| rules::Edit {
        replace: caret..caret + next,
        text: String::new(),
        selection: (caret, caret),
    })
}

/// Backspace just after a rendered block (or Delete just before it) would remove the whole hidden
/// block in one keystroke; open the block for editing instead. Returns where to put the caret.
fn hidden_block_edge(s: &App, key: &Key, caret: usize) -> Option<usize> {
    let live = s.live_now();
    let len = s.editor.text.len();
    let text = &s.editor.text;
    live.blocks.iter().filter(|b| !b.editing).find_map(|b| match key {
        Key::Backspace if caret == (b.source.end + newline_len_after(text, b.source.end).unwrap_or(1)).min(len) => {
            Some(b.source.end)
        }
        Key::Delete if newline_before(text, b.source.start).is_some_and(|(nl, _)| caret == nl) => Some(b.source.start),
        _ => None,
    })
}

/// Clicks on checkboxes toggle them; ⌘-click opens links.
fn live_press(s: &mut App, press: &InputPress, tx: &mut Tx) -> bool {
    let Some(at) = press.glyph_offset() else { return false };
    let live = s.live_now();
    if let Some(task) = live.tasks.iter().find(|t| t.marker.contains(&at)) {
        s.toggle_task_at(task.marker.start, tx);
        return true;
    }
    if press.mods().cmd
        && let Some((_, url)) = live.links.iter().find(|(r, _)| r.contains(&at))
    {
        if is_web_link(url) {
            let _ = tx.open_url(url);
        }
        return true;
    }
    false
}

/// Notes can come from anywhere (a synced folder, a paste), so ⌘-click only opens web and mail
/// links, never `file:` or app-specific schemes.
fn is_web_link(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| ["http", "https", "mailto"].iter().any(|s| scheme.eq_ignore_ascii_case(s)))
}

fn scroll_slash(s: &App, tx: &mut Tx) {
    if let Some(m) = &s.slash
        && let Some(cmd) = s.slash_matches().get(m.selected)
    {
        tx.scroll_into_view_in("slash-list", format!("slash-{}", cmd.id));
    }
}

fn editor(s: &App, cx: &mut Cx<App>, f: &Flavor) -> El {
    let viewport_h = cx.layout_size("editor-scroll").map_or(300.0, |sz| sz[1]);
    let mut field = text_input(&s.editor, EDITOR)
        .key("editor")
        .label("Note")
        .w_full()
        .wrap()
        .min_h((viewport_h - 40.0).max(60.0))
        .return_inserts_newline(true)
        .color(f.text)
        .caret_color(f.rosewater)
        .selection_color(f.overlay2.alpha(0.3))
        .placeholder("Start writing…   Type / for blocks, # for a heading", f.overlay0)
        .on_edit(|s: &mut App| &mut s.editor)
        .on_input_change(|s: &mut App, tx: &mut Tx| s.edited(tx))
        .on_input_selection(|s: &mut App, _: &mut Tx| {
            s.snap_caret(true);
            s.refresh_slash();
        })
        .on_input_key(editor_key)
        .on_pressing_change(|s: &mut App, down: bool, _: &mut Tx| s.set_pressing(down));
    let field_size = cx.layout_size("editor");
    if s.mode == Mode::Live {
        let live = s.live(f);
        field = field
            .spans(live.spans.clone())
            .line_fills(live.fills.iter().copied())
            .conceal(live.conceal.iter().cloned())
            .replace_ranges(live.replace.iter().cloned())
            .on_input_press(live_press);
        for (i, &at) in live.gaps.iter().enumerate() {
            field = field.line_widget(at, crate::live::BLOCK_GAP, el().key(format!("gap-{i}")));
        }
        for block in &live.blocks {
            if block.editing && matches!(block.kind, BlockKind::Table | BlockKind::Divider) {
                continue;
            }
            let source = &s.editor.text[block.source.clone()];
            let mut widget = widgets::block(block.kind, &block.key, source, block.editing, s.pictures.as_ref(), f);
            if let Some([w, _]) = field_size {
                // Widen to match the code and callout backgrounds, which extend past the text.
                let pad = crate::live::BLOCK_PAD_X;
                widget = widget.w(w + 2.0 * pad).ml(-pad);
            }
            let mut widget = col().w_full().instant_changes().child(widget);
            if !block.editing {
                let at = block.source.start;
                widget = widget.on_press(move |s: &mut App, tx: &mut Tx| s.enter_block(at, tx));
            }
            field = field.line_widget_auto(block.anchor, widget);
        }
        for r in &live.runnables {
            let mut panel = run_panel(s, r, f);
            if let Some([w, _]) = field_size {
                let pad = crate::live::BLOCK_PAD_X;
                panel = panel.w(w + 2.0 * pad).ml(-pad);
            }
            field = field.line_widget_auto(r.anchor, col().w_full().instant_changes().child(panel));
        }
    } else {
        let deco = s.decorations(f);
        field = field.spans(deco.spans.clone()).line_fills(deco.fills.iter().copied());
    }
    col()
        .key("editor-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(col().w_full().max_w(760.0).self_center().px(32.0).pt(10.0).pb(28.0).child(field))
}

const OUTPUT: TextStyle = TextStyle::new(12.5, 420.0).mono().lh(18.0);
/// Taller output scrolls inside its panel instead of pushing the rest of the note away.
const OUTPUT_LINES_MAX: usize = 14;

fn run_chip(key: &str, label: &str, ink: Color, ic: Option<&'static Icon>, f: &Flavor) -> El {
    let mut chip = row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .h(24.0)
        .px(8.0)
        .gap(5.0)
        .radius(6.0)
        .center_y()
        .cursor(rune::Cursor::Pointer)
        .hover_fill(f.surface0)
        .press_fill(f.surface1);
    if let Some(ic) = ic {
        chip = chip.child(icon(ic, 11.0).color(ink));
    }
    chip.child(text(label.to_owned()).font(SMALL).color(ink))
}

/// The bar under a runnable code block: Run / Stop, status, and what the script printed.
fn run_panel(s: &App, r: &Runnable, f: &Flavor) -> El {
    let run = s.runs.get(&r.key);
    let running = run.is_some_and(|run| run.running());
    let key = r.key.clone();
    let toggle = if running {
        run_chip("toggle", "Stop", f.red, Some(&icons::STOP), f)
    } else {
        run_chip("toggle", "Run", f.green, Some(&icons::PLAY), f)
    }
    .fill(f.surface0.alpha(0.45))
    .help_keys(["⌘", "↵"])
    .on_press({
        let key = key.clone();
        move |s: &mut App, _: &mut Tx| {
            if s.runs.get(&key).is_some_and(|r| r.running()) {
                s.stop_run(&key);
            } else {
                s.run_block(&key);
            }
        }
    });
    let mut bar = row().key("bar").w_full().gap(6.0).center_y().child(toggle);
    let Some(run) = run else {
        let hint = text("⌘↵").font(SMALL).color(f.overlay0);
        return col().key(r.key.clone()).w_full().pt(10.0).pb(6.0).child(bar.child(hint));
    };

    let out = run.output();
    let ms = out.elapsed.as_millis();
    let took = if ms < 1000 { format!("{ms} ms") } else { format!("{:.1} s", out.elapsed.as_secs_f64()) };
    let (status, ink) = match &out.status {
        Status::Running => (format!("Running with {}…", out.engine), f.overlay1),
        Status::Exited(0) => (format!("{} · {took}", out.engine), f.overlay1),
        Status::Exited(code) => (format!("Exited with code {code} · {took}"), f.red),
        Status::Killed => (format!("Stopped · {took}"), f.peach),
        Status::Failed(_) => ("Couldn't run".to_owned(), f.red),
    };
    bar = bar.child(text(status).font(SMALL).color(ink)).child(spacer());
    let has_output = !out.lines.is_empty();
    if has_output {
        let key = key.clone();
        bar = bar.child(
            run_chip("copy", "Copy", f.overlay2, None, f).on_press(move |s: &mut App, tx: &mut Tx| s.copy_run(&key, tx)),
        );
    }
    if !running {
        let key = key.clone();
        bar = bar.child(run_chip("clear", "Clear", f.overlay2, None, f).on_press(move |s: &mut App, _: &mut Tx| s.clear_run(&key)));
    }

    let mut body = col().w_full();
    let mut chunk: Option<(bool, String)> = None;
    let flush = |body: El, chunk: Option<(bool, String)>| match chunk {
        Some((stderr, t)) => body.child(text(t).font(OUTPUT).color(if stderr { f.red } else { f.text }).wrap().selectable(true)),
        None => body,
    };
    for line in &out.lines {
        match &mut chunk {
            Some((stderr, t)) if *stderr == line.stderr => {
                t.push('\n');
                t.push_str(&line.text);
            }
            _ => {
                body = flush(body, chunk.take());
                chunk = Some((line.stderr, line.text.clone()));
            }
        }
    }
    body = flush(body, chunk);
    if let Status::Failed(msg) = &out.status {
        body = body.child(text(msg.clone()).font(SMALL).color(f.red).wrap().selectable(true));
    }
    if out.truncated {
        body = body.child(text("Output truncated").font(SMALL).color(f.overlay1).pt(4.0));
    }
    let show_panel = has_output || matches!(out.status, Status::Failed(_));
    let tall = out.lines.len() > OUTPUT_LINES_MAX;
    drop(out);

    let mut root = col().key(r.key.clone()).w_full().pt(10.0).pb(6.0).gap(6.0).child(bar);
    if show_panel {
        let mut panel = col()
            .key("output")
            .w_full()
            .radius(8.0)
            .fill(f.mantle)
            .border(1.0, f.surface0)
            .px(12.0)
            .py(9.0)
            .child(body);
        if tall {
            panel = panel.h(OUTPUT_LINES_MAX as f32 * OUTPUT.line_height + 18.0).scroll(ScrollSpec { stick_bottom: true });
        }
        root = root.child(panel);
    }
    root
}

fn preview(s: &App, f: &Flavor) -> El {
    let k = theme::kit(f);
    let content: El = if s.editor.text.trim().is_empty() {
        col()
            .w_full()
            .pt(40.0)
            .items_center()
            .child(text("Nothing to preview yet").font(UI).color(f.overlay1))
    } else {
        read_blocks(&s.editor.text, s.pictures.as_ref(), f, &k)
    };
    col()
        .key("preview-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(col().w_full().max_w(860.0).self_center().px(30.0).pt(8.0).pb(32.0).child(content))
}

/// The note as Markdown, with callouts drawn by the app: the Markdown widget shows them as
/// plain quotes. `base` maps the widget's task offsets back into the note.
fn read_markdown(key: String, src: &str, pictures: Option<&Pictures>, f: &Flavor, k: &Kit, base: impl Fn(usize) -> usize + 'static) -> El {
    let mut md = Markdown::new(src.to_owned());
    if let Some(p) = pictures.cloned() {
        md = md.images(move |src| p.get(src));
    }
    md
        .key(key)
        .style(theme::markdown_style(f))
        .selectable(true)
        .on_task_tx(move |s: &mut App, _: &str, offset: usize, checked: bool, tx: &mut Tx| {
            s.set_task(base(offset), checked);
            s.schedule_save(tx);
        })
        .build(k)
}

fn read_blocks(text: &str, pictures: Option<&Pictures>, f: &Flavor, k: &Kit) -> El {
    let callouts = live::callouts(text, f);
    if callouts.is_empty() {
        return read_markdown("preview-md".into(), text, pictures, f, k, |at| at);
    }
    let mut doc = col().key("preview-blocks").w_full().gap(READ_BLOCK_GAP);
    let mut parts = 0;
    let mut part = |doc: El, from: usize, to: usize| {
        let src = &text[from..to];
        if src.trim().is_empty() {
            return doc;
        }
        let key = if parts == 0 { "preview-md".to_owned() } else { format!("preview-md-{parts}") };
        parts += 1;
        doc.child(read_markdown(key, src, pictures, f, k, move |o| from + o))
    };
    let mut at = 0;
    for (i, c) in callouts.into_iter().enumerate() {
        doc = part(doc, at, c.source.start);
        at = c.source.end;
        doc = doc.child(read_callout(i, c, pictures, f, k));
    }
    part(doc, at, text.len())
}

const READ_BLOCK_GAP: f32 = 14.0;

fn read_callout(i: usize, c: Callout, pictures: Option<&Pictures>, f: &Flavor, k: &Kit) -> El {
    let title = TextStyle { weight: 650.0, ..theme::markdown_style(f).body_text_style() };
    let mut card = col()
        .key(format!("preview-callout-{i}"))
        .role("note")
        .label(c.title.clone())
        .w_full()
        .gap(4.0)
        .px(16.0)
        .py(12.0)
        .radius(8.0)
        .fill(c.color.alpha(0.12))
        .child(text(format!("{} {}", c.icon, c.title)).font(title).color(c.color).wrap());
    if !c.body.trim().is_empty() {
        let body = c.body.clone();
        card = card.child(read_markdown(format!("preview-callout-body-{i}"), &body, pictures, f, k, move |o| c.note_offset(o)));
    }
    card
}

// ---- slash menu ------------------------------------------------------------------------------

fn keycap(label: &str, f: &Flavor) -> El {
    row()
        .h(20.0)
        .min_w(20.0)
        .px(5.0)
        .radius(5.0)
        .center()
        .fill(f.surface0)
        .border(1.0, f.surface1)
        .child(text(label.to_owned()).font(SMALL).color(f.subtext0))
}

fn keycaps(keys: &[&str], f: &Flavor) -> El {
    row().gap(3.0).children(keys.iter().map(|k| keycap(k, f)))
}

fn icon_tile(glyph: &str, on: bool, f: &Flavor) -> El {
    row()
        .size(30.0, 30.0)
        .radius(7.0)
        .center()
        .fill(if on { f.base } else { f.surface0 })
        .border(1.0, if on { f.mauve.alpha(0.5) } else { f.surface1 })
        .child(text(glyph.to_owned()).font(TextStyle::new(12.0, 600.0).lh(14.0)).color(if on { f.mauve } else { f.subtext0 }))
}

fn slash_menu(s: &App, cx: &mut Cx<App>, f: &Flavor, caret: [f32; 4]) -> El {
    let menu = s.slash.as_ref().expect("slash menu open");
    let matches = s.slash_matches();
    let selected = menu.selected.min(matches.len().saturating_sub(1));
    let wide = cx.window_width() >= 600.0;

    let mut list = col().key("slash-list").w(if wide { 290.0 } else { 300.0 }).max_h(320.0).scroll(ScrollSpec::default()).py(6.0);
    let mut last_group: Option<Group> = None;
    for (i, cmd) in matches.iter().enumerate() {
        if last_group != Some(cmd.group) {
            last_group = Some(cmd.group);
            list = list.child(
                row().h(26.0).px(14.0).pt(6.0).center_y().child(text(cmd.group.label().to_uppercase()).font(CAPS).color(f.overlay1)),
            );
        }
        let on = i == selected;
        list = list.child(
            row()
                .key(format!("slash-{}", cmd.id))
                .role("option")
                .label(cmd.title)
                .h(46.0)
                .mx(6.0)
                .px(8.0)
                .gap(10.0)
                .radius(8.0)
                .center_y()
                .fill(if on { f.mauve.alpha(0.14) } else { Color::TRANSPARENT })
                .child(icon_tile(cmd.icon, on, f))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0)
                        .gap(1.0)
                        .child(text(cmd.title).font(UI_MEDIUM).color(f.text).truncate())
                        .child(text(cmd.subtitle).font(SMALL).color(f.overlay1).truncate()),
                )
                .child(text(cmd.hint).font(TextStyle { family: rune::Family::Mono, ..SMALL }).color(f.overlay0))
                .on_hover(move |s: &mut App| {
                    if let Some(m) = &mut s.slash {
                        m.selected = i;
                    }
                })
                .on_press(move |s: &mut App, tx: &mut Tx| s.slash_apply(i, tx)),
        );
    }

    let footer = row()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .fill(f.mantle)
        .child(keycaps(&["↑", "↓"], f))
        .child(text("Navigate").font(SMALL).color(f.overlay1))
        .child(el().w(6.0))
        .child(keycap("↵", f))
        .child(text("Insert").font(SMALL).color(f.overlay1))
        .child(el().w(6.0))
        .child(keycap("esc", f))
        .child(text("Close").font(SMALL).color(f.overlay1))
        .child(spacer())
        .child(text(format!("{} results", matches.len())).font(SMALL).color(f.overlay0));

    let mut top = row().w_full().child(list);
    if wide && let Some(cmd) = matches.get(selected) {
        top = top.child(el().w(1.0).h_full().fill(f.surface0)).child(slash_preview(cmd, f));
    }
    col()
        .key("slash-menu")
        .preserve_focus_on_press(true)
        .anchored_rect(caret, Side::Bottom, Align::Start, 8.0)
        .anchored_margin(10.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(f.mantle)
        .border(1.0, f.surface1)
        .shadow(12.0, 36.0, Color::BLACK.alpha(if f.dark { 0.45 } else { 0.18 }))
        .child(top.fill(f.base))
        .child(el().h(1.0).w_full().fill(f.surface0))
        .child(footer)
}

fn slash_preview(cmd: &slash::Command, f: &Flavor) -> El {
    let k = theme::kit(f);
    let snippet = cmd.snippet.replace("$0", "").replace("{{date}}", &slash::today());
    let code = text(snippet.trim_end().to_owned())
        .font(TextStyle { family: rune::Family::Mono, ..TextStyle::new(11.5, 420.0).lh(16.0) })
        .color(f.subtext1)
        .wrap();
    let render_src = cmd.preview();
    col()
        .key("slash-preview")
        .w(290.0)
        .max_h(320.0)
        .scroll(ScrollSpec::default())
        .padding(16.0)
        .gap(8.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(text(cmd.title).font(TextStyle::new(15.0, 650.0).lh(20.0)).color(f.text))
                .child(row().h(20.0).px(6.0).radius(5.0).center().fill(f.surface0).child(text(cmd.hint).font(SMALL).color(f.subtext0))),
        )
        .child(text(cmd.description).font(UI).color(f.subtext0).wrap())
        .child(text("INSERTS").font(CAPS).color(f.overlay1).mt(4.0))
        .child(col().w_full().padding(10.0).radius(8.0).fill(f.mantle).border(1.0, f.surface0).child(code))
        .child(text("RENDERS AS").font(CAPS).color(f.overlay1).mt(4.0))
        .child(
            col()
                .key(format!("slash-render-{}", cmd.id))
                .w_full()
                .padding(10.0)
                .radius(8.0)
                .border(1.0, f.surface0)
                .child(Markdown::new(render_src).key(format!("slash-md-{}", cmd.id)).style(theme::markdown_style(f)).build(&k)),
        )
}

// ---- overlays: palette & browser -------------------------------------------------------------

fn scrim(f: &Flavor, card: El) -> El {
    el()
        .key("scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(if f.dark { 0.35 } else { 0.12 }))
        .pt(TITLEBAR_H + 4.0)
        .px(16.0)
        .justify_center()
        .items_start()
        .child(card)
}

fn overlay_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match ev.key {
        Key::Down => s.overlay_move(1, tx),
        Key::Up => s.overlay_move(-1, tx),
        Key::Enter => s.overlay_activate(tx),
        Key::Escape => s.close_overlay(tx),
        Key::Backspace if ev.mods.cmd && s.overlay == Overlay::Browse => {
            if let Some(&i) = s.browse_list().get(s.picked) {
                let id = s.notes[i].id.clone();
                s.delete_note(&id, tx);
            }
        }
        _ => return false,
    }
    true
}

fn card(f: &Flavor, key: &str, placeholder: &str, s: &App) -> El {
    let field = text_input(&s.query, QUERY)
        .key("overlay-query")
        .label(placeholder.to_owned())
        .single_line()
        .grow(1.0)
        .color(f.text)
        .caret_color(f.rosewater)
        .selection_color(f.overlay2.alpha(0.3))
        .placeholder(placeholder.to_owned(), f.overlay0)
        .on_edit(|s: &mut App| &mut s.query)
        .on_input_change(|s: &mut App, _: &mut Tx| s.picked = 0)
        .on_input_key(overlay_key);
    col()
        .key(key.to_owned())
        .role("dialog")
        .label(placeholder.to_owned())
        .modal_tx(true, |s: &mut App, tx: &mut Tx| s.close_overlay(tx))
        .w_full()
        .max_w(520.0)
        .max_h(440.0)
        .radius(14.0)
        .clip_rounded(14.0)
        .fill(f.mantle)
        .border(1.0, f.surface1)
        .shadow(14.0, 40.0, Color::BLACK.alpha(if f.dark { 0.5 } else { 0.2 }))
        .child(
            row()
                .h(52.0)
                .px(16.0)
                .gap(10.0)
                .center_y()
                .child(icon(&icons::SEARCH, 16.0).color(f.overlay1))
                .child(field),
        )
        .child(el().h(1.0).w_full().fill(f.surface0))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    NewNote,
    Duplicate,
    Browse,
    InsertBlock,
    ToggleFloat,
    Settings,
    Live,
    Source,
    Read,
    CopyMarkdown,
    Reveal,
    Delete,
    TouchId,
}

struct ActionInfo {
    action: Action,
    title: &'static str,
    icon: &'static Icon,
    keys: &'static [&'static str],
    section: u8,
}

const ACTIONS: &[ActionInfo] = &[
    ActionInfo { action: Action::NewNote, title: "New Note", icon: &icons::PLUS, keys: &["⌘", "N"], section: 0 },
    ActionInfo { action: Action::Duplicate, title: "Duplicate Note", icon: &icons::DUPLICATE, keys: &["⌘", "D"], section: 0 },
    ActionInfo { action: Action::Browse, title: "Browse Notes", icon: &icons::NOTES, keys: &["⌘", "P"], section: 0 },
    ActionInfo { action: Action::InsertBlock, title: "Insert Block…", icon: &icons::SLASH, keys: &["/"], section: 1 },
    ActionInfo { action: Action::ToggleFloat, title: "Toggle Floating Window", icon: &icons::FLOAT, keys: &["⇧", "⌘", "F"], section: 1 },
    ActionInfo { action: Action::Settings, title: "Settings…", icon: &icons::SETTINGS, keys: &["⌘", ","], section: 1 },
    ActionInfo { action: Action::Live, title: "Live Editing", icon: &icons::TYPE, keys: &["⌘", "1"], section: 1 },
    ActionInfo { action: Action::Source, title: "Edit Markdown Source", icon: &icons::SPLIT, keys: &["⌘", "2"], section: 1 },
    ActionInfo { action: Action::Read, title: "Reading View", icon: &icons::EYE, keys: &["⌘", "3"], section: 1 },
    ActionInfo { action: Action::CopyMarkdown, title: "Copy Note as Markdown", icon: &icons::COPY, keys: &["⇧", "⌘", "C"], section: 2 },
    ActionInfo { action: Action::Reveal, title: "Reveal in Finder", icon: &icons::FOLDER, keys: &["⇧", "⌘", "R"], section: 2 },
    ActionInfo { action: Action::Delete, title: "Delete Note", icon: &icons::TRASH, keys: &["⇧", "⌘", "⌫"], section: 2 },
    ActionInfo { action: Action::TouchId, title: "Touch ID Unlock", icon: &icons::FINGERPRINT, keys: &[], section: 3 },
];

fn fuzzy(hay: &str, needle: &str) -> bool {
    let mut chars = hay.chars().flat_map(char::to_lowercase);
    needle.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).all(|n| chars.any(|h| h == n))
}

fn action_title(s: &App, a: &ActionInfo) -> &'static str {
    match a.action {
        Action::ToggleFloat if s.settings.floating => "Stop Floating",
        Action::ToggleFloat => "Float on Top",
        Action::TouchId => s.touch_id_title().unwrap_or(a.title),
        _ => a.title,
    }
}

fn palette_matches(s: &App, query: &str) -> Vec<&'static ActionInfo> {
    let q = query.trim();
    let mut out: Vec<&ActionInfo> = ACTIONS
        .iter()
        .filter(|a| app::DESKTOP || !matches!(a.action, Action::ToggleFloat | Action::Reveal))
        .filter(|a| a.action != Action::TouchId || s.touch_id_title().is_some())
        .filter(|a| q.is_empty() || fuzzy(a.title, q) || fuzzy(action_title(s, a), q))
        .collect();
    if !q.is_empty() {
        let ql = q.to_lowercase();
        out.sort_by_key(|a| ![a.title, action_title(s, a)].iter().any(|t| t.to_lowercase().contains(&ql)));
    }
    out
}

pub fn run_action(s: &mut App, action: Action, tx: &mut Tx) {
    match action {
        Action::NewNote => s.new_note(tx),
        Action::Duplicate => s.duplicate_note(tx),
        Action::Browse => {
            s.overlay = Overlay::None;
            s.open_overlay(Overlay::Browse, tx);
        }
        Action::InsertBlock => s.insert_block(tx),
        Action::ToggleFloat => s.toggle_floating(tx),
        Action::Settings => s.open_settings(tx),
        Action::Live => s.set_mode(Mode::Live, tx),
        Action::Source => s.set_mode(Mode::Source, tx),
        Action::Read => s.set_mode(Mode::Read, tx),
        Action::CopyMarkdown => s.copy_markdown(tx),
        Action::Reveal => s.reveal(tx),
        Action::TouchId => s.toggle_touch_id(tx),
        Action::Delete => {
            let id = s.current_note().id.clone();
            s.close_overlay(tx);
            s.delete_note(&id, tx);
        }
    }
}

impl App {
    fn overlay_len(&self) -> usize {
        match self.overlay {
            Overlay::Palette => palette_matches(self, &self.query.text).len(),
            Overlay::Browse => self.browse_list().len(),
            Overlay::None => 0,
        }
    }

    fn overlay_move(&mut self, delta: isize, tx: &mut Tx) {
        let n = self.overlay_len();
        if n == 0 {
            return;
        }
        self.picked = (self.picked as isize + delta).rem_euclid(n as isize) as usize;
        tx.scroll_into_view_in("overlay-list", format!("item-{}", self.picked));
    }

    fn overlay_activate(&mut self, tx: &mut Tx) {
        match self.overlay {
            Overlay::Palette => {
                if let Some(a) = palette_matches(self, &self.query.text).get(self.picked) {
                    run_action(self, a.action, tx);
                }
            }
            Overlay::Browse => {
                if let Some(&i) = self.browse_list().get(self.picked) {
                    let id = self.notes[i].id.clone();
                    self.open_note(&id, tx);
                }
            }
            Overlay::None => {}
        }
    }
}

fn palette(s: &App, f: &Flavor) -> El {
    let matches = palette_matches(s, &s.query.text);
    let mut list = col().key("overlay-list").w_full().shrink().min_h(0.0).scroll(ScrollSpec::default()).py(6.0);
    let mut last = None;
    for (i, a) in matches.iter().enumerate() {
        if last.is_some_and(|l| l != a.section) {
            list = list.child(el().h(1.0).mx(12.0).my(5.0).fill(f.surface0));
        }
        last = Some(a.section);
        let on = i == s.picked;
        let title = action_title(s, a);
        let action = a.action;
        list = list.child(
            row()
                .key(format!("item-{i}"))
                .role("option")
                .label(title)
                .h(40.0)
                .mx(6.0)
                .px(10.0)
                .gap(12.0)
                .radius(8.0)
                .center_y()
                .fill(if on { f.surface0 } else { Color::TRANSPARENT })
                .child(icon(a.icon, 16.0).color(if on { f.mauve } else { f.subtext0 }))
                .child(text(title).font(TextStyle::new(14.0, 450.0).lh(19.0)).color(f.text).grow(1.0).truncate())
                .child(keycaps(a.keys, f))
                .on_hover(move |s: &mut App| s.picked = i)
                .on_press(move |s: &mut App, tx: &mut Tx| run_action(s, action, tx)),
        );
    }
    if matches.is_empty() {
        list = list.child(row().h(60.0).justify_center().center_y().child(text("No matching actions").font(UI).color(f.overlay1)));
    }
    card(f, "palette", "Search for actions…", s).child(list)
}

fn ago(unix: u64) -> String {
    let secs = crate::app::now_unix().saturating_sub(unix);
    let unit = |n: u64, w: &str| if n == 1 { format!("1 {w} ago") } else { format!("{n} {w}s ago") };
    match secs {
        0..60 => "just now".into(),
        60..3600 => unit(secs / 60, "minute"),
        3600..86_400 => unit(secs / 3600, "hour"),
        86_400..604_800 => unit(secs / 86_400, "day"),
        604_800..2_592_000 => unit(secs / 604_800, "week"),
        2_592_000..31_536_000 => unit(secs / 2_592_000, "month"),
        _ => unit(secs / 31_536_000, "year"),
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn browser(s: &App, f: &Flavor) -> El {
    let list_idx = s.browse_list();
    let visible = s.notes.iter().enumerate().filter(|(i, n)| *i == s.current || !n.body.trim().is_empty()).count();
    let mut header = row()
        .h(34.0)
        .px(18.0)
        .center_y()
        .child(text("Notes").font(UI_MEDIUM).color(f.subtext0))
        .child(spacer())
        .child(text(format!("{}/{} Notes", list_idx.len(), visible)).font(UI).color(f.overlay1));
    if app::DESKTOP {
        header = header.child(el().w(8.0)).child(
            row()
                .key("notes-folder")
                .role("button")
                .label("Reveal notes folder")
                .size(22.0, 22.0)
                .radius(11.0)
                .center()
                .hover_fill(f.surface0)
                .child(icon(&icons::INFO, 15.0).color(f.overlay1))
                .help(format!("Notes are Markdown files in {}", store::notes_dir().display()))
                .on_press(|s: &mut App, tx: &mut Tx| s.reveal(tx)),
        );
    }
    let mut list = col().key("overlay-list").w_full().shrink().min_h(0.0).scroll(ScrollSpec::default()).pb(6.0);
    for (row_i, &i) in list_idx.iter().enumerate() {
        let note = &s.notes[i];
        let body = s.body_of(i);
        let on = row_i == s.picked;
        let pinned = s.is_pinned(&note.id);
        let chars = body.chars().count();
        let meta = if i == s.current {
            format!("Current • {} Characters", thousands(chars))
        } else {
            format!("Opened {} • {} Characters", ago(note.opened.max(1)), thousands(chars))
        };
        let id = note.id.clone();
        let mut sub = row().gap(6.0).center_y();
        if i == s.current {
            sub = sub.child(el().size(7.0, 7.0).radius(3.5).fill(f.red));
        } else if pinned {
            sub = sub.child(icon(&icons::PIN, 11.0).color(f.mauve));
        }
        let sub = sub.child(text(meta).font(UI).color(f.overlay1).truncate());
        let (pin_id, del_id, open_id) = (id.clone(), id.clone(), id);
        let mut r = row()
            .key(format!("item-{row_i}"))
            .role("option")
            .label(store::title_of(body))
            .h(58.0)
            .mx(6.0)
            .px(12.0)
            .gap(8.0)
            .radius(9.0)
            .center_y()
            .fill(if on { f.surface0 } else { Color::TRANSPARENT })
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(3.0)
                    .child(text(store::title_of(body)).font(ROW_TITLE).color(f.text).truncate())
                    .child(sub),
            )
            .on_hover(move |s: &mut App| s.picked = row_i)
            .on_press(move |s: &mut App, tx: &mut Tx| s.open_note(&open_id, tx));
        if on {
            r = r
                .child(
                    icon_button(&format!("pin-{row_i}"), &icons::PIN, if pinned { "Unpin" } else { "Pin" }, &[], pinned, f)
                        .on_press(move |s: &mut App| s.toggle_pin(&pin_id)),
                )
                .child(
                    icon_button(&format!("delete-{row_i}"), &icons::TRASH, "Delete Note", &["⌘", "⌫"], false, f)
                        .on_press(move |s: &mut App, tx: &mut Tx| s.delete_note(&del_id, tx)),
                );
        }
        list = list.child(r);
    }
    if list_idx.is_empty() {
        list = list.child(row().h(60.0).justify_center().center_y().child(text("No notes found").font(UI).color(f.overlay1)));
    }
    card(f, "browser", "Search for notes…", s).child(header).child(list)
}

// ---- settings window --------------------------------------------------------------------------

pub const SETTINGS_WINDOW: &str = "settings";
pub const SETTINGS_SIZE: (f32, f32) = (720.0, 640.0);
/// Six cards and their gaps fit the page at the default window width, so a family stays on one row.
const CARD_W: f32 = 96.0;
const CARD_GAP: f32 = 10.0;
const CARD_PREVIEW_H: f32 = 62.0;
const SETTINGS_PAD: f32 = 28.0;
const SECTION: TextStyle = TextStyle::new(11.0, 650.0).lh(14.0).tracking(0.7);
const SETTING: TextStyle = TextStyle::new(14.0, 520.0).lh(19.0);

/// A miniature note in `v`'s colours: window dots, a heading, and a few lines of code.
fn theme_mock(v: &Flavor, w: f32) -> El {
    let inner = w - 14.0;
    let bar = |ink: Color, frac: f32, h: f32| el().w((inner * frac).round()).h(h).radius(h / 2.0).fill(ink);
    let line = |a: (Color, f32), b: (Color, f32)| row().gap(3.0).child(bar(a.0, a.1, 3.0)).child(bar(b.0, b.1, 3.0));
    col()
        .w(w)
        .h_full()
        .fill(v.base)
        .px(7.0)
        .py(7.0)
        .gap(5.0)
        .child(row().gap(3.0).children([v.red, v.yellow, v.green].map(|c| el().size(4.0, 4.0).radius(2.0).fill(c))))
        .child(bar(v.text, 0.6, 5.0))
        .child(line((v.mauve, 0.22), (v.green, 0.5)))
        .child(line((v.blue, 0.38), (v.peach, 0.18)))
        .child(line((v.overlay1, 0.3), (v.yellow, 0.34)))
}

fn theme_card(c: theme::Choice, selected: bool, f: &Flavor) -> El {
    let id = c.id();
    let variants = c.swatches();
    let half = (CARD_W - 4.0) / variants.len() as f32;
    let preview = row()
        .w(CARD_W)
        .h(CARD_PREVIEW_H)
        .radius(8.0)
        .clip_rounded(8.0)
        .border(if selected { 2.0 } else { 1.0 }, if selected { f.mauve } else { f.surface1 })
        .padding(2.0)
        .child(
            row()
                .w_full()
                .h_full()
                .radius(6.0)
                .clip_rounded(6.0)
                .children(variants.into_iter().map(|v| theme_mock(v, half))),
        );
    let label = row()
        .gap(5.0)
        .center_y()
        .child(text(c.short()).font(TextStyle::new(12.5, 550.0).lh(17.0)).color(f.text).truncate())
        .child(if selected { icon(&icons::CHECK, 13.0).color(f.mauve) } else { el() });
    col()
        .key(format!("theme-{id}"))
        .role("radio")
        .label(c.title())
        .a11y_selected(selected)
        .focusable(true)
        .w(CARD_W)
        .gap(6.0)
        .child(preview)
        .child(col().px(2.0).child(label).child(text(c.detail()).font(SMALL).color(f.overlay1).truncate()))
        .help(c.title())
        .on_press(move |s: &mut App| s.set_theme(id))
}

fn theme_setting(s: &App, f: &Flavor) -> El {
    let saved = theme::canonical(&s.settings.theme);
    let mut families = col().w_full().gap(18.0);
    for fam in theme::FAMILIES {
        let cards = theme::choices().into_iter().filter(|c| c.family().id == fam.id).map(|c| theme_card(c, c.id() == saved, f));
        families = families.child(
            col()
                .key(format!("family-{}", fam.id))
                .w_full()
                .gap(8.0)
                .child(text(fam.name).font(UI).color(f.subtext0))
                .child(row().w_full().flex_wrap().gap(CARD_GAP).children(cards)),
        );
    }
    col()
        .w_full()
        .gap(14.0)
        .child(
            col()
                .gap(3.0)
                .child(text("Theme").font(SETTING).color(f.text))
                .child(text("Auto switches between a theme's light and dark versions with your system appearance.").font(UI).color(f.overlay1).wrap()),
        )
        .child(families)
}

fn setting_row(title: &str, detail: El, control: El, f: &Flavor) -> El {
    row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(col().grow(1.0).shrink().min_w(0.0).gap(3.0).child(text(title.to_owned()).font(SETTING).color(f.text)).child(detail))
        .child(control)
}

fn section(key: &str, title: &str, body: El, f: &Flavor) -> El {
    col().key(key.to_owned()).w_full().gap(12.0).child(text(title.to_uppercase()).font(SECTION).color(f.overlay1)).child(body)
}

fn group(body: El, f: &Flavor) -> El {
    col().w_full().padding(16.0).radius(12.0).fill(f.mantle).border(1.0, f.surface0).child(body)
}

fn small_button(key: &str, label: &str, busy: bool, f: &Flavor) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .label(label.to_owned())
        .focusable(!busy)
        .h(28.0)
        .px(12.0)
        .radius(7.0)
        .center()
        .fill(f.surface0)
        .hover_fill(if busy { f.surface0 } else { f.surface1 })
        .press_fill(f.surface2)
        .child(text(label.to_owned()).font(UI).color(if busy { f.overlay1 } else { f.text }))
}

#[cfg(not(target_arch = "wasm32"))]
fn link_field(
    key: &str,
    edit: &TextEdit,
    label: &str,
    f: &Flavor,
    access: impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit + 'static,
) -> El {
    let mut input = text_input(edit, UI)
        .key(key.to_owned())
        .label(label.to_owned())
        .single_line()
        .grow(1.0)
        .color(f.text)
        .caret_color(f.rosewater)
        .selection_color(f.overlay2.alpha(0.3))
        .placeholder(label.to_owned(), f.overlay0)
        .on_edit(access)
        .on_submit(|s: &mut App, _: &mut Tx| s.link_submit());
    if edit.is_secure() {
        input = input.secure();
    }
    row()
        .w_full()
        .h(34.0)
        .px(10.0)
        .radius(7.0)
        .center_y()
        .fill(f.base)
        .border(1.0, f.surface1)
        .child(input)
}

fn sync_setting(s: &App, f: &Flavor) -> El {
    let status = s.sync_status();
    #[cfg(not(target_arch = "wasm32"))]
    if s.settings.sync_url.is_none() {
        let busy = s.link.busy();
        let label = if busy { "Connecting…" } else { "Turn on sync" };
        let mut form = col()
            .w_full()
            .gap(10.0)
            .child(
                col().gap(3.0).child(text("Sync with the web version").font(SETTING).color(f.text)).child(
                    text(
                        "Enter the web version's address and the passphrase you chose there. Notes are \
                         encrypted before they leave this Mac, and the key is kept in your Keychain.",
                    )
                    .font(UI)
                    .color(f.overlay1)
                    .wrap(),
                ),
            )
            .child(link_field("sync-url", &s.link.url, "notes.example.workers.dev", f, |s| &mut s.link.url))
            .child(link_field("sync-pass", &s.link.pass, "Passphrase", f, |s| &mut s.link.pass));
        if let Some(error) = &s.link.error {
            form = form.child(text(error.clone()).key("sync-error").font(SMALL).color(f.red).wrap());
        }
        let submit = small_button("sync-on", label, busy, f).on_press(|s: &mut App, _: &mut Tx| s.link_submit());
        return form.child(row().w_full().child(spacer()).child(submit));
    }
    let detail = match &s.settings.sync_url {
        Some(url) => format!("{status} · {}", url.trim_start_matches("https://")),
        None => status,
    };
    let detail = text(detail).key("sync-status").font(UI).color(f.overlay1).wrap();
    #[cfg(not(target_arch = "wasm32"))]
    let control = small_button("sync-off", "Turn off", false, f).on_press(|s: &mut App, tx: &mut Tx| s.unlink(tx));
    #[cfg(target_arch = "wasm32")]
    let control = el();
    setting_row("Sync", detail, control, f)
}

fn settings_page(s: &App, f: &Flavor) -> El {
    let k = theme::kit(f);
    let floating = setting_row(
        "Float on Top",
        text("Keep the note window above other apps, on every Space and over full-screen apps.").font(UI).color(f.overlay1).wrap(),
        Switch::new(s.settings.floating)
            .key("setting-floating")
            .label("Float on Top")
            .hide_label()
            .track_on_color(f.mauve)
            .on_toggle(|s: &mut App| s.set_floating(!s.settings.floating))
            .build(&k),
        f,
    );
    let folder = store::notes_dir();
    let reveal = small_button("setting-reveal", "Reveal", false, f).label("Reveal notes folder").on_press(|_: &mut App, tx: &mut Tx| {
        tx.reveal_path(store::notes_dir()).ok();
    });
    let notes = setting_row(
        "Notes folder",
        text(folder.display().to_string()).key("setting-folder").font(SMALL).color(f.overlay1).truncate(),
        reveal,
        f,
    );
    let mut sections = col()
        .w_full()
        .px(SETTINGS_PAD)
        .pt(8.0)
        .pb(32.0)
        .gap(28.0)
        .child(section("settings-appearance", "Appearance", theme_setting(s, f), f));
    if app::DESKTOP {
        sections = sections
            .child(section("settings-window", "Window", group(floating, f), f))
            .child(section("settings-notes", "Notes", group(notes, f), f));
    }
    sections = sections.child(section("settings-sync", "Sync", group(sync_setting(s, f), f), f));

    let body = col()
        .key("settings")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(sections);
    col().key("settings-page").role("region").label("Settings").w_full().grow(1.0).min_h(0.0).child(body)
}

fn settings_titlebar(cx: &mut Cx<App>, f: &Flavor) -> El {
    let insets = cx.chrome_insets();
    row()
        .key("settings-titlebar")
        .h(TITLEBAR_H)
        .w_full()
        .pl(insets.leading.max(12.0))
        .pr(insets.trailing.max(10.0))
        .center()
        .window_drag()
        .child(text("Settings").font(TITLE).color(f.subtext1))
}

/// The settings window's view, drawn from the same state as the note window.
pub fn settings_view(s: &App, cx: &mut Cx<App>) -> El {
    let f = s.flavor(cx.system_dark());
    app::sync_color_scheme(&s.settings.theme);
    col()
        .key("settings-root")
        .w_full()
        .h_full()
        .fill(f.base)
        .child(settings_titlebar(cx, f))
        .child(settings_page(s, f))
}

fn settings_key(_: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let close = ev.key == Key::Escape || (ev.mods.cmd && !ev.mods.shift && ev.key == Key::Command('w'));
    if close {
        tx.close_window();
    }
    close
}

pub fn settings_window(scheme: ColorScheme) -> SharedWindowSpec<App> {
    SharedWindowSpec::new(SETTINGS_WINDOW, "Settings", SETTINGS_SIZE, settings_view)
        .min_size((480.0, 360.0))
        .titlebar(Titlebar::new(TITLEBAR_H))
        .color_scheme(scheme)
        .on_key_capture(settings_key)
}
