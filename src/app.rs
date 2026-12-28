//! App state and every action the UI and shortcuts can run.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use rune::time::{Instant, SystemTime, UNIX_EPOCH};
use rune::{ColorScheme, TextEdit, Tx, WakeKey, Waker, WindowHandle};

use crate::highlight::{self, Decorations};
use crate::live::{self, Live};
use crate::remote::{self, Client};
use crate::rules::{self, Edit};
use crate::runner::Run;
use crate::slash::{self, Trigger};
use crate::store::{self, Gate, Note, Settings, Store};
use crate::sync::Apply;
use crate::theme::{self, Flavor};
use crate::ui;
use crate::vault::{self, Opening};

/// Floating windows, Finder, the notes folder and running code exist only in the desktop app.
pub const DESKTOP: bool = cfg!(not(target_arch = "wasm32"));

pub const APP_NAME: &str = "Markdown Note";

const SAVE_WAKE: WakeKey = WakeKey::new(1);
const TOAST_WAKE: WakeKey = WakeKey::new(2);
const SYNC_WAKE: WakeKey = WakeKey::new(3);
const SAVE_DELAY: f64 = 0.4;
const TOAST_SECS: f64 = 1.6;

/// `CanJoinAllSpaces | FullScreenAuxiliary`: a floating note follows you across Spaces and
/// sits over full-screen apps.
const FLOAT_COLLECTION_BEHAVIOR: usize = (1 << 0) | (1 << 8);

thread_local! {
    static WINDOW: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
    static FLOATING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static SCHEME: std::cell::Cell<ColorScheme> = const { std::cell::Cell::new(ColorScheme::System) };
    static SETTINGS_WINDOW: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
}

/// The note window, and the settings window while it is open.
fn each_window(f: impl Fn(&WindowHandle)) {
    WINDOW.with(|w| w.borrow().as_ref().map(&f));
    SETTINGS_WINDOW.with(|w| w.borrow().as_ref().filter(|h| !h.is_closed()).map(&f));
}

fn float_window(h: &WindowHandle, on: bool) {
    h.set_always_on_top(on);
    h.set_collection_behavior(on.then_some(FLOAT_COLLECTION_BEHAVIOR));
}

/// Remembers the native window (it may be recreated) and re-applies the floating level and
/// appearance to it.
#[cfg(not(target_arch = "wasm32"))]
pub fn attach_window(handle: &WindowHandle) {
    WINDOW.with(|w| *w.borrow_mut() = Some(handle.clone()));
    apply_floating(FLOATING.with(std::cell::Cell::get));
    handle.set_color_scheme(SCHEME.with(std::cell::Cell::get));
}

/// Pins the window's native appearance (titlebar buttons, menus, tooltips) to a theme that is
/// always light or always dark, or lets it follow the system for an `Auto` theme.
pub fn sync_color_scheme(theme_id: &str) {
    let scheme = match theme::fixed_dark(theme_id) {
        None => ColorScheme::System,
        Some(true) => ColorScheme::Dark,
        Some(false) => ColorScheme::Light,
    };
    if SCHEME.with(|c| c.replace(scheme)) == scheme {
        return;
    }
    each_window(|h| h.set_color_scheme(scheme));
}

fn apply_floating(on: bool) {
    FLOATING.with(|f| f.set(on));
    each_window(|h| float_window(h, on));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Formatted as you type: Markdown markers hidden, blocks rendered in place.
    Live,
    /// The raw Markdown, syntax highlighted.
    Source,
    /// Rendered, read-only.
    Read,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Live, Mode::Source, Mode::Read];

    pub fn parse(s: &str) -> Mode {
        match s {
            "source" => Mode::Source,
            "read" | "preview" => Mode::Read,
            _ => Mode::Live,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Live => "live",
            Mode::Source => "source",
            Mode::Read => "read",
        }
    }

    pub fn next(self) -> Mode {
        match self {
            Mode::Live => Mode::Source,
            Mode::Source => Mode::Read,
            Mode::Read => Mode::Live,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Mode::Live => "Live",
            Mode::Source => "Source",
            Mode::Read => "Read",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    None,
    Palette,
    Browse,
}

pub struct NoteEntry {
    pub id: String,
    pub body: String,
    pub modified: SystemTime,
    pub opened: u64,
    /// Whether a file exists for it (an empty new note stays in memory until typed into).
    pub on_disk: bool,
}

pub struct SlashMenu {
    pub trigger: Trigger,
    pub selected: usize,
}

/// The projection with the revision, selection and theme it was made for.
type LiveCache = (u64, (usize, usize), &'static str, Rc<Live>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateScreen {
    Create,
    Unlock,
    Recover,
    /// A vault was just created: its recovery key, shown once.
    RecoveryKey(String),
}

/// The passphrase screen shown before encrypted notes can be read.
pub struct GateState {
    /// `None` once the notes are open.
    pub screen: Option<GateScreen>,
    pub pass: TextEdit,
    pub confirm: TextEdit,
    pub recovery: TextEdit,
    pub error: Option<String>,
    /// Set when the passphrase is submitted; the slow unlock runs once a frame saying so has
    /// had time to paint.
    pub busy: Option<Instant>,
}

impl GateState {
    fn new(screen: Option<GateScreen>) -> Self {
        let secure = || {
            let mut edit = TextEdit::new("");
            edit.set_secure(true);
            edit
        };
        Self {
            screen,
            pass: secure(),
            confirm: secure(),
            recovery: TextEdit::new(""),
            error: None,
            busy: None,
        }
    }
}

/// Long enough for the frame that says "Unlocking…" to reach the screen.
const GATE_PAINT: Duration = Duration::from_millis(60);

pub struct App {
    pub store: Option<Store>,
    pub gate: GateState,
    pub loaded: bool,
    /// Headless scenes seed their own notes and ignore disk.
    pub demo: bool,
    pub notes: Vec<NoteEntry>,
    pub current: usize,
    pub editor: TextEdit,
    pub rev: u64,
    pub dirty: bool,
    pub settings: Settings,
    pub mode: Mode,
    pub slash: Option<SlashMenu>,
    slash_dismissed: Option<usize>,
    pub overlay: Overlay,
    pub query: TextEdit,
    pub picked: usize,
    pub toast: Option<String>,
    deco: RefCell<Option<(u64, &'static str, Rc<Decorations>)>>,
    live: RefCell<Option<LiveCache>>,
    /// While the pointer is held in the editor: the text revision and the selection the live
    /// projection was drawn with when the press began.
    held: Option<(u64, (usize, usize))>,
    last_caret: usize,
    math: rune_kit::math::Client,
    /// Readiness of the Mermaid and syntax modules a browser loads after the first frame.
    web_modules: u64,
    /// The window title last set (the browser tab's, on the web).
    window_title: String,
    waker: Option<Waker>,
    pub pictures: Option<crate::pictures::Pictures>,
    /// Output of code blocks run in the current note, by [`live::Runnable::key`].
    pub runs: HashMap<String, Run>,
    pub sync: Option<Client>,
    /// The sync state loaded with the notes, until a client takes it.
    sync_state: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pub link: crate::link::Link,
    #[cfg(target_arch = "wasm32")]
    pub passkey: crate::passkey::Passkey,
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl App {
    pub fn init() -> App {
        let mut editor = TextEdit::new("");
        editor.focused = true;
        App {
            store: None,
            gate: GateState::new(None),
            loaded: false,
            demo: false,
            notes: vec![NoteEntry {
                id: store::new_id(),
                body: String::new(),
                modified: SystemTime::now(),
                opened: now_unix(),
                on_disk: false,
            }],
            current: 0,
            editor,
            rev: 0,
            dirty: false,
            settings: Settings { mode: "live".into(), theme: theme::DEFAULT.into(), ..Settings::default() },
            mode: Mode::Live,
            slash: None,
            slash_dismissed: None,
            overlay: Overlay::None,
            query: TextEdit::new(""),
            picked: 0,
            toast: None,
            deco: RefCell::new(None),
            live: RefCell::new(None),
            held: None,
            last_caret: 0,
            math: rune_kit::math::Client::default(),
            web_modules: 0,
            window_title: String::new(),
            waker: None,
            pictures: None,
            runs: HashMap::new(),
            sync: None,
            sync_state: None,
            #[cfg(not(target_arch = "wasm32"))]
            link: crate::link::Link::default(),
            #[cfg(target_arch = "wasm32")]
            passkey: crate::passkey::Passkey::default(),
        }
    }

    pub fn setup(&mut self, waker: Waker) {
        self.math.set_waker(waker.clone());
        let wake = waker.clone();
        rune_kit::mermaid::set_web_waker(move || wake());
        let wake = waker.clone();
        rune_kit::syntax::set_web_waker(move || wake());
        self.waker = Some(waker.clone());
        self.pictures.get_or_insert_with(|| crate::pictures::Pictures::new(waker.clone()));
        if self.store.is_none() {
            self.store = Some(if self.demo {
                Store::memory(Vec::new(), Settings::default())
            } else {
                Store::start(waker)
            });
        }
    }

    /// Lands the notes loaded from disk. Returns true when anything visible changed.
    pub fn poll_store(&mut self) -> bool {
        let Some(loaded) = self.store.as_ref().and_then(Store::take_loaded) else { return false };
        if self.demo || self.loaded {
            return false;
        }
        self.loaded = true;
        let typed = std::mem::take(&mut self.editor.text);
        let mut notes: Vec<NoteEntry> = loaded
            .notes
            .into_iter()
            .map(|n: Note| NoteEntry { opened: 0, on_disk: true, id: n.id, body: n.body, modified: n.modified })
            .collect();
        for (id, at) in &loaded.settings.opened {
            if let Some(n) = notes.iter_mut().find(|n| &n.id == id) {
                n.opened = *at;
            }
        }
        self.settings = loaded.settings;
        self.sync_state = loaded.sync_state;
        self.mode = Mode::parse(&self.settings.mode);
        apply_floating(self.settings.floating);
        let last = self.settings.last_note.clone();
        self.notes = notes;
        let index = last
            .and_then(|id| self.notes.iter().position(|n| n.id == id))
            .or_else(|| (0..self.notes.len()).max_by_key(|&i| (self.notes[i].opened, self.notes[i].modified)));
        match index {
            Some(i) => self.open_index(i),
            None => self.push_new(),
        }
        if !typed.trim().is_empty() {
            self.push_new();
            self.editor.replace_text(typed);
            self.edited_now();
        }
        true
    }

    pub fn load_demo(&mut self, notes: Vec<(&str, &str)>) {
        self.demo = true;
        self.loaded = true;
        let now = now_unix();
        self.notes = notes
            .into_iter()
            .enumerate()
            .map(|(i, (id, body))| NoteEntry {
                id: id.into(),
                body: body.into(),
                modified: SystemTime::now() - Duration::from_secs(i as u64 * 86_400 * 9),
                opened: now.saturating_sub(i as u64 * 86_400 * 9),
                on_disk: true,
            })
            .collect();
        self.open_index(0);
    }

    pub fn current_note(&self) -> &NoteEntry {
        &self.notes[self.current]
    }

    pub fn title(&self) -> String {
        store::title_of(&self.editor.text)
    }

    /// The note's title, or the app's name while the note has none.
    pub fn window_title(&self) -> String {
        if store::has_title(&self.editor.text) { self.title() } else { APP_NAME.to_owned() }
    }

    pub fn decorations(&self, f: &Flavor) -> Rc<Decorations> {
        let mut cache = self.deco.borrow_mut();
        if let Some((rev, name, deco)) = cache.as_ref()
            && *rev == self.rev
            && *name == f.name
        {
            return deco.clone();
        }
        let deco = Rc::new(highlight::decorate(&self.editor.text, f));
        *cache = Some((self.rev, f.name, deco.clone()));
        deco
    }

    pub fn live(&self, f: &Flavor) -> Rc<Live> {
        let sel = match self.held {
            Some((rev, sel)) if rev == self.rev => sel,
            _ => self.editor.range(),
        };
        let mut cache = self.live.borrow_mut();
        if let Some((rev, at, name, live)) = cache.as_ref()
            && *rev == self.rev
            && *at == sel
            && *name == f.name
        {
            return live.clone();
        }
        let live = Rc::new(live::project(&self.editor.text, sel, f));
        *cache = Some((self.rev, sel, f.name, live.clone()));
        live
    }

    // ---- live editing --------------------------------------------------------------------

    pub fn apply_edit(&mut self, edit: Edit, tx: &mut Tx) {
        self.editor.undo_group(|e| {
            e.set_selection(edit.replace.start, edit.replace.end);
            e.insert(&edit.text);
            e.set_selection(edit.selection.0, edit.selection.1);
        });
        self.edited(tx);
    }

    /// Revealing markup under a held pointer moves the text beneath it, and Rune turns that into a
    /// drag selection (a click near a table or diagram could select most of the note). Keep the
    /// drawn projection until release.
    pub fn set_pressing(&mut self, down: bool) {
        self.held = if down {
            let drawn = self.live.borrow().as_ref().filter(|c| c.0 == self.rev).map(|c| c.1);
            Some((self.rev, drawn.unwrap_or_else(|| self.editor.range())))
        } else {
            None
        };
    }

    /// The latest projection, whatever theme it was made for (task and link ranges don't depend on it).
    pub fn live_now(&self) -> Rc<Live> {
        let drawn = self.live.borrow().as_ref().and_then(|c| theme::by_name(c.2));
        self.live(drawn.unwrap_or_else(theme::mocha))
    }

    /// Keeps a collapsed caret out of hidden block prefixes so typing lands in the content.
    /// After a caret move (`moved`), stepping left out of a line's content goes on to the end of
    /// the line above instead.
    pub fn snap_caret(&mut self, moved: bool) {
        let (a, b) = self.editor.range();
        let last = std::mem::replace(&mut self.last_caret, b);
        if self.mode != Mode::Live || a != b {
            return;
        }
        let to = live::snap_caret(&self.editor.text, a);
        if to == a {
            return;
        }
        let line_start = self.editor.text[..a].rfind('\n').map_or(0, |i| i + 1);
        let to = if moved && last == to && line_start > 0 { line_start - 1 } else { to };
        self.editor.set_caret(to);
        self.last_caret = to;
    }

    pub fn toggle_task_at(&mut self, bracket: usize, tx: &mut Tx) {
        let Some(edit) = rules::toggle_task(&self.editor.text, bracket) else { return };
        let (a, b) = self.editor.range();
        self.apply_edit(Edit { selection: (a, b), ..edit }, tx);
    }

    pub fn toggle_inline(&mut self, marker: &str, tx: &mut Tx) {
        if self.mode == Mode::Read {
            return;
        }
        let edit = rules::toggle_inline(&self.editor.text, self.editor.range(), marker);
        self.apply_edit(edit, tx);
    }

    /// Moves the caret into a rendered block so its source opens for editing.
    pub fn enter_block(&mut self, at: usize, tx: &mut Tx) {
        self.slash = None;
        self.editor.set_caret(at.min(self.editor.text.len()));
        self.editor.focused = true;
        tx.focus("editor", false);
    }

    // ---- editing & saving --------------------------------------------------------------

    pub fn edited(&mut self, tx: &mut Tx) {
        self.edited_now();
        self.snap_caret(false);
        self.schedule_save(tx);
        self.refresh_slash();
    }

    pub fn schedule_save(&mut self, tx: &mut Tx) {
        let due = tx.clock() + SAVE_DELAY;
        tx.wake_at_key(SAVE_WAKE, due);
    }

    fn edited_now(&mut self) {
        self.rev += 1;
        self.dirty = true;
        let note = &mut self.notes[self.current];
        note.modified = SystemTime::now();
    }

    pub fn save_now(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let body = self.editor.text.clone();
        let note = &mut self.notes[self.current];
        if body.trim().is_empty() && !note.on_disk {
            note.body = body;
            return;
        }
        note.on_disk = true;
        if let Some(store) = &self.store {
            store.save(&note.id, &body);
        }
        note.body = body;
        self.touched();
    }

    /// A note was saved or deleted, so the sync server has something to hear.
    fn touched(&mut self) {
        if let Some(client) = &mut self.sync {
            client.touched(Instant::now());
        }
    }

    fn save_settings(&mut self) {
        self.settings.mode = self.mode.as_str().into();
        self.settings.last_note = Some(self.notes[self.current].id.clone());
        self.settings.opened = self.notes.iter().filter(|n| n.opened > 0).map(|n| (n.id.clone(), n.opened)).collect();
        if let Some(store) = &self.store {
            store.save_settings(&self.settings);
        }
    }

    pub fn quit_flush(&mut self) {
        self.runs.clear();
        self.save_now();
        self.save_settings();
        if let Some(store) = &self.store {
            store.flush();
        }
    }

    /// Leaves the current note, dropping it when it is empty and was never saved.
    fn leave_current(&mut self) {
        self.save_now();
        let note = &self.notes[self.current];
        if note.body.trim().is_empty() && self.notes.len() > 1 {
            let id = note.id.clone();
            if note.on_disk
                && let Some(store) = &self.store
            {
                store.delete(&id);
            }
            self.notes.remove(self.current);
            self.touched();
            self.current = self.current.min(self.notes.len() - 1);
        }
    }

    fn open_index(&mut self, index: usize) {
        self.current = index;
        let note = &mut self.notes[index];
        note.opened = now_unix();
        let mut editor = TextEdit::new(note.body.clone());
        editor.focused = true;
        editor.set_caret(note.body.len());
        self.last_caret = note.body.len();
        self.editor = editor;
        self.rev += 1;
        self.dirty = false;
        self.slash = None;
        self.slash_dismissed = None;
        self.runs.clear();
    }

    fn push_new(&mut self) {
        self.notes.push(NoteEntry {
            id: store::new_id(),
            body: String::new(),
            modified: SystemTime::now(),
            opened: now_unix(),
            on_disk: false,
        });
        let i = self.notes.len() - 1;
        self.open_index(i);
    }

    pub fn open_note(&mut self, id: &str, tx: &mut Tx) {
        let current_id = self.notes[self.current].id.clone();
        if current_id != id {
            self.leave_current();
            if let Some(i) = self.notes.iter().position(|n| n.id == id) {
                self.open_index(i);
            }
            self.save_settings();
        }
        self.close_overlay(tx);
    }

    pub fn new_note(&mut self, tx: &mut Tx) {
        if !self.editor.text.trim().is_empty() || self.notes[self.current].on_disk {
            self.leave_current();
            self.push_new();
            self.save_settings();
        }
        self.close_overlay(tx);
    }

    pub fn duplicate_note(&mut self, tx: &mut Tx) {
        let body = self.editor.text.clone();
        if body.trim().is_empty() {
            return self.close_overlay(tx);
        }
        self.leave_current();
        self.push_new();
        self.editor.replace_text(body);
        self.edited_now();
        self.save_now();
        self.save_settings();
        self.close_overlay(tx);
        self.show_toast("Duplicated note", tx);
    }

    pub fn delete_note(&mut self, id: &str, tx: &mut Tx) {
        let Some(i) = self.notes.iter().position(|n| n.id == id) else { return };
        let was_current = i == self.current;
        if was_current {
            self.dirty = false;
        }
        let note = self.notes.remove(i);
        if note.on_disk
            && let Some(store) = &self.store
        {
            store.delete(&note.id);
            self.touched();
        }
        self.settings.pinned.retain(|p| p != &note.id);
        if self.notes.is_empty() {
            self.current = 0;
            self.push_new();
        } else if was_current {
            let next = (0..self.notes.len()).max_by_key(|&j| self.notes[j].opened).unwrap_or(0);
            self.open_index(next);
        } else if i < self.current {
            self.current -= 1;
        }
        self.save_settings();
        self.picked = self.picked.min(self.notes.len().saturating_sub(1));
        if self.overlay == Overlay::None {
            tx.focus("editor", false);
        }
        self.show_toast("Moved note to trash", tx);
    }

    pub fn toggle_pin(&mut self, id: &str) {
        if let Some(i) = self.settings.pinned.iter().position(|p| p == id) {
            self.settings.pinned.remove(i);
        } else {
            self.settings.pinned.push(id.to_owned());
        }
        self.save_settings();
    }

    pub fn is_pinned(&self, id: &str) -> bool {
        self.settings.pinned.iter().any(|p| p == id)
    }

    pub fn set_floating(&mut self, on: bool) {
        self.settings.floating = on;
        apply_floating(on);
        self.save_settings();
    }

    pub fn toggle_floating(&mut self, tx: &mut Tx) {
        self.set_floating(!self.settings.floating);
        let msg = if self.settings.floating { "Floating on top" } else { "Floating off" };
        self.close_overlay(tx);
        self.show_toast(msg, tx);
    }

    pub fn flavor(&self, system_dark: bool) -> &'static Flavor {
        theme::resolve(&self.settings.theme, system_dark)
    }

    pub fn set_theme(&mut self, id: &str) {
        self.settings.theme = theme::canonical(id).to_owned();
        self.save_settings();
    }

    pub fn set_mode(&mut self, mode: Mode, tx: &mut Tx) {
        self.mode = mode;
        self.snap_caret(false);
        self.slash = None;
        self.save_settings();
        self.close_overlay(tx);
    }

    #[cfg(test)]
    pub fn set_mode_quiet(&mut self, mode: Mode) {
        self.mode = mode;
    }

    pub fn copy_markdown(&mut self, tx: &mut Tx) {
        tx.copy(self.editor.text.clone());
        self.close_overlay(tx);
        self.show_toast("Copied Markdown", tx);
    }

    pub fn reveal(&mut self, tx: &mut Tx) {
        self.save_now();
        let note = &self.notes[self.current];
        if let Some(store) = &self.store {
            let path = if note.on_disk { store.path_of(&note.id) } else { store::notes_dir() };
            tx.reveal_path(path).ok();
        }
        self.close_overlay(tx);
    }

    /// Toggles a GFM task box the preview reported at `offset` (the `[` byte).
    pub fn set_task(&mut self, offset: usize, checked: bool) {
        let text = &self.editor.text;
        if text.as_bytes().get(offset) != Some(&b'[') || offset + 2 >= text.len() {
            return;
        }
        let mark = if checked { "x" } else { " " };
        if text.as_bytes()[offset + 1] == mark.as_bytes()[0] {
            return;
        }
        let caret = self.editor.range();
        self.editor.undo_group(|e| {
            e.set_selection(offset + 1, offset + 2);
            e.insert(mark);
            e.set_selection(caret.0, caret.1);
        });
        self.edited_now();
    }

    pub fn word_count(&self) -> usize {
        self.editor.text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
    }

    pub fn show_toast(&mut self, msg: &str, tx: &mut Tx) {
        self.toast = Some(msg.to_owned());
        tx.wake_after_key(TOAST_WAKE, Duration::from_secs_f64(TOAST_SECS));
    }

    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let mut changed = self.poll_gate(tx);
        #[cfg(target_arch = "wasm32")]
        {
            changed |= self.poll_passkey(tx);
        }
        changed |= self.poll_store() | self.math.changed();
        changed |= self.pictures.as_ref().is_some_and(|p| p.changed());
        let web_modules = rune_kit::mermaid::web_ready_generation() + rune_kit::syntax::web_ready_generation();
        if web_modules != self.web_modules {
            self.web_modules = web_modules;
            changed = true;
        }
        for run in self.runs.values() {
            changed |= run.take_changed();
        }
        if self.dirty {
            self.save_now();
        }
        changed |= self.poll_sync(tx);
        if self.toast.is_some() {
            self.toast = None;
            changed = true;
        }
        let title = self.window_title();
        if title != self.window_title {
            tx.set_title(title.clone());
            self.window_title = title;
        }
        changed
    }

    // ---- the passphrase gate ----------------------------------------------------------------

    fn poll_gate(&mut self, tx: &mut Tx) -> bool {
        let Some(store) = &self.store else {
            return false;
        };
        if self.gate.screen.is_none() {
            if self.loaded {
                return false;
            }
            let screen = match store.gate() {
                Gate::Create => GateScreen::Create,
                Gate::Unlock => GateScreen::Unlock,
                Gate::Loading | Gate::Open => return false,
            };
            self.gate = GateState::new(Some(screen));
            tx.focus("gate-pass", false);
            // Chrome shows Touch ID without a click; Safari refuses quietly and the button stays.
            #[cfg(target_arch = "wasm32")]
            if !self.passkey.tried {
                self.passkey.tried = true;
                self.passkey_unlock();
            }
            return true;
        }
        let Some(since) = self.gate.busy else {
            return false;
        };
        let waited = since.elapsed();
        if waited < GATE_PAINT {
            tx.wake_after(GATE_PAINT - waited);
            return false;
        }
        self.finish_gate(tx);
        true
    }

    pub fn gate_submit(&mut self, tx: &mut Tx) {
        let g = &mut self.gate;
        if g.busy.is_some() {
            return;
        }
        g.error = match &g.screen {
            None => return,
            Some(GateScreen::RecoveryKey(_)) => {
                self.close_gate(tx);
                return;
            }
            Some(GateScreen::Unlock) if g.pass.text.is_empty() => return,
            Some(GateScreen::Unlock) => None,
            Some(GateScreen::Recover) if g.recovery.text.trim().is_empty() => {
                Some("Enter your recovery key".into())
            }
            Some(GateScreen::Create | GateScreen::Recover) => {
                vault::passphrase_problem(&g.pass.text, &g.confirm.text)
            }
        };
        if g.error.is_none() {
            g.busy = Some(Instant::now());
            tx.wake_after(GATE_PAINT);
        }
    }

    fn finish_gate(&mut self, tx: &mut Tx) {
        let g = &mut self.gate;
        g.busy = None;
        let passphrase = g.pass.text.clone();
        let opening = match &g.screen {
            Some(GateScreen::Create) => Opening::Create(passphrase),
            Some(GateScreen::Unlock) => Opening::Unlock(passphrase),
            Some(GateScreen::Recover) => Opening::Recover {
                key: g.recovery.text.clone(),
                passphrase,
            },
            Some(GateScreen::RecoveryKey(_)) | None => return,
        };
        let opened = match &self.store {
            Some(store) => store.open_vault(opening),
            None => Ok(None),
        };
        match opened {
            Ok(Some(key)) => self.gate = GateState::new(Some(GateScreen::RecoveryKey(key))),
            Ok(None) => self.close_gate(tx),
            Err(e) => {
                let screen = self.gate.screen.take();
                let recovery = std::mem::replace(&mut self.gate.recovery, TextEdit::new(""));
                self.gate = GateState::new(screen);
                self.gate.recovery = recovery;
                self.gate.error = Some(e.to_string());
                tx.focus("gate-pass", false);
            }
        }
    }

    pub fn gate_switch(&mut self, screen: GateScreen, tx: &mut Tx) {
        if self.gate.busy.is_some() {
            return;
        }
        let first = if screen == GateScreen::Recover {
            "gate-recovery"
        } else {
            "gate-pass"
        };
        self.gate = GateState::new(Some(screen));
        tx.focus(first, false);
    }

    fn close_gate(&mut self, tx: &mut Tx) {
        self.gate = GateState::new(None);
        tx.focus("editor", false);
    }

    // ---- Touch ID (browser only) ------------------------------------------------------------

    /// Asks for Touch ID to unlock, when this browser has a passkey set up.
    #[cfg(target_arch = "wasm32")]
    pub fn passkey_unlock(&mut self) {
        let (Some(store), Some(waker)) = (&self.store, &self.waker) else { return };
        let Some(record) = store.passkey() else { return };
        if self.passkey.busy().is_some() || self.gate.busy.is_some() {
            return;
        }
        self.gate.error = None;
        let request = crate::passkey::get(&record.id, &record.salt, waker.clone());
        self.passkey.start(crate::passkey::Purpose::Unlock, request);
    }

    /// The command palette's Touch ID action, when this browser could have one.
    #[cfg(target_arch = "wasm32")]
    pub fn touch_id_title(&self) -> Option<&'static str> {
        if self.store.as_ref().is_some_and(|store| store.passkey().is_some()) {
            Some("Turn Off Touch ID Unlock")
        } else if self.passkey.available != Some(true) {
            None
        } else if self.passkey.unconfirmed.is_some() {
            Some("Finish Turning On Touch ID Unlock")
        } else {
            Some("Turn On Touch ID Unlock")
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn touch_id_title(&self) -> Option<&'static str> {
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn toggle_touch_id(&mut self, _: &mut Tx) {}

    #[cfg(target_arch = "wasm32")]
    pub fn toggle_touch_id(&mut self, tx: &mut Tx) {
        self.close_overlay(tx);
        if self.store.as_ref().is_some_and(|store| store.passkey().is_some()) {
            self.passkey_off(tx);
        } else {
            self.passkey_on();
        }
    }

    /// Makes a passkey for unlocking this browser, or finishes one that needs a second press.
    /// Runs from a press so the browser sees a user gesture.
    #[cfg(target_arch = "wasm32")]
    fn passkey_on(&mut self) {
        let Some(waker) = self.waker.clone() else { return };
        if self.passkey.busy().is_some() {
            return;
        }
        let (salt, request) = match &self.passkey.unconfirmed {
            Some((id, salt)) => (salt.clone(), crate::passkey::get(id, salt, waker)),
            None => {
                let salt = crate::passkey::new_salt();
                let request = crate::passkey::create(&salt, waker);
                (salt, request)
            }
        };
        self.passkey.start(crate::passkey::Purpose::Enroll { salt }, request);
    }

    /// Stops unlocking with Touch ID here and asks the passkey provider to delete the passkey.
    #[cfg(target_arch = "wasm32")]
    fn passkey_off(&mut self, tx: &mut Tx) {
        if let Some(store) = &self.store
            && let Some(record) = store.passkey()
        {
            crate::passkey::forget(&record.id);
            store.forget_passkey();
        }
        if let Some((id, _)) = self.passkey.unconfirmed.take() {
            crate::passkey::forget(&id);
        }
        self.show_toast("Touch ID unlock turned off", tx);
    }

    #[cfg(target_arch = "wasm32")]
    fn poll_passkey(&mut self, tx: &mut Tx) -> bool {
        use crate::passkey::{Outcome, Purpose};
        if let Some(waker) = &self.waker {
            self.passkey.probe(waker.clone());
        }
        let (done, probed) = self.passkey.take();
        let (Some((purpose, outcome)), Some(store)) = (done, &self.store) else { return probed };
        match purpose {
            Purpose::Unlock if self.gate.screen != Some(GateScreen::Unlock) => {}
            Purpose::Unlock => match outcome {
                Outcome::Secret { secret, .. } => {
                    let Some(record) = store.passkey() else { return true };
                    match store.open_vault(Opening::Passkey { secret, wrapped: record.wrapped }) {
                        Ok(_) => self.close_gate(tx),
                        Err(e) => {
                            if e == crate::crypto::Error::WrongPasskey {
                                crate::passkey::forget(&record.id);
                                store.forget_passkey();
                            }
                            self.gate.error = Some(e.to_string());
                        }
                    }
                }
                Outcome::Cancelled | Outcome::Confirm { .. } => {}
                Outcome::Unsupported => {
                    self.gate.error = Some("This passkey can't unlock notes. Use your passphrase.".into());
                }
                Outcome::Failed(why) => self.gate.error = Some(format!("Touch ID didn't work: {why}")),
            },
            Purpose::Enroll { salt } => match outcome {
                Outcome::Secret { id, secret } => {
                    self.passkey.unconfirmed = None;
                    match store.set_passkey(id, salt, &secret) {
                        Ok(()) => self.show_toast("Touch ID unlock is on", tx),
                        Err(e) => self.show_toast(&format!("Couldn't turn on Touch ID unlock: {e}"), tx),
                    }
                }
                Outcome::Confirm { id } => {
                    self.passkey.unconfirmed = Some((id, salt));
                    self.show_toast("Passkey saved. Run Finish Turning On Touch ID Unlock to finish.", tx);
                }
                Outcome::Cancelled => {}
                Outcome::Unsupported => {
                    self.show_toast("This browser or passkey provider can't unlock notes with Touch ID", tx);
                }
                Outcome::Failed(why) => self.show_toast(&format!("Touch ID didn't work: {why}"), tx),
            },
        }
        true
    }

    // ---- sync ---------------------------------------------------------------------------------

    fn poll_sync(&mut self, tx: &mut Tx) -> bool {
        if self.demo || !self.loaded {
            return false;
        }
        let mut changed = self.start_sync();
        let Some(mut client) = self.sync.take() else { return changed };
        let before = client.status().clone();
        let out = client.poll(self, Instant::now());
        changed |= out.changed || *client.status() != before;
        self.sync = Some(client);
        if let Some(store) = &self.store {
            if let Some(state) = &out.save {
                store.save_sync_state(state);
            }
            #[cfg(target_arch = "wasm32")]
            if let Some(lock) = &out.adopt_lock {
                store.adopt_lock(lock);
            }
        }
        if out.conflicts > 0 {
            self.show_toast("A note changed in two places; kept both versions", tx);
            changed = true;
        }
        if let Some(wait) = out.wake {
            tx.wake_after_key(SYNC_WAKE, wait);
        }
        changed
    }

    /// The browser syncs with the server it was loaded from as soon as the notes are unlocked.
    #[cfg(target_arch = "wasm32")]
    fn start_sync(&mut self) -> bool {
        if self.sync.is_some() {
            return false;
        }
        let (Some(store), Some(waker)) = (&self.store, &self.waker) else { return false };
        let Some(vault) = store.vault() else { return false };
        let state = self.sync_state.take();
        self.sync = Some(Client::start("", None, vault, store.local_lock(), state.as_deref(), waker.clone()));
        true
    }

    /// The desktop syncs once linked to a server, with the vault key kept in the Keychain.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_sync(&mut self) -> bool {
        use crate::link::Done;
        let Some(waker) = self.waker.clone() else { return false };
        let (vault, access) = match self.link.take() {
            None => {
                if self.sync.is_none()
                    && let Some(url) = &self.settings.sync_url
                {
                    self.link.load(url, waker);
                }
                return false;
            }
            Some(Done::Failed(why)) => {
                self.link.error = Some(why);
                return true;
            }
            Some(Done::Loaded(vault, access)) => (vault, access),
            Some(Done::Linked(url, vault, access)) => {
                self.settings.sync_url = Some(url);
                self.sync_state = None;
                if let Some(store) = &self.store {
                    store.save_sync_state("");
                }
                self.save_settings();
                (vault, access)
            }
        };
        let Some(url) = self.settings.sync_url.clone() else { return true };
        let state = self.sync_state.take();
        self.sync = Some(Client::start(&url, access, Rc::new(vault), None, state.as_deref(), waker));
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn link_submit(&mut self) {
        if let Some(waker) = self.waker.clone() {
            self.link.connect(waker);
        }
    }

    /// Stops syncing this desktop. Its notes stay; the key leaves the Keychain.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn unlink(&mut self, tx: &mut Tx) {
        self.sync = None;
        self.settings.sync_url = None;
        self.link = crate::link::Link::default();
        if let Some(store) = &self.store {
            store.save_sync_state("");
        }
        self.save_settings();
        if let Some(waker) = self.waker.clone() {
            crate::link::forget(waker);
        }
        self.show_toast("Sync turned off", tx);
    }

    /// A line on how syncing is going, for the settings window.
    pub fn sync_status(&self) -> String {
        if let Some(client) = &self.sync {
            return client.status().describe();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(why) = &self.link.error {
                return why.clone();
            }
            if self.link.busy() || self.settings.sync_url.is_some() {
                return "Connecting…".into();
            }
            "Off".into()
        }
        #[cfg(target_arch = "wasm32")]
        "Not connected".into()
    }

    fn apply_remote(&mut self, id: &str, apply: Apply) {
        let at = self.notes.iter().position(|n| n.id == id);
        match apply {
            Apply::Nothing => {}
            Apply::Set(body) => {
                if let Some(store) = &self.store {
                    store.save(id, &body);
                }
                match at {
                    Some(i) => {
                        if i == self.current {
                            let (a, b) = self.editor.range();
                            self.editor.replace_text(body.clone());
                            let clamp = |x: usize| (0..=x.min(body.len())).rev().find(|&x| body.is_char_boundary(x)).unwrap_or(0);
                            self.editor.set_selection(clamp(a), clamp(b));
                            self.rev += 1;
                            self.slash = None;
                        }
                        let note = &mut self.notes[i];
                        note.body = body;
                        note.on_disk = true;
                        note.modified = SystemTime::now();
                    }
                    None => self.notes.push(NoteEntry {
                        id: id.to_owned(),
                        body,
                        modified: SystemTime::now(),
                        opened: 0,
                        on_disk: true,
                    }),
                }
            }
            Apply::Delete => {
                let Some(i) = at else { return };
                if let Some(store) = &self.store {
                    store.delete(id);
                }
                self.notes.remove(i);
                self.settings.pinned.retain(|p| p != id);
                if self.notes.is_empty() {
                    self.current = 0;
                    self.push_new();
                } else if i == self.current {
                    let next = (0..self.notes.len()).max_by_key(|&j| self.notes[j].opened).unwrap_or(0);
                    self.open_index(next);
                } else if i < self.current {
                    self.current -= 1;
                }
            }
            Apply::Conflict { copy } => {
                let id = store::new_id();
                if let Some(store) = &self.store {
                    store.save(&id, &copy);
                }
                self.notes.push(NoteEntry { id, body: copy, modified: SystemTime::now(), opened: 0, on_disk: true });
            }
        }
    }

    // ---- running code -----------------------------------------------------------------------

    /// Runs the code block `key` (restarting it if it is still running).
    pub fn run_block(&mut self, key: &str) {
        let live = self.live_now();
        let Some(r) = live.runnables.iter().find(|r| r.key == key) else { return };
        let code = self.editor.text[r.code.clone()].to_owned();
        self.runs.insert(r.key.clone(), Run::start(r.lang, &code, self.waker.clone()));
    }

    /// ⌘↵: runs the code block holding the caret. Returns false when there is none.
    pub fn run_at_caret(&mut self, tx: &mut Tx) -> bool {
        if self.mode != Mode::Live || self.overlay != Overlay::None {
            return false;
        }
        let caret = self.editor.range().1;
        let live = self.live_now();
        let Some(r) = live.runnables.iter().find(|r| r.source.start <= caret && caret <= r.source.end) else {
            return false;
        };
        let key = r.key.clone();
        if self.runs.get(&key).is_some_and(Run::running) {
            self.stop_run(&key);
        } else {
            self.run_block(&key);
        }
        tx.focus("editor", false);
        true
    }

    pub fn stop_run(&mut self, key: &str) {
        if let Some(run) = self.runs.get(key) {
            run.stop();
        }
    }

    pub fn clear_run(&mut self, key: &str) {
        self.runs.remove(key);
    }

    pub fn copy_run(&mut self, key: &str, tx: &mut Tx) {
        if let Some(run) = self.runs.get(key) {
            tx.copy(run.text());
            self.show_toast("Copied output", tx);
        }
    }

    // ---- slash menu ---------------------------------------------------------------------

    pub fn refresh_slash(&mut self) {
        let (a, b) = self.editor.range();
        let trig = (a == b && self.mode != Mode::Read).then(|| slash::trigger(&self.editor.text, b)).flatten();
        let Some(trigger) = trig else {
            self.slash = None;
            self.slash_dismissed = None;
            return;
        };
        if self.slash_dismissed == Some(trigger.start) {
            self.slash = None;
            return;
        }
        let count = slash::filter(&trigger.query).len();
        if count == 0 {
            self.slash = None;
            return;
        }
        let selected = match &self.slash {
            Some(m) if m.trigger.start == trigger.start && m.trigger.query == trigger.query => m.selected.min(count - 1),
            _ => 0,
        };
        self.slash = Some(SlashMenu { trigger, selected });
    }

    pub fn slash_matches(&self) -> Vec<&'static slash::Command> {
        self.slash.as_ref().map(|m| slash::filter(&m.trigger.query)).unwrap_or_default()
    }

    pub fn slash_move(&mut self, delta: isize) {
        let n = self.slash_matches().len();
        if let Some(m) = &mut self.slash
            && n > 0
        {
            m.selected = (m.selected as isize + delta).rem_euclid(n as isize) as usize;
        }
    }

    pub fn slash_dismiss(&mut self) {
        if let Some(m) = self.slash.take() {
            self.slash_dismissed = Some(m.trigger.start);
        }
    }

    pub fn slash_apply(&mut self, index: usize, tx: &mut Tx) {
        let Some(menu) = self.slash.take() else { return };
        let matches = slash::filter(&menu.trigger.query);
        let Some(cmd) = matches.get(index) else { return };
        let ins = slash::expand(cmd, &self.editor.text, &menu.trigger);
        self.editor.undo_group(|e| {
            e.set_selection(ins.replace.start, ins.replace.end);
            e.insert(&ins.text);
            e.set_caret(ins.caret);
        });
        self.edited(tx);
        self.slash = None;
        tx.focus("editor", false);
    }

    /// Opens the block menu at the caret, as typing `/` would.
    pub fn insert_block(&mut self, tx: &mut Tx) {
        self.close_overlay(tx);
        if self.mode == Mode::Read {
            self.mode = Mode::Live;
        }
        let (a, b) = self.editor.range();
        let text = &self.editor.text;
        let at_break = a == 0 || text[..a].ends_with(['\n', ' ', '\t']);
        let ins = if at_break { "/" } else { " /" };
        self.editor.set_selection(a, b);
        self.editor.insert(ins);
        self.editor.focused = true;
        self.edited(tx);
        tx.focus("editor", false);
    }

    // ---- overlays -------------------------------------------------------------------------

    pub fn open_overlay(&mut self, which: Overlay, tx: &mut Tx) {
        if self.overlay == which {
            return self.close_overlay(tx);
        }
        self.save_now();
        self.slash = None;
        self.overlay = which;
        self.query = TextEdit::new("");
        self.query.focused = true;
        self.picked = match which {
            Overlay::Browse => self.browse_list().iter().position(|&i| i == self.current).unwrap_or(0),
            _ => 0,
        };
        tx.focus("overlay-query", false);
    }

    /// Opens the settings window, or brings it forward when it is already open.
    pub fn open_settings(&mut self, tx: &mut Tx) {
        self.save_now();
        self.slash = None;
        self.close_overlay(tx);
        let open = SETTINGS_WINDOW.with(|w| w.borrow().as_ref().is_some_and(|h| !h.is_closed()));
        if open {
            tx.focus_window(ui::SETTINGS_WINDOW);
            return;
        }
        let handle = tx.open_shared_window(ui::settings_window(SCHEME.with(std::cell::Cell::get)));
        // A floating note sits above normal windows, so the settings window floats with it.
        if FLOATING.with(std::cell::Cell::get) {
            float_window(&handle, true);
        }
        SETTINGS_WINDOW.with(|w| *w.borrow_mut() = Some(handle));
    }

    pub fn close_overlay(&mut self, tx: &mut Tx) {
        if self.overlay != Overlay::None {
            self.overlay = Overlay::None;
            self.query.focused = false;
        }
        self.editor.focused = true;
        tx.focus("editor", false);
    }

    /// Note indices for the browser: pinned first, then most recently opened, filtered by the query.
    pub fn browse_list(&self) -> Vec<usize> {
        let q = self.query.text.trim().to_lowercase();
        let mut list: Vec<usize> = (0..self.notes.len())
            .filter(|&i| {
                let n = &self.notes[i];
                let body = if i == self.current { &self.editor.text } else { &n.body };
                (i == self.current || !body.trim().is_empty()) && (q.is_empty() || body.to_lowercase().contains(&q))
            })
            .collect();
        list.sort_by_key(|&i| {
            let n = &self.notes[i];
            (!self.is_pinned(&n.id), i != self.current, std::cmp::Reverse((n.opened, n.modified)))
        });
        list
    }

    pub fn body_of(&self, index: usize) -> &str {
        if index == self.current { &self.editor.text } else { &self.notes[index].body }
    }
}

impl remote::Notes for App {
    fn notes(&self) -> Vec<(String, String)> {
        (0..self.notes.len())
            .filter(|&i| self.notes[i].on_disk)
            .map(|i| (self.notes[i].id.clone(), self.body_of(i).to_owned()))
            .collect()
    }

    fn body(&self, id: &str) -> Option<String> {
        let i = self.notes.iter().position(|n| n.id == id && n.on_disk)?;
        Some(self.body_of(i).to_owned())
    }

    fn apply(&mut self, id: &str, apply: Apply) {
        self.apply_remote(id, apply);
    }
}
