//! Notion-like editing rules over Markdown source: list continuation, prefix removal,
//! indentation, inline formatting toggles. Pure text transforms; no UI.
//!
//! All offsets are UTF-8 byte offsets. Incoming offsets are clamped to the text and to char
//! boundaries, and a selection given in reverse order is reordered, so callers can't make these
//! functions panic. Lines inside fenced code blocks are never rewritten except by the explicit
//! code-block rules (Enter keeps indentation, Tab indents by four spaces).
#![allow(dead_code)]

use std::fmt::Write as _;
use std::ops::Range;

/// Replace `replace` with `text`, then select `selection` (absolute byte offsets in the new text;
/// equal values mean a caret).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edit {
    pub replace: Range<usize>,
    pub text: String,
    pub selection: (usize, usize),
}

impl Edit {
    /// An edit that changes nothing; used to consume a key while keeping (or moving) the selection.
    pub fn select(sel: (usize, usize)) -> Edit {
        Edit { replace: sel.0..sel.0, text: String::new(), selection: sel }
    }
}

/// Return pressed with selection `sel` (ordered byte offsets).
///
/// A ranged selection is handled only when it lies within the content of one list or quote line:
/// the selection is replaced by a new continued item (even if that leaves the first part empty).
/// Every other ranged selection returns `None`.
pub fn on_enter(text: &str, sel: (usize, usize)) -> Option<Edit> {
    let (s, e) = norm(text, sel);
    let line = line_at(text, s);
    if e > line.end {
        return None;
    }
    let nl = newline(text);
    let fs = fences(text);
    match ctx(&fs, line.start) {
        Ctx::Outside => {}
        Ctx::Close(_) => return None,
        Ctx::Open(f) if f.close.is_none() => {
            if s != e || !text[s..line.end].trim().is_empty() {
                return None;
            }
            let (ch, n, run_end) = fence_run(text, line.start, line.end)?;
            let lead = &text[line.start..run_end - n];
            let fence = (ch as char).to_string().repeat(n);
            let ins = format!("{nl}{lead}{nl}{lead}{fence}");
            let caret = s + nl.len() + lead.len();
            return Some(Edit { replace: s..line.end, text: ins, selection: (caret, caret) });
        }
        Ctx::Open(_) | Ctx::Body(_) => {
            let raw = &text[line.start..line.end];
            let ws_end = line.start + (raw.len() - raw.trim_start_matches([' ', '\t']).len());
            let lead = &text[line.start..ws_end.min(s)];
            if lead.is_empty() {
                return None;
            }
            let ins = format!("{nl}{lead}");
            let caret = s + ins.len();
            return Some(Edit { replace: s..e, text: ins, selection: (caret, caret) });
        }
    }

    let content_blank = text[line.content_start..line.end].trim().is_empty();
    let quote_para = line.quote_depth > 0 && line.marker == Marker::None;
    if s != e {
        if s >= line.content_start && (line.marker.is_list() || quote_para) {
            return Some(split(text, &line, s, e, nl));
        }
        return None;
    }
    let c = s;
    if let Some(cells) = table_cells(text, &line) {
        if is_trailing_empty_row(text, &line, &cells) {
            return Some(Edit { replace: line.start..line.end, text: String::new(), selection: (line.start, line.start) });
        }
        if text[c..line.end].trim().is_empty() {
            return Some(new_row(text, &line, cells.len(), nl));
        }
        return None;
    }
    match line.marker {
        Marker::Heading(_) => {
            if c != line.content_start || content_blank {
                return None;
            }
            let ins = format!("{}{nl}", line.quote(text).trim_end());
            let caret = c + ins.len();
            Some(Edit { replace: line.start..line.start, text: ins, selection: (caret, caret) })
        }
        m if m.is_list() => {
            if c < line.content_start {
                return None;
            }
            if content_blank {
                let d = outdent_bytes(text, &line);
                if d > 0 {
                    let r = line.quote_end..line.quote_end + d;
                    return Some(Edit { replace: r, text: String::new(), selection: (c - d, c - d) });
                }
                let q = line.quote_end;
                return Some(Edit { replace: q..line.end, text: String::new(), selection: (q, q) });
            }
            if matches!(m, Marker::Task { .. }) && c == line.content_start {
                // Keep the checkbox state with the text: the new empty item goes above.
                let ins = format!("{}{nl}", continuation(text, &line));
                let caret = c + ins.len();
                return Some(Edit { replace: line.start..line.start, text: ins, selection: (caret, caret) });
            }
            Some(split(text, &line, c, c, nl))
        }
        Marker::None if quote_para => {
            if c < line.quote_end {
                return None;
            }
            if content_blank {
                if line.quote_depth == 1 && line.start > 0 && line_at(text, line.start - 1).quote_depth > 0 {
                    // Without a blank line, whatever is typed next joins the quote above.
                    let caret = line.start + nl.len();
                    return Some(Edit { replace: line.start..line.end, text: nl.to_string(), selection: (caret, caret) });
                }
                let gt = last_gt(text, &line);
                return Some(Edit { replace: gt..line.end, text: String::new(), selection: (gt, gt) });
            }
            Some(split(text, &line, c, c, nl))
        }
        _ => None,
    }
}

/// Backspace pressed with a collapsed or ranged selection.
///
/// Only a collapsed caret exactly at the content start of a prefixed line is handled; it removes
/// one level of prefix (inner list/heading marker before the quote marker).
pub fn on_backspace(text: &str, sel: (usize, usize)) -> Option<Edit> {
    let (s, e) = norm(text, sel);
    if s != e {
        return None;
    }
    let line = line_at(text, s);
    if s != line.content_start || !matches!(ctx(&fences(text), line.start), Ctx::Outside) {
        return None;
    }
    let strip = |r: Range<usize>| {
        let at = r.start;
        Some(Edit { replace: r, text: String::new(), selection: (at, at) })
    };
    match line.marker {
        Marker::Heading(_) | Marker::Task { .. } => strip(line.indent_end..line.content_start),
        Marker::Bullet(_) | Marker::Ordered { .. } => {
            let d = outdent_bytes(text, &line);
            if d > 0 {
                let r = line.quote_end..line.quote_end + d;
                Some(Edit { replace: r, text: String::new(), selection: (s - d, s - d) })
            } else {
                strip(line.indent_end..line.content_start)
            }
        }
        Marker::None if line.quote_depth > 0 => strip(last_gt(text, &line)..line.quote_end),
        Marker::None if s == line.start && line.start > 0 => {
            // Live hides the blank line that ends a quote, so step over it rather than into it:
            // a caret left just below the quote would join it on the next `>`.
            let blank = line_at(text, line.start - 1);
            if !blank.is_blank(text) || blank.start == 0 || line_at(text, blank.start - 1).quote_depth == 0 {
                return None;
            }
            let q = line_at(text, blank.start - 1).end;
            Some(Edit { replace: q..s, text: String::new(), selection: (q, q) })
        }
        Marker::None => None,
    }
}

/// Tab (or Shift+Tab when `outdent`) pressed.
///
/// List lines: indent every list line touched by the selection by one unit (Shift+Tab removes up
/// to one unit; `None` when nothing can be removed). The unit is a tab when the document indents
/// lists with tabs, otherwise enough spaces to nest under the previous sibling's marker (at least
/// the document's own unit, 2–4 spaces). Code blocks: four spaces. Table rows: move to the
/// next/previous cell, selecting its trimmed content (Tab in the last cell adds a row).
pub fn on_tab(text: &str, sel: (usize, usize), outdent: bool) -> Option<Edit> {
    let (s, e) = norm(text, sel);
    let line = line_at(text, s);
    let fs = fences(text);
    let bias = if s == e { (Bias::Right, Bias::Right) } else { (Bias::Left, Bias::Right) };
    match ctx(&fs, line.start) {
        Ctx::Open(_) | Ctx::Close(_) => None,
        Ctx::Body(f) => {
            let lines = touched_lines(text, s, e);
            if !lines.iter().all(|l| matches!(ctx(&fs, l.start), Ctx::Body(g) if g.open == f.open)) {
                return None;
            }
            if !outdent && s == e {
                return Some(Edit { replace: s..s, text: "    ".into(), selection: (s + 4, s + 4) });
            }
            let changes = lines
                .iter()
                .filter_map(|l| {
                    if outdent {
                        let raw = &text[l.start..l.end];
                        let n = if raw.starts_with('\t') {
                            1
                        } else {
                            raw.bytes().take(4).take_while(|&b| b == b' ').count()
                        };
                        (n > 0).then(|| (l.start..l.start + n, String::new()))
                    } else {
                        (!l.is_blank(text)).then(|| (l.start..l.start, "    ".to_string()))
                    }
                })
                .collect();
            build(text, changes, (s, e), bias)
        }
        Ctx::Outside => {
            if let Some(cells) = table_cells(text, &line) {
                return Some(table_tab(text, &line, &cells, (s, e), outdent));
            }
            let list: Vec<Line> = touched_lines(text, s, e)
                .into_iter()
                .filter(|l| l.marker.is_list() && matches!(ctx(&fs, l.start), Ctx::Outside))
                .collect();
            let reference = *list.iter().min_by_key(|l| width(l.indent(text)))?;
            let changes = if outdent {
                let ri = reference.indent(text);
                let d = if ri.is_empty() {
                    unit_width(text)
                } else if ri.starts_with('\t') {
                    4
                } else {
                    outdent_bytes(text, &reference)
                };
                list.iter()
                    .filter_map(|l| {
                        let ind = l.indent(text);
                        let n = if ind.starts_with('\t') {
                            1
                        } else {
                            ind.bytes().take_while(|&b| b == b' ').count().min(d)
                        };
                        (n > 0).then(|| (l.quote_end..l.quote_end + n, String::new()))
                    })
                    .collect()
            } else {
                let unit = indent_unit(text, &reference);
                list.iter().map(|l| (l.quote_end..l.quote_end, unit.clone())).collect()
            };
            build(text, changes, (s, e), bias)
        }
    }
}

/// Space typed: Markdown shortcuts that need normalising, e.g. "[]" + space at line start → "- [ ] ".
///
/// Called before the space is inserted; the returned edit includes the space. Handles `[]`, `[ ]`,
/// `[x]` at line start (optionally glued to a bullet: `-[]`), and `[]` right after a list marker.
pub fn on_space(text: &str, sel: (usize, usize)) -> Option<Edit> {
    let (s, e) = norm(text, sel);
    if s != e {
        return None;
    }
    let line = line_at(text, s);
    if !matches!(ctx(&fences(text), line.start), Ctx::Outside) {
        return None;
    }
    let base = match line.marker {
        Marker::None => line.indent_end,
        Marker::Bullet(_) | Marker::Ordered { .. } => line.content_start,
        _ => return None,
    };
    if s < base {
        return None;
    }
    let seg = &text[base..s];
    let task_box = |t: &str| match t {
        "[]" | "[ ]" => Some("[ ]"),
        "[x]" | "[X]" => Some("[x]"),
        _ => None,
    };
    let new = if line.marker == Marker::None {
        let (bullet, rest) = match seg.as_bytes().first() {
            Some(&b @ (b'-' | b'*' | b'+')) => (b as char, &seg[1..]),
            _ => ('-', seg),
        };
        format!("{bullet} {} ", task_box(rest)?)
    } else {
        format!("{} ", task_box(seg)?)
    };
    let caret = base + new.len();
    Some(Edit { replace: base..s, text: new, selection: (caret, caret) })
}

/// Wrap/unwrap the selection (or word at caret) in `marker` ("**", "*", "~~", "`", "==").
///
/// A selection spanning several lines is toggled per line on each line's content (block prefixes
/// excluded, surrounding whitespace trimmed). `*` and `**` are told apart by counting the run of
/// `*` around the content, so italic inside bold (`***x***`) toggles correctly.
pub fn toggle_inline(text: &str, sel: (usize, usize), marker: &str) -> Edit {
    let (s, e) = norm(text, sel);
    if marker.is_empty() {
        return Edit::select((s, e));
    }
    let fs = fences(text);
    if s == e {
        return toggle_at_caret(text, &fs, s, marker);
    }
    let mut segs = Vec::new();
    for l in touched_lines(text, s, e) {
        if !matches!(ctx(&fs, l.start), Ctx::Outside) {
            continue;
        }
        let (a, b) = (s.max(l.content_start), e.min(l.end));
        if a < b {
            let r = trim_range(text, a..b);
            if !r.is_empty() {
                segs.push(r);
            }
        }
    }
    let found: Vec<Option<[Range<usize>; 2]>> =
        segs.iter().map(|r| wrapped(text, r.clone(), marker)).collect();
    let changes: Vec<(Range<usize>, String)> = if !segs.is_empty() && found.iter().all(Option::is_some) {
        found.into_iter().flatten().flatten().map(|r| (r, String::new())).collect()
    } else {
        segs.iter()
            .zip(&found)
            .filter(|(_, f)| f.is_none())
            .flat_map(|(r, _)| [(r.start..r.start, marker.to_string()), (r.end..r.end, marker.to_string())])
            .collect()
    };
    build(text, changes, (s, e), (Bias::Right, Bias::Left)).unwrap_or(Edit::select((s, e)))
}

/// Flip the task box whose `[` is at `bracket`.
///
/// The replaced range is the single character inside the brackets, so every offset in the
/// document stays valid. `selection` is just `bracket + 4` (clamped); callers should restore their
/// own previous selection instead of using it.
pub fn toggle_task(text: &str, bracket: usize) -> Option<Edit> {
    let b = text.as_bytes().get(bracket..bracket.checked_add(3)?)?;
    let flip = match b {
        b"[ ]" => "x",
        b"[x]" | b"[X]" => " ",
        _ => return None,
    };
    let caret = (bracket + 4).min(text.len());
    Some(Edit { replace: bracket + 1..bracket + 2, text: flip.into(), selection: (caret, caret) })
}

/// Turn the line(s) of `sel` into the given block prefix ("# ", "## ", "> ", "- ", "1. ", "- [ ] ", "" for paragraph).
///
/// Existing heading/list/task/quote prefixes are replaced. List prefixes keep the line's
/// indentation; others drop it. Ordered prefixes number consecutive lines. With several lines,
/// blank lines are skipped. Code-block lines are left alone.
pub fn set_block(text: &str, sel: (usize, usize), prefix: &str) -> Edit {
    let (s, e) = norm(text, sel);
    let fs = fences(text);
    let target = parse_line(prefix, 0, prefix.len()).marker;
    let lines = touched_lines(text, s, e);
    let multi = lines.len() > 1;
    let mut nth = 0u64;
    let mut changes = Vec::new();
    for l in &lines {
        if !matches!(ctx(&fs, l.start), Ctx::Outside) || (multi && l.is_blank(text)) {
            continue;
        }
        let mut p = String::new();
        if target.is_list() {
            p.push_str(l.indent(text));
        }
        match target {
            Marker::Ordered { n, delim } => {
                let _ = write!(p, "{}{} ", n.saturating_add(nth), delim as char);
                nth += 1;
            }
            _ => p.push_str(prefix),
        }
        changes.push((l.start..l.content_start, p));
    }
    build(text, changes, (s, e), (Bias::Right, Bias::Right)).unwrap_or(Edit::select((s, e)))
}

// ---------------------------------------------------------------------------------------------
// Line model

/// Block-level marker of a line (after any quote prefix and indentation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    None,
    Heading(u8),
    Bullet(u8),
    Ordered { n: u64, delim: u8 },
    Task { bullet: u8, checked: bool },
}

impl Marker {
    pub fn is_list(self) -> bool {
        matches!(self, Marker::Bullet(_) | Marker::Ordered { .. } | Marker::Task { .. })
    }
}

/// One parsed source line; all fields are absolute byte offsets.
/// `start..quote_end` is the quote prefix (`> > `), `quote_end..indent_end` the indentation,
/// `indent_end..content_start` the marker including one following space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub start: usize,
    /// End of the line, excluding `\n` / `\r\n`.
    pub end: usize,
    pub quote_end: usize,
    pub quote_depth: usize,
    pub indent_end: usize,
    pub content_start: usize,
    pub marker: Marker,
}

impl Line {
    pub fn quote<'a>(&self, text: &'a str) -> &'a str {
        &text[self.start..self.quote_end]
    }

    pub fn indent<'a>(&self, text: &'a str) -> &'a str {
        &text[self.quote_end..self.indent_end]
    }

    pub fn content<'a>(&self, text: &'a str) -> &'a str {
        &text[self.content_start..self.end]
    }

    pub fn is_blank(&self, text: &str) -> bool {
        text[self.start..self.end].trim().is_empty()
    }
}

/// Start and end (excluding the line terminator) of the line containing `pos`.
pub fn line_bounds(text: &str, pos: usize) -> (usize, usize) {
    let pos = pos.min(text.len());
    let start = text.as_bytes()[..pos].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    if end > start && text.as_bytes()[end - 1] == b'\r' {
        end -= 1;
    }
    (start, end)
}

/// The parsed line containing `pos`.
pub fn line_at(text: &str, pos: usize) -> Line {
    let (s, e) = line_bounds(text, clamp(text, pos));
    parse_line(text, s, e)
}

/// Parse the block prefix of `text[start..end]` (a single line without its terminator).
pub fn parse_line(text: &str, start: usize, end: usize) -> Line {
    let b = text.as_bytes();
    let ws = |k: usize| k < end && (b[k] == b' ' || b[k] == b'\t');
    let ws_or_end = |k: usize| k >= end || b[k] == b' ' || b[k] == b'\t';
    let skip_one = |k: usize| if k < end { k + 1 } else { k };

    let (mut quote_end, mut depth, mut i) = (start, 0, start);
    loop {
        let mut j = i;
        while j < end && b[j] == b' ' && j - i < 3 {
            j += 1;
        }
        if j < end && b[j] == b'>' {
            j += 1;
            if ws(j) {
                j += 1;
            }
            depth += 1;
            i = j;
            quote_end = j;
        } else {
            break;
        }
    }
    let mut k = quote_end;
    while ws(k) {
        k += 1;
    }
    let mut line = Line {
        start,
        end,
        quote_end,
        quote_depth: depth,
        indent_end: k,
        content_start: k,
        marker: Marker::None,
    };
    if k >= end {
        return line;
    }
    let c = b[k];
    if c == b'#' {
        let n = b[k..end].iter().take_while(|&&x| x == b'#').count();
        if n <= 6 && ws_or_end(k + n) && width(&text[quote_end..k]) <= 3 {
            line.marker = Marker::Heading(n as u8);
            line.content_start = skip_one(k + n);
        }
        return line;
    }
    if is_thematic_break(&text[k..end]) {
        return line;
    }
    if matches!(c, b'-' | b'*' | b'+') && ws(k + 1) {
        let m = k + 2;
        let bx = &b[m..end];
        if bx.len() >= 3 && bx[0] == b'[' && bx[2] == b']' && matches!(bx[1], b' ' | b'x' | b'X') && ws_or_end(m + 3) {
            line.marker = Marker::Task { bullet: c, checked: bx[1] != b' ' };
            line.content_start = skip_one(m + 3);
        } else {
            line.marker = Marker::Bullet(c);
            line.content_start = m;
        }
        return line;
    }
    let digits = b[k..end].iter().take_while(|x| x.is_ascii_digit()).count();
    let d = k + digits;
    if (1..=9).contains(&digits)
        && d < end
        && matches!(b[d], b'.' | b')')
        && ws(d + 1)
        && let Ok(n) = text[k..d].parse()
    {
        line.marker = Marker::Ordered { n, delim: b[d] };
        line.content_start = d + 2;
    }
    line
}

fn is_thematic_break(s: &str) -> bool {
    let mut it = s.bytes().filter(|b| !b.is_ascii_whitespace());
    let Some(first) = it.next() else { return false };
    let mut count = 1;
    for b in it {
        if b != first {
            return false;
        }
        count += 1;
    }
    matches!(first, b'-' | b'*' | b'_') && count >= 3
}

/// Visual width of leading whitespace (tabs advance to the next multiple of 4).
fn width(s: &str) -> usize {
    s.bytes().fold(0, |w, b| if b == b'\t' { (w / 4 + 1) * 4 } else { w + 1 })
}

fn newline(text: &str) -> &'static str {
    if text.contains("\r\n") { "\r\n" } else { "\n" }
}

fn clamp(text: &str, p: usize) -> usize {
    let mut p = p.min(text.len());
    while !text.is_char_boundary(p) {
        p -= 1;
    }
    let b = text.as_bytes();
    if p > 0 && b[p - 1] == b'\r' && b.get(p) == Some(&b'\n') {
        p -= 1;
    }
    p
}

fn norm(text: &str, sel: (usize, usize)) -> (usize, usize) {
    let (a, b) = (clamp(text, sel.0), clamp(text, sel.1));
    (a.min(b), a.max(b))
}

/// `(start, end)` of every line.
fn lines(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut pos = Some(0);
    std::iter::from_fn(move || {
        let start = pos?;
        let (s, e) = line_bounds(text, start);
        pos = text[s..].find('\n').map(|i| s + i + 1);
        Some((s, e))
    })
}

fn next_line(text: &str, l: &Line) -> Option<Line> {
    let start = l.end + text[l.end..].find('\n')? + 1;
    let (s, e) = line_bounds(text, start);
    Some(parse_line(text, s, e))
}

fn prev_line(text: &str, l: &Line) -> Option<Line> {
    if l.start == 0 {
        return None;
    }
    let (s, e) = line_bounds(text, l.start - 1);
    Some(parse_line(text, s, e))
}

/// Lines touched by the selection; a ranged selection ending at a line start excludes that line.
fn touched_lines(text: &str, s: usize, e: usize) -> Vec<Line> {
    let mut l = line_at(text, s);
    let mut out = vec![l];
    while e > l.end {
        match next_line(text, &l) {
            Some(n) if e > n.start => {
                out.push(n);
                l = n;
            }
            _ => break,
        }
    }
    out
}

/// Byte offset of the last `>` of the quote prefix.
fn last_gt(text: &str, l: &Line) -> usize {
    l.quote(text).rfind('>').map_or(l.quote_end, |i| l.start + i)
}

fn trim_range(text: &str, r: Range<usize>) -> Range<usize> {
    let s = &text[r.clone()];
    let lead = s.len() - s.trim_start().len();
    let t = s.trim();
    r.start + lead..r.start + lead + t.len()
}

// ---------------------------------------------------------------------------------------------
// Fenced code blocks

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Fence {
    /// Start of the opening fence line.
    open: usize,
    /// Start of the closing fence line, if any.
    close: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
enum Ctx {
    Outside,
    Open(Fence),
    Body(Fence),
    Close(Fence),
}

/// `(fence char, run length, end of run)` when the line starts (after whitespace) with ``` or ~~~.
fn fence_run(text: &str, start: usize, end: usize) -> Option<(u8, usize, usize)> {
    let s = &text[start..end];
    let t = s.trim_start_matches([' ', '\t']);
    let ch = *t.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let n = t.bytes().take_while(|&b| b == ch).count();
    (n >= 3).then_some((ch, n, start + (s.len() - t.len()) + n))
}

fn fences(text: &str) -> Vec<Fence> {
    let mut out = Vec::new();
    let mut open: Option<(usize, u8, usize)> = None;
    for (s, e) in lines(text) {
        let Some((ch, n, run_end)) = fence_run(text, s, e) else { continue };
        let rest = &text[run_end..e];
        match open {
            None => {
                if !(ch == b'`' && rest.contains('`')) {
                    open = Some((s, ch, n));
                }
            }
            Some((os, och, on)) => {
                if ch == och && n >= on && rest.trim().is_empty() {
                    out.push(Fence { open: os, close: Some(s) });
                    open = None;
                }
            }
        }
    }
    if let Some((os, ..)) = open {
        out.push(Fence { open: os, close: None });
    }
    out
}

fn ctx(fences: &[Fence], line_start: usize) -> Ctx {
    for &f in fences {
        if line_start == f.open {
            return Ctx::Open(f);
        }
        if f.close == Some(line_start) {
            return Ctx::Close(f);
        }
        if line_start > f.open && f.close.is_none_or(|c| line_start < c) {
            return Ctx::Body(f);
        }
    }
    Ctx::Outside
}

/// Whether `pos` lies on a line inside (or on a fence of) a fenced code block.
pub fn in_code_block(text: &str, pos: usize) -> bool {
    let line = line_at(text, pos);
    !matches!(ctx(&fences(text), line.start), Ctx::Outside)
}

// ---------------------------------------------------------------------------------------------
// Lists

fn continuation(text: &str, line: &Line) -> String {
    let mut out = line.quote(text).to_string();
    if line.quote_depth > 0 && !out.ends_with([' ', '\t']) {
        out.push(' ');
    }
    if line.marker.is_list() {
        out.push_str(line.indent(text));
    }
    match line.marker {
        Marker::Bullet(b) => {
            out.push(b as char);
            out.push(' ');
        }
        Marker::Task { bullet, .. } => {
            out.push(bullet as char);
            out.push_str(" [ ] ");
        }
        Marker::Ordered { n, delim } => {
            let _ = write!(out, "{}{} ", n.saturating_add(1), delim as char);
        }
        _ => {}
    }
    out
}

fn split(text: &str, line: &Line, s: usize, e: usize, nl: &str) -> Edit {
    let end = if text[e..line.end].trim().is_empty() { line.end } else { e };
    let ins = format!("{nl}{}", continuation(text, line));
    let caret = s + ins.len();
    Edit { replace: s..end, text: ins, selection: (caret, caret) }
}

fn list_lines(text: &str) -> impl Iterator<Item = Line> + '_ {
    lines(text).map(|(s, e)| parse_line(text, s, e)).filter(|l| l.marker.is_list())
}

fn uses_tabs(text: &str) -> bool {
    list_lines(text).any(|l| l.indent(text).starts_with('\t'))
}

/// The document's space indentation unit for lists: its smallest nested indent, clamped to 2..=4.
fn unit_width(text: &str) -> usize {
    list_lines(text)
        .map(|l| l.indent(text))
        .filter(|i| !i.is_empty() && !i.contains('\t'))
        .map(width)
        .min()
        .map_or(2, |w| w.clamp(2, 4))
}

/// Width of a list marker as seen by children (`- ` → 2, `10. ` → 4; task boxes don't count).
fn marker_width(l: &Line) -> usize {
    match l.marker {
        Marker::Task { .. } => 2,
        _ => l.content_start - l.indent_end,
    }
}

fn parent_width(text: &str, line: &Line) -> Option<usize> {
    let w = width(line.indent(text));
    let mut cur = *line;
    while let Some(p) = prev_line(text, &cur) {
        cur = p;
        if p.is_blank(text) {
            continue;
        }
        if p.quote_depth != line.quote_depth {
            return None;
        }
        let pw = width(p.indent(text));
        if pw < w {
            return p.marker.is_list().then_some(pw);
        }
    }
    None
}

fn prev_sibling(text: &str, line: &Line) -> Option<Line> {
    let w = width(line.indent(text));
    let mut cur = *line;
    while let Some(p) = prev_line(text, &cur) {
        cur = p;
        if p.is_blank(text) {
            continue;
        }
        if p.quote_depth != line.quote_depth {
            return None;
        }
        let pw = width(p.indent(text));
        if pw == w {
            return p.marker.is_list().then_some(p);
        }
        if pw < w {
            return None;
        }
    }
    None
}

/// Indentation to add to nest `line` one level deeper.
pub fn indent_unit(text: &str, line: &Line) -> String {
    if line.indent(text).contains('\t') || uses_tabs(text) {
        return "\t".into();
    }
    let mut w = unit_width(text);
    if let Some(sib) = prev_sibling(text, line) {
        w = w.max(marker_width(&sib));
    }
    " ".repeat(w)
}

/// Bytes to remove from the start of `line`'s indentation to outdent it one level
/// (to its parent item's indentation when there is one); 0 when it isn't indented.
pub fn outdent_bytes(text: &str, line: &Line) -> usize {
    let ind = line.indent(text);
    if ind.is_empty() {
        return 0;
    }
    if ind.starts_with('\t') {
        return 1;
    }
    let spaces = ind.bytes().take_while(|&b| b == b' ').count();
    let w = width(ind);
    let target = parent_width(text, line).unwrap_or_else(|| w.saturating_sub(unit_width(text)));
    w.saturating_sub(target).clamp(1, spaces)
}

// ---------------------------------------------------------------------------------------------
// Tables

/// Cell ranges (between pipes, untrimmed) when `line` is a pipe table row (`| a | b |`).
fn table_cells(text: &str, line: &Line) -> Option<Vec<Range<usize>>> {
    if line.quote_depth > 0 {
        return None;
    }
    let raw = &text[line.start..line.end];
    let first = line.start + (raw.len() - raw.trim_start().len());
    let t_end = line.start + raw.trim_end().len();
    let b = text.as_bytes();
    if first >= t_end || b[first] != b'|' {
        return None;
    }
    let mut pipes = Vec::new();
    let mut i = first;
    while i < t_end {
        match b[i] {
            b'\\' => i += 1,
            b'|' => pipes.push(i),
            _ => {}
        }
        i += 1;
    }
    let mut cells: Vec<Range<usize>> = pipes.windows(2).map(|w| w[0] + 1..w[1]).collect();
    let last = *pipes.last()?;
    if last + 1 < t_end {
        cells.push(last + 1..t_end);
    }
    (!cells.is_empty()).then_some(cells)
}

fn is_delim_row(text: &str, cells: &[Range<usize>]) -> bool {
    cells.iter().all(|r| {
        let t = text[r.clone()].trim();
        let core = t.strip_prefix(':').unwrap_or(t);
        let core = core.strip_suffix(':').unwrap_or(core);
        !core.is_empty() && core.bytes().all(|b| b == b'-')
    })
}

/// The table's last row with every cell blank: Enter there leaves the table, like on an empty
/// list item.
fn is_trailing_empty_row(text: &str, line: &Line, cells: &[Range<usize>]) -> bool {
    cells.iter().all(|r| text[r.clone()].trim().is_empty())
        && prev_line(text, line).is_some_and(|p| table_cells(text, &p).is_some())
        && !next_line(text, line).is_some_and(|n| table_cells(text, &n).is_some())
}

/// Insert an empty row with `n` cells after `line` (after the delimiter row when `line` is the header).
fn new_row(text: &str, line: &Line, n: usize, nl: &str) -> Edit {
    let mut at = *line;
    let is_header = table_cells(text, line).is_some_and(|c| !is_delim_row(text, &c));
    if is_header
        && let Some(next) = next_line(text, line)
        && table_cells(text, &next).is_some_and(|c| is_delim_row(text, &c))
    {
        at = next;
    }
    let raw = &text[line.start..line.end];
    let lead = &raw[..raw.len() - raw.trim_start().len()];
    let row = format!("{nl}{lead}|{}", "  |".repeat(n));
    let caret = at.end + nl.len() + lead.len() + 2;
    Edit { replace: at.end..at.end, text: row, selection: (caret, caret) }
}

fn select_cell(text: &str, cell: &Range<usize>) -> Edit {
    let t = trim_range(text, cell.clone());
    if !t.is_empty() {
        return Edit::select((t.start, t.end));
    }
    let caret = text[cell.clone()].chars().next().map_or(cell.start, |c| cell.start + c.len_utf8());
    Edit::select((caret, caret))
}

fn table_tab(text: &str, line: &Line, cells: &[Range<usize>], sel: (usize, usize), back: bool) -> Edit {
    let idx = cells.iter().position(|r| sel.0 <= r.end).unwrap_or(cells.len() - 1);
    let mut cur = *line;
    if back {
        if idx > 0 {
            return select_cell(text, &cells[idx - 1]);
        }
        while let Some(p) = prev_line(text, &cur) {
            let Some(pc) = table_cells(text, &p) else { break };
            if !is_delim_row(text, &pc) {
                return select_cell(text, &pc[pc.len() - 1]);
            }
            cur = p;
        }
        return Edit::select(sel);
    }
    if idx + 1 < cells.len() {
        return select_cell(text, &cells[idx + 1]);
    }
    while let Some(n) = next_line(text, &cur) {
        let Some(nc) = table_cells(text, &n) else { break };
        if !is_delim_row(text, &nc) {
            return select_cell(text, &nc[0]);
        }
        cur = n;
    }
    new_row(text, &cur, cells.len(), newline(text))
}

// ---------------------------------------------------------------------------------------------
// Inline markers

fn uniform_byte(marker: &str) -> Option<u8> {
    let b = marker.as_bytes();
    (b[0].is_ascii() && b.iter().all(|&x| x == b[0])).then_some(b[0])
}

fn run_before(s: &str, pos: usize, marker: &str) -> usize {
    match uniform_byte(marker) {
        Some(c) => s.as_bytes()[..pos].iter().rev().take_while(|&&b| b == c).count(),
        None => if s[..pos].ends_with(marker) { marker.len() } else { 0 },
    }
}

fn run_after(s: &str, pos: usize, marker: &str) -> usize {
    match uniform_byte(marker) {
        Some(c) => s.as_bytes()[pos..].iter().take_while(|&&b| b == c).count(),
        None => if s[pos..].starts_with(marker) { marker.len() } else { 0 },
    }
}

/// Whether runs of the marker character on both sides encode `marker` (`*` = odd run, `**` = 2+).
fn present(left: usize, right: usize, marker: &str) -> bool {
    let n = left.min(right);
    match marker {
        "*" | "_" => n % 2 == 1,
        "**" | "__" => n >= 2,
        _ => n >= marker.len(),
    }
}

/// The two marker ranges wrapping the content of `r`. Marker runs just outside `r` and just inside
/// its edges are counted together, so `**x**` is found whether or not the stars are selected.
fn wrapped(text: &str, r: Range<usize>, marker: &str) -> Option<[Range<usize>; 2]> {
    let m = marker.len();
    let seg = &text[r.clone()];
    let (li, ri) = (run_after(seg, 0, marker), run_before(seg, seg.len(), marker));
    if li + ri >= seg.len() {
        return None;
    }
    let (cs, ce) = (r.start + li, r.end - ri);
    let left = run_before(text, r.start, marker) + li;
    let right = ri + run_after(text, r.end, marker);
    present(left, right, marker).then(|| [cs - m..cs, ce..ce + m])
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn word_at(text: &str, c: usize, lo: usize, hi: usize) -> Range<usize> {
    let start = text[lo..c].char_indices().rev().take_while(|&(_, ch)| is_word(ch)).last().map_or(c, |(i, _)| lo + i);
    let end = text[c..hi].char_indices().find(|&(_, ch)| !is_word(ch)).map_or(hi, |(i, _)| c + i);
    start..end
}

fn toggle_at_caret(text: &str, fs: &[Fence], c: usize, marker: &str) -> Edit {
    let line = line_at(text, c);
    if !matches!(ctx(fs, line.start), Ctx::Outside) {
        return Edit::select((c, c));
    }
    let c = c.clamp(line.content_start, line.end.max(line.content_start));
    let w = word_at(text, c, line.content_start, line.end);
    let m = marker.to_string();
    let changes = if !w.is_empty() {
        match wrapped(text, w.clone(), marker) {
            Some([a, b]) => vec![(a, String::new()), (b, String::new())],
            None => vec![(w.start..w.start, m.clone()), (w.end..w.end, m)],
        }
    } else if present(run_before(text, c, marker), run_after(text, c, marker), marker) {
        vec![(c - marker.len()..c, String::new()), (c..c + marker.len(), String::new())]
    } else {
        let caret = c + marker.len();
        return Edit { replace: c..c, text: format!("{marker}{marker}"), selection: (caret, caret) };
    };
    let bias = if c == w.start && !w.is_empty() { Bias::Right } else { Bias::Left };
    build(text, changes, (c, c), (bias, bias)).unwrap_or(Edit::select((c, c)))
}

// ---------------------------------------------------------------------------------------------
// Edit construction

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bias {
    /// A position inside a changed range maps to the start of its replacement.
    Left,
    /// A position inside a changed range maps to the end of its replacement.
    Right,
}

/// Combine non-overlapping changes into one minimal `Edit`, mapping the selection through them.
/// Returns `None` when no change alters the text.
fn build(text: &str, mut changes: Vec<(Range<usize>, String)>, sel: (usize, usize), bias: (Bias, Bias)) -> Option<Edit> {
    changes.retain(|(r, s)| text[r.clone()] != *s);
    if changes.is_empty() {
        return None;
    }
    changes.sort_by_key(|(r, _)| (r.start, r.end));
    let lo = changes[0].0.start;
    let hi = changes[changes.len() - 1].0.end;
    let mut out = String::new();
    let mut pos = lo;
    for (r, s) in &changes {
        out.push_str(&text[pos..r.start]);
        out.push_str(s);
        pos = r.end;
    }
    let map = |p: usize, b: Bias| {
        let mut delta = 0isize;
        for (r, s) in &changes {
            if p < r.start {
                break;
            }
            if p > r.end {
                delta += s.len() as isize - r.len() as isize;
                continue;
            }
            let base = (r.start as isize + delta) as usize;
            return if b == Bias::Left { base } else { base + s.len() };
        }
        (p as isize + delta) as usize
    };
    Some(Edit { replace: lo..hi, text: out, selection: (map(sel.0, bias.0), map(sel.1, bias.1)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Strip `^` markers (one = caret, two = selection) and return the text and selection.
    fn parse(s: &str) -> (String, (usize, usize)) {
        let mut out = String::new();
        let mut marks = Vec::new();
        for ch in s.chars() {
            if ch == '^' {
                marks.push(out.len());
            } else {
                out.push(ch);
            }
        }
        let sel = match marks.as_slice() {
            [a] => (*a, *a),
            [a, b] => (*a, *b),
            _ => panic!("need one or two ^ markers in {s:?}"),
        };
        (out, sel)
    }

    fn apply(text: &str, edit: &Edit) -> (String, (usize, usize)) {
        let mut t = text.to_string();
        t.replace_range(edit.replace.clone(), &edit.text);
        let (a, b) = edit.selection;
        assert!(a <= b && b <= t.len(), "selection {:?} out of range for {t:?}", edit.selection);
        assert!(t.is_char_boundary(a) && t.is_char_boundary(b));
        (t, edit.selection)
    }

    fn show(text: &str, sel: (usize, usize)) -> String {
        let mut t = text.to_string();
        t.insert(sel.1, '^');
        if sel.0 != sel.1 {
            t.insert(sel.0, '^');
        }
        t
    }

    fn run(f: impl Fn(&str, (usize, usize)) -> Option<Edit>, input: &str) -> String {
        let (t, sel) = parse(input);
        match f(&t, sel) {
            Some(edit) => {
                let (n, s) = apply(&t, &edit);
                show(&n, s)
            }
            None => "None".into(),
        }
    }

    fn enter(s: &str) -> String {
        run(on_enter, s)
    }
    fn back(s: &str) -> String {
        run(on_backspace, s)
    }
    fn tab(s: &str) -> String {
        run(|t, sel| on_tab(t, sel, false), s)
    }
    fn untab(s: &str) -> String {
        run(|t, sel| on_tab(t, sel, true), s)
    }
    fn space(s: &str) -> String {
        run(on_space, s)
    }
    fn inline(s: &str, m: &str) -> String {
        run(|t, sel| Some(toggle_inline(t, sel, m)), s)
    }
    fn block(s: &str, p: &str) -> String {
        run(|t, sel| Some(set_block(t, sel, p)), s)
    }

    #[test]
    fn enter_continues_lists() {
        assert_eq!(enter("- foo^"), "- foo\n- ^");
        assert_eq!(enter("* foo^"), "* foo\n* ^");
        assert_eq!(enter("+ foo^"), "+ foo\n+ ^");
        assert_eq!(enter("- fo^o"), "- fo\n- ^o");
        assert_eq!(enter("- foo^   "), "- foo\n- ^");
        assert_eq!(enter("- a^\n- b"), "- a\n- ^\n- b");
        assert_eq!(enter("- 日本語^"), "- 日本語\n- ^");
        assert_eq!(enter("- 日^本"), "- 日\n- ^本");
    }

    #[test]
    fn enter_numbers_ordered_items() {
        assert_eq!(enter("1. a^"), "1. a\n2. ^");
        assert_eq!(enter("9. a^"), "9. a\n10. ^");
        assert_eq!(enter("1) a^"), "1) a\n2) ^");
        assert_eq!(enter("1. ^a"), "1. \n2. ^a");
    }

    #[test]
    fn enter_tasks_are_unchecked() {
        assert_eq!(enter("- [x] done^"), "- [x] done\n- [ ] ^");
        assert_eq!(enter("- [ ] a^"), "- [ ] a\n- [ ] ^");
        assert_eq!(enter("* [X] a^"), "* [X] a\n* [ ] ^");
        assert_eq!(enter("- [x] ^task"), "- [ ] \n- [x] ^task");
    }

    #[test]
    fn enter_keeps_indentation() {
        assert_eq!(enter("- a\n  - nested^"), "- a\n  - nested\n  - ^");
        assert_eq!(enter("- a\n\t- tab^"), "- a\n\t- tab\n\t- ^");
        assert_eq!(enter("1. a\n   1. b^"), "1. a\n   1. b\n   2. ^");
    }

    #[test]
    fn enter_on_empty_item_exits_or_outdents() {
        assert_eq!(enter("- a\n- ^"), "- a\n^");
        assert_eq!(enter("- [ ] ^"), "^");
        assert_eq!(enter("1. ^"), "^");
        assert_eq!(enter("- a\n  - ^"), "- a\n- ^");
        assert_eq!(enter("- a\n\t- ^"), "- a\n- ^");
        assert_eq!(enter("1. a\n   1. ^"), "1. a\n1. ^");
        assert_eq!(enter("- a\n    - b\n        - ^"), "- a\n    - b\n    - ^");
        assert_eq!(enter("- a\n- ^   "), "- a\n^");
    }

    #[test]
    fn enter_in_quotes() {
        assert_eq!(enter("> hi^"), "> hi\n> ^");
        assert_eq!(enter("> > hi^"), "> > hi\n> > ^");
        assert_eq!(enter(">hi^"), ">hi\n> ^");
        assert_eq!(enter("> h^i"), "> h\n> ^i");
        assert_eq!(enter("> hi\n> ^"), "> hi\n\n^");
        assert_eq!(enter("> hi\n> ^\n> more"), "> hi\n\n^\n> more");
        assert_eq!(enter("> ^"), "^");
        assert_eq!(enter("> > ^"), "> ^");
        assert_eq!(enter("> [!NOTE] Title^"), "> [!NOTE] Title\n> ^");
        assert_eq!(enter("> - a^"), "> - a\n> - ^");
        assert_eq!(enter("> - ^"), "> ^");
    }

    #[test]
    fn enter_on_headings() {
        assert_eq!(enter("## Title^"), "None");
        assert_eq!(enter("## Ti^tle"), "None");
        assert_eq!(enter("## ^"), "None");
        assert_eq!(enter("## ^Title"), "\n## ^Title");
        assert_eq!(enter("a\n# ^T"), "a\n\n# ^T");
        assert_eq!(enter("> ## ^T"), ">\n> ## ^T");
    }

    #[test]
    fn enter_on_code_fences() {
        assert_eq!(enter("```rust^"), "```rust\n^\n```");
        assert_eq!(enter("````^"), "````\n^\n````");
        assert_eq!(enter("~~~^"), "~~~\n^\n~~~");
        assert_eq!(enter("- a\n  ```^"), "- a\n  ```\n  ^\n  ```");
        assert_eq!(enter("```rust^\n```"), "None");
        assert_eq!(enter("```ru^st"), "None");
        assert_eq!(enter("```\n    foo^\n```"), "```\n    foo\n    ^\n```");
        assert_eq!(enter("```\n\tfoo^\n```"), "```\n\tfoo\n\t^\n```");
        assert_eq!(enter("```\n- foo^\n```"), "None");
        assert_eq!(enter("```\n> foo^\n```"), "None");
        assert_eq!(enter("```\na\n```^"), "None");
        assert_eq!(enter("```\na\n```\n- b^"), "```\na\n```\n- b\n- ^");
        assert_eq!(enter("```\n  a^"), "```\n  a\n  ^");
    }

    #[test]
    fn enter_in_tables() {
        assert_eq!(enter("| a | b |^"), "| a | b |\n| ^ |  |");
        assert_eq!(enter("| a | b |^\n|---|---|"), "| a | b |\n|---|---|\n| ^ |  |");
        assert_eq!(enter("| a | b |\n|---|---|^"), "| a | b |\n|---|---|\n| ^ |  |");
        assert_eq!(enter("| a | b^"), "| a | b\n| ^ |  |");
        assert_eq!(enter("| a \\| x | b |^"), "| a \\| x | b |\n| ^ |  |");
        assert_eq!(enter("| a^ | b |"), "None");
        assert_eq!(enter("| a | b |\n|---|---|\n| ^ |  |"), "| a | b |\n|---|---|\n^");
        assert_eq!(enter("| a | b |\n|---|---|\n|  |  |^\n\nnext"), "| a | b |\n|---|---|\n^\n\nnext");
        assert_eq!(enter("| a | b |\n|---|---|\n| ^ |  |\n| c | d |"), "None");
        assert_eq!(enter("| ^ |  |\n|---|---|"), "None");
    }

    #[test]
    fn enter_edge_cases() {
        assert_eq!(enter("^"), "None");
        assert_eq!(enter("plain^"), "None");
        assert_eq!(enter("-^ a"), "None");
        assert_eq!(enter("- - -^"), "None");
        assert_eq!(enter("***^"), "None");
        assert_eq!(enter("- a^bc^d"), "- a\n- ^d");
        assert_eq!(enter("> a^b^"), "> a\n> ^");
        assert_eq!(enter("^plain^"), "None");
        assert_eq!(enter("- a^\n- b^"), "None");
        assert_eq!(enter("- a^\r\n- b"), "- a\r\n- ^\r\n- b");
        assert_eq!(enter("```^\r\nx"), "```\r\n^\r\n```\r\nx");
    }

    #[test]
    fn backspace_removes_one_level() {
        assert_eq!(back("## ^Title"), "^Title");
        assert_eq!(back("# ^"), "^");
        assert_eq!(back("- [ ] ^task"), "^task");
        assert_eq!(back("  - [x] ^task"), "  ^task");
        assert_eq!(back("- ^item"), "^item");
        assert_eq!(back("1. ^"), "^");
        assert_eq!(back("10. ^x"), "^x");
        assert_eq!(back("- a\n  - ^b"), "- a\n- ^b");
        assert_eq!(back("1. a\n   - ^b"), "1. a\n- ^b");
        assert_eq!(back("- a\n\t- ^b"), "- a\n- ^b");
        assert_eq!(back("    - ^b"), "- ^b");
        assert_eq!(back("> ^q"), "^q");
        assert_eq!(back("> > ^q"), "> ^q");
        assert_eq!(back("> - ^a"), "> ^a");
        assert_eq!(back("> ## ^h"), "> ^h");
        assert_eq!(back("> ^"), "^");
        assert_eq!(back("> [!NOTE]\n> ^body"), "> [!NOTE]\n^body");
        assert_eq!(back("> q\n\n^"), "> q^");
        assert_eq!(back("> q\n\n^text"), "> q^text");
    }

    #[test]
    fn backspace_ignored_elsewhere() {
        assert_eq!(back("para^"), "None");
        assert_eq!(back("^para"), "None");
        assert_eq!(back("## T^itle"), "None");
        assert_eq!(back("^"), "None");
        assert_eq!(back("- ^a^"), "None");
        assert_eq!(back("```\n- ^a\n```"), "None");
        assert_eq!(back("-^ a"), "None");
        assert_eq!(back("- 日本^"), "None");
        assert_eq!(back("q\n\n^"), "None");
        assert_eq!(back("> q\n\n\n^"), "None");
    }

    #[test]
    fn tab_indents_list_items() {
        assert_eq!(tab("- a\n- b^"), "- a\n  - b^");
        assert_eq!(tab("- a\n- ^b"), "- a\n  - ^b");
        assert_eq!(tab("1. a\n2. b^"), "1. a\n   2. b^");
        assert_eq!(tab("10. a\n11. b^"), "10. a\n    11. b^");
        assert_eq!(tab("- [ ] a\n- [ ] b^"), "- [ ] a\n  - [ ] b^");
        assert_eq!(tab("- a\n\t- b\n- c^"), "- a\n\t- b\n\t- c^");
        assert_eq!(tab("- a\n    - b\n- c^"), "- a\n    - b\n    - c^");
        assert_eq!(tab("- a^"), "  - a^");
        assert_eq!(tab("> - a\n> - b^"), "> - a\n>   - b^");
        assert_eq!(tab("- a\n^- b\n- c^"), "- a\n^  - b\n  - c^");
        assert_eq!(tab("- a\n- ^b\npara\n- c^"), "- a\n  - ^b\npara\n  - c^");
    }

    #[test]
    fn shift_tab_outdents_list_items() {
        assert_eq!(untab("- a\n  - b^"), "- a\n- b^");
        assert_eq!(untab("1. a\n   - b^"), "1. a\n- b^");
        assert_eq!(untab("- a\n\t- b^"), "- a\n- b^");
        assert_eq!(untab("- a^"), "None");
        assert_eq!(untab("- a\n  ^- b\n    - c^"), "- a\n^- b\n  - c^");
        assert_eq!(untab("^- a\n  - b^"), "^- a\n- b^");
    }

    #[test]
    fn tab_in_code_blocks() {
        assert_eq!(tab("```\nfoo^\n```"), "```\nfoo    ^\n```");
        assert_eq!(untab("```\n    foo^\n```"), "```\nfoo^\n```");
        assert_eq!(untab("```\n      foo^\n```"), "```\n  foo^\n```");
        assert_eq!(untab("```\n\tfoo^\n```"), "```\nfoo^\n```");
        assert_eq!(untab("```\nfoo^\n```"), "None");
        assert_eq!(tab("```\n^a\n\nb^\n```"), "```\n^    a\n\n    b^\n```");
        assert_eq!(tab("```\n- a^\n```"), "```\n- a    ^\n```");
        assert_eq!(tab("```^\na\n```"), "None");
        assert_eq!(tab("^```\na^\n```"), "None");
    }

    #[test]
    fn tab_moves_between_table_cells() {
        let t = "| a^ | b |\n|---|---|\n| c | d |";
        assert_eq!(tab(t), "| a | ^b^ |\n|---|---|\n| c | d |");
        assert_eq!(tab("| a | b^ |\n|---|---|\n| c | d |"), "| a | b |\n|---|---|\n| ^c^ | d |");
        assert_eq!(tab("| a | b |\n|---|---|\n| c | ^d^ |"), "| a | b |\n|---|---|\n| c | d |\n| ^ |  |");
        assert_eq!(tab("| a | b^ |\n|---|---|"), "| a | b |\n|---|---|\n| ^ |  |");
        assert_eq!(tab("| a |  ^|"), "| a |  |\n| ^ |  |");
        assert_eq!(tab("| ^a | |"), "| a | ^|");
        assert_eq!(untab("| a | ^b^ |"), "| ^a^ | b |");
        assert_eq!(untab("| a | b |\n|---|---|\n| ^c | d |"), "| a | ^b^ |\n|---|---|\n| c | d |");
        assert_eq!(untab("| ^a | b |"), "| ^a | b |");
        assert_eq!(untab("| 日本 | ^b |"), "| ^日本^ | b |");
    }

    #[test]
    fn tab_ignored_elsewhere() {
        assert_eq!(tab("para^"), "None");
        assert_eq!(tab("^"), "None");
        assert_eq!(tab("## h^"), "None");
        assert_eq!(untab("> q^"), "None");
    }

    #[test]
    fn space_normalises_task_shortcuts() {
        assert_eq!(space("[]^"), "- [ ] ^");
        assert_eq!(space("[ ]^"), "- [ ] ^");
        assert_eq!(space("[x]^"), "- [x] ^");
        assert_eq!(space("-[]^"), "- [ ] ^");
        assert_eq!(space("*[]^"), "* [ ] ^");
        assert_eq!(space("- []^"), "- [ ] ^");
        assert_eq!(space("1. []^"), "1. [ ] ^");
        assert_eq!(space("> []^"), "> - [ ] ^");
        assert_eq!(space("  []^"), "  - [ ] ^");
        assert_eq!(space("[]^hello"), "- [ ] ^hello");
        assert_eq!(space("a\n[]^\nb"), "a\n- [ ] ^\nb");
    }

    #[test]
    fn space_ignored_elsewhere() {
        assert_eq!(space("a []^"), "None");
        assert_eq!(space("- [ ]^"), "None");
        assert_eq!(space("1)^"), "None");
        assert_eq!(space("-^"), "None");
        assert_eq!(space("^"), "None");
        assert_eq!(space("```\n[]^\n```"), "None");
        assert_eq!(space("^[]^"), "None");
        assert_eq!(space("[^]"), "None");
    }

    #[test]
    fn inline_wraps_and_unwraps_selection() {
        assert_eq!(inline("^hello^", "**"), "**^hello^**");
        assert_eq!(inline("**^hello^**", "**"), "^hello^");
        assert_eq!(inline("^**hello**^", "**"), "^hello^");
        assert_eq!(inline("a ^b^ c", "~~"), "a ~~^b^~~ c");
        assert_eq!(inline("a ~~^b^~~ c", "~~"), "a ^b^ c");
        assert_eq!(inline("^code^", "`"), "`^code^`");
        assert_eq!(inline("`^code^`", "`"), "^code^");
        assert_eq!(inline("^hi^", "=="), "==^hi^==");
        assert_eq!(inline("==^hi^==", "=="), "^hi^");
        assert_eq!(inline("^ hi ^", "**"), "^ **hi** ^");
        assert_eq!(inline("^日本^", "**"), "**^日本^**");
    }

    #[test]
    fn inline_distinguishes_single_and_double_star() {
        assert_eq!(inline("**^hello^**", "*"), "***^hello^***");
        assert_eq!(inline("*^hello^*", "**"), "***^hello^***");
        assert_eq!(inline("*^hello^*", "*"), "^hello^");
        assert_eq!(inline("***^x^***", "*"), "**^x^**");
        assert_eq!(inline("***^x^***", "**"), "*^x^*");
        assert_eq!(inline("^**x**^", "*"), "*^**x**^*");
    }

    #[test]
    fn inline_at_caret() {
        assert_eq!(inline("hel^lo world", "**"), "**hel^lo** world");
        assert_eq!(inline("^hello", "**"), "**^hello**");
        assert_eq!(inline("hello^ x", "**"), "**hello^** x");
        assert_eq!(inline("**hel^lo** world", "**"), "hel^lo world");
        assert_eq!(inline("a ^ b", "**"), "a **^** b");
        assert_eq!(inline("**^**", "**"), "^");
        assert_eq!(inline("**^**", "*"), "***^***");
        assert_eq!(inline("^", "`"), "`^`");
        assert_eq!(inline("- ^", "**"), "- **^**");
        assert_eq!(inline("## ti^tle", "*"), "## *ti^tle*");
        assert_eq!(inline("日^本 x", "~~"), "~~日^本~~ x");
    }

    #[test]
    fn inline_multiline_and_prefixes() {
        assert_eq!(inline("- ^a\n- b^", "**"), "- **^a**\n- **b^**");
        assert_eq!(inline("^- a\n- b^", "**"), "^- **a**\n- **b^**");
        assert_eq!(inline("- **^a**\n- **b^**", "**"), "- ^a\n- b^");
        assert_eq!(inline("^a\n\n**b**^", "**"), "**^a**\n\n**b**^");
        assert_eq!(inline("```\n^x^\n```", "**"), "```\n^x^\n```");
        assert_eq!(inline("```\nx^\n```", "**"), "```\nx^\n```");
    }

    #[test]
    fn toggles_task_boxes() {
        let flip = |t: &str, at: usize| toggle_task(t, at).map(|e| apply(t, &e).0);
        assert_eq!(flip("- [ ] a", 2).as_deref(), Some("- [x] a"));
        assert_eq!(flip("- [x] a", 2).as_deref(), Some("- [ ] a"));
        assert_eq!(flip("- [X] a", 2).as_deref(), Some("- [ ] a"));
        assert_eq!(flip("- [ ]", 2).as_deref(), Some("- [x]"));
        assert_eq!(flip("- [?] a", 2), None);
        assert_eq!(flip("- [ ] a", 3), None);
        assert_eq!(flip("- [", 2), None);
        assert_eq!(flip("", usize::MAX), None);
        let e = toggle_task("- [ ]", 2).unwrap();
        assert_eq!(e.replace, 3..4);
        assert_eq!(e.selection, (5, 5));
    }

    #[test]
    fn set_block_replaces_prefixes() {
        assert_eq!(block("^Hello", "## "), "## ^Hello");
        assert_eq!(block("Hel^lo", "# "), "# Hel^lo");
        assert_eq!(block("## ^Hello", ""), "^Hello");
        assert_eq!(block("- ^item", "## "), "## ^item");
        assert_eq!(block("  - ^item", "- [ ] "), "  - [ ] ^item");
        assert_eq!(block("  ^item", "> "), "> ^item");
        assert_eq!(block("> ^q", "- "), "- ^q");
        assert_eq!(block("- [x] ^a", "- [ ] "), "- [ ] ^a");
        assert_eq!(block("## ^a", "## "), "## ^a");
        assert_eq!(block("^", "## "), "## ^");
        assert_eq!(block("## ^", "> "), "> ^");
    }

    #[test]
    fn set_block_multiline() {
        assert_eq!(block("^a\nb^", "- "), "- ^a\n- b^");
        assert_eq!(block("^a\n\nb^", "1. "), "1. ^a\n\n2. b^");
        assert_eq!(block("^a\nb\nc^", "3) "), "3) ^a\n4) b\n5) c^");
        assert_eq!(block("^a\n^b", "## "), "## ^a\n^b");
        assert_eq!(block("- ^a\n- b^", ""), "^a\nb^");
        assert_eq!(block("^a\n```\nx\n```\nb^", "> "), "> ^a\n```\nx\n```\n> b^");
        assert_eq!(block("```\n^x^\n```", "## "), "```\n^x^\n```");
        assert_eq!(block("^a\r\nb^", "- "), "- ^a\r\n- b^");
    }

    #[test]
    fn parses_lines() {
        let l = line_at("> > - [x] hi", 0);
        assert_eq!(l.quote_depth, 2);
        assert_eq!(l.marker, Marker::Task { bullet: b'-', checked: true });
        assert_eq!(l.content_start, 10);
        assert_eq!(line_at("#hashtag", 0).marker, Marker::None);
        assert_eq!(line_at("####### x", 0).marker, Marker::None);
        assert_eq!(line_at("    # x", 0).marker, Marker::None);
        assert_eq!(line_at("1234567890. x", 0).marker, Marker::None);
        assert_eq!(line_at("-x", 0).marker, Marker::None);
        assert_eq!(line_at("---", 0).marker, Marker::None);
        assert_eq!(line_at("a\r\n- b\r\n", 3).marker, Marker::Bullet(b'-'));
        assert_eq!(line_at("a\r\n- b\r\n", 3).end, 6);
        assert!(in_code_block("```\nx\n```\ny", 4));
        assert!(!in_code_block("```\nx\n```\ny", 10));
        assert!(in_code_block("~~~\nx\n```\ny", 10));
    }

    /// Every function, every selection, a set of awkward documents: no panics, and every edit
    /// produces a valid selection.
    #[test]
    fn never_panics() {
        let docs = [
            "",
            "\n",
            "\r\n",
            "- a\r\n  - b\r\n> c\r\n",
            "# 日本語\n- [x] ü\n1. é\n> > ✓\n| á | b |\n|---|---|\n```\n  code\n~~~\n",
            "```rust\nfn main() {}\n",
            "***x***\n**\n*\n`\n==a==\n- \n>\n|",
            "\t- tab\n\t\t- deeper\n    - four\n10) ten\n",
        ];
        for doc in docs {
            let bounds: Vec<usize> = (0..=doc.len()).filter(|&i| doc.is_char_boundary(i)).collect();
            for &a in &bounds {
                for &b in &bounds {
                    let sel = (a, b);
                    let mut edits = vec![
                        on_enter(doc, sel),
                        on_backspace(doc, sel),
                        on_tab(doc, sel, false),
                        on_tab(doc, sel, true),
                        on_space(doc, sel),
                        toggle_task(doc, a),
                    ];
                    for m in ["**", "*", "~~", "`", "=="] {
                        edits.push(Some(toggle_inline(doc, sel, m)));
                    }
                    for p in ["", "# ", "> ", "- ", "1. ", "- [ ] "] {
                        edits.push(Some(set_block(doc, sel, p)));
                    }
                    for e in edits.into_iter().flatten() {
                        assert!(e.replace.start <= e.replace.end && e.replace.end <= doc.len());
                        assert!(doc.is_char_boundary(e.replace.start) && doc.is_char_boundary(e.replace.end));
                        apply(doc, &e);
                    }
                }
            }
        }
    }
}
