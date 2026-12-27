//! Keeping notes in sync across devices: per-note revisions checked by the server, and a
//! line-based three-way merge when two devices edited the same note. Transport-agnostic: the
//! caller moves [`Push`]es and [`Change`]s to and from the server.

use std::collections::{HashMap, HashSet};

use crate::store::{Json, json_str, json_u64, parse_json};

/// A note as the server holds it. Revisions come from one counter per account, so they also
/// order changes across notes. `body` is `None` once the note is deleted.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub id: String,
    pub rev: u64,
    pub body: Option<String>,
}

/// A local edit (or delete, when `body` is `None`) to send. The server accepts it only if the
/// note is still at `base_rev`; 0 means the server has never seen the note.
#[derive(Clone, Debug, PartialEq)]
pub struct Push {
    pub id: String,
    pub base_rev: u64,
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Accepted { rev: u64 },
    /// Another device got there first; this is what the server has now.
    Stale(Change),
}

/// What the app must do to its local copy of a note after a remote change.
#[derive(Clone, Debug, PartialEq)]
pub enum Apply {
    Nothing,
    /// Replace (or create) the local note with this body.
    Set(String),
    /// Move the local note to the trash.
    Delete,
    /// Both sides changed the same lines. The local note keeps its body and wins on the next
    /// push; the other side's version is saved as a new note so neither is lost.
    Conflict { copy: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Synced {
    rev: u64,
    body: Option<String>,
}

/// What this device last agreed with the server on, per note. The agreed body is the base of
/// three-way merges, so it is kept in full.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Engine {
    cursor: u64,
    synced: HashMap<String, Synced>,
}

impl Engine {
    /// The state as JSON, for keeping between launches. It holds note bodies in the clear, so it
    /// goes wherever this device's notes go: next to them on disk, sealed in the browser.
    pub fn to_json(&self) -> String {
        let mut ids: Vec<&String> = self.synced.keys().collect();
        ids.sort();
        let notes: Vec<String> = ids
            .into_iter()
            .map(|id| {
                let s = &self.synced[id];
                let body = s.body.as_deref().map_or("null".to_owned(), json_str);
                format!("[{},{},{body}]", json_str(id), s.rev)
            })
            .collect();
        format!("{{\"v\":1,\"cursor\":{},\"notes\":[{}]}}", self.cursor, notes.join(","))
    }

    pub fn from_json(text: &str) -> Option<Engine> {
        let Json::Obj(fields) = parse_json(text)? else { return None };
        let mut engine = Engine::default();
        let mut version = None;
        for (key, value) in fields {
            match (key.as_str(), value) {
                ("v", Json::Num(n)) => version = json_u64(&n),
                ("cursor", Json::Num(n)) => engine.cursor = json_u64(&n)?,
                ("notes", Json::Arr(items)) => {
                    for item in items {
                        let Json::Arr(parts) = item else { return None };
                        let Ok([Json::Str(id), Json::Num(rev), body]) = <[Json; 3]>::try_from(parts) else {
                            return None;
                        };
                        let body = match body {
                            Json::Str(b) => Some(b),
                            Json::Null => None,
                            _ => return None,
                        };
                        engine.synced.insert(id, Synced { rev: json_u64(&rev)?, body });
                    }
                }
                _ => {}
            }
        }
        (version == Some(1)).then_some(engine)
    }

    /// Whether the server has ever had this note.
    pub fn knows(&self, id: &str) -> bool {
        self.synced.contains_key(id)
    }

    /// Every note the server has had, deleted ones included.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.synced.keys().map(String::as_str)
    }

    /// Ask the server for changes with a revision above this.
    pub fn cursor(&self) -> u64 {
        self.cursor
    }

    /// Records that every change up to `rev` has been applied. Only pulls may advance the
    /// cursor: a push reply's revision can be ahead of other notes' changes not yet pulled.
    pub fn pulled(&mut self, rev: u64) {
        self.cursor = self.cursor.max(rev);
    }

    /// Local edits and deletes the server has not accepted yet, given every note this device
    /// has now. A synced note missing from `notes` was deleted here.
    pub fn pending<'a>(&self, notes: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<Push> {
        let mut out = Vec::new();
        let mut present = HashSet::new();
        for (id, body) in notes {
            present.insert(id);
            let synced = self.synced.get(id);
            if synced.and_then(|s| s.body.as_deref()) != Some(body) {
                out.push(Push {
                    id: id.to_string(),
                    base_rev: synced.map_or(0, |s| s.rev),
                    body: Some(body.to_string()),
                });
            }
        }
        let mut deleted: Vec<Push> = self
            .synced
            .iter()
            .filter(|(id, s)| s.body.is_some() && !present.contains(id.as_str()))
            .map(|(id, s)| Push {
                id: id.clone(),
                base_rev: s.rev,
                body: None,
            })
            .collect();
        deleted.sort_by(|a, b| a.id.cmp(&b.id));
        out.extend(deleted);
        out
    }

    /// The server accepted `push` as revision `rev`.
    pub fn accepted(&mut self, push: &Push, rev: u64) {
        self.synced.insert(
            push.id.clone(),
            Synced {
                rev,
                body: push.body.clone(),
            },
        );
    }

    /// Takes in a change from the server, from a pull or a [`Reply::Stale`], given the local
    /// body of that note (`None` if this device doesn't have it). Edits beat deletes, so a
    /// note edited on one device and deleted on another comes back.
    pub fn remote(&mut self, change: Change, local: Option<&str>) -> Apply {
        let prev = self.synced.get(&change.id).cloned().unwrap_or_default();
        if change.rev <= prev.rev {
            return Apply::Nothing;
        }
        self.synced.insert(
            change.id,
            Synced {
                rev: change.rev,
                body: change.body.clone(),
            },
        );
        let base = prev.body.as_deref();
        match (local, change.body) {
            (None, None) => Apply::Nothing,
            (None, Some(theirs)) if base == Some(theirs.as_str()) => Apply::Nothing,
            (None, Some(theirs)) => Apply::Set(theirs),
            (Some(ours), None) if base == Some(ours) => Apply::Delete,
            (Some(_), None) => Apply::Nothing,
            (Some(ours), Some(theirs)) if ours == theirs => Apply::Nothing,
            (Some(ours), Some(theirs)) if base == Some(ours) => Apply::Set(theirs),
            (Some(_), Some(theirs)) if base.is_none() => Apply::Conflict { copy: theirs },
            (Some(ours), Some(theirs)) => match merge3(base.unwrap_or_default(), ours, &theirs) {
                Merge::Clean(text) if text == ours => Apply::Nothing,
                Merge::Clean(text) => Apply::Set(text),
                Merge::Conflict => Apply::Conflict { copy: theirs },
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Merge {
    Clean(String),
    Conflict,
}

/// Merges two edits of `base` line by line. Changes to different lines combine; lines added
/// at the same place by both sides are all kept, ours first; anything else touching the same
/// lines is a conflict.
pub fn merge3(base: &str, ours: &str, theirs: &str) -> Merge {
    if ours == theirs || theirs == base {
        return Merge::Clean(ours.to_string());
    }
    if ours == base {
        return Merge::Clean(theirs.to_string());
    }
    let (nb, no, nt) = (terminated(base), terminated(ours), terminated(theirs));
    let (b, o, t) = (lines(&nb), lines(&no), lines(&nt));
    let mo = matched(&b, &o);
    let mt = matched(&b, &t);
    let mut out = String::new();
    let (mut i, mut j, mut k) = (0, 0, 0);
    loop {
        let stable = (i..b.len()).find_map(|x| Some((x, mo[x]?, mt[x]?)));
        let (ie, je, ke) = stable.unwrap_or((b.len(), o.len(), t.len()));
        if !resolve(&b[i..ie], &o[j..je], &t[k..ke], &mut out) {
            return Merge::Conflict;
        }
        let Some(_) = stable else { break };
        out.push_str(b[ie]);
        (i, j, k) = (ie + 1, je + 1, ke + 1);
    }
    let ends = |s: &str| s.is_empty() || s.ends_with('\n');
    let newline = if ends(ours) != ends(base) { ends(ours) } else { ends(theirs) };
    if !newline && out.ends_with('\n') {
        out.pop();
    }
    Merge::Clean(out)
}

/// The text with a final `\n`, so an edit that only appends a line doesn't also look like a
/// change to the line before it. [`merge3`] restores the ending afterwards.
fn terminated(text: &str) -> String {
    let mut s = text.to_string();
    if !s.is_empty() && !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn resolve(base: &[&str], ours: &[&str], theirs: &[&str], out: &mut String) -> bool {
    let chunk = if ours == theirs || theirs == base {
        ours.concat()
    } else if ours == base {
        theirs.concat()
    } else if base.is_empty() {
        ours.concat() + &theirs.concat()
    } else {
        return false;
    };
    out.push_str(&chunk);
    true
}

/// For each line of `a`, the line of `b` it is kept as in a longest common subsequence.
fn matched(a: &[&str], b: &[&str]) -> Vec<Option<usize>> {
    let mut out = vec![None; a.len()];
    for (x, y) in common(a, b) {
        out[x] = Some(y);
    }
    out
}

/// Past this many differing lines the middle of a diff is left unmatched, which turns the
/// merge into a conflict copy instead of spending quadratic memory.
const MAX_EDITS: usize = 1000;

/// Index pairs of a longest common subsequence of `a` and `b`, in increasing order (Myers'
/// O(ND) diff, after trimming the common prefix and suffix).
fn common(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut out: Vec<(usize, usize)> = (0..pre).map(|i| (i, i)).collect();
    out.extend(myers(ma, mb).into_iter().map(|(x, y)| (x + pre, y + pre)));
    out.extend((0..suf).map(|i| (a.len() - suf + i, b.len() - suf + i)));
    out
}

fn myers(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let max = (n + m) as usize;
    let off = max as isize + 1;
    let mut v = vec![0isize; 2 * max + 3];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut last = None;
    'outer: for d in 0..=max.min(MAX_EDITS) as isize {
        trace.push(v[(off - d) as usize..=(off + d) as usize].to_vec());
        for k in (-d..=d).step_by(2) {
            let down = k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]);
            let mut x = if down {
                v[(off + k + 1) as usize]
            } else {
                v[(off + k - 1) as usize] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[(off + k) as usize] = x;
            if x >= n && y >= m {
                last = Some(d);
                break 'outer;
            }
        }
    }
    let Some(edits) = last else { return Vec::new() };
    let mut pairs = Vec::new();
    let (mut x, mut y) = (n, m);
    for d in (1..=edits).rev() {
        let prev = &trace[d as usize];
        let at = |k: isize| prev[(k + d) as usize];
        let k = x - y;
        let pk = if k == -d || (k != d && at(k - 1) < at(k + 1)) { k + 1 } else { k - 1 };
        let (px, py) = (at(pk), at(pk) - pk);
        while x > px && y > py {
            x -= 1;
            y -= 1;
            pairs.push((x as usize, y as usize));
        }
        (x, y) = (px, py);
    }
    while x > 0 && y > 0 {
        x -= 1;
        y -= 1;
        pairs.push((x as usize, y as usize));
    }
    pairs.reverse();
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(base: &str, ours: &str, theirs: &str) -> String {
        match merge3(base, ours, theirs) {
            Merge::Clean(text) => text,
            Merge::Conflict => panic!("unexpected conflict merging {ours:?} and {theirs:?}"),
        }
    }

    #[test]
    fn edits_to_different_lines_combine() {
        let base = "# Groceries\n\n- milk\n- eggs\n- bread\n";
        let ours = "# Groceries\n\n- oat milk\n- eggs\n- bread\n";
        let theirs = "# Groceries\n\n- milk\n- eggs\n- sourdough\n";
        assert_eq!(clean(base, ours, theirs), "# Groceries\n\n- oat milk\n- eggs\n- sourdough\n");
        assert_eq!(clean(base, theirs, ours), clean(base, ours, theirs));
    }

    #[test]
    fn a_delete_and_an_edit_elsewhere_combine() {
        let base = "a\nb\nc\nd\n";
        assert_eq!(clean(base, "a\nc\nd\n", "a\nb\nc\nD\n"), "a\nc\nD\n");
    }

    #[test]
    fn edits_to_the_same_line_conflict() {
        assert_eq!(merge3("a\nb\nc\n", "a\nB\nc\n", "a\nbee\nc\n"), Merge::Conflict);
        assert_eq!(merge3("a\nb\nc\n", "a\nc\n", "a\nbee\nc\n"), Merge::Conflict);
    }

    #[test]
    fn lines_added_at_the_same_place_are_all_kept() {
        let base = "# Log\n- one\n";
        assert_eq!(clean(base, "# Log\n- one\n- two\n", "# Log\n- one\n- 2\n"), "# Log\n- one\n- two\n- 2\n");
    }

    #[test]
    fn same_change_on_both_sides_is_clean() {
        assert_eq!(clean("a\nb\n", "a\nB\n", "a\nB\n"), "a\nB\n");
        assert_eq!(clean("a\nb\nc\n", "a\nB\nc\nx\n", "a\nB\nc\n"), "a\nB\nc\nx\n");
    }

    #[test]
    fn missing_final_newline_is_not_a_change() {
        assert_eq!(clean("a\nb", "a\nb\nc", "A\nb"), "A\nb\nc");
        assert_eq!(clean("a\nb", "a\nB", "a\nb\n"), "a\nB\n");
        assert_eq!(clean("a\nb\n", "a\nB\n", "a\nb"), "a\nB");
        assert_eq!(clean("", "x", "y"), "x\ny");
    }

    #[test]
    fn myers_finds_a_longest_common_subsequence() {
        fn lcs_len(a: &[&str], b: &[&str]) -> usize {
            let mut dp = vec![vec![0; b.len() + 1]; a.len() + 1];
            for i in (0..a.len()).rev() {
                for j in (0..b.len()).rev() {
                    dp[i][j] = if a[i] == b[j] { dp[i + 1][j + 1] + 1 } else { dp[i + 1][j].max(dp[i][j + 1]) };
                }
            }
            dp[0][0]
        }
        let alphabet = ["a", "b", "c", "d"];
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for _ in 0..500 {
            let a: Vec<&str> = (0..next(12)).map(|_| alphabet[next(4)]).collect();
            let b: Vec<&str> = (0..next(12)).map(|_| alphabet[next(4)]).collect();
            let pairs = common(&a, &b);
            assert_eq!(pairs.len(), lcs_len(&a, &b), "{a:?} vs {b:?}");
            assert!(pairs.iter().all(|&(x, y)| a[x] == b[y]));
            assert!(pairs.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
        }
    }

    #[test]
    fn huge_rewrites_give_up_instead_of_exhausting_memory() {
        let a: Vec<String> = (0..3000).map(|i| format!("a{i}\n")).collect();
        let b: Vec<String> = (0..3000).map(|i| format!("b{i}\n")).collect();
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        let b: Vec<&str> = b.iter().map(String::as_str).collect();
        assert!(common(&a, &b).is_empty());
    }

    #[derive(Default)]
    struct Server {
        rev: u64,
        notes: HashMap<String, (u64, Option<String>)>,
    }

    impl Server {
        fn push(&mut self, p: &Push) -> Reply {
            let (rev, body) = self.notes.get(&p.id).cloned().unwrap_or((0, None));
            if rev != p.base_rev {
                return Reply::Stale(Change { id: p.id.clone(), rev, body });
            }
            self.rev += 1;
            self.notes.insert(p.id.clone(), (self.rev, p.body.clone()));
            Reply::Accepted { rev: self.rev }
        }

        fn since(&self, cursor: u64) -> (Vec<Change>, u64) {
            let mut out: Vec<Change> = self
                .notes
                .iter()
                .filter(|(_, (rev, _))| *rev > cursor)
                .map(|(id, (rev, body))| Change { id: id.clone(), rev: *rev, body: body.clone() })
                .collect();
            out.sort_by_key(|c| c.rev);
            (out, self.rev)
        }
    }

    #[derive(Default)]
    struct Device {
        notes: HashMap<String, String>,
        engine: Engine,
    }

    impl Device {
        fn apply(&mut self, change: Change) {
            let id = change.id.clone();
            let local = self.notes.get(&id).map(String::as_str);
            match self.engine.remote(change, local) {
                Apply::Nothing => {}
                Apply::Set(body) => {
                    self.notes.insert(id, body);
                }
                Apply::Delete => {
                    self.notes.remove(&id);
                }
                Apply::Conflict { copy } => {
                    self.notes.insert(crate::store::new_id(), copy);
                }
            }
        }

        fn sync(&mut self, server: &mut Server) {
            let (changes, upto) = server.since(self.engine.cursor());
            for change in changes {
                self.apply(change);
            }
            self.engine.pulled(upto);
            for _ in 0..10 {
                let pending = self.engine.pending(self.notes.iter().map(|(id, b)| (id.as_str(), b.as_str())));
                if pending.is_empty() {
                    return;
                }
                for push in pending {
                    match server.push(&push) {
                        Reply::Accepted { rev } => self.engine.accepted(&push, rev),
                        Reply::Stale(current) => self.apply(current),
                    }
                }
            }
            panic!("sync did not settle");
        }

        fn sorted(&self) -> Vec<&str> {
            let mut bodies: Vec<&str> = self.notes.values().map(String::as_str).collect();
            bodies.sort();
            bodies
        }
    }

    fn pair(id: &str, body: &str) -> (Server, Device, Device) {
        let mut server = Server::default();
        let mut a = Device::default();
        let mut b = Device::default();
        a.notes.insert(id.into(), body.into());
        a.sync(&mut server);
        b.sync(&mut server);
        assert_eq!(b.notes, a.notes);
        (server, a, b)
    }

    fn settle(server: &mut Server, a: &mut Device, b: &mut Device) {
        a.sync(server);
        b.sync(server);
        a.sync(server);
        assert_eq!(a.sorted(), b.sorted());
        assert!(a.engine.pending(a.notes.iter().map(|(i, s)| (i.as_str(), s.as_str()))).is_empty());
    }

    #[test]
    fn offline_edits_on_two_devices_merge() {
        let (mut server, mut a, mut b) = pair("n", "title\n\none\ntwo\n");
        a.notes.insert("n".into(), "Title\n\none\ntwo\n".into());
        b.notes.insert("n".into(), "title\n\none\ntwo\nthree\n".into());
        settle(&mut server, &mut a, &mut b);
        assert_eq!(a.sorted(), ["Title\n\none\ntwo\nthree\n"]);
    }

    #[test]
    fn conflicting_edits_keep_both_versions() {
        let (mut server, mut a, mut b) = pair("n", "hello\n");
        a.notes.insert("n".into(), "hello from a\n".into());
        b.notes.insert("n".into(), "hello from b\n".into());
        settle(&mut server, &mut a, &mut b);
        assert_eq!(a.sorted(), ["hello from a\n", "hello from b\n"]);
        assert_eq!(b.notes["n"], "hello from b\n", "the device that found the conflict keeps its edit in place");
    }

    #[test]
    fn deletes_reach_other_devices() {
        let (mut server, mut a, mut b) = pair("n", "bye\n");
        a.notes.remove("n");
        settle(&mut server, &mut a, &mut b);
        assert!(b.notes.is_empty());
    }

    #[test]
    fn an_edit_beats_a_delete() {
        let (mut server, mut a, mut b) = pair("n", "keep me\n");
        a.notes.remove("n");
        b.notes.insert("n".into(), "keep me, edited\n".into());
        settle(&mut server, &mut a, &mut b);
        assert_eq!(a.sorted(), ["keep me, edited\n"]);

        let (mut server, mut a, mut b) = pair("n", "keep me\n");
        b.notes.insert("n".into(), "keep me, edited\n".into());
        b.sync(&mut server);
        a.notes.remove("n");
        settle(&mut server, &mut a, &mut b);
        assert_eq!(a.sorted(), ["keep me, edited\n"]);
    }

    #[test]
    fn new_notes_on_both_devices_all_arrive() {
        let (mut server, mut a, mut b) = pair("n", "shared\n");
        a.notes.insert("from-a".into(), "a\n".into());
        b.notes.insert("from-b".into(), "b\n".into());
        settle(&mut server, &mut a, &mut b);
        assert_eq!(a.sorted(), ["a\n", "b\n", "shared\n"]);
    }

    #[test]
    fn own_changes_coming_back_are_ignored() {
        let (mut server, mut a, _) = pair("n", "x\n");
        a.notes.insert("n".into(), "y\n".into());
        a.sync(&mut server);
        a.sync(&mut server);
        assert_eq!(a.notes["n"], "y\n");
        assert_eq!(a.engine.cursor(), server.rev);
    }

    #[test]
    fn state_round_trips_through_json() {
        let (mut server, mut a, _) = pair("n", "line \"quoted\"\n\ttab ✓\n");
        a.notes.insert("gone".into(), "x\n".into());
        a.sync(&mut server);
        a.notes.remove("gone");
        a.sync(&mut server);
        let text = a.engine.to_json();
        assert_eq!(Engine::from_json(&text), Some(a.engine.clone()));
        assert!(text.contains("null"), "a deleted note keeps its tombstone");
        assert_eq!(Engine::from_json("{\"v\":2,\"cursor\":1,\"notes\":[]}"), None);
        assert_eq!(Engine::from_json("not json"), None);
        assert_eq!(Engine::from_json(&Engine::default().to_json()), Some(Engine::default()));
    }

    #[test]
    fn a_stale_reply_does_not_skip_unpulled_changes() {
        let (mut server, mut a, mut b) = pair("n", "x\n");
        b.notes.insert("other".into(), "from b\n".into());
        b.notes.insert("n".into(), "x b\n".into());
        b.sync(&mut server);
        a.notes.insert("n".into(), "x a\n".into());
        let push = a.engine.pending([("n", "x a\n")]).remove(0);
        let Reply::Stale(current) = server.push(&push) else { panic!("expected stale") };
        a.apply(current);
        assert!(a.engine.cursor() < server.rev);
        settle(&mut server, &mut a, &mut b);
        assert!(a.notes.contains_key("other"));
    }
}
