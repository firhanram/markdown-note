//! Syncing with the server: what goes over the wire, and the [`Client`] that decides when to
//! sync and lands what comes back. Notes leave this device only sealed under blinded ids (see
//! [`crate::crypto`]); the merge decisions are [`crate::sync::Engine`]'s.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use rune::time::Instant;

use crate::crypto::Vault;
use crate::net::{Access, Answer, Call, Transport};
use crate::store::{self, Json, json_str, json_u64, parse_json};
use crate::sync::{Apply, Change, Engine, Push, Reply};

/// How long edits must settle before they are pushed, so typing doesn't push every keystroke.
const PUSH_DELAY: Duration = Duration::from_secs(2);
/// A sync this often even if the socket said nothing, in case a notice was missed.
const FALLBACK: Duration = Duration::from_secs(10 * 60);
const MAX_PUSHES: usize = 200;
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);

#[cfg(target_arch = "wasm32")]
const TURNED_AWAY: &str = "Signed out of Cloudflare Access. Reload the page to sign in.";
#[cfg(not(target_arch = "wasm32"))]
const TURNED_AWAY: &str = "Cloudflare Access didn't let this device in. Check the service token in the Keychain item \"dev.markdown-note.access\", then restart Markdown Note.";

/// The device's notes, as [`Client::poll`] sees and changes them.
pub trait Notes {
    /// Every note to sync, by id, as last saved.
    fn notes(&self) -> Vec<(String, String)>;
    fn body(&self, id: &str) -> Option<String>;
    fn apply(&mut self, id: &str, apply: Apply);
}

// ---- wire format ---------------------------------------------------------------------------

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let text = text.trim_end_matches('=');
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = B64.iter().position(|&b| b == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    (bits < 6 && acc & ((1 << bits) - 1) == 0).then_some(out)
}

/// The body of `POST /api/sync`.
pub fn request(vault: &Vault, since: u64, pushes: &[Push]) -> String {
    let items: Vec<String> = pushes
        .iter()
        .map(|p| {
            let (blind, data) = match &p.body {
                Some(body) => {
                    let (blind, sealed) = vault.seal_note(&p.id, body);
                    (blind, json_str(&base64(&sealed)))
                }
                None => (vault.blind(&p.id), "null".to_owned()),
            };
            format!("{{\"id\":{},\"base\":{},\"data\":{data}}}", json_str(&blind), p.base_rev)
        })
        .collect();
    format!("{{\"since\":{since},\"pushes\":[{}]}}", items.join(","))
}

/// A decoded reply to [`request`].
#[derive(Debug, PartialEq)]
pub struct Round {
    pub epoch: Option<String>,
    pub upto: u64,
    pub more: bool,
    pub changes: Vec<Change>,
    /// One per push, in order.
    pub replies: Vec<Reply>,
    /// Notes that came back but couldn't be opened.
    pub damaged: usize,
}

fn field<'a>(fields: &'a [(String, Json)], name: &str) -> Option<&'a Json> {
    fields.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

fn number(json: Option<&Json>) -> Option<u64> {
    match json? {
        Json::Num(n) => json_u64(n),
        _ => None,
    }
}

/// Opens a change. `Ok(None)` is a change this device can't use: a delete of a note it never
/// had, or a note it can't decrypt (counted in `damaged`).
fn change(vault: &Vault, json: &Json, ids: &HashMap<String, String>, damaged: &mut usize) -> Result<Option<Change>, String> {
    let Json::Obj(fields) = json else { return Err("a change is not an object".into()) };
    let (Some(Json::Str(blind)), Some(rev)) = (field(fields, "id"), number(field(fields, "rev"))) else {
        return Err("a change lacks its id or revision".into());
    };
    match field(fields, "data") {
        Some(Json::Str(data)) => {
            let opened = unbase64(data).ok_or(crate::crypto::Error::Damaged).and_then(|bytes| vault.open_note(blind, &bytes));
            match opened {
                Ok((id, body)) if store::valid_id(&id) => Ok(Some(Change { id, rev, body: Some(body) })),
                Ok(_) | Err(_) => {
                    *damaged += 1;
                    Ok(None)
                }
            }
        }
        Some(Json::Null) | None => Ok(ids.get(blind).map(|id| Change { id: id.clone(), rev, body: None })),
        Some(_) => Err("a change's data is not a string".into()),
    }
}

/// Decodes the server's answer to `pushes`. `ids` maps blinded ids back to this device's note
/// ids, for deletes, which carry no ciphertext to read the id from.
pub fn round(vault: &Vault, text: &str, pushes: &[Push], ids: &HashMap<String, String>) -> Result<Round, String> {
    let Some(Json::Obj(fields)) = parse_json(text) else { return Err("the server's reply is not JSON".into()) };
    let mut damaged = 0;
    let mut changes = Vec::new();
    if let Some(Json::Arr(items)) = field(&fields, "changes") {
        for item in items {
            changes.extend(change(vault, item, ids, &mut damaged)?);
        }
    }
    let Some(Json::Arr(items)) = field(&fields, "replies") else { return Err("the reply lacks replies".into()) };
    if items.len() != pushes.len() {
        return Err("the server answered a different number of pushes".into());
    }
    let mut replies = Vec::with_capacity(items.len());
    for (item, push) in items.iter().zip(pushes) {
        let Json::Obj(reply) = item else { return Err("a reply is not an object".into()) };
        if let Some(rev) = number(field(reply, "rev")) {
            replies.push(Reply::Accepted { rev });
            continue;
        }
        let Some(stale) = field(reply, "stale") else { return Err("a reply is neither accepted nor stale".into()) };
        let one = HashMap::from([(vault.blind(&push.id), push.id.clone())]);
        let current = change(vault, stale, &one, &mut damaged)?;
        let rev = match stale {
            Json::Obj(f) => number(field(f, "rev")).unwrap_or(0),
            _ => 0,
        };
        replies.push(Reply::Stale(current.unwrap_or(Change { id: push.id.clone(), rev, body: None })));
    }
    let epoch = match field(&fields, "epoch") {
        Some(Json::Str(e)) => Some(e.clone()),
        _ => None,
    };
    Ok(Round {
        epoch,
        upto: number(field(&fields, "upto")).ok_or("the reply lacks upto")?,
        more: matches!(field(&fields, "more"), Some(Json::Bool(true))),
        changes,
        replies,
        damaged,
    })
}

/// The lock and epoch from `GET /api/lock`.
fn lock_answer(text: &str) -> Option<Option<String>> {
    let Json::Obj(fields) = parse_json(text)? else { return None };
    match field(&fields, "lock") {
        Some(Json::Str(lock)) => Some(Some(lock.clone())),
        Some(Json::Null) | None => Some(None),
        Some(_) => None,
    }
}

// ---- the client ----------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Syncing,
    Synced,
    /// The server can't be reached; trying again on its own.
    Offline(String),
    /// Something only the person can fix; sync has stopped.
    Failed(String),
}

impl Status {
    pub fn describe(&self) -> String {
        match self {
            Status::Connecting => "Connecting…".into(),
            Status::Syncing => "Syncing…".into(),
            Status::Synced => "Up to date".into(),
            Status::Offline(why) => format!("Can't sync right now: {why}. Trying again soon."),
            Status::Failed(why) => why.clone(),
        }
    }
}

/// This device's vault lock, for a device that keeps one (the browser).
pub struct LocalLock {
    pub hex: String,
    /// This device set a new passphrase, so its lock replaces the server's.
    pub changed: bool,
}

enum Stage {
    CheckLock,
    Ready,
    Stopped,
}

enum Flight {
    Lock,
    Claim,
    Sync(Vec<Push>),
}

/// What the app has to do after a [`Client::poll`].
#[derive(Default)]
pub struct Outcome {
    /// The client's state to save (see [`Client::start`]).
    pub save: Option<String>,
    /// The server's lock opens this vault and differs from this device's: keep it locally.
    pub adopt_lock: Option<String>,
    pub conflicts: usize,
    /// Notes changed here because of the server.
    pub changed: bool,
    /// Call `poll` again after this long, if nothing else does first.
    pub wake: Option<Duration>,
}

pub struct Client {
    vault: Rc<Vault>,
    engine: Engine,
    epoch: Option<String>,
    device: String,
    lock: Option<LocalLock>,
    net: Transport,
    stage: Stage,
    flight: Option<Flight>,
    want: bool,
    changed_at: Option<Instant>,
    last_round: Option<Instant>,
    retry: Option<(Instant, Duration)>,
    adopt: Option<String>,
    status: Status,
}

impl Client {
    /// Starts syncing with the server at `base` (empty for the page's own origin), picking up from
    /// `state`, which a previous client gave in [`Outcome::save`].
    pub fn start(
        base: &str,
        access: Option<Access>,
        vault: Rc<Vault>,
        lock: Option<LocalLock>,
        state: Option<&str>,
        waker: rune::Waker,
    ) -> Client {
        let (engine, epoch, device) = state.and_then(load_state).unwrap_or_else(|| (Engine::default(), None, crate::crypto::device_id()));
        let net = Transport::start(base, access, &vault.auth_token(), &device, waker);
        Client {
            vault,
            engine,
            epoch,
            device,
            lock,
            net,
            stage: Stage::CheckLock,
            flight: None,
            want: true,
            changed_at: None,
            last_round: None,
            retry: None,
            adopt: None,
            status: Status::Connecting,
        }
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// A note was saved or deleted here.
    pub fn touched(&mut self, now: Instant) {
        self.changed_at = Some(now);
    }

    fn save_state(&self) -> String {
        let epoch = self.epoch.as_deref().map_or("null".to_owned(), json_str);
        let engine = self.engine.to_json();
        format!("{{\"epoch\":{epoch},\"device\":{},{}", json_str(&self.device), &engine[1..])
    }

    fn retry_later(&mut self, why: String, now: Instant) {
        let wait = self.retry.map_or(RETRY_FIRST, |(_, w)| (w * 2).min(RETRY_MAX));
        self.retry = Some((now + wait, wait));
        self.status = Status::Offline(why);
    }

    fn stop(&mut self, why: impl Into<String>) {
        self.stage = Stage::Stopped;
        self.status = Status::Failed(why.into());
    }

    pub fn poll(&mut self, notes: &mut impl Notes, now: Instant) -> Outcome {
        let mut out = Outcome::default();
        if self.net.take_nudge() {
            self.want = true;
        }
        if let Some(answer) = self.net.take() {
            self.land(answer, notes, now, &mut out);
        }
        if self.flight.is_none() {
            out.wake = self.next(notes, now);
        }
        out
    }

    fn next(&mut self, notes: &impl Notes, now: Instant) -> Option<Duration> {
        if let Some((at, _)) = self.retry {
            if now < at {
                return Some(at - now);
            }
            self.want = true;
        }
        match self.stage {
            Stage::Stopped => None,
            Stage::CheckLock => {
                self.flight = Some(Flight::Lock);
                self.net.send(Call::GetLock);
                None
            }
            Stage::Ready => {
                let settled = self.changed_at.map(|at| at + PUSH_DELAY);
                let stale = self.last_round.is_none_or(|at| now >= at + FALLBACK);
                if !(self.want || stale || settled.is_some_and(|at| now >= at)) {
                    let fallback = self.last_round.map_or(FALLBACK, |at| at + FALLBACK - now);
                    return Some(settled.map_or(fallback, |at| (at - now).min(fallback)));
                }
                let pending = self.pending(notes);
                self.want = pending.len() > MAX_PUSHES;
                self.changed_at = None;
                let pushes: Vec<Push> = pending.into_iter().take(MAX_PUSHES).collect();
                self.net.send(Call::Sync(request(&self.vault, self.engine.cursor(), &pushes)));
                self.flight = Some(Flight::Sync(pushes));
                if self.status != Status::Synced {
                    self.status = Status::Syncing;
                }
                None
            }
        }
    }

    /// Local changes to push. A welcome note the server never had stays on this device, so each
    /// new install doesn't add another copy everywhere.
    fn pending(&self, notes: &impl Notes) -> Vec<Push> {
        let all = notes.notes();
        let present = all.iter().filter(|(id, body)| body != store::WELCOME || self.engine.knows(id));
        self.engine.pending(present.map(|(id, body)| (id.as_str(), body.as_str())))
    }

    fn land(&mut self, answer: Answer, notes: &mut impl Notes, now: Instant, out: &mut Outcome) {
        let Some(flight) = self.flight.take() else { return };
        let (status, text) = match answer {
            Ok(ok) => ok,
            Err(why) => return self.retry_later(why, now),
        };
        if crate::net::turned_away(status, &text) {
            return self.stop(TURNED_AWAY);
        }
        if status == 401 {
            return self.stop("This device's key doesn't open the notes on the sync server.");
        }
        match flight {
            Flight::Lock if status == 404 => self.stop("No sync server here"),
            Flight::Lock if status == 200 => match (lock_answer(&text), &self.lock) {
                (None, _) => self.retry_later("unexpected reply".into(), now),
                (Some(None), Some(ours)) => {
                    self.flight = Some(Flight::Claim);
                    self.net.send(Call::PutLock(lock_body(&ours.hex)));
                }
                (Some(None), None) => self.retry_later("no browser has set up this server yet".into(), now),
                (Some(Some(theirs)), Some(ours)) if theirs != ours.hex => {
                    if ours.changed {
                        self.flight = Some(Flight::Claim);
                        self.net.send(Call::PutLock(lock_body(&ours.hex)));
                    } else {
                        self.adopt = Some(theirs);
                        self.ready();
                    }
                }
                (Some(Some(_)), _) => self.ready(),
            },
            Flight::Claim if status == 200 => {
                if let Some(lock) = &mut self.lock {
                    lock.changed = false;
                }
                self.ready();
            }
            Flight::Sync(_) if status == 409 => self.stage = Stage::CheckLock,
            Flight::Sync(pushes) if status == 200 => match round(&self.vault, &text, &pushes, &self.ids(&pushes)) {
                Ok(round) => self.finish(round, &pushes, notes, now, out),
                Err(why) => self.retry_later(why, now),
            },
            _ => self.retry_later(format!("the server answered {status}"), now),
        }
    }

    /// Once notes from elsewhere arrive, this device's own starter note is only clutter: it never
    /// left the device (see [`Client::pending`]), so it would linger here and nowhere else.
    fn drop_welcome(&self, notes: &mut impl Notes, out: &mut Outcome) {
        for (id, body) in notes.notes() {
            if body == store::WELCOME && !self.engine.knows(&id) {
                notes.apply(&id, Apply::Delete);
                out.changed = true;
            }
        }
    }

    fn ready(&mut self) {
        self.stage = Stage::Ready;
        self.want = true;
        self.retry = None;
    }

    fn ids(&self, pushes: &[Push]) -> HashMap<String, String> {
        self.engine
            .ids()
            .chain(pushes.iter().map(|p| p.id.as_str()))
            .map(|id| (self.vault.blind(id), id.to_owned()))
            .collect()
    }

    fn finish(&mut self, round: Round, pushes: &[Push], notes: &mut impl Notes, now: Instant, out: &mut Outcome) {
        self.retry = None;
        self.last_round = Some(now);
        if round.damaged > 0 {
            eprintln!("markdown-note: {} synced notes could not be decrypted", round.damaged);
        }
        if self.epoch.is_some() && round.epoch != self.epoch {
            // The server was set up again: what this device agreed with the old one means nothing.
            self.engine = Engine::default();
            self.epoch = round.epoch;
            self.want = true;
            out.save = Some(self.save_state());
            return;
        }
        self.epoch = round.epoch;
        let mut arrived = false;
        let mut take = |client: &mut Client, change: Change, arrived: &mut bool| {
            let id = change.id.clone();
            let local = notes.body(&id);
            let apply = client.engine.remote(change, local.as_deref());
            match apply {
                Apply::Nothing => {}
                Apply::Conflict { .. } => {
                    out.conflicts += 1;
                    out.changed = true;
                }
                Apply::Set(_) => {
                    *arrived = true;
                    out.changed = true;
                }
                Apply::Delete => out.changed = true,
            }
            notes.apply(&id, apply);
        };
        for change in round.changes {
            take(self, change, &mut arrived);
        }
        self.engine.pulled(round.upto);
        for (push, reply) in pushes.iter().zip(round.replies) {
            match reply {
                Reply::Accepted { rev } => self.engine.accepted(push, rev),
                Reply::Stale(current) => {
                    take(self, current, &mut arrived);
                    self.want = true;
                }
            }
        }
        if arrived {
            self.drop_welcome(notes, out);
        }
        if round.more {
            self.want = true;
        }
        out.adopt_lock = self.adopt.take();
        out.save = Some(self.save_state());
        self.status = Status::Synced;
    }
}

fn lock_body(hex: &str) -> String {
    format!("{{\"lock\":{}}}", json_str(hex))
}

fn load_state(text: &str) -> Option<(Engine, Option<String>, String)> {
    let engine = Engine::from_json(text)?;
    let Json::Obj(fields) = parse_json(text)? else { return None };
    let epoch = match field(&fields, "epoch") {
        Some(Json::Str(e)) => Some(e.clone()),
        _ => None,
    };
    let Some(Json::Str(device)) = field(&fields, "device") else { return None };
    Some((engine, epoch, device.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::Cost;

    fn new_vault() -> Vault {
        Vault::create("correct horse battery staple", Cost::TEST).vault
    }

    #[test]
    fn base64_round_trips() {
        for (bytes, text) in [(&b""[..], ""), (b"f", "Zg=="), (b"fo", "Zm8="), (b"foo", "Zm9v"), (b"foob", "Zm9vYg==")] {
            assert_eq!(base64(bytes), text);
            assert_eq!(unbase64(text).as_deref(), Some(bytes));
        }
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(unbase64(&base64(&all)), Some(all));
        assert_eq!(unbase64("Zm9v!"), None);
        assert_eq!(unbase64("Zh=="), None, "stray bits after the last byte");
    }

    /// The server's side of one round trip, as the Durable Object does it.
    fn serve(notes: &mut Vec<(String, u64, Option<String>)>, head: &mut u64, body: &str) -> String {
        let Some(Json::Obj(fields)) = parse_json(body) else { panic!("bad request") };
        let since = number(field(&fields, "since")).unwrap();
        let mut changes: Vec<&(String, u64, Option<String>)> = notes.iter().filter(|n| n.1 > since).collect();
        changes.sort_by_key(|n| n.1);
        let changes: Vec<String> = changes
            .into_iter()
            .map(|(id, rev, data)| format!("{{\"id\":\"{id}\",\"rev\":{rev},\"data\":{}}}", data.as_deref().map_or("null".into(), json_str)))
            .collect();
        let upto = *head;
        let mut replies = Vec::new();
        let Some(Json::Arr(pushes)) = field(&fields, "pushes") else { panic!("no pushes") };
        for p in pushes {
            let Json::Obj(p) = p else { panic!() };
            let Some(Json::Str(id)) = field(p, "id") else { panic!() };
            let base = number(field(p, "base")).unwrap();
            let data = match field(p, "data") {
                Some(Json::Str(d)) => Some(d.clone()),
                _ => None,
            };
            match notes.iter_mut().find(|n| &n.0 == id) {
                Some(n) if n.1 != base => replies.push(format!(
                    "{{\"stale\":{{\"id\":\"{id}\",\"rev\":{},\"data\":{}}}}}",
                    n.1,
                    n.2.as_deref().map_or("null".into(), json_str)
                )),
                None if base != 0 => replies.push(format!("{{\"stale\":{{\"id\":\"{id}\",\"rev\":0,\"data\":null}}}}")),
                found => {
                    *head += 1;
                    match found {
                        Some(n) => *n = (id.clone(), *head, data),
                        None => notes.push((id.clone(), *head, data)),
                    }
                    replies.push(format!("{{\"rev\":{head}}}"));
                }
            }
        }
        format!(
            "{{\"epoch\":\"e1\",\"head\":{upto},\"upto\":{upto},\"more\":false,\"changes\":[{}],\"replies\":[{}]}}",
            changes.join(","),
            replies.join(",")
        )
    }

    #[test]
    fn notes_cross_the_wire_sealed_and_come_back() {
        let vault = new_vault();
        let mut server = Vec::new();
        let mut head = 0;
        let pushes = vec![
            Push { id: "note-a".into(), base_rev: 0, body: Some("# A\nsecret words\n".into()) },
            Push { id: "note-b".into(), base_rev: 0, body: Some("# B\n".into()) },
        ];
        let body = request(&vault, 0, &pushes);
        assert!(!body.contains("note-a") && !body.contains("secret"), "ids and text never leave in the clear");
        let ids = HashMap::new();
        let r = round(&vault, &serve(&mut server, &mut head, &body), &pushes, &ids).unwrap();
        assert_eq!(r.replies, [Reply::Accepted { rev: 1 }, Reply::Accepted { rev: 2 }]);
        assert_eq!(r.epoch.as_deref(), Some("e1"));

        let deletes = vec![Push { id: "note-b".into(), base_rev: 2, body: None }];
        let r = round(&vault, &serve(&mut server, &mut head, &request(&vault, 0, &deletes)), &deletes, &ids).unwrap();
        assert_eq!(r.replies, [Reply::Accepted { rev: 3 }]);

        let known = HashMap::from([(vault.blind("note-b"), "note-b".to_owned())]);
        let r = round(&vault, &serve(&mut server, &mut head, &request(&vault, 0, &[])), &[], &known).unwrap();
        assert_eq!(
            r.changes,
            [
                Change { id: "note-a".into(), rev: 1, body: Some("# A\nsecret words\n".into()) },
                Change { id: "note-b".into(), rev: 3, body: None },
            ]
        );

        let stale = vec![Push { id: "note-a".into(), base_rev: 0, body: Some("other".into()) }];
        let r = round(&vault, &serve(&mut server, &mut head, &request(&vault, 3, &stale)), &stale, &known).unwrap();
        assert_eq!(r.replies, [Reply::Stale(Change { id: "note-a".into(), rev: 1, body: Some("# A\nsecret words\n".into()) })]);

        let stranger = new_vault();
        let r = round(&stranger, &serve(&mut server, &mut head, &request(&vault, 0, &[])), &[], &HashMap::new()).unwrap();
        assert!(r.changes.is_empty());
        assert_eq!(r.damaged, 1, "another vault's notes can't be read");
    }

    #[test]
    fn malformed_replies_are_errors() {
        let vault = new_vault();
        let one = [Push { id: "a".into(), base_rev: 0, body: None }];
        assert!(round(&vault, "nope", &[], &HashMap::new()).is_err());
        assert!(round(&vault, r#"{"upto":0,"replies":[]}"#, &one, &HashMap::new()).is_err());
        assert!(round(&vault, r#"{"replies":[]}"#, &[], &HashMap::new()).is_err());
    }

    #[test]
    fn client_state_round_trips() {
        let text = format!("{{\"epoch\":\"e\",\"device\":\"d1\",{}", &Engine::default().to_json()[1..]);
        let (engine, epoch, device) = load_state(&text).unwrap();
        assert_eq!((engine, epoch.as_deref(), device.as_str()), (Engine::default(), Some("e"), "d1"));
        assert!(load_state("{}").is_none());
    }
}

/// Two devices syncing through a real server: `node web/test/e2e.mjs` starts one in Miniflare
/// and runs this with its address.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod e2e {
    use std::collections::HashMap;
    use std::sync::Arc;

    use super::*;
    use crate::crypto::Cost;

    #[derive(Default)]
    struct Device {
        notes: HashMap<String, String>,
    }

    impl Notes for Device {
        fn notes(&self) -> Vec<(String, String)> {
            self.notes.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
        }
        fn body(&self, id: &str) -> Option<String> {
            self.notes.get(id).cloned()
        }
        fn apply(&mut self, id: &str, apply: Apply) {
            match apply {
                Apply::Nothing => {}
                Apply::Set(body) => {
                    self.notes.insert(id.to_owned(), body);
                }
                Apply::Delete => {
                    self.notes.remove(id);
                }
                Apply::Conflict { copy } => {
                    self.notes.insert(store::new_id(), copy);
                }
            }
        }
    }

    fn sorted(d: &Device) -> Vec<String> {
        let mut v: Vec<String> = d.notes.values().cloned().collect();
        v.sort();
        v
    }

    /// Polls both clients, as their apps would, until `done` holds.
    fn until(pairs: &mut [(&mut Client, &mut Device)], what: &str, done: impl Fn(&[(&mut Client, &mut Device)]) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !done(pairs) {
            assert!(std::time::Instant::now() < deadline, "timed out waiting until {what}");
            for (client, device) in pairs.iter_mut() {
                let out = client.poll(&mut **device, Instant::now());
                if let Status::Failed(why) = client.status() {
                    panic!("sync stopped: {why}");
                }
                drop(out);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "needs a server: node web/test/e2e.mjs"]
    fn two_devices_stay_in_step() {
        let url = std::env::var("MARKDOWN_NOTE_SYNC_URL").expect("MARKDOWN_NOTE_SYNC_URL");
        let created = Vault::create("correct horse battery staple", Cost::TEST);
        let web_vault = Rc::new(created.vault);
        let desk_vault = Rc::new(Vault::import_key(&web_vault.export_key()).unwrap());
        let waker: rune::Waker = Arc::new(|| {});

        let mut web = Device::default();
        web.notes.insert("note-1".into(), "# Groceries\n\n- milk\n- eggs\n".into());
        web.notes.insert("welcome".into(), store::WELCOME.into());
        let lock = LocalLock { hex: created.lock.to_hex(), changed: false };
        let mut web_client = Client::start(&url, None, web_vault, Some(lock), None, waker.clone());
        let mut desk = Device::default();
        desk.notes.insert("note-2".into(), "# Desk\n".into());
        let mut desk_client = Client::start(&url, None, desk_vault, None, None, waker);

        let mut pairs = [(&mut web_client, &mut web), (&mut desk_client, &mut desk)];
        until(&mut pairs, "the browser claims the server and both devices have both notes", |p| {
            p.iter().all(|(_, d)| d.notes.contains_key("note-1") && d.notes.contains_key("note-2"))
        });
        assert!(
            pairs.iter().all(|(_, d)| d.notes.len() == 2 && !d.notes.values().any(|b| b == store::WELCOME)),
            "the browser's untouched welcome note neither syncs nor lingers once other notes arrive"
        );

        pairs[1].1.notes.insert("note-1".into(), "# Groceries\n\n- oat milk\n- eggs\n".into());
        pairs[1].0.touched(Instant::now());
        until(&mut pairs, "the browser sees the desktop's edit", |p| p[0].1.notes["note-1"].contains("oat milk"));

        pairs[0].1.notes.insert("note-1".into(), "# Groceries\n\n- oat milk\n- eggs\n- bread\n".into());
        pairs[1].1.notes.insert("note-1".into(), "# Shopping\n\n- oat milk\n- eggs\n".into());
        pairs[0].0.touched(Instant::now());
        pairs[1].0.touched(Instant::now());
        until(&mut pairs, "edits to different lines merge", |p| {
            let want = "# Shopping\n\n- oat milk\n- eggs\n- bread\n";
            p[0].1.notes["note-1"] == want && p[1].1.notes["note-1"] == want
        });

        pairs[0].1.notes.remove("note-2");
        pairs[0].0.touched(Instant::now());
        until(&mut pairs, "a delete reaches the desktop", |p| !p[1].1.notes.contains_key("note-2"));

        pairs[0].1.notes.insert("note-1".into(), "from the browser\n".into());
        pairs[1].1.notes.insert("note-1".into(), "from the desktop\n".into());
        pairs[0].0.touched(Instant::now());
        pairs[1].0.touched(Instant::now());
        until(&mut pairs, "a real conflict keeps both versions on both devices", |p| {
            let a: Vec<String> = sorted(p[0].1).into_iter().filter(|b| b.starts_with("from")).collect();
            let b: Vec<String> = sorted(p[1].1).into_iter().filter(|b| b.starts_with("from")).collect();
            a == ["from the browser\n", "from the desktop\n"] && a == b
        });

        let stranger = Rc::new(Vault::create("someone else entirely", Cost::TEST).vault);
        let mut odd = Device::default();
        let mut odd_client = Client::start(&url, None, stranger, None, None, Arc::new(|| {}));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !matches!(odd_client.status(), Status::Failed(_)) {
            assert!(std::time::Instant::now() < deadline, "another vault was let in");
            odd_client.poll(&mut odd, Instant::now());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
