//! The browser build's [`Store`]: notes encrypted in IndexedDB, with the desktop store's API.
//!
//! Nothing readable is written: notes are sealed under blinded ids and settings under the vault
//! key, which lives only in memory, so every visit starts locked ([`Store::gate`]).
//!
//! Writes go out as soon as they are made and IndexedDB commits them in order. A tab that closes
//! can't wait for a commit, so [`Store::flush`] copies writes still in flight to `localStorage`,
//! which is synchronous, and the next load applies them.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use js_sys::{Array, Uint8Array};
use rune::Waker;
use rune::time::{SystemTime, UNIX_EPOCH};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

use crate::crypto::{self, Cost, Error, Lock, Vault};
use crate::passkey::Record;
use crate::store::{self, Gate, Loaded, Settings};
use crate::vault::{self, Data, Opening, Raw, Row, Write};

#[wasm_bindgen(inline_js = r#"
const NAME = 'markdown-note';
const UNSAVED = 'markdown-note:unsaved';
const pending = new Map();
let pendingSettings = null;
let pendingOpen = null;
let stopped = false;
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
        tx.onerror = tx.onabort = () => reject(tx.error ?? new Error('aborted'));
    });
}

async function write(stores, fill) {
    if (stopped) return;
    const db = await open();
    const tx = db.transaction(stores, 'readwrite');
    fill(tx);
    await committed(tx);
}

function toBase64(bytes) {
    let s = '';
    for (let i = 0; i < bytes.length; i += 0x8000) {
        s += String.fromCharCode.apply(null, bytes.subarray(i, i + 0x8000));
    }
    return btoa(s);
}

function fromBase64(text) {
    const s = atob(text);
    const out = new Uint8Array(s.length);
    for (let i = 0; i < s.length; i++) out[i] = s.charCodeAt(i);
    return out;
}

const packWrite = w => w.map(v => v instanceof Uint8Array ? toBase64(v) : v);

function unpackWrite(w) {
    if (w[0] === 'note') return ['note', w[1], fromBase64(w[2]), w[3]];
    if (w[0] === 'settings') return ['settings', fromBase64(w[1])];
    return w;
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

function applyWrites(notes, meta, writes, existingLock) {
    for (const w of writes) {
        switch (w[0]) {
            case 'lock':
                if (w[2] && existingLock != null) throw new Error('a vault already exists');
                meta.put(w[1], 'lock');
                break;
            case 'note': notes.put({ id: w[1], data: w[2], modified: w[3] }); break;
            case 'remove': notes.delete(w[1]); break;
            case 'settings': meta.put(w[1], 'settings'); break;
        }
    }
}

function applyUnsaved(unsaved, notes, meta, existingLock) {
    if (unsaved.v === 2) {
        if (unsaved.open) applyWrites(notes, meta, unsaved.open.map(unpackWrite), existingLock);
        for (const n of unsaved.notes) notes.put({ id: n.id, data: fromBase64(n.data), modified: n.modified });
        if (unsaved.settings) meta.put(fromBase64(unsaved.settings), 'settings');
    } else {
        for (const note of unsaved.notes ?? []) notes.put(note);
        if (typeof unsaved.settings === 'string') meta.put(unsaved.settings, 'settings');
    }
}

// A browser with no vault of its own joins the sync server's, if this page has one.
async function serverLock() {
    try {
        const r = await fetch('/api/lock', { cache: 'no-store', signal: AbortSignal.timeout(5000) });
        if (!r.ok) return null;
        const { lock } = await r.json();
        return typeof lock === 'string' ? lock : null;
    } catch {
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
        const lock = meta.get('lock');
        let rows, settings, lockHex, sync, passkey;
        lock.onsuccess = () => {
            try {
                if (unsaved) applyUnsaved(unsaved, notes, meta, lock.result);
            } catch (e) {
                console.error('markdown-note: dropped unsaved edits', e);
            }
            rows = notes.getAll();
            settings = meta.get('settings');
            lockHex = meta.get('lock');
            sync = meta.get('sync');
            passkey = meta.get('passkey');
        };
        await committed(tx);
        if (unsaved) localStorage.removeItem(UNSAVED);
        const local = lockHex.result ?? null;
        const remote = local === null ? await serverLock() : null;
        done(
            rows.result.map(n => [n.id, n.body ?? null, n.data ?? null, n.modified]),
            settings.result ?? null,
            local ?? remote,
            null,
            sync.result ?? null,
            remote !== null,
            local !== null ? passkey.result ?? null : null,
        );
    } catch (e) {
        done([], null, null, String(e?.message ?? e), null, false, null);
    }
}

function stop(message) {
    stopped = true;
    pending.clear();
    pendingSettings = pendingOpen = null;
    alert(message);
    location.reload();
}

export function mnApply(writes) {
    pendingOpen = writes;
    (async () => {
        const db = await open();
        const tx = db.transaction(['notes', 'meta'], 'readwrite');
        const notes = tx.objectStore('notes');
        const meta = tx.objectStore('meta');
        const lock = meta.get('lock');
        let conflict = false;
        lock.onsuccess = () => {
            try {
                applyWrites(notes, meta, writes, lock.result);
            } catch (e) {
                conflict = true;
                tx.abort();
            }
        };
        try {
            await committed(tx);
            if (pendingOpen === writes) pendingOpen = null;
        } catch (e) {
            if (!conflict) throw e;
            stop('A passphrase was already set in another tab. This page will reload so you can unlock with it.');
        }
    })().catch(e => console.error('markdown-note: cannot save the vault', e));
}

export function mnPut(id, data, modified) {
    if (stopped) return;
    const note = { id, data, modified };
    pending.set(id, note);
    write(['notes'], tx => tx.objectStore('notes').put(note)).then(
        () => { if (pending.get(id) === note) pending.delete(id); },
        e => console.error('markdown-note: cannot save a note', e),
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
    }).catch(e => console.error('markdown-note: cannot move a note to the trash', e));
}

export function mnPutSettings(data) {
    if (stopped) return;
    pendingSettings = data;
    write(['meta'], tx => tx.objectStore('meta').put(data, 'settings')).then(
        () => { if (pendingSettings === data) pendingSettings = null; },
        e => console.error('markdown-note: cannot save settings', e),
    );
}

export function mnPutSync(data) {
    if (stopped) return;
    write(['meta'], tx => tx.objectStore('meta').put(data, 'sync'))
        .catch(e => console.error('markdown-note: cannot save the sync state', e));
}

export function mnPutPasskey(record) {
    if (stopped) return;
    write(['meta'], tx => {
        const meta = tx.objectStore('meta');
        if (record) meta.put(record, 'passkey');
        else meta.delete('passkey');
    }).catch(e => console.error('markdown-note: cannot save the passkey', e));
}

export function mnStash() {
    if (stopped || (pending.size === 0 && pendingSettings === null && pendingOpen === null)) return;
    try {
        localStorage.setItem(UNSAVED, JSON.stringify({
            v: 2,
            open: pendingOpen?.map(packWrite) ?? null,
            notes: [...pending.values()].map(n => ({ id: n.id, data: toBase64(n.data), modified: n.modified })),
            settings: pendingSettings ? toBase64(pendingSettings) : null,
        }));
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
    #[wasm_bindgen(js_name = mnApply)]
    fn js_apply(writes: Array);
    #[wasm_bindgen(js_name = mnPut)]
    fn js_put(id: &str, data: Uint8Array, modified: f64);
    #[wasm_bindgen(js_name = mnTrash)]
    fn js_trash(id: &str, at: f64);
    #[wasm_bindgen(js_name = mnPutSettings)]
    fn js_put_settings(data: Uint8Array);
    #[wasm_bindgen(js_name = mnPutSync)]
    fn js_put_sync(data: Uint8Array);
    #[wasm_bindgen(js_name = mnPutPasskey)]
    fn js_put_passkey(record: JsValue);
    #[wasm_bindgen(js_name = mnStash)]
    fn js_stash();
    #[wasm_bindgen(js_name = mnError)]
    fn js_error(message: &str);
}

fn ms_of(t: SystemTime) -> f64 {
    t.duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

fn time_of(ms: &JsValue) -> SystemTime {
    let ms = ms
        .as_f64()
        .filter(|ms| ms.is_finite() && *ms >= 0.0)
        .unwrap_or(0.0);
    UNIX_EPOCH + Duration::from_secs_f64(ms / 1000.0)
}

fn bytes_of(value: &JsValue) -> Option<Vec<u8>> {
    value.dyn_ref::<Uint8Array>().map(Uint8Array::to_vec)
}

fn decode_rows(rows: &JsValue) -> Vec<Row> {
    let Some(rows) = rows.dyn_ref::<Array>() else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let row = row.dyn_into::<Array>().ok()?;
            let key = row.get(0).as_string()?;
            let data = match (row.get(1).as_string(), bytes_of(&row.get(2))) {
                (_, Some(sealed)) => Data::Sealed(sealed),
                (Some(body), None) => Data::Plain(body),
                (None, None) => return None,
            };
            Some(Row {
                key,
                data,
                modified: time_of(&row.get(3)),
            })
        })
        .collect()
}

fn decode_passkey(value: &JsValue) -> Option<Record> {
    let field = |name: &str| bytes_of(&js_sys::Reflect::get(value, &name.into()).ok()?);
    if !value.is_object() {
        return None;
    }
    Some(Record {
        id: field("id")?,
        salt: field("salt")?,
        wrapped: field("wrapped")?,
    })
}

fn encode_passkey(record: &Record) -> JsValue {
    let object = js_sys::Object::new();
    for (name, bytes) in [("id", &record.id), ("salt", &record.salt), ("wrapped", &record.wrapped)] {
        js_sys::Reflect::set(&object, &name.into(), &Uint8Array::from(&bytes[..])).ok();
    }
    object.into()
}

fn encode_writes(writes: &[Write]) -> Array {
    writes
        .iter()
        .map(|w| -> JsValue {
            let parts: Vec<JsValue> = match w {
                Write::Lock { hex, fresh } => {
                    vec!["lock".into(), hex.as_str().into(), (*fresh).into()]
                }
                Write::Note {
                    key,
                    data,
                    modified,
                } => vec![
                    "note".into(),
                    key.as_str().into(),
                    Uint8Array::from(&data[..]).into(),
                    ms_of(*modified).into(),
                ],
                Write::Remove(key) => vec!["remove".into(), key.as_str().into()],
                Write::Settings(data) => {
                    vec!["settings".into(), Uint8Array::from(&data[..]).into()]
                }
            };
            parts.into_iter().collect::<Array>().into()
        })
        .collect()
}

enum Phase {
    Loading,
    Locked(Raw),
    Open { vault: Rc<Vault>, lock: String, relocked: bool },
    /// Headless runs, and a database that can't be opened: nothing is written.
    Memory,
}

struct Inner {
    phase: Phase,
    loaded: Option<Loaded>,
    passkey: Option<Record>,
}

pub struct Store {
    inner: Rc<RefCell<Inner>>,
}

impl Store {
    /// Opens the database and reads what it holds; `waker` is called when the read lands.
    pub fn start(waker: Waker) -> Store {
        let inner = Rc::new(RefCell::new(Inner {
            phase: Phase::Loading,
            loaded: None,
            passkey: None,
        }));
        let slot = inner.clone();
        let done = Closure::once_into_js(
            move |rows: JsValue,
                  settings: JsValue,
                  lock: JsValue,
                  error: JsValue,
                  sync: JsValue,
                  from_server: JsValue,
                  passkey: JsValue| {
                let mut inner = slot.borrow_mut();
                inner.passkey = decode_passkey(&passkey);
                if let Some(error) = error.as_string() {
                    js_error(&format!("cannot open the notes database: {error}"));
                    inner.phase = Phase::Memory;
                    inner.loaded = Some(Loaded {
                        notes: Vec::new(),
                        settings: store::default_settings(),
                        sync_state: None,
                    });
                } else {
                    let settings = match (settings.as_string(), bytes_of(&settings)) {
                        (_, Some(sealed)) => Some(Data::Sealed(sealed)),
                        (Some(json), None) => Some(Data::Plain(json)),
                        (None, None) => None,
                    };
                    inner.phase = Phase::Locked(Raw {
                        lock: lock.as_string(),
                        lock_from_server: from_server.as_bool() == Some(true),
                        notes: decode_rows(&rows),
                        settings,
                        sync: bytes_of(&sync),
                    });
                }
                drop(inner);
                waker();
            },
        );
        js_load(done);
        Store { inner }
    }

    /// An inert store for headless runs (never touches the database).
    pub fn memory(notes: Vec<store::Note>, settings: Settings) -> Store {
        Store {
            inner: Rc::new(RefCell::new(Inner {
                phase: Phase::Memory,
                loaded: Some(Loaded { notes, settings, sync_state: None }),
                passkey: None,
            })),
        }
    }

    pub fn gate(&self) -> Gate {
        match &self.inner.borrow().phase {
            Phase::Loading => Gate::Loading,
            Phase::Locked(raw) if raw.has_lock() => Gate::Unlock,
            Phase::Locked(_) => Gate::Create,
            Phase::Open { .. } | Phase::Memory => Gate::Open,
        }
    }

    /// Unlocks (or first creates) the vault and lands the notes for [`Self::take_loaded`].
    /// Returns the recovery key of a vault just created. Slow on purpose: it stretches the
    /// passphrase.
    pub fn open_vault(&self, opening: Opening) -> Result<Option<String>, Error> {
        let mut inner = self.inner.borrow_mut();
        let Phase::Locked(raw) = &inner.phase else {
            return Ok(None);
        };
        let opened = raw.open(opening, Cost::DEFAULT)?;
        for problem in &opened.problems {
            js_error(problem);
        }
        if !opened.writes.is_empty() {
            js_apply(encode_writes(&opened.writes));
        }
        inner.phase = Phase::Open {
            vault: Rc::new(opened.vault),
            lock: opened.lock,
            relocked: opened.relocked,
        };
        inner.loaded = Some(opened.loaded);
        Ok(opened.recovery_key)
    }

    /// The passkey this browser unlocks with, if one is set up.
    pub fn passkey(&self) -> Option<Record> {
        self.inner.borrow().passkey.clone()
    }

    /// Wraps the open vault's key under a passkey's secret and keeps it.
    pub fn set_passkey(&self, id: Vec<u8>, salt: Vec<u8>, secret: &[u8]) -> Result<(), Error> {
        let mut inner = self.inner.borrow_mut();
        let Phase::Open { vault, lock, .. } = &inner.phase else {
            return Err(Error::Damaged);
        };
        let secret: &[u8; crypto::KEY] = secret.try_into().map_err(|_| Error::WrongPasskey)?;
        let wrapped = vault.wrap_for_passkey(&Lock::from_hex(lock)?, secret);
        let record = Record { id, salt, wrapped };
        js_put_passkey(encode_passkey(&record));
        inner.passkey = Some(record);
        Ok(())
    }

    pub fn forget_passkey(&self) {
        self.inner.borrow_mut().passkey = None;
        js_put_passkey(JsValue::NULL);
    }

    /// The open vault, for syncing.
    pub fn vault(&self) -> Option<Rc<Vault>> {
        match &self.inner.borrow().phase {
            Phase::Open { vault, .. } => Some(vault.clone()),
            _ => None,
        }
    }

    pub fn local_lock(&self) -> Option<crate::remote::LocalLock> {
        match &self.inner.borrow().phase {
            Phase::Open { lock, relocked, .. } => Some(crate::remote::LocalLock { hex: lock.clone(), changed: *relocked }),
            _ => None,
        }
    }

    /// Keeps the server's lock for this vault (the passphrase was changed on another device).
    pub fn adopt_lock(&self, hex: &str) {
        if let Phase::Open { lock, relocked, .. } = &mut self.inner.borrow_mut().phase {
            *lock = hex.to_owned();
            *relocked = false;
            js_apply(encode_writes(&[Write::Lock { hex: hex.to_owned(), fresh: false }]));
        }
    }

    pub fn save_sync_state(&self, state: &str) {
        if let Phase::Open { vault, .. } = &self.inner.borrow().phase {
            js_put_sync(Uint8Array::from(&vault.seal(vault::SYNC, state.as_bytes())[..]));
        }
    }

    pub fn take_loaded(&self) -> Option<Loaded> {
        self.inner.try_borrow_mut().ok()?.loaded.take()
    }

    pub fn save(&self, id: &str, body: &str) {
        if let Phase::Open { vault, .. } = &self.inner.borrow().phase
            && store::check_id(id)
        {
            let (key, data) = vault.seal_note(id, body);
            js_put(&key, Uint8Array::from(&data[..]), ms_of(SystemTime::now()));
        }
    }

    pub fn delete(&self, id: &str) {
        if let Phase::Open { vault, .. } = &self.inner.borrow().phase
            && store::check_id(id)
        {
            js_trash(&vault.blind(id), ms_of(SystemTime::now()));
        }
    }

    pub fn save_settings(&self, settings: &Settings) {
        if let Phase::Open { vault, .. } = &self.inner.borrow().phase {
            let json = store::settings_to_json(settings);
            let data = vault.seal(vault::SETTINGS, json.as_bytes());
            js_put_settings(Uint8Array::from(&data[..]));
        }
    }

    /// Can't wait for IndexedDB in a closing tab: keeps writes still in flight for the next load.
    pub fn flush(&self) {
        if matches!(self.inner.borrow().phase, Phase::Open { .. }) {
            js_stash();
        }
    }

    pub fn path_of(&self, id: &str) -> PathBuf {
        PathBuf::from(format!("{id}.md"))
    }
}
