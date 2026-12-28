use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::app::{App, Mode, Overlay};
use crate::{demo, ui};

fn scene(name: &str) -> App {
    let mut s = App::init();
    let (_, f) = demo::SCENES.iter().find(|(n, _)| *n == name).expect("scene");
    f(&mut s);
    s
}

fn runtime(s: App) -> Runtime<App> {
    let mut rt = Runtime::new(s, ui::view, (760.0, 560.0), Env { system_dark: true, scale: 2.0 });
    rt.frame(0.0);
    rt
}

fn step(rt: &mut Runtime<App>, t: &mut f64) {
    *t += 1.0 / 60.0;
    rt.frame(*t);
}

fn typ(rt: &mut Runtime<App>, t: &mut f64, s: &str) {
    for c in s.chars() {
        rt.key(KeyEvent { key: Key::Text(c.to_string()), mods: Mods::NONE });
        step(rt, t);
    }
}

fn press(rt: &mut Runtime<App>, t: &mut f64, key: Key) {
    rt.key(KeyEvent { key, mods: Mods::NONE });
    step(rt, t);
}

fn focused_empty_note() -> (Runtime<App>, f64) {
    let mut rt = runtime(scene("empty"));
    let mut t = 0.0;
    rt.click("editor");
    step(&mut rt, &mut t);
    (rt, t)
}

#[test]
fn typing_slash_opens_the_menu_and_enter_inserts_a_table() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "# Goals\n\n/");
    assert!(rt.state.slash.is_some(), "menu opens on /");
    assert!(rt.find("slash-menu").is_some(), "menu is drawn");
    typ(&mut rt, &mut t, "tab");
    assert_eq!(rt.state.slash_matches()[0].id, "table");
    press(&mut rt, &mut t, Key::Enter);
    let text = rt.state.editor.text.clone();
    assert!(text.starts_with("# Goals\n\n| Column | Column | Column |\n| ------ |"), "{text:?}");
    assert!(!text.contains("/tab"));
    assert!(rt.state.slash.is_none());
    assert!(rt.state.dirty);
    assert!(text.as_bytes().get(rt.state.editor.range().0) == Some(&b' '), "caret lands in the first cell");
}

#[test]
fn arrows_move_the_selection_and_escape_dismisses_until_retyped() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "/");
    press(&mut rt, &mut t, Key::Down);
    press(&mut rt, &mut t, Key::Down);
    assert_eq!(rt.state.slash.as_ref().unwrap().selected, 2);
    press(&mut rt, &mut t, Key::Escape);
    assert!(rt.state.slash.is_none());
    typ(&mut rt, &mut t, "h");
    assert!(rt.state.slash.is_none(), "stays dismissed for the same /");
    typ(&mut rt, &mut t, " /");
    assert!(rt.state.slash.is_some(), "a new / opens it again");
}

#[test]
fn slash_inside_a_word_or_code_fence_does_not_open() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "and/or");
    assert!(rt.state.slash.is_none());
    typ(&mut rt, &mut t, "\n```\n/");
    assert!(rt.state.slash.is_none());
}

#[test]
fn mermaid_block_inserts_a_fence() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "/flowchart");
    press(&mut rt, &mut t, Key::Enter);
    assert!(rt.state.editor.text.starts_with("```mermaid\nflowchart"), "{:?}", rt.state.editor.text);
    assert!(rt.state.editor.text.trim_end().ends_with("```"));
}

#[test]
fn window_title_follows_the_note() {
    let s = scene("welcome");
    assert_eq!(s.window_title(), "Welcome to Markdown Note");
    let s = scene("empty");
    assert_eq!(s.window_title(), "Markdown Note");
    let mut s = scene("empty");
    s.editor.replace_text("```\ncode only\n```\n---\n".to_owned());
    assert_eq!(s.window_title(), "code only");
}

#[test]
fn preview_task_toggle_edits_the_source() {
    let mut s = scene("welcome");
    let at = s.editor.text.find("- [ ]").unwrap() + 2;
    s.set_task(at, true);
    assert_eq!(&s.editor.text[at..at + 3], "[x]");
    s.set_task(at, false);
    assert_eq!(&s.editor.text[at..at + 3], "[ ]");
    s.set_mode_quiet(Mode::Read);
    let rt = runtime(s);
    assert!(rt.find("preview-md").is_some());
}

#[test]
fn notes_new_switch_and_delete() {
    let mut rt = runtime(scene("welcome"));
    let mut t = 0.0;
    let before = rt.state.notes.len();
    rt.click("new-note");
    step(&mut rt, &mut t);
    assert_eq!(rt.state.notes.len(), before + 1);
    assert!(rt.state.editor.text.is_empty());
    rt.click("open-browse");
    step(&mut rt, &mut t);
    assert_eq!(rt.state.overlay, Overlay::Browse);
    let docker = rt.state.notes.iter().position(|n| n.id == "docker").unwrap();
    let row = rt.state.browse_list().iter().position(|&i| i == docker).unwrap();
    rt.click(&format!("item-{row}"));
    step(&mut rt, &mut t);
    assert_eq!(rt.state.overlay, Overlay::None);
    assert_eq!(rt.state.current_note().id, "docker");
    assert_eq!(rt.state.notes.len(), before, "the empty new note was dropped on leaving it");
    let id = rt.state.current_note().id.clone();
    rt.update(move |s, tx| s.delete_note(&id, tx));
    step(&mut rt, &mut t);
    assert_eq!(rt.state.notes.len(), before - 1);
    assert!(rt.state.notes.iter().all(|n| n.id != "docker"));
}

#[test]
fn palette_filters_and_runs_actions() {
    let mut rt = runtime(scene("palette"));
    let mut t = 0.0;
    rt.state.query.focused = true;
    step(&mut rt, &mut t);
    rt.click("overlay-query");
    step(&mut rt, &mut t);
    typ(&mut rt, &mut t, "source");
    press(&mut rt, &mut t, Key::Enter);
    assert_eq!(rt.state.mode, Mode::Source);
    assert_eq!(rt.state.overlay, Overlay::None);
}

#[test]
fn live_heading_hides_its_marker_as_you_type() {
    let (mut rt, mut t) = focused_empty_note();
    assert_eq!(rt.state.mode, Mode::Live);
    typ(&mut rt, &mut t, "## Plan");
    assert_eq!(rt.state.editor.text, "## Plan");
    let live = rt.state.live_now();
    assert!(live.conceal.iter().any(|r| r.start == 0 && r.end >= 3), "{:?}", live.conceal);
}

#[test]
fn live_enter_continues_lists_and_exits_on_an_empty_item() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "- milk");
    press(&mut rt, &mut t, Key::Enter);
    typ(&mut rt, &mut t, "eggs");
    assert_eq!(rt.state.editor.text, "- milk\n- eggs");
    press(&mut rt, &mut t, Key::Enter);
    press(&mut rt, &mut t, Key::Enter);
    assert!(!rt.state.editor.text.ends_with("- "), "{:?}", rt.state.editor.text);
}

#[test]
fn live_backspace_at_content_start_turns_a_heading_into_text() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "# Hi");
    rt.update(|s, _| s.editor.set_caret(2));
    step(&mut rt, &mut t);
    press(&mut rt, &mut t, Key::Backspace);
    assert_eq!(rt.state.editor.text, "Hi");
}

#[test]
fn live_checkbox_toggle_keeps_the_caret() {
    let mut s = scene("empty");
    s.editor.replace_text("- [ ] call mum");
    s.editor.set_caret(14);
    let mut rt = runtime(s);
    rt.update(|s, tx| s.toggle_task_at(2, tx));
    rt.frame(0.1);
    assert_eq!(rt.state.editor.text, "- [x] call mum");
    assert_eq!(rt.state.editor.range(), (14, 14));
    let live = rt.state.live_now();
    assert!(live.tasks.first().is_some_and(|t| t.checked));
}

#[test]
fn live_table_renders_as_a_widget_until_the_caret_enters_it() {
    let mut s = scene("empty");
    let doc = "# T\n\n| a | b |\n| - | - |\n| 1 | 2 |\n\nafter";
    s.editor.replace_text(doc);
    s.editor.set_caret(doc.len());
    let mut rt = runtime(s);
    rt.frame(0.1);
    let key = rt.state.live_now().blocks.first().map(|b| b.key.clone()).expect("table block");
    assert!(rt.find(&key).is_some(), "table widget drawn");
    let start = doc.find('|').unwrap();
    rt.update(move |s, tx| s.enter_block(start + 2, tx));
    rt.frame(0.2);
    assert!(rt.state.live_now().blocks.first().is_some_and(|b| b.editing));
    assert!(rt.find(&key).is_none(), "source shown instead");
}

#[test]
fn overlay_after_a_rendered_table_is_removed() {
    let mut rt = runtime(scene("welcome"));
    let mut t = 0.0;
    rt.update(|s, tx| s.new_note(tx));
    step(&mut rt, &mut t);
    rt.update(|s, tx| s.open_overlay(Overlay::Palette, tx));
    step(&mut rt, &mut t);
    rt.update(|s, tx| s.close_overlay(tx));
    step(&mut rt, &mut t);
    assert_eq!(rt.state.overlay, Overlay::None);
}

fn live_doc(doc: &str, caret: usize) -> (Runtime<App>, f64) {
    let mut s = scene("empty");
    s.editor.replace_text(doc);
    s.editor.set_caret(caret);
    s.rev += 1;
    let mut rt = runtime(s);
    let mut t = 0.0;
    rt.click("editor");
    step(&mut rt, &mut t);
    rt.update(move |s, _| s.editor.set_caret(caret));
    step(&mut rt, &mut t);
    (rt, t)
}

fn settings_runtime(s: App) -> Runtime<App> {
    let mut rt = Runtime::new(s, ui::settings_view, ui::SETTINGS_SIZE, Env { system_dark: true, scale: 2.0 });
    rt.frame(0.0);
    rt
}

/// The whole app, so `Tx::open_shared_window` really opens the settings window.
fn app_runtime(name: &str) -> Runtime<App> {
    let size = (760.0, 560.0);
    let spec = rune::AppSpec::new("Untitled", size, App::init, ui::view);
    let mut rt = rune::App::new(spec).headless_runtime(size, Env { system_dark: true, scale: 2.0 });
    let (_, f) = *demo::SCENES.iter().find(|(n, _)| *n == name).expect("scene");
    rt.update(move |s, _| f(s));
    rt.frame(0.0);
    rt
}

fn click_in_settings(rt: &mut Runtime<App>, t: &mut f64, key: &str) {
    let k = key.to_owned();
    rt.update(move |_, tx| tx.scroll_into_view_in("settings", k));
    for _ in 0..30 {
        step(rt, t);
    }
    rt.click(key);
    step(rt, t);
}

fn cmd(c: char) -> KeyEvent {
    KeyEvent { key: Key::Command(c), mods: Mods { cmd: true, ..Mods::NONE } }
}

#[test]
fn settings_open_in_their_own_window() {
    let mut rt = app_runtime("welcome");
    let mut t = 0.0;
    rt.click("open-palette");
    step(&mut rt, &mut t);
    rt.click("overlay-query");
    step(&mut rt, &mut t);
    typ(&mut rt, &mut t, "settings");
    press(&mut rt, &mut t, Key::Enter);
    assert_eq!(rt.shared_window_keys(), [ui::SETTINGS_WINDOW]);
    assert_eq!(rt.state.overlay, Overlay::None, "the palette closes");
    assert!(rt.find("editor").is_some(), "the note stays in its window");
    assert!(rt.find("settings").is_none());

    rt.key(cmd(','));
    step(&mut rt, &mut t);
    assert_eq!(rt.shared_window_keys(), [ui::SETTINGS_WINDOW], "⌘, again brings the same window forward");

    let picked = rt
        .with_window(ui::SETTINGS_WINDOW, |w| {
            let mut t = 0.0;
            w.frame(t);
            assert!(w.find("settings-page").is_some());
            click_in_settings(w, &mut t, "theme-tokyonight-storm");
            w.key(KeyEvent { key: Key::Escape, mods: Mods::NONE });
            step(w, &mut t);
        })
        .is_some();
    assert!(picked, "the settings window is open");
    step(&mut rt, &mut t);
    assert_eq!(rt.state.settings.theme, "tokyonight-storm", "the note window shares the choice");
    assert!(rt.shared_window_keys().is_empty(), "esc closes the settings window");
}

#[test]
fn settings_window_picks_a_theme_and_toggles_floating() {
    let mut rt = settings_runtime(scene("welcome"));
    let mut t = 0.0;
    assert_eq!(rt.state.flavor(true).name, "catppuccin-mocha");
    assert_eq!(rt.state.flavor(false).name, "catppuccin-latte", "the default follows the system");

    click_in_settings(&mut rt, &mut t, "theme-tokyonight-storm");
    assert_eq!(rt.state.settings.theme, "tokyonight-storm");
    assert_eq!(rt.state.flavor(false).name, "tokyonight-storm", "a fixed variant ignores the system");

    click_in_settings(&mut rt, &mut t, "theme-rose-pine");
    assert_eq!(rt.state.flavor(true).name, "rose-pine-main");
    assert_eq!(rt.state.flavor(false).name, "rose-pine-dawn");

    assert!(!rt.state.settings.floating);
    click_in_settings(&mut rt, &mut t, "setting-floating");
    assert!(rt.state.settings.floating);
    assert_eq!(rt.state.settings.theme, "rose-pine");
}

#[test]
fn settings_page_lists_every_theme_once() {
    let rt = settings_runtime(scene("settings"));
    for c in crate::theme::choices() {
        assert!(rt.find(&format!("theme-{}", c.id())).is_some(), "{} has a card", c.id());
    }
    let (page, _) = rt.presented("settings").expect("page");
    let (card, _) = rt.presented("theme-catppuccin").expect("card");
    assert!(card[0] >= page[0] && card[0] + card[2] <= page[0] + page[2] + 0.5, "cards wrap inside the page: {card:?} {page:?}");
}

#[test]
fn the_settings_page_fills_its_window() {
    let rt = settings_runtime(scene("settings"));
    let (page, _) = rt.presented("settings-page").expect("page");
    assert!((page[2] - ui::SETTINGS_SIZE.0).abs() < 0.5, "full width: {page:?}");
    assert!((page[1] + page[3] - ui::SETTINGS_SIZE.1).abs() < 0.5, "reaches the bottom: {page:?}");
}

#[test]
fn a_family_of_six_themes_fits_one_row_at_the_default_width() {
    let rt = settings_runtime(scene("settings"));
    let tops: Vec<f32> = crate::theme::choices()
        .into_iter()
        .filter(|c| c.family().id == "tomorrow")
        .map(|c| rt.presented(&format!("theme-{}", c.id())).expect("card").0[1])
        .collect();
    assert_eq!(tops.len(), 6);
    assert!(tops.iter().all(|&y| (y - tops[0]).abs() < 0.5), "{tops:?}");
}

#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn theme_gallery_png() {
    let dir = std::env::var("THEMES_PNG_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    for f in crate::theme::all() {
        let mut s = scene("welcome");
        s.settings.theme = f.name.into();
        let mut rt = Runtime::new(s, ui::view, (680.0, 480.0), Env { system_dark: true, scale: 2.0 });
        for i in 0..20 {
            rt.frame(i as f64 / 60.0);
        }
        let px = rt.capture_subtree_pixels("root").expect("capture");
        let (w, h) = px.size();
        std::fs::write(format!("{dir}/{}.png", f.name), rune::encode_png_rgba8(w, h, &px.rgba()).expect("png")).unwrap();
    }
}

#[test]
fn every_theme_renders_every_mode() {
    for f in crate::theme::all() {
        for mode in Mode::ALL {
            let mut s = scene("run");
            s.settings.theme = f.name.into();
            s.set_mode_quiet(mode);
            let rt = runtime(s);
            assert!(rt.find("editor").is_some() || rt.find("preview-md").is_some(), "{} {mode:?}", f.name);
        }
    }
}

fn chord(rt: &mut Runtime<App>, t: &mut f64, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    step(rt, t);
}

#[test]
fn backspace_after_a_crlf_table_opens_it_instead_of_deleting_it() {
    let doc = "intro\r\n| a | b |\r\n| - | - |\r\n| 1 | 2 |\r\nafter";
    let (mut rt, mut t) = live_doc(doc, doc.find("after").unwrap());
    press(&mut rt, &mut t, Key::Backspace);
    assert_eq!(rt.state.editor.text, doc);
    let (mut rt, mut t) = live_doc(doc, doc.find('\r').unwrap());
    press(&mut rt, &mut t, Key::Delete);
    assert_eq!(rt.state.editor.text, doc);
}

#[test]
fn backspace_after_a_hidden_closing_fence_keeps_the_fence() {
    let doc = "intro\n```\ncode\n```\nafter";
    let (mut rt, mut t) = live_doc(doc, doc.find("after").unwrap());
    press(&mut rt, &mut t, Key::Backspace);
    assert_eq!(rt.state.editor.text, doc);
}

#[test]
fn tab_in_a_paragraph_keeps_focus() {
    let (mut rt, mut t) = live_doc("para", 4);
    press(&mut rt, &mut t, Key::Tab);
    typ(&mut rt, &mut t, "Z");
    assert!(rt.state.editor.focused);
    assert_eq!(rt.state.editor.text, "paraZ");
}

#[test]
fn cmd_backspace_clears_a_heading_but_keeps_it_a_heading() {
    let (mut rt, mut t) = live_doc("## Title", 8);
    chord(&mut rt, &mut t, Key::Backspace, Mods { cmd: true, ..Mods::NONE });
    assert_eq!(rt.state.editor.text, "## ");
    let (mut rt, mut t) = live_doc("- [ ] buy milk", 14);
    chord(&mut rt, &mut t, Key::Backspace, Mods { alt: true, ..Mods::NONE });
    assert_eq!(rt.state.editor.text, "- [ ] buy ");
}

#[test]
fn delete_at_a_line_end_joins_the_next_lines_text_not_its_marker() {
    let (mut rt, mut t) = live_doc("first line\n## Title", 10);
    press(&mut rt, &mut t, Key::Delete);
    assert_eq!(rt.state.editor.text, "first lineTitle");
}

#[test]
fn typing_after_a_deletion_never_lands_inside_a_hidden_prefix() {
    let (mut rt, mut t) = live_doc("intro\n\n## Title", 6);
    press(&mut rt, &mut t, Key::Delete);
    typ(&mut rt, &mut t, "X");
    assert_eq!(rt.state.editor.text, "intro\n## XTitle");
}

#[test]
fn caret_at_a_callout_start_snaps_past_its_tag() {
    let src = "> [!NOTE] Heads up";
    assert_eq!(crate::live::snap_caret(src, 0), src.find("Heads").unwrap());
}

#[test]
fn a_slash_block_typed_in_an_empty_list_item_replaces_the_bullet() {
    let (mut rt, mut t) = focused_empty_note();
    typ(&mut rt, &mut t, "- /h1");
    press(&mut rt, &mut t, Key::Enter);
    assert_eq!(rt.state.editor.text, "# ");
}

#[test]
fn a_still_click_never_selects_even_when_it_reveals_a_block() {
    let mut rt = Runtime::new(scene("welcome"), ui::view, (1500.0, 1000.0), Env { system_dark: true, scale: 2.0 });
    rt.frame(0.0);
    rt.click("editor");
    rt.frame(0.02);
    for i in 0..60 {
        let (x, y) = (420.0, 30.0 + i as f32 * 16.0);
        rt.frame(1.0);
        rt.pointer_move(x, y);
        rt.frame(0.016);
        rt.pointer_down(x, y);
        rt.frame(0.016);
        // A held mouse still reports moves; each one re-hit-tests against the current layout.
        rt.pointer_move(x, y);
        rt.frame(0.016);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        let (a, b) = rt.state.editor.range();
        assert_eq!(a, b, "click at y={y} selected {:?}", &rt.state.editor.text[a..b]);
    }
}

#[test]
fn run_button_runs_the_block_and_shows_its_output() {
    let mut s = scene("empty");
    s.load_demo(vec![("js", "# Script\n\n```js\nconsole.log('hello from', 40 + 2)\n```\n")]);
    let mut rt = runtime(s);
    let mut t = 0.0;
    assert!(rt.find("run-0").is_some(), "run bar is drawn under the block");
    rt.click("run-0/bar/toggle");
    step(&mut rt, &mut t);
    assert!(rt.state.runs.contains_key("run-0"), "pressing Run starts it");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while rt.state.runs["run-0"].running() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    rt.invalidate();
    step(&mut rt, &mut t);
    let text = rt.state.runs["run-0"].text();
    let status = rt.state.runs["run-0"].output().status.clone();
    match status {
        crate::runner::Status::Failed(msg) => eprintln!("skipped: {msg}"),
        other => {
            assert_eq!(other, crate::runner::Status::Exited(0));
            assert_eq!(text, "hello from 42\n");
            assert!(rt.find("run-0/output").is_some(), "output panel is drawn");
        }
    }
    assert!(rt.state.editor.text.ends_with("```\n"), "running never edits the note");
    rt.click("run-0/bar/clear");
    step(&mut rt, &mut t);
    assert!(!rt.state.runs.contains_key("run-0"));
}

#[test]
fn switching_notes_drops_their_output() {
    let mut s = scene("run");
    assert!(!s.runs.is_empty());
    s.load_demo(vec![("other", "text")]);
    assert!(s.runs.is_empty());
}

#[test]
fn sync_settings_offer_to_link_and_then_to_turn_off() {
    let mut s = scene("settings");
    s.link.error = Some("That passphrase doesn't open the notes on this server".into());
    let rt = settings_runtime(s);
    for key in ["sync-url", "sync-pass", "sync-on", "sync-error"] {
        assert!(rt.find(key).is_some(), "the form has {key}");
    }
    assert!(rt.find("sync-off").is_none());

    let mut s = scene("settings");
    s.settings.sync_url = Some("https://notes.example.workers.dev".into());
    let rt = settings_runtime(s);
    assert!(rt.find("sync-off").is_some() && rt.find("sync-status").is_some());
    assert!(rt.find("sync-url").is_none(), "a linked desktop isn't asked again");
}

#[test]
#[ignore = "writes PNGs for eyeballing; run with --ignored"]
fn sync_settings_png() {
    let dir = std::env::var("SYNC_PNG_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
    for (name, linked) in [("sync-off", false), ("sync-on", true)] {
        let mut s = scene("settings");
        if linked {
            s.settings.sync_url = Some("https://notes.example.workers.dev".into());
        } else {
            s.link.url.replace_text("notes.example.workers.dev");
            s.link.error = Some("That passphrase doesn't open the notes on this server".into());
        }
        let mut rt = settings_runtime(s);
        for i in 1..20 {
            rt.frame(i as f64 / 60.0);
        }
        let px = rt.capture_subtree_pixels("settings-sync").expect("capture");
        let (w, h) = px.size();
        std::fs::write(format!("{dir}/{name}.png"), rune::encode_png_rgba8(w, h, &px.rgba()).expect("png")).unwrap();
    }
}

fn callout_fill(doc: &str) -> [f32; 4] {
    let (rt, _) = live_doc(doc, doc.len());
    let fills: Vec<_> = rt.instances.iter().filter(|q| q.kind() == Some(rune::render::Kind::Rect) && q.radii[0] > 10.0 && q.rect[2] > 500.0).collect();
    assert_eq!(fills.len(), 1, "one callout background");
    fills[0].rect
}

#[test]
fn a_new_callouts_empty_body_line_sits_inside_its_background() {
    assert_eq!(callout_fill("> [!TIP]\n> ")[3], callout_fill("> [!TIP]\n> x")[3]);
}

#[test]
fn a_quote_started_after_leaving_a_callout_stays_out_of_it() {
    let doc = "> [!TIP]\n> asdas";
    let (mut rt, mut t) = live_doc(doc, doc.len());
    press(&mut rt, &mut t, Key::Enter);
    press(&mut rt, &mut t, Key::Enter);
    typ(&mut rt, &mut t, "> q");
    let text = rt.state.editor.text.clone();
    let c = crate::live::callouts(&text, crate::theme::flavor(true));
    assert_eq!(&text[c[0].source.clone()], "> [!TIP]\n> asdas", "{text:?}");
}

fn caret_y(rt: &Runtime<App>) -> f32 {
    let carets: Vec<_> = rt.instances.iter().filter(|q| q.kind() == Some(rune::render::Kind::Rect) && q.rect[2] < 6.0 && q.rect[3] > 20.0).map(|q| q.rect).collect();
    carets[0][1]
}

#[test]
fn leaving_a_callout_adds_no_visible_gap_and_backspace_returns_into_it() {
    let doc = "> [!TIP]\n> asdas";
    let (mut rt, mut t) = live_doc(doc, doc.len());
    let inside = caret_y(&rt);
    press(&mut rt, &mut t, Key::Enter);
    press(&mut rt, &mut t, Key::Enter);
    let outside = caret_y(&rt);
    let line = 25.0 * 2.0;
    let gap = crate::live::BLOCK_GAP * 2.0;
    assert!(outside - inside <= line + gap + 1.0, "only the callout's gap separates it: {inside} -> {outside}");
    press(&mut rt, &mut t, Key::Backspace);
    assert_eq!(rt.state.editor.text, doc);
}

#[test]
fn clicking_a_slash_item_renders_like_enter() {
    let render = |click: bool| {
        let (mut rt, mut t) = focused_empty_note();
        typ(&mut rt, &mut t, "intro\n\n/h4");
        if click {
            let (x, y) = rt.find("slash-h4").expect("item drawn");
            rt.pointer_move(x, y);
            step(&mut rt, &mut t);
            rt.pointer_down(x, y);
            step(&mut rt, &mut t);
            rt.pointer_up(x, y);
        } else {
            rt.key(KeyEvent { key: Key::Enter, mods: Mods::NONE });
        }
        for _ in 0..10 {
            step(&mut rt, &mut t);
        }
        typ(&mut rt, &mut t, "Title");
        let s = &rt.state;
        (s.editor.text.clone(), s.editor.range(), s.editor.focused)
    };
    assert_eq!(render(true), render(false));
}
