//! Notes on disk: one Markdown file per note, written off the UI thread. In a browser the
//! same [`Store`] API is backed by IndexedDB (see [`crate::idb`]).
#![allow(dead_code)]

#[cfg(not(target_arch = "wasm32"))]
use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::hash::{DefaultHasher, Hash, Hasher};
#[cfg(not(target_arch = "wasm32"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc::{self, Receiver, Sender};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::{Arc, Mutex, TryLockError};
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
use rune::Waker;
use rune::time::{SystemTime, UNIX_EPOCH};

#[cfg(target_arch = "wasm32")]
pub use crate::idb::Store;

#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    /// File stem; stable for the note's life.
    pub id: String,
    pub body: String,
    pub modified: SystemTime,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub floating: bool,
    /// "edit", "split" or "preview".
    pub mode: String,
    pub last_note: Option<String>,
    pub pinned: Vec<String>,
    /// (note id, unix seconds) of when each note was last opened.
    pub opened: Vec<(String, u64)>,
    /// A theme variant id, or a family id to follow the system (see [`crate::theme::resolve`]).
    pub theme: String,
    /// The sync server this desktop syncs with; its vault key is in the Keychain.
    pub sync_url: Option<String>,
}

/// Whether the notes can be shown yet. Only the browser's notes are encrypted at rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Loading,
    /// No vault yet: a passphrase has to be chosen.
    Create,
    Unlock,
    Open,
}

#[derive(Debug)]
pub struct Loaded {
    pub notes: Vec<Note>,
    pub settings: Settings,
    /// What [`crate::sync::Client`] last saved, if anything.
    pub sync_state: Option<String>,
}

const DIR_ENV: &str = "MARKDOWN_NOTE_DIR";
const APP_ID: &str = "dev.markdown-note";
#[cfg(not(target_arch = "wasm32"))]
const TRASH: &str = ".trash";
#[cfg(not(target_arch = "wasm32"))]
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);

/// The notes folder: `$MARKDOWN_NOTE_DIR`, else `<platform data dir>/dev.markdown-note/notes`.
pub fn notes_dir() -> PathBuf {
    if let Some(dir) = env_dir() {
        return dir;
    }
    match rune::dirs::AppDirs::new(APP_ID) {
        Some(dirs) => dirs.data().join("notes"),
        None => rune::dirs::home()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".markdown-note")
            .join("notes"),
    }
}

fn env_dir() -> Option<PathBuf> {
    std::env::var_os(DIR_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Where settings live: next to the notes folder in the app's data dir, or, when
/// `$MARKDOWN_NOTE_DIR` points at a user-chosen folder, hidden inside it so that folder's
/// parent is never written to.
pub fn settings_path() -> PathBuf {
    let dir = notes_dir();
    if env_dir().is_some() {
        return dir.join(".settings.json");
    }
    settings_beside(&dir)
}

/// Where the sync engine keeps what it last agreed with the server: beside the settings.
fn sync_state_path(settings: &Path) -> PathBuf {
    let name = if settings.file_name().is_some_and(|n| n == ".settings.json") { ".sync.json" } else { "sync.json" };
    settings.with_file_name(name)
}

fn settings_beside(notes: &Path) -> PathBuf {
    match notes.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join("settings.json"),
        _ => notes.join(".settings.json"),
    }
}

static LAST_ID: AtomicU64 = AtomicU64::new(0);

/// `note-YYYYMMDD-HHMMSS-xxxx` in UTC; ids issued by one process are unique and increase.
pub fn new_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let candidate = (now.as_secs() << 16) | u64::from((now.subsec_nanos() >> 14) & 0xffff);
    let mut last = LAST_ID.load(Ordering::Relaxed);
    let id = loop {
        let next = if candidate > last {
            candidate
        } else {
            last + 1
        };
        match LAST_ID.compare_exchange_weak(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break next,
            Err(seen) => last = seen,
        }
    };
    let secs = id >> 16;
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let tod = secs % 86_400;
    format!(
        "note-{y:04}{m:02}{d:02}-{:02}{:02}{:02}-{:04x}",
        tod / 3600,
        tod / 60 % 60,
        tod % 60,
        id & 0xffff
    )
}

/// Howard Hinnant's days-since-1970-01-01 to proleptic Gregorian (year, month, day).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

const TITLE_MAX: usize = 80;

/// Display title: first non-empty line with Markdown markers stripped, else "Untitled".
pub fn title_of(body: &str) -> String {
    first_title_line(body).map_or_else(|| "Untitled".to_string(), truncate)
}

/// Whether the note has a line [`title_of`] would use, rather than its "Untitled" fallback.
pub fn has_title(body: &str) -> bool {
    first_title_line(body).is_some()
}

fn first_title_line(body: &str) -> Option<&str> {
    body.lines().map(str::trim).find_map(|line| {
        if line.starts_with("```") || line.starts_with("~~~") || is_rule(line) {
            return None;
        }
        Some(strip_markers(line)).filter(|t| !t.is_empty())
    })
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact.len() >= 3
        && ["-", "*", "_"]
            .iter()
            .any(|m| compact.chars().all(|c| c.to_string() == *m))
}

fn strip_markers(mut s: &str) -> &str {
    loop {
        let before = s;
        s = s.trim_start_matches('#').trim_start();
        s = s.trim_start_matches('>').trim_start();
        for marker in ["- ", "* ", "+ "] {
            if let Some(rest) = s.strip_prefix(marker) {
                s = rest.trim_start();
            }
        }
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let rest = &s[digits..];
            if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
                s = rest.trim_start();
            }
        }
        for box_ in ["[ ]", "[x]", "[X]"] {
            if let Some(rest) = s.strip_prefix(box_)
                && (rest.is_empty() || rest.starts_with(char::is_whitespace))
            {
                s = rest.trim_start();
            }
        }
        s = s.trim();
        for wrap in ["**", "__", "`"] {
            if s.len() >= 2 * wrap.len() && s.starts_with(wrap) && s.ends_with(wrap) {
                s = s[wrap.len()..s.len() - wrap.len()].trim();
            }
        }
        if s == before {
            return s;
        }
    }
}

fn truncate(s: &str) -> String {
    match s.char_indices().nth(TITLE_MAX) {
        None => s.to_string(),
        Some((cut, _)) => format!("{}…", s[..cut].trim_end()),
    }
}

/// Ids are file stems: no separators, no `..`, nothing hidden.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && !id.contains("..")
        && !id.contains(['/', '\\', ':', '\0'])
}

#[cfg(not(target_arch = "wasm32"))]
enum Msg {
    Save(String, String),
    Delete(String),
    Settings(Settings),
    SyncState(String),
    Flush(Sender<()>),
}

#[cfg(not(target_arch = "wasm32"))]
pub struct Store {
    dir: PathBuf,
    tx: Option<Sender<Msg>>,
    loaded: Arc<Mutex<Option<Loaded>>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Store {
    /// Starts the IO thread and begins loading; `waker` is called when the load lands.
    pub fn start(waker: Waker) -> Store {
        Store::start_in(notes_dir(), settings_path(), waker)
    }

    fn start_in(dir: PathBuf, settings: PathBuf, waker: Waker) -> Store {
        let loaded = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let mut io = Io {
            dir: dir.clone(),
            sync_state: sync_state_path(&settings),
            settings,
            written: HashMap::new(),
        };
        let slot = loaded.clone();
        let wake = waker.clone();
        let spawned = std::thread::Builder::new()
            .name("markdown-note-io".into())
            .spawn(move || {
                let result = io.load();
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                wake();
                io.run(rx);
            });
        let tx = match spawned {
            Ok(_) => Some(tx),
            Err(e) => {
                eprintln!("markdown-note: could not start the IO thread: {e}");
                *loaded.lock().unwrap_or_else(|e| e.into_inner()) = Some(Loaded {
                    notes: Vec::new(),
                    settings: default_settings(),
                    sync_state: None,
                });
                waker();
                None
            }
        };
        Store { dir, tx, loaded }
    }

    /// An inert store for headless runs and tests (never touches disk).
    pub fn memory(notes: Vec<Note>, settings: Settings) -> Store {
        Store {
            dir: notes_dir(),
            tx: None,
            loaded: Arc::new(Mutex::new(Some(Loaded { notes, settings, sync_state: None }))),
        }
    }

    pub fn gate(&self) -> Gate {
        Gate::Open
    }

    /// Saves the sync engine's state; empty text removes it.
    pub fn save_sync_state(&self, state: &str) {
        self.send(Msg::SyncState(state.to_owned()));
    }

    pub fn open_vault(
        &self,
        _: crate::vault::Opening,
    ) -> Result<Option<String>, crate::crypto::Error> {
        Ok(None)
    }

    pub fn take_loaded(&self) -> Option<Loaded> {
        match self.loaded.try_lock() {
            Ok(mut slot) => slot.take(),
            Err(TryLockError::Poisoned(e)) => e.into_inner().take(),
            Err(TryLockError::WouldBlock) => None,
        }
    }

    pub fn save(&self, id: &str, body: &str) {
        if check_id(id) {
            self.send(Msg::Save(id.to_string(), body.to_string()));
        }
    }

    pub fn delete(&self, id: &str) {
        if check_id(id) {
            self.send(Msg::Delete(id.to_string()));
        }
    }

    pub fn save_settings(&self, settings: &Settings) {
        self.send(Msg::Settings(settings.clone()));
    }

    /// Blocks until every queued write has hit disk (used on quit).
    pub fn flush(&self) {
        let Some(tx) = &self.tx else { return };
        let (ack_tx, ack_rx) = mpsc::channel();
        if tx.send(Msg::Flush(ack_tx)).is_err() {
            eprintln!("markdown-note: IO thread is gone; flush skipped");
            return;
        }
        if ack_rx.recv_timeout(FLUSH_TIMEOUT).is_err() {
            eprintln!("markdown-note: flush did not finish");
        }
    }

    pub fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    fn send(&self, msg: Msg) {
        if let Some(tx) = &self.tx
            && tx.send(msg).is_err()
        {
            eprintln!("markdown-note: IO thread is gone; write dropped");
        }
    }
}

pub(crate) fn check_id(id: &str) -> bool {
    let ok = valid_id(id);
    if !ok {
        eprintln!("markdown-note: rejected note id {id:?}");
    }
    ok
}

pub(crate) fn default_settings() -> Settings {
    Settings {
        mode: "edit".to_string(),
        theme: crate::theme::DEFAULT.to_string(),
        ..Settings::default()
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct Io {
    dir: PathBuf,
    settings: PathBuf,
    sync_state: PathBuf,
    /// Hash of each note's body as last read from or written to disk.
    written: HashMap<String, u64>,
}

#[cfg(not(target_arch = "wasm32"))]
impl Io {
    fn load(&mut self) -> Loaded {
        if let Err(e) = fs::create_dir_all(&self.dir) {
            eprintln!("markdown-note: cannot create {}: {e}", self.dir.display());
        }
        let mut notes = self.read_notes();
        if notes.is_empty() {
            let id = new_id();
            self.write_note(&id, WELCOME);
            notes.push(Note {
                id,
                body: WELCOME.to_string(),
                modified: SystemTime::now(),
            });
        }
        notes.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.id.cmp(&a.id)));
        let sync_state = match fs::read_to_string(&self.sync_state) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                eprintln!("markdown-note: cannot read {}: {e}", self.sync_state.display());
                None
            }
        };
        Loaded {
            notes,
            settings: read_settings(&self.settings),
            sync_state,
        }
    }

    fn read_notes(&mut self) -> Vec<Note> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(e) => {
                eprintln!("markdown-note: cannot list {}: {e}", self.dir.display());
                return Vec::new();
            }
        };
        let mut notes = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                eprintln!("markdown-note: skipping non-UTF-8 file name {name:?}");
                continue;
            };
            let Some(id) = name.strip_suffix(".md") else {
                continue;
            };
            if !valid_id(id) {
                continue;
            }
            let path = entry.path();
            let meta = match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => meta,
                Ok(_) => continue,
                Err(e) => {
                    eprintln!("markdown-note: cannot stat {}: {e}", path.display());
                    continue;
                }
            };
            let bytes = match fs::read(&path) {
                Ok(bytes) => bytes,
                Err(e) => {
                    eprintln!("markdown-note: cannot read {}: {e}", path.display());
                    continue;
                }
            };
            let body = String::from_utf8_lossy(&bytes).into_owned();
            self.written.insert(id.to_string(), hash(&body));
            notes.push(Note {
                id: id.to_string(),
                body,
                modified: meta.modified().unwrap_or(UNIX_EPOCH),
            });
        }
        notes
    }

    fn run(&mut self, rx: Receiver<Msg>) {
        while let Ok(first) = rx.recv() {
            let mut batch = vec![first];
            batch.extend(rx.try_iter());
            let keep = plan(&batch);
            for (msg, keep) in batch.into_iter().zip(keep) {
                match msg {
                    Msg::Flush(ack) => {
                        let _ = ack.send(());
                    }
                    _ if !keep => {}
                    Msg::Save(id, body) => self.write_note(&id, &body),
                    Msg::Delete(id) => self.trash(&id),
                    Msg::Settings(settings) => {
                        if let Err(e) =
                            write_atomic(&self.settings, settings_to_json(&settings).as_bytes())
                        {
                            eprintln!(
                                "markdown-note: cannot write {}: {e}",
                                self.settings.display()
                            );
                        }
                    }
                    Msg::SyncState(state) if state.is_empty() => {
                        let _ = fs::remove_file(&self.sync_state);
                    }
                    Msg::SyncState(state) => {
                        if let Err(e) = write_atomic(&self.sync_state, state.as_bytes()) {
                            eprintln!("markdown-note: cannot write {}: {e}", self.sync_state.display());
                        }
                    }
                }
            }
        }
    }

    fn note_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    fn write_note(&mut self, id: &str, body: &str) {
        let h = hash(body);
        if self.written.get(id) == Some(&h) {
            return;
        }
        let path = self.note_path(id);
        match write_atomic(&path, body.as_bytes()) {
            Ok(()) => {
                self.written.insert(id.to_string(), h);
            }
            Err(e) => eprintln!("markdown-note: cannot write {}: {e}", path.display()),
        }
    }

    fn trash(&mut self, id: &str) {
        self.written.remove(id);
        let path = self.note_path(id);
        if !path.exists() {
            return;
        }
        let trash = self.dir.join(TRASH);
        if let Err(e) = fs::create_dir_all(&trash) {
            eprintln!("markdown-note: cannot create {}: {e}", trash.display());
            return;
        }
        let dest = trash.join(format!("{id}.md"));
        let _ = fs::remove_file(&dest);
        if let Err(e) = fs::rename(&path, &dest) {
            eprintln!(
                "markdown-note: cannot move {} to trash: {e}",
                path.display()
            );
        }
    }
}

/// Which messages of a batch still need doing: a save is dropped when a later save of the same
/// note follows with no delete or flush between, and settings likewise. Flushes are barriers.
#[cfg(not(target_arch = "wasm32"))]
fn plan(batch: &[Msg]) -> Vec<bool> {
    let mut keep = vec![true; batch.len()];
    let mut saved: HashSet<&str> = HashSet::new();
    let mut settings_later = false;
    let mut sync_later = false;
    for (i, msg) in batch.iter().enumerate().rev() {
        match msg {
            Msg::SyncState(_) => {
                keep[i] = !sync_later;
                sync_later = true;
            }
            Msg::Save(id, _) => keep[i] = saved.insert(id),
            Msg::Delete(id) => {
                saved.remove(id.as_str());
            }
            Msg::Settings(_) => {
                keep[i] = !settings_later;
                settings_later = true;
            }
            Msg::Flush(_) => {
                saved.clear();
                settings_later = false;
                sync_later = false;
            }
        }
    }
    keep
}

#[cfg(not(target_arch = "wasm32"))]
fn hash(body: &str) -> u64 {
    let mut h = DefaultHasher::new();
    body.hash(&mut h);
    h.finish()
}

#[cfg(not(target_arch = "wasm32"))]
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[cfg(not(target_arch = "wasm32"))]
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if cfg!(windows) {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(not(target_arch = "wasm32"))]
fn read_settings(path: &Path) -> Settings {
    match fs::read_to_string(path) {
        Ok(text) => settings_from_json(&text).unwrap_or_else(|| {
            eprintln!(
                "markdown-note: {} is corrupt; using defaults",
                path.display()
            );
            default_settings()
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => default_settings(),
        Err(e) => {
            eprintln!("markdown-note: cannot read {}: {e}", path.display());
            default_settings()
        }
    }
}

/// Settings as a small JSON object:
/// `{"floating":bool,"mode":str,"theme":str,"last_note":str|null,"pinned":[str],"opened":[[str,u64]]}`.
pub fn settings_to_json(s: &Settings) -> String {
    let mut out = String::from("{\n");
    out.push_str(&format!("  \"floating\": {},\n", s.floating));
    out.push_str(&format!("  \"mode\": {},\n", json_str(&s.mode)));
    out.push_str(&format!("  \"theme\": {},\n", json_str(&s.theme)));
    let last = s.last_note.as_deref().map_or("null".to_string(), json_str);
    out.push_str(&format!("  \"last_note\": {last},\n"));
    let pinned: Vec<String> = s.pinned.iter().map(|p| json_str(p)).collect();
    out.push_str(&format!("  \"pinned\": [{}],\n", pinned.join(", ")));
    let opened: Vec<String> = s
        .opened
        .iter()
        .map(|(id, t)| format!("[{}, {t}]", json_str(id)))
        .collect();
    out.push_str(&format!("  \"opened\": [{}]", opened.join(", ")));
    if let Some(url) = &s.sync_url {
        out.push_str(&format!(",\n  \"sync_url\": {}", json_str(url)));
    }
    out.push_str("\n}\n");
    out
}

pub(crate) fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Parses what [`settings_to_json`] writes; unknown keys and mistyped values are ignored.
/// `None` when the text is not JSON or not an object.
pub fn settings_from_json(text: &str) -> Option<Settings> {
    let Json::Obj(fields) = Parser::parse(text)? else {
        return None;
    };
    let mut s = default_settings();
    for (key, value) in fields {
        match (key.as_str(), value) {
            ("floating", Json::Bool(b)) => s.floating = b,
            ("mode", Json::Str(m)) if !m.is_empty() => s.mode = m,
            ("theme", Json::Str(t)) if !t.is_empty() => s.theme = t,
            ("last_note", Json::Str(id)) => s.last_note = Some(id),
            ("sync_url", Json::Str(url)) if !url.is_empty() => s.sync_url = Some(url),
            ("pinned", Json::Arr(items)) => {
                s.pinned = items
                    .into_iter()
                    .filter_map(|v| match v {
                        Json::Str(id) => Some(id),
                        _ => None,
                    })
                    .collect();
            }
            ("opened", Json::Arr(items)) => {
                s.opened = items
                    .into_iter()
                    .filter_map(|v| match v {
                        Json::Arr(pair) => match <[Json; 2]>::try_from(pair) {
                            Ok([Json::Str(id), Json::Num(n)]) => Some((id, json_u64(&n)?)),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
            }
            _ => {}
        }
    }
    Some(s)
}

pub(crate) fn json_u64(n: &str) -> Option<u64> {
    n.parse::<u64>().ok().or_else(|| {
        let f = n.parse::<f64>().ok()?;
        (f.is_finite() && f >= 0.0).then_some(f as u64)
    })
}

pub(crate) enum Json {
    Null,
    Bool(bool),
    Num(String),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

const MAX_DEPTH: usize = 32;

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

/// Parses a JSON document; `None` unless it is well formed.
pub(crate) fn parse_json(text: &str) -> Option<Json> {
    Parser::parse(text)
}

impl Parser<'_> {
    fn parse(text: &str) -> Option<Json> {
        let mut p = Parser {
            s: text.as_bytes(),
            i: 0,
        };
        let v = p.value(0)?;
        p.ws();
        (p.i == p.s.len()).then_some(v)
    }

    fn ws(&mut self) {
        while matches!(self.s.get(self.i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    fn eat(&mut self, lit: &[u8]) -> bool {
        let ok = self.s[self.i..].starts_with(lit);
        if ok {
            self.i += lit.len();
        }
        ok
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        match *self.s.get(self.i)? {
            b'n' => self.eat(b"null").then_some(Json::Null),
            b't' => self.eat(b"true").then_some(Json::Bool(true)),
            b'f' => self.eat(b"false").then_some(Json::Bool(false)),
            b'"' => self.string().map(Json::Str),
            b'[' => {
                self.i += 1;
                let mut items = Vec::new();
                self.ws();
                if self.eat(b"]") {
                    return Some(Json::Arr(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.ws();
                    if self.eat(b"]") {
                        return Some(Json::Arr(items));
                    }
                    if !self.eat(b",") {
                        return None;
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut fields = Vec::new();
                self.ws();
                if self.eat(b"}") {
                    return Some(Json::Obj(fields));
                }
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.ws();
                    if !self.eat(b":") {
                        return None;
                    }
                    fields.push((key, self.value(depth + 1)?));
                    self.ws();
                    if self.eat(b"}") {
                        return Some(Json::Obj(fields));
                    }
                    if !self.eat(b",") {
                        return None;
                    }
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = self.i;
                while matches!(
                    self.s.get(self.i),
                    Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                ) {
                    self.i += 1;
                }
                let n = std::str::from_utf8(&self.s[start..self.i]).ok()?;
                n.parse::<f64>().ok()?;
                Some(Json::Num(n.to_string()))
            }
            _ => None,
        }
    }

    fn string(&mut self) -> Option<String> {
        if !self.eat(b"\"") {
            return None;
        }
        let mut out: Vec<u8> = Vec::new();
        loop {
            let b = *self.s.get(self.i)?;
            self.i += 1;
            match b {
                b'"' => return String::from_utf8(out).ok(),
                b'\\' => {
                    let e = *self.s.get(self.i)?;
                    self.i += 1;
                    let c = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode_escape()?,
                        _ => return None,
                    };
                    let mut buf = [0; 4];
                    out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
                b => out.push(b),
            }
        }
    }

    /// After `\u`: four hex digits, joining a surrogate pair when one follows.
    fn unicode_escape(&mut self) -> Option<char> {
        let hi = self.hex4()?;
        if (0xD800..0xDC00).contains(&hi) && self.s[self.i..].starts_with(b"\\u") {
            let save = self.i;
            self.i += 2;
            let lo = self.hex4()?;
            if (0xDC00..0xE000).contains(&lo) {
                let cp = 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00);
                return Some(char::from_u32(cp).unwrap_or('\u{FFFD}'));
            }
            self.i = save;
        }
        Some(char::from_u32(hi).unwrap_or('\u{FFFD}'))
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.s.get(self.i..self.i + 4)?;
        let v = u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
        self.i += 4;
        Some(v)
    }
}

pub const WELCOME: &str = r#"# Welcome to Markdown Note

Every note is a plain Markdown file in your notes folder, saved as you type.

## Things to try

- [x] Open this note
- [ ] Type `/` at the start of a line to open the block menu
- [ ] Click a checkbox to tick it
- [ ] Press ⌘K for commands and ⌘P to browse notes
- [ ] Press ⌘N for a new note

## Shortcuts

| Keys | Does |
| --- | --- |
| ⌘K | Command palette |
| ⌘P | Browse notes |
| ⌘N | New note |
| ⌘E | Cycle Live, Source and Read |
| ⌘⇧F | Toggle floating (always on top) |

## Diagrams

```mermaid
flowchart LR
    Idea --> Note --> Done
```

## Code

```rust
fn main() {
    println!("Hello, notes!");
}
```

> [!TIP]
> Type `##` and a space for a heading, `-` for a list, `[]` for a checkbox, or `/` for any block.
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "markdown-note-test-{tag}-{}-{nanos}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
        fn notes(&self) -> PathBuf {
            self.0.join("notes")
        }
        fn settings(&self) -> PathBuf {
            self.0.join("settings.json")
        }
        fn start(&self) -> (Store, Loaded) {
            let store = Store::start_in(self.notes(), self.settings(), Arc::new(|| {}));
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                if let Some(loaded) = store.take_loaded() {
                    return (store, loaded);
                }
                assert!(Instant::now() < deadline, "load timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn load_creates_welcome_note() {
        let tmp = TempDir::new("welcome");
        let (store, loaded) = tmp.start();
        assert_eq!(loaded.notes.len(), 1);
        let note = &loaded.notes[0];
        assert_eq!(title_of(&note.body), "Welcome to Markdown Note");
        for needle in [
            "- [ ]",
            "| --- |",
            "```mermaid",
            "```rust",
            "⌘K",
            "⌘P",
            "⌘N",
            "⌘⇧F",
            "⌘E",
            "`/`",
        ] {
            assert!(note.body.contains(needle), "welcome lacks {needle}");
        }
        assert_eq!(
            fs::read_to_string(store.path_of(&note.id)).unwrap(),
            note.body
        );
        assert_eq!(loaded.settings, default_settings());
        assert!(store.take_loaded().is_none());
    }

    #[test]
    fn loads_existing_notes_newest_first() {
        let tmp = TempDir::new("existing");
        fs::create_dir_all(tmp.notes()).unwrap();
        fs::write(tmp.notes().join("old.md"), "old").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(tmp.notes().join("new.md"), b"new \xff").unwrap();
        fs::write(tmp.notes().join(".hidden.md"), "x").unwrap();
        fs::write(tmp.notes().join("readme.txt"), "x").unwrap();
        let (_store, loaded) = tmp.start();
        let ids: Vec<&str> = loaded.notes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["new", "old"]);
        assert_eq!(loaded.notes[0].body, "new \u{FFFD}");
    }

    #[test]
    fn save_then_flush_persists_and_coalesces() {
        let tmp = TempDir::new("save");
        let (store, _) = tmp.start();
        for i in 0..50 {
            store.save("draft", &format!("body {i}"));
        }
        store.flush();
        assert_eq!(
            fs::read_to_string(store.path_of("draft")).unwrap(),
            "body 49"
        );
        let leftovers: Vec<_> = fs::read_dir(tmp.notes())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn unchanged_body_is_not_rewritten() {
        let tmp = TempDir::new("same");
        let (store, _) = tmp.start();
        store.save("a", "same");
        store.flush();
        let path = store.path_of("a");
        fs::write(&path, "edited elsewhere").unwrap();
        store.save("a", "same");
        store.flush();
        assert_eq!(fs::read_to_string(&path).unwrap(), "edited elsewhere");
    }

    #[test]
    fn plan_keeps_last_save_per_note() {
        let (ack, _rx) = mpsc::channel();
        let s = |id: &str, b: &str| Msg::Save(id.into(), b.into());
        let batch = vec![
            s("a", "1"),
            s("b", "1"),
            s("a", "2"),
            Msg::Settings(Settings::default()),
            Msg::Delete("b".into()),
            s("b", "2"),
            Msg::Settings(Settings::default()),
            Msg::Flush(ack),
            s("a", "3"),
        ];
        assert_eq!(
            plan(&batch),
            [false, true, true, false, true, true, true, true, true]
        );
    }

    #[test]
    fn delete_moves_to_trash() {
        let tmp = TempDir::new("delete");
        let (store, _) = tmp.start();
        store.save("gone", "first");
        store.delete("gone");
        store.save("gone", "second");
        store.delete("gone");
        store.flush();
        assert!(!store.path_of("gone").exists());
        let trashed = tmp.notes().join(TRASH).join("gone.md");
        assert_eq!(fs::read_to_string(trashed).unwrap(), "second");
    }

    #[test]
    fn settings_round_trip() {
        let settings = Settings {
            floating: true,
            mode: "split".into(),
            last_note: Some("note-\"q\"\\path".into()),
            pinned: vec!["ünïcødé ✓ 🎉".into(), "tab\there\nline\u{1}".into()],
            opened: vec![("a".into(), 1_766_620_800), ("b".into(), u64::MAX)],
            theme: "tokyonight-storm".into(),
            sync_url: Some("https://notes.example.workers.dev".into()),
        };
        assert_eq!(
            settings_from_json(&settings_to_json(&settings)),
            Some(settings.clone())
        );

        let tmp = TempDir::new("settings");
        let (store, _) = tmp.start();
        store.save_settings(&Settings::default());
        store.save_settings(&settings);
        store.flush();
        drop(store);
        let (_store, loaded) = tmp.start();
        assert_eq!(loaded.settings, settings);
    }

    #[test]
    fn settings_parse_escapes_and_defaults() {
        let s = settings_from_json(
            r#"{"mode":"\u00e9\ud83c\udf89\/","pinned":[1,"x"],"extra":{"a":[null]}}"#,
        )
        .unwrap();
        assert_eq!(s.mode, "é🎉/");
        assert_eq!(s.pinned, ["x"]);
        assert_eq!(s.theme, crate::theme::DEFAULT, "a missing theme keeps the default");
        assert!(settings_from_json("{\"mode\": ").is_none());
        assert!(settings_from_json("[]").is_none());
        assert_eq!(settings_from_json("{}").unwrap(), default_settings());

        let tmp = TempDir::new("corrupt");
        fs::write(tmp.settings(), "not json").unwrap();
        let (_store, loaded) = tmp.start();
        assert_eq!(loaded.settings, default_settings());
    }

    #[test]
    fn titles() {
        let cases = [
            ("# Hello", "Hello"),
            ("\n\n  ## **Bold** heading  ", "**Bold** heading"),
            ("### **Bold**", "Bold"),
            ("> quote", "quote"),
            ("- [ ] task", "task"),
            ("* [x] done", "done"),
            ("+ item", "item"),
            ("12. numbered", "numbered"),
            ("`code`", "code"),
            ("__under__", "under"),
            ("#\n- [ ]\n---\nReal", "Real"),
            ("```rust\nfn x", "fn x"),
            ("", "Untitled"),
            ("   \n\t\n", "Untitled"),
        ];
        for (body, want) in cases {
            assert_eq!(title_of(body), want, "for {body:?}");
            assert_eq!(has_title(body), want != "Untitled", "for {body:?}");
        }
        assert!(has_title("# Untitled"));
        let long = "é".repeat(100);
        let t = title_of(&long);
        assert_eq!(t.chars().count(), TITLE_MAX + 1);
        assert!(t.ends_with('…'));
    }

    #[test]
    fn bad_ids_rejected() {
        let tmp = TempDir::new("badid");
        let (store, _) = tmp.start();
        for id in ["../escape", "a/b", "a\\b", "..", "", ".hidden"] {
            store.save(id, "x");
            store.delete(id);
        }
        store.flush();
        assert!(!tmp.0.join("escape.md").exists());
        assert!(!tmp.notes().join("a").exists());
        assert!(valid_id("note-20261225-000000-00ff"));
    }

    #[test]
    fn ids_are_unique_sortable_and_valid() {
        let ids: Vec<String> = (0..1000).map(|_| new_id()).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, ids);
        assert!(
            ids.iter()
                .all(|id| valid_id(id) && id.len() == "note-YYYYMMDD-HHMMSS-xxxx".len())
        );
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_447), (2025, 12, 25));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
    }

    #[test]
    fn memory_store_is_inert() {
        let note = Note {
            id: "m".into(),
            body: "# M".into(),
            modified: UNIX_EPOCH,
        };
        let store = Store::memory(vec![note.clone()], default_settings());
        store.save("m", "changed");
        store.delete("m");
        store.save_settings(&Settings::default());
        store.flush();
        let loaded = store.take_loaded().unwrap();
        assert_eq!(loaded.notes, [note]);
        assert!(store.take_loaded().is_none());
        assert!(store.path_of("m").ends_with("m.md"));
    }
}
