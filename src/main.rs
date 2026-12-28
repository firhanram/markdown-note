//! Markdown Note: a floating, themeable Markdown notes app built on Rune.

#![forbid(unsafe_code)]

mod app;
mod crypto;
mod demo;
mod highlight;
mod icons;
#[cfg(target_arch = "wasm32")]
mod idb;
#[cfg(not(target_arch = "wasm32"))]
mod link;
mod live;
mod net;
#[cfg(target_arch = "wasm32")]
mod passkey;
mod pictures;
mod remote;
mod rules;
mod runner;
mod slash;
mod store;
mod sync;
mod theme;
#[cfg(test)]
mod tests;
mod ui;
mod vault;
mod widgets;

use rune::{AppSpec, ColorScheme, Key, KeyEvent, Titlebar, Tx};

use app::{App, Mode, Overlay};
use ui::Action;

fn shortcut(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if !ev.mods.cmd || s.gate.screen.is_some() {
        return false;
    }
    let shift = ev.mods.shift;
    if ev.key == Key::Enter && !shift {
        return s.run_at_caret(tx);
    }
    if let Key::Backspace = ev.key {
        if shift {
            ui::run_action(s, Action::Delete, tx);
            return true;
        }
        return false;
    }
    let Key::Command(c) = ev.key else { return false };
    match (c, shift) {
        ('k', false) => s.open_overlay(Overlay::Palette, tx),
        ('p', false) => s.open_overlay(Overlay::Browse, tx),
        (',', false) => s.open_settings(tx),
        ('n', false) => s.new_note(tx),
        ('d', false) => s.duplicate_note(tx),
        ('e', false) => s.set_mode(s.mode.next(), tx),
        ('1', false) => s.set_mode(Mode::Live, tx),
        ('2', false) => s.set_mode(Mode::Source, tx),
        ('3', false) => s.set_mode(Mode::Read, tx),
        ('b', false) => s.toggle_inline("**", tx),
        ('i', false) => s.toggle_inline("*", tx),
        ('x', true) => s.toggle_inline("~~", tx),
        ('h', true) => s.toggle_inline("==", tx),
        ('s', false) => {
            s.save_now();
            s.show_toast("Saved", tx);
        }
        ('f', true) => s.toggle_floating(tx),
        ('c', true) => s.copy_markdown(tx),
        ('r', true) => s.reveal(tx),
        _ => return false,
    }
    true
}

fn main() {
    rune::set_app_id("dev.markdown-note");
    let spec = AppSpec::<App> {
        min_size: Some((360.0, 260.0)),
        setup: Some(|s, waker| s.setup(waker)),
        poll: Some(|s, _, tx| s.poll(tx)),
        scenes: demo::SCENES,
        ..AppSpec::new(app::APP_NAME, (680.0, 480.0), App::init, ui::view)
    };
    let app = rune::App::new(spec).titlebar(Titlebar::new(ui::TITLEBAR_H)).color_scheme(ColorScheme::System);
    #[cfg(not(target_arch = "wasm32"))]
    let app = app.on_window(app::attach_window);
    app.on_key_capture(shortcut)
        .on_quit(|s, _| s.quit_flush())
        .on_close(|s, _| s.quit_flush())
        .run();
}
