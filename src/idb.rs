//! The browser build's [`Store`]: notes in IndexedDB, with the desktop store's API.
//!
//! Writes go out as soon as they are made and IndexedDB commits them in order. A tab that closes
//! can't wait for a commit, so [`Store::flush`] copies writes still in flight to `localStorage`,
//! which is synchronous, and the next load applies them.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use js_sys::Array;
use rune::Waker;
use rune::time::{SystemTime, UNIX_EPOCH};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::store::{self, Loaded, Note, Settings};

#[wasm_bindgen(inline_js = r#"
const NAME = 'markdown-note';
const UNSAVED = 'markdown-note:unsaved';
const pending = new Map();
let pendingSettings = null;
let opening = null;

function open() {
    opening ??= new Promise((resolve, reject) => {
        const req = indexedDB.open(NAME, 1);
        req.onupgradeneeded = () => {
            const db = req.result;
            db.createObjectStore('notes', { keyPath: 'id' });
            db.createObjectStore('trash', { keyPath: 'id' });
            db.createObjectStore('meta');
        };
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => reject(req.error);
        req.onblocked = () => reject(new Error('another tab is upgrading the notes database'));
    });
    return opening;
}

function committed(tx) {
    return new Promise((resolve, reject) => {
        tx.oncomplete = () => resolve();
        tx.onerror = tx.onabort = () => reject(tx.error);
    });
}

async function write(stores, fill) {
    const db = await open();
    const tx = db.transaction(stores, 'readwrite');
    fill(tx);
    await committed(tx);
}

function takeUnsaved() {
    try {
        const raw = localStorage.getItem(UNSAVED);
        return raw ? JSON.parse(raw) : null;
    } catch (e) {
        console.error('markdown-note: unreadable unsaved edits', e);
        return null;
    }
}

export async function mnLoad(done) {
    try {
        const db = await open();
        const unsaved = takeUnsaved();
        const tx = db.transaction(['notes', 'meta'], 'readwrite');
        const notes = tx.objectStore('notes');
        const meta = tx.objectStore('meta');
        for (const note of unsaved?.notes ?? []) notes.put(note);
        if (typeof unsaved?.settings === 'string') meta.put(unsaved.settings, 'settings');
        const all = notes.getAll();
        const settings = meta.get('settings');
        await committed(tx);
        if (unsaved) localStorage.removeItem(UNSAVED);
        done(all.result.map(n => [n.id, n.body, n.modified]), settings.result ?? null, null);
    } catch (e) {
        done([], null, String(e?.message ?? e));
    }
}

export function mnPut(id, body, modified) {
    const note = { id, body, modified };
    pending.set(id, note);
    write(['notes'], tx => tx.objectStore('notes').put(note)).then(
        () => { if (pending.get(id) === note) pending.delete(id); },
        e => console.error(`markdown-note: cannot save ${id}`, e),
    );
}

export function mnTrash(id, at) {
    pending.delete(id);
    write(['notes', 'trash'], tx => {
        const notes = tx.objectStore('notes');
        const get = notes.get(id);
        get.onsuccess = () => {
            if (!get.result) return;
            tx.objectStore('trash').put({ ...get.result, trashed: at });
            notes.delete(id);
        };
    }).catch(e => console.error(`markdown-note: cannot move ${id} to trash`, e));
}

export function mnPutSettings(json) {
    pendingSettings = json;
    write(['meta'], tx => tx.objectStore('meta').put(json, 'settings')).then(
        () => { if (pendingSettings === json) pendingSettings = null; },
        e => console.error('markdown-note: cannot save settings', e),
    );
}

export function mnStash() {
    if (pending.size === 0 && pendingSettings === null) return;
    try {
        localStorage.setItem(UNSAVED, JSON.stringify({ notes: [...pending.values()], settings: pendingSettings }));
    } catch (e) {
        console.error('markdown-note: cannot keep unsaved edits', e);
    }
}

export function mnError(message) {
    console.error(`markdown-note: ${message}`);
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = mnLoad)]
    fn js_load(done: JsValue);
    #[wasm_bindgen(js_name = mnPut)]
    fn js_put(id: &str, body: &str, modified: f64);
    #[wasm_bindgen(js_name = mnTrash)]
    fn js_trash(id: &str, at: f64);
    #[wasm_bindgen(js_name = mnPutSettings)]
    fn js_put_settings(json: &str);
    #[wasm_bindgen(js_name = mnStash)]
    fn js_stash();
    #[wasm_bindgen(js_name = mnError)]
    fn js_error(message: &str);
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn decode(notes: &JsValue) -> Vec<Note> {
    let Some(rows) = notes.dyn_ref::<Array>() else { return Vec::new() };
    rows.iter()
        .filter_map(|row| {
            let row = row.dyn_into::<Array>().ok()?;
            let id = row.get(0).as_string().filter(|id| store::valid_id(id))?;
            let body = row.get(1).as_string()?;
            let ms = row.get(2).as_f64().filter(|ms| ms.is_finite() && *ms >= 0.0).unwrap_or(0.0);
            Some(Note { id, body, modified: UNIX_EPOCH + Duration::from_secs_f64(ms / 1000.0) })
        })
        .collect()
}

pub struct Store {
    persist: bool,
    loaded: Rc<RefCell<Option<Loaded>>>,
}

impl Store {
    /// Opens the database and begins loading; `waker` is called when the load lands.
    pub fn start(waker: Waker) -> Store {
        let loaded = Rc::new(RefCell::new(None));
        let slot = loaded.clone();
        let done = Closure::once_into_js(move |notes: JsValue, settings: JsValue, error: JsValue| {
            if let Some(error) = error.as_string() {
                js_error(&format!("cannot open the notes database: {error}"));
            }
            let mut notes = decode(&notes);
            if notes.is_empty() && error.is_null() {
                let id = store::new_id();
                js_put(&id, store::WELCOME, now_ms());
                notes.push(Note { id, body: store::WELCOME.to_string(), modified: SystemTime::now() });
            }
            notes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.id.cmp(&a.id)));
            let settings = settings
                .as_string()
                .map(|json| {
                    store::settings_from_json(&json).unwrap_or_else(|| {
                        js_error("saved settings are corrupt; using defaults");
                        store::default_settings()
                    })
                })
                .unwrap_or_else(store::default_settings);
            *slot.borrow_mut() = Some(Loaded { notes, settings });
            waker();
        });
        js_load(done);
        Store { persist: true, loaded }
    }

    /// An inert store for headless runs (never touches the database).
    pub fn memory(notes: Vec<Note>, settings: Settings) -> Store {
        Store { persist: false, loaded: Rc::new(RefCell::new(Some(Loaded { notes, settings }))) }
    }

    pub fn take_loaded(&self) -> Option<Loaded> {
        self.loaded.try_borrow_mut().ok()?.take()
    }

    pub fn save(&self, id: &str, body: &str) {
        if self.persist && store::check_id(id) {
            js_put(id, body, now_ms());
        }
    }

    pub fn delete(&self, id: &str) {
        if self.persist && store::check_id(id) {
            js_trash(id, now_ms());
        }
    }

    pub fn save_settings(&self, settings: &Settings) {
        if self.persist {
            js_put_settings(&store::settings_to_json(settings));
        }
    }

    /// Can't wait for IndexedDB in a closing tab: keeps writes still in flight for the next load.
    pub fn flush(&self) {
        if self.persist {
            js_stash();
        }
    }

    pub fn path_of(&self, id: &str) -> PathBuf {
        PathBuf::from(format!("{id}.md"))
    }
}
