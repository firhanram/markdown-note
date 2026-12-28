//! Live (Notion-style) projection of Markdown source: what to hide, replace, style and render
//! as widgets so the editor shows formatted text while the file stays plain Markdown.
#![allow(dead_code)]

use std::ops::Range;

use rune::{Color, LineFill, Span};
use rune_kit::syntax::{Highlighter, Paint, SyntaxTheme};

use crate::highlight::heading_size;
use crate::runner::Lang;
use crate::theme::Flavor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Table,
    Mermaid,
    Math,
    Divider,
    Image,
}

/// A block shown as a rendered widget (via `El::line_widget_auto`) instead of its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// Stable-ish element key, e.g. "blk-table-<ordinal>".
    pub key: String,
    pub kind: BlockKind,
    /// Byte range of the block's full source (fences included), excluding its trailing newline.
    pub source: Range<usize>,
    /// Byte offset passed to `line_widget_auto`: the widget appears below the visual line holding it.
    pub anchor: usize,
    /// True while the caret is inside the block: its source is shown (and styled) for editing.
    /// Mermaid/Math still get a live widget under the source while editing; Table/Divider don't.
    pub editing: bool,
}

/// A fenced code block in a language that can run, which gets a run bar below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runnable {
    /// "run-<ordinal>" among runnable blocks; keeps a block's output while it is edited.
    pub key: String,
    pub lang: Lang,
    /// Byte range of the code between the fences.
    pub code: Range<usize>,
    /// The whole block, fences included.
    pub source: Range<usize>,
    /// Where the run bar is anchored: the end of the block.
    pub anchor: usize,
}

/// A GFM task marker drawn as a checkbox glyph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Task {
    /// Byte range of `[ ]` / `[x]` / `[X]`.
    pub marker: Range<usize>,
    pub checked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Live {
    pub spans: Vec<Span>,
    pub fills: Vec<LineFill>,
    /// Sorted, non-overlapping ranges hidden from display.
    pub conceal: Vec<Range<usize>>,
    /// Sorted, non-overlapping display replacements (e.g. "- " → "• ", "[ ]" → "☐").
    pub replace: Vec<(Range<usize>, String)>,
    pub blocks: Vec<Block>,
    pub tasks: Vec<Task>,
    /// Link targets: (byte range of the visible link text, url) for ⌘-click.
    pub links: Vec<(Range<usize>, String)>,
    /// Offsets on the lines just above and on the last line of each filled code block or
    /// callout, sorted and deduplicated. The editor reserves [`BLOCK_GAP`] below each, or the
    /// fill's outset would crowd or cover the neighbouring line.
    pub gaps: Vec<usize>,
    pub runnables: Vec<Runnable>,
}

impl BlockKind {
    pub fn name(self) -> &'static str {
        match self {
            BlockKind::Table => "table",
            BlockKind::Mermaid => "mermaid",
            BlockKind::Math => "math",
            BlockKind::Divider => "divider",
            BlockKind::Image => "image",
        }
    }
}

/// Project `src` for display with the selection `(anchor, focus)` (byte offsets).
pub fn project(src: &str, selection: (usize, usize), f: &Flavor) -> Live {
    let len = src.len();
    let mut p = Projector {
        src,
        b: src.as_bytes(),
        f,
        syntax: crate::theme::syntax(f),
        sel: (selection.0.min(len), selection.1.min(len)),
        out: Live { spans: Vec::with_capacity(len / 24 + 8), ..Live::default() },
        last: Style::default(),
        marks: Vec::new(),
        events: Vec::new(),
        delims: Vec::new(),
        quote: None,
        lists: Vec::new(),
        ordinals: [0; 5],
    };
    p.run();
    p.finish()
}

/// Where a caret at `caret` should sit so typing lands after a hidden block prefix (e.g. a caret
/// at the start of "## Title" moves past "## "). Returns `caret` when no move is needed.
pub fn snap_caret(src: &str, caret: usize) -> usize {
    let b = src.as_bytes();
    let caret = caret.min(b.len());
    if !src.is_char_boundary(caret) {
        return caret;
    }
    let ls = src[..caret].rfind('\n').map_or(0, |k| k + 1);
    if !prefix_lines_live(b, ls) {
        return caret;
    }
    let le = line_end(b, ls);
    let p = parse_prefix(b, ls, le);
    let mut segs: [(usize, usize); 2] = [(0, 0); 2];
    if let Some(q) = p.quote {
        let mut end = q;
        if let Some((after, _)) = callout_tag(b, q, le) {
            end = after;
            if end < le && (b[end] == b'+' || b[end] == b'-') {
                end += 1;
            }
            if end < le && b[end] == b' ' {
                end += 1;
            }
        }
        segs[0] = (ls, end);
    }
    segs[1] = match p.marker {
        Marker::Heading { text, spaced: true, .. } => (ls, text),
        Marker::Bullet { end, .. } => (p.lead, bullet_replace_end(b, end)),
        Marker::Task { bullet, open, .. } => {
            let after = open + 3;
            let after = if after < le && (b[after] == b' ' || b[after] == b'\t') { after + 1 } else { after };
            (if bullet { p.lead } else { open }, after)
        }
        _ => (0, 0),
    };
    let (q, m) = (segs[0], segs[1]);
    let merged = if q.1 > q.0 && m.1 > m.0 && m.0 <= q.1 { [(q.0, m.1.max(q.1)), (0, 0)] } else { segs };
    for (s, e) in merged {
        if s < e && caret >= s && caret < e {
            return e;
        }
    }
    caret
}

// ---------------------------------------------------------------------------------------------

/// Set to `false` to stop shrinking the newline of blank lines between paragraphs.
const TIGHTEN_BLANK_LINES: bool = false;
const BLANK_LINE_SIZE: f32 = 9.0;

const HEADING_WEIGHT: f32 = 700.0;
const STRONG_WEIGHT: f32 = 700.0;
const CALLOUT_WEIGHT: f32 = 650.0;
const LANG_LABEL_SIZE: f32 = 11.0;
/// Room around code blocks, callouts and quotes, drawn outside the text so it doesn't shift.
pub const BLOCK_PAD_X: f32 = 14.0;
const BLOCK_PAD_Y: f32 = 6.0;
pub const BLOCK_GAP: f32 = 2.0 * BLOCK_PAD_Y + 8.0;
const QUOTE_BAR: f32 = 3.0;
const LINK_TEXT_CAP: usize = 1024;
const URL_CAP: usize = 2048;
const ANGLE_CAP: usize = 1024;
/// How many lines a `$$` opener searches for its closing `$$` (bounds pathological input).
const MATH_SCAN_LINES: usize = 256;

const BULLETS: [&str; 3] = ["•", "◦", "▪"];
const BOX_OPEN: &str = "☐";
const BOX_DONE: &str = "☑";

const DIM: u8 = 0;
const STRONG: u8 = 1;
const EM: u8 = 2;
const STRIKE: u8 = 3;
const CODE: u8 = 4;
const LINK: u8 = 5;
const URL: u8 = 6;
const AUTOLINK: u8 = 7;
const IMAGE: u8 = 8;
const HILITE: u8 = 9;
const HTML: u8 = 10;
const BULLET: u8 = 11;
const ORDERED: u8 = 12;
const TASK_OPEN: u8 = 13;
const TASK_DONE: u8 = 14;
const KINDS: usize = 15;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
struct Style {
    weight: Option<f32>,
    mono: bool,
    size: Option<f32>,
    color: Option<Color>,
    bg: Option<Color>,
    bg_pad: f32,
    underline: Option<Color>,
    italic: bool,
}

impl Style {
    fn mono() -> Style {
        Style { mono: true, ..Style::default() }
    }

    fn color(mut self, c: Color) -> Style {
        self.color = Some(c);
        self
    }
}

struct Delim {
    ch: u8,
    lo: usize,
    hi: usize,
    open: bool,
    close: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Marker {
    None,
    /// A thematic-break-looking line where blocks are not recognised (inside a quote).
    Rule,
    Heading { level: usize, text: usize, spaced: bool },
    Bullet { end: usize, text: usize },
    Ordered { end: usize, text: usize },
    Task { bullet: bool, end: usize, open: usize, checked: bool },
}

/// Block-level prefix of one line: quote markers, then a heading / list / task marker.
struct Prefix {
    /// End of the hidden `> ` run (one optional space after the last `>`), when quoted.
    quote: Option<usize>,
    /// First non-blank byte after the quote prefix.
    lead: usize,
    /// Indentation of `lead` in columns (tabs count 4).
    indent: usize,
    marker: Marker,
}

struct FenceOpen {
    lead: usize,
    ch: u8,
    n: usize,
    lang: (usize, usize),
}

struct Projector<'a> {
    src: &'a str,
    b: &'a [u8],
    f: &'a Flavor,
    syntax: SyntaxTheme,
    sel: (usize, usize),
    out: Live,
    last: Style,
    marks: Vec<(usize, usize, u8)>,
    events: Vec<(usize, bool, u8)>,
    delims: Vec<Delim>,
    /// Open quote run: (start, end, callout tint).
    quote: Option<(usize, usize, Option<Color>)>,
    lists: Vec<usize>,
    ordinals: [usize; 5],
}

#[inline]
fn is_ws(c: u8) -> bool {
    c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' || c == 0x0b || c == 0x0c
}

#[inline]
fn is_punct(c: u8) -> bool {
    c.is_ascii_punctuation()
}

#[inline]
fn run(b: &[u8], i: usize, end: usize, c: u8) -> usize {
    let mut j = i;
    while j < end && b[j] == c {
        j += 1;
    }
    j - i
}

#[inline]
fn skip_ws(b: &[u8], mut i: usize, end: usize) -> usize {
    while i < end && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    i
}

fn trim_end(b: &[u8], start: usize, mut end: usize) -> usize {
    while end > start && (b[end - 1] == b' ' || b[end - 1] == b'\t') {
        end -= 1;
    }
    end
}

fn cols(b: &[u8], from: usize, to: usize) -> usize {
    b[from..to].iter().map(|&c| if c == b'\t' { 4 } else { 1 }).sum()
}

/// End of the line starting at `start`, excluding `\r\n` / `\n`.
fn line_end(b: &[u8], start: usize) -> usize {
    let nl = b[start..].iter().position(|&c| c == b'\n').map_or(b.len(), |k| start + k);
    if nl > start && b[nl - 1] == b'\r' { nl - 1 } else { nl }
}

fn next_line_start(b: &[u8], le: usize) -> usize {
    let mut i = le;
    if i < b.len() && b[i] == b'\r' {
        i += 1;
    }
    if i < b.len() && b[i] == b'\n' {
        i += 1;
    }
    i
}

/// Start of the newline that ends the line before the one starting at `ls` (`ls > 0`).
/// `end` moved back over one trailing line break, staying at or after `start`.
fn trim_newline(b: &[u8], start: usize, mut end: usize) -> usize {
    if end > start && b[end - 1] == b'\n' {
        end -= 1;
    }
    if end > start && b[end - 1] == b'\r' {
        end -= 1;
    }
    end
}

fn newline_before(b: &[u8], ls: usize) -> usize {
    let nl = ls - 1;
    if nl > 0 && b[nl - 1] == b'\r' { nl - 1 } else { nl }
}

fn find_ticks(b: &[u8], from: usize, limit: usize, n: usize) -> Option<usize> {
    let mut j = from;
    while j < limit {
        if b[j] == b'`' {
            let m = run(b, j, limit, b'`');
            if m == n {
                return Some(j);
            }
            j += m;
        } else {
            j += 1;
        }
    }
    None
}

/// `![alt](src)` alone on the line, give or take trailing whitespace.
fn is_image_line(line: &[u8]) -> bool {
    let end = line.iter().rposition(|c| !c.is_ascii_whitespace()).map_or(0, |i| i + 1);
    let line = &line[..end];
    if !line.starts_with(b"![") || !line.ends_with(b")") {
        return false;
    }
    let Some(mid) = line.windows(2).position(|w| w == b"](") else { return false };
    let alt = &line[2..mid];
    let dest = &line[mid + 2..line.len() - 1];
    !alt.contains(&b']') && !dest.is_empty() && !dest.contains(&b')') && !dest.contains(&b'(')
}

fn is_hr(b: &[u8], start: usize, end: usize) -> bool {
    let c = b[start];
    if c != b'-' && c != b'*' && c != b'_' {
        return false;
    }
    let mut n = 0;
    for &x in &b[start..end] {
        if x == c {
            n += 1;
        } else if x != b' ' && x != b'\t' {
            return false;
        }
    }
    n >= 3
}

fn is_table_sep(b: &[u8], start: usize, end: usize) -> bool {
    let mut dash = false;
    let mut pipe = false;
    for &x in &b[start..end] {
        match x {
            b'-' => dash = true,
            b'|' => pipe = true,
            b':' | b' ' | b'\t' => {}
            _ => return false,
        }
    }
    dash && pipe
}

/// Setext underline level (`===` → 1, `---` → 2) of the line `ls..le`.
fn setext_level(b: &[u8], ls: usize, le: usize) -> Option<usize> {
    let lead = skip_ws(b, ls, le);
    if lead >= le || lead - ls > 3 {
        return None;
    }
    let t = trim_end(b, lead, le);
    let c = b[lead];
    let n = run(b, lead, t, c);
    if lead + n != t {
        return None;
    }
    match c {
        b'=' if n >= 2 => Some(1),
        b'-' if n >= 3 => Some(2),
        _ => None,
    }
}

fn is_scheme_uri(s: &[u8]) -> bool {
    let Some(colon) = s.iter().position(|&c| c == b':') else { return false };
    (2..=32).contains(&colon)
        && s[0].is_ascii_alphabetic()
        && s[1..colon].iter().all(|&c| c.is_ascii_alphanumeric() || c == b'+' || c == b'.' || c == b'-')
}

fn is_email(s: &[u8]) -> bool {
    match s.iter().position(|&c| c == b'@') {
        Some(at) => at > 0 && at + 1 < s.len() && s[at + 1..].contains(&b'.'),
        None => false,
    }
}

/// End of a bare `http(s)://` URL starting at `i`, trailing punctuation excluded.
fn bare_url(b: &[u8], i: usize, limit: usize) -> Option<usize> {
    let rest = &b[i..limit];
    let prefix = if rest.starts_with(b"https://") {
        8
    } else if rest.starts_with(b"http://") {
        7
    } else {
        return None;
    };
    let start = i + prefix;
    let mut j = start;
    let cap = limit.min(i + URL_CAP);
    let (mut opens, mut closes) = (0usize, 0usize);
    while j < cap && !is_ws(b[j]) && b[j] != b'<' && b[j] != b'`' {
        match b[j] {
            b'(' => opens += 1,
            b')' => closes += 1,
            _ => {}
        }
        j += 1;
    }
    while j < b.len() && j > start && b[j] & 0xC0 == 0x80 {
        j -= 1;
    }
    loop {
        if j <= start {
            break;
        }
        match b[j - 1] {
            b'.' | b',' | b':' | b';' | b'!' | b'?' | b'\'' | b'"' | b'*' | b'_' | b'~' => j -= 1,
            b')' if closes > opens => {
                closes -= 1;
                j -= 1;
            }
            _ => break,
        }
    }
    (j > start).then_some(j)
}

fn link_url(raw: &str) -> String {
    let t = raw.trim();
    if let Some(rest) = t.strip_prefix('<') {
        return rest.split('>').next().unwrap_or("").to_string();
    }
    t.split_whitespace().next().unwrap_or("").to_string()
}

fn parse_prefix(b: &[u8], ls: usize, le: usize) -> Prefix {
    let mut c = skip_ws(b, ls, le);
    let mut quote = None;
    if c - ls <= 3 {
        while c < le && b[c] == b'>' {
            c += 1;
            if c < le && (b[c] == b' ' || b[c] == b'\t') {
                c += 1;
            }
            quote = Some(c);
            let d = skip_ws(b, c, le);
            if d < le && b[d] == b'>' {
                c = d;
            } else {
                break;
            }
        }
    }
    let base = quote.unwrap_or(ls);
    let lead = skip_ws(b, base, le);
    let indent = cols(b, base, lead);
    let marker = if lead >= le { Marker::None } else { line_marker(b, lead, le, indent) };
    Prefix { quote, lead, indent, marker }
}

fn line_marker(b: &[u8], lead: usize, le: usize, indent: usize) -> Marker {
    let ch = b[lead];
    if ch == b'#' && indent <= 3 {
        let n = run(b, lead, le, b'#');
        if (1..=6).contains(&n) {
            if lead + n == le {
                return Marker::Heading { level: n, text: le, spaced: false };
            }
            if b[lead + n] == b' ' || b[lead + n] == b'\t' {
                return Marker::Heading { level: n, text: skip_ws(b, lead + n, le), spaced: true };
            }
        }
        return Marker::None;
    }
    if indent <= 3 && is_hr(b, lead, le) {
        return Marker::Rule;
    }
    let bullet = matches!(ch, b'-' | b'*' | b'+');
    let end = if bullet {
        lead + 1
    } else if ch.is_ascii_digit() {
        let d = lead + b[lead..le].iter().take_while(|c| c.is_ascii_digit()).count();
        if d - lead > 9 || d >= le || (b[d] != b'.' && b[d] != b')') {
            return Marker::None;
        }
        d + 1
    } else {
        return Marker::None;
    };
    // A bare marker at end of line ("-", "1.") stays literal: it may be the start of "---".
    if end >= le || (b[end] != b' ' && b[end] != b'\t') {
        return Marker::None;
    }
    let t = skip_ws(b, end, le);
    if t + 3 <= le
        && b[t] == b'['
        && b[t + 2] == b']'
        && matches!(b[t + 1], b' ' | b'x' | b'X')
        && (t + 3 == le || is_ws(b[t + 3]))
    {
        return Marker::Task { bullet, end, open: t, checked: b[t + 1] != b' ' };
    }
    if bullet { Marker::Bullet { end, text: t } } else { Marker::Ordered { end, text: t } }
}

/// End of the bullet bytes drawn as the glyph: the marker plus one following space.
fn bullet_replace_end(b: &[u8], end: usize) -> usize {
    if b[end] == b' ' { end + 1 } else { end }
}

fn fence_open(b: &[u8], ls: usize, le: usize) -> Option<FenceOpen> {
    let lead = skip_ws(b, ls, le);
    if lead >= le || lead - ls > 3 {
        return None;
    }
    let ch = b[lead];
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let n = run(b, lead, le, ch);
    if n < 3 {
        return None;
    }
    let info_s = skip_ws(b, lead + n, le);
    let info_e = trim_end(b, info_s, le);
    if ch == b'`' && b[info_s..info_e].contains(&b'`') {
        return None;
    }
    let lang_e = b[info_s..info_e]
        .iter()
        .position(|&x| is_ws(x) || x == b'{' || x == b',')
        .map_or(info_e, |k| info_s + k);
    Some(FenceOpen { lead, ch, n, lang: (info_s, lang_e) })
}

/// The closing fence after `from`: (line start, fence start, line end).
fn fence_close(b: &[u8], mut pos: usize, ch: u8, n: usize) -> Option<(usize, usize, usize)> {
    while pos < b.len() {
        let le = line_end(b, pos);
        let lead = skip_ws(b, pos, le);
        let m = run(b, lead, le, ch);
        if m >= n && skip_ws(b, lead + m, le) == le {
            return Some((pos, lead, le));
        }
        pos = next_line_start(b, le);
    }
    None
}

/// End of YAML front matter (`---` … `---` at the very top): where body lines start, or 0.
fn front_matter_end(b: &[u8]) -> Option<(usize, usize, usize)> {
    let first = line_end(b, 0);
    if &b[..trim_end(b, 0, first)] != b"---" || first >= b.len() {
        return None;
    }
    let body = next_line_start(b, first);
    let mut pos = body;
    while pos < b.len() {
        let le = line_end(b, pos);
        let t = &b[pos..trim_end(b, pos, le)];
        if t == b"---" || t == b"..." {
            return Some((first, pos, le));
        }
        pos = next_line_start(b, le);
    }
    None
}

/// Whether block prefixes on the line starting at `ls` are live (not inside code or front matter).
fn prefix_lines_live(b: &[u8], ls: usize) -> bool {
    let mut pos = 0;
    if let Some((_, close_s, close_e)) = front_matter_end(b) {
        if ls <= close_s {
            return false;
        }
        pos = next_line_start(b, close_e);
    }
    while pos < ls {
        let le = line_end(b, pos);
        let next = next_line_start(b, le);
        if let Some(fo) = fence_open(b, pos, le) {
            match fence_close(b, next, fo.ch, fo.n) {
                Some((cs, _, ce)) if cs < ls => pos = next_line_start(b, ce),
                _ => return false,
            }
            continue;
        }
        pos = next;
    }
    true
}

/// Where a block's widget anchors and which bytes hide so the widget takes the block's place.
///
/// Not editing: the block collapses together with the newline before it, so the widget (placed
/// below the previous line) sits exactly where the source was; a block at the very top keeps its
/// trailing newline as an empty first line and anchors there. Editing: nothing hides and the
/// widget (if any) goes below the source.
fn block_layout(b: &[u8], source: Range<usize>, editing: bool) -> (usize, Option<Range<usize>>) {
    if editing {
        return (source.end, None);
    }
    if source.start == 0 {
        return (0, Some(0..source.end));
    }
    let nl = newline_before(b, source.start);
    // Hiding the block with its trailing newline (not the one before it) keeps the end of the
    // previous line a real caret stop; hiding the leading newline lets clicks and arrows land on
    // the hidden block's last byte, where typing would edit it unseen.
    let next = match b.get(source.end) {
        Some(b'\n') => source.end + 1,
        Some(b'\r') if b.get(source.end + 1) == Some(&b'\n') => source.end + 2,
        _ => return (nl, Some(nl..source.end)),
    };
    (nl, Some(source.start..next))
}

const CALLOUTS: [(&str, &str, &str); 5] = [
    ("NOTE", "ⓘ", "Note"),
    ("TIP", "✓", "Tip"),
    ("IMPORTANT", "!", "Important"),
    ("WARNING", "⚠", "Warning"),
    ("CAUTION", "⛔", "Caution"),
];

fn callout_color(f: &Flavor, idx: usize) -> Color {
    [f.blue, f.green, f.mauve, f.yellow, f.red][idx]
}

/// A top-level GitHub callout (`> [!TIP]`), for views that draw callouts themselves because the
/// Markdown widget renders them as plain quotes.
#[derive(Clone, Debug, PartialEq)]
pub struct Callout {
    /// The whole quote in the note, without its final line break.
    pub source: Range<usize>,
    pub icon: &'static str,
    /// The text after the tag, or the kind's name ("Tip").
    pub title: String,
    pub color: Color,
    /// The lines after the tag with one level of `>` removed.
    pub body: String,
    /// Where each line of `body` starts: (offset in `body`, offset in the note).
    pub lines: Vec<(usize, usize)>,
}

impl Callout {
    /// The note offset of `at` in [`Callout::body`].
    pub fn note_offset(&self, at: usize) -> usize {
        let k = self.lines.partition_point(|&(b, _)| b <= at);
        self.lines.get(k.wrapping_sub(1)).map_or(self.source.start, |&(b, n)| n + (at - b))
    }
}

/// The `>` of a quote line and the byte after its optional space, when the line opens a quote.
fn quote_mark(b: &[u8], ls: usize, le: usize) -> Option<usize> {
    let lead = skip_ws(b, ls, le);
    if lead - ls > 3 || lead >= le || b[lead] != b'>' {
        return None;
    }
    let c = lead + 1;
    Some(if c < le && (b[c] == b' ' || b[c] == b'\t') { c + 1 } else { c })
}

/// Callouts outside code blocks and front matter, in order.
pub fn callouts(src: &str, f: &Flavor) -> Vec<Callout> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut pos = front_matter_end(b).map_or(0, |(_, _, e)| next_line_start(b, e));
    while pos < b.len() {
        let le = line_end(b, pos);
        if let Some(open) = fence_open(b, pos, le) {
            pos = fence_close(b, next_line_start(b, le), open.ch, open.n).map_or(b.len(), |(_, _, e)| next_line_start(b, e));
            continue;
        }
        let tag = quote_mark(b, pos, le).and_then(|c| callout_tag(b, skip_ws(b, c, le), le));
        let Some((close, idx)) = tag else {
            pos = next_line_start(b, le);
            continue;
        };
        let (_, icon, label) = CALLOUTS[idx];
        let mut after = close;
        if after < le && (b[after] == b'+' || b[after] == b'-') {
            after += 1;
        }
        let t = skip_ws(b, after, le);
        let title = if t < le { src[t..trim_end(b, t, le)].to_string() } else { label.to_string() };
        let (start, mut end) = (pos, le);
        let (mut body, mut lines) = (String::new(), Vec::new());
        pos = next_line_start(b, le);
        while pos < b.len() {
            let le = line_end(b, pos);
            let Some(c) = quote_mark(b, pos, le) else { break };
            lines.push((body.len(), c));
            body.push_str(&src[c..le]);
            body.push('\n');
            end = le;
            pos = next_line_start(b, le);
        }
        out.push(Callout { source: start..end, icon, title, color: callout_color(f, idx), body, lines });
    }
    out
}

/// A GitHub callout tag `[!TYPE]` at `at`: (byte after `]`, index into [`CALLOUTS`]).
fn callout_tag(b: &[u8], at: usize, le: usize) -> Option<(usize, usize)> {
    if !b[at..le].starts_with(b"[!") {
        return None;
    }
    let close = at + 2 + b[at + 2..le.min(at + 16)].iter().position(|&c| c == b']')?;
    let name = &b[at + 2..close];
    let idx = CALLOUTS.iter().position(|(t, _, _)| t.as_bytes().eq_ignore_ascii_case(name))?;
    Some((close + 1, idx))
}

impl Projector<'_> {
    fn finish(mut self) -> Live {
        let mut conceal = std::mem::take(&mut self.out.conceal);
        conceal.sort_unstable_by_key(|r| r.start);
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(conceal.len());
        for r in conceal {
            match merged.last_mut() {
                Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
                _ => merged.push(r),
            }
        }
        let mut replace = std::mem::take(&mut self.out.replace);
        replace.sort_by_key(|(r, _)| r.start);
        let mut ci = 0;
        let mut prev_end = 0;
        replace.retain(|(r, _)| {
            while ci < merged.len() && merged[ci].end <= r.start {
                ci += 1;
            }
            let hidden = ci < merged.len() && merged[ci].start < r.end;
            let keep = !hidden && r.start >= prev_end && r.start < r.end;
            if keep {
                prev_end = r.end;
            }
            keep
        });
        self.out.conceal = merged;
        self.out.replace = replace;
        self.out.links.sort_by_key(|(r, _)| r.start);
        self.out
    }

    #[inline]
    fn touches(&self, lo: usize, hi: usize) -> bool {
        let (a, f) = self.sel;
        (lo <= a && a <= hi) || (lo <= f && f <= hi)
    }

    #[inline]
    fn hide(&mut self, start: usize, end: usize) {
        if start < end {
            self.out.conceal.push(start..end);
        }
    }

    fn replace(&mut self, start: usize, end: usize, with: String) {
        if start < end {
            self.out.replace.push((start..end, with));
        }
    }

    #[inline]
    fn mark(&mut self, start: usize, end: usize, kind: u8) {
        if start < end {
            self.marks.push((start, end, kind));
        }
    }

    /// Inline construct `lo..hi` with delimiter ranges `ms`: hidden unless the selection touches it.
    fn markers(&mut self, lo: usize, hi: usize, ms: &[(usize, usize)]) {
        let reveal = self.touches(lo, hi);
        for &(a, z) in ms {
            if reveal {
                self.mark(a, z, DIM);
            } else {
                self.hide(a, z);
            }
        }
    }

    fn push(&mut self, start: usize, end: usize, s: Style) {
        let start = start.max(self.out.spans.last().map_or(0, |l| l.end as usize));
        if start >= end || s == Style::default() {
            return;
        }
        if let Some(last) = self.out.spans.last_mut()
            && last.end as usize == start
            && self.last == s
        {
            last.end = end as u32;
            return;
        }
        self.last = s;
        self.out.spans.push(Span {
            start: start as u32,
            end: end as u32,
            weight: s.weight,
            mono: s.mono,
            size: s.size,
            color: s.color,
            bg: s.bg,
            bg_pad: s.bg_pad,
            underline: s.underline,
            italic: s.italic,
        });
    }

    fn dim(&self) -> Style {
        Style::mono().color(self.f.overlay0)
    }

    fn code_fill(&self, start: usize, end: usize) -> LineFill {
        LineFill::new(start, end).bg(self.f.surface0.alpha(0.45)).radius(8.0).outset(BLOCK_PAD_X, BLOCK_PAD_Y)
    }

    fn gap_around(&mut self, start: usize, end: usize) {
        if start > 0 {
            self.out.gaps.push(start - 1);
        }
        self.out.gaps.push(end);
    }

    fn run(&mut self) {
        let b = self.b;
        let len = b.len();
        let mut pos = self.front_matter();
        while pos < len {
            let le = line_end(b, pos);
            let next = next_line_start(b, le);
            if let Some(after) = self.try_block(pos, le, next) {
                pos = after;
                continue;
            }
            pos = self.line(pos, le, next);
        }
        self.close_quote();
        self.out.gaps.sort_unstable();
        self.out.gaps.dedup();
    }

    fn front_matter(&mut self) -> usize {
        let Some((first, close_s, close_e)) = front_matter_end(self.b) else { return 0 };
        let dim = self.dim();
        self.push(0, first, dim);
        self.code_lang(next_line_start(self.b, first), close_s, "yaml");
        self.push(close_s, close_e, dim);
        next_line_start(self.b, close_e)
    }

    fn close_quote(&mut self) {
        if let Some((s, e, tint)) = self.quote.take() {
            let fill = match tint {
                Some(c) => {
                    self.gap_around(s, e);
                    LineFill::new(s, e).bg(c.alpha(0.12)).radius(8.0).outset(BLOCK_PAD_X, BLOCK_PAD_Y)
                }
                None => LineFill::new(s, e).left_bar(QUOTE_BAR, self.f.overlay0).outset(BLOCK_PAD_X, 2.0),
            };
            self.out.fills.push(fill);
        }
    }

    fn callout_color(&self, idx: usize) -> Color {
        callout_color(self.f, idx)
    }

    fn list_level(&mut self, indent: usize) -> usize {
        while let Some(&top) = self.lists.last() {
            if top > indent {
                self.lists.pop();
            } else {
                break;
            }
        }
        if self.lists.last() != Some(&indent) {
            self.lists.push(indent);
        }
        self.lists.len() - 1
    }

    // ---- blocks ------------------------------------------------------------------------------

    /// Fenced code, math, dividers and tables starting at line `ls`; returns where the next
    /// line after the block starts.
    fn try_block(&mut self, ls: usize, le: usize, next: usize) -> Option<usize> {
        let b = self.b;
        let lead = skip_ws(b, ls, le);
        if lead >= le || lead - ls > 3 {
            return None;
        }
        let after = match b[lead] {
            b'`' | b'~' => self.fence(ls, le, next),
            b'$' => self.math(ls, lead, le),
            _ => None,
        };
        let after = after.or_else(|| {
            is_hr(b, lead, le).then(|| {
                self.close_quote();
                if self.block(BlockKind::Divider, ls, le) {
                    let dim = self.dim();
                    self.push(lead, le, dim);
                }
                next
            })
        });
        let after = after.or_else(|| self.table(ls, le, next));
        let after = after.or_else(|| self.image(ls, lead, le, next));
        if after.is_some() {
            self.lists.clear();
        }
        after
    }

    /// A line holding one image and nothing else shows the picture. While it is being edited
    /// the line projects as usual, with the picture below it.
    fn image(&mut self, ls: usize, lead: usize, le: usize, next: usize) -> Option<usize> {
        if !is_image_line(&self.b[lead..le]) {
            return None;
        }
        self.close_quote();
        if self.block(BlockKind::Image, ls, le) { None } else { Some(next) }
    }

    /// Records a block over `start..end`; returns whether it is being edited.
    fn block(&mut self, kind: BlockKind, start: usize, end: usize) -> bool {
        let editing = self.touches(start, end);
        let ord = &mut self.ordinals[kind as usize];
        let key = format!("blk-{}-{}", kind.name(), *ord);
        *ord += 1;
        let (anchor, hidden) = block_layout(self.b, start..end, editing);
        if let Some(r) = hidden {
            self.hide(r.start, r.end);
        }
        self.out.blocks.push(Block { key, kind, source: start..end, anchor, editing });
        editing
    }

    fn fence(&mut self, ls: usize, le: usize, next: usize) -> Option<usize> {
        let b = self.b;
        let fo = fence_open(b, ls, le)?;
        self.close_quote();
        let close = fence_close(b, next, fo.ch, fo.n);
        let lang = &self.src[fo.lang.0..fo.lang.1];
        let block_kind = if lang.eq_ignore_ascii_case("mermaid") {
            Some(BlockKind::Mermaid)
        } else if lang.eq_ignore_ascii_case("math") || lang.eq_ignore_ascii_case("latex") {
            Some(BlockKind::Math)
        } else {
            None
        };
        let dim = self.dim();
        if let (Some(kind), Some((cs, clead, ce))) = (block_kind, close) {
            if self.block(kind, ls, ce) {
                self.push(fo.lead, le, dim);
                self.code_lang(next, cs, lang);
                self.push(clead, ce, dim);
                self.out.fills.push(self.code_fill(ls, ce));
            }
            return Some(next_line_start(b, ce));
        }

        let block_end = close.map_or(b.len(), |c| c.2);
        let body_end = close.map_or(b.len(), |c| c.0);
        if self.touches(ls, block_end) {
            self.push(fo.lead, le, dim);
            self.code_lang(next, body_end, lang);
            if let Some((_, clead, ce)) = close {
                self.push(clead, ce, dim);
            }
        } else {
            let (lang_s, lang_e) = fo.lang;
            if lang_s < lang_e {
                self.hide(ls, lang_s);
                self.hide(lang_e, le);
                let label = Style { size: Some(LANG_LABEL_SIZE), color: Some(self.f.overlay1), ..Style::default() };
                self.push(lang_s, lang_e, label);
            } else {
                self.hide(ls, next);
            }
            self.code_lang(next, body_end, lang);
            if let Some((cs, _, ce)) = close {
                self.hide(newline_before(b, cs), ce);
            }
        }
        self.out.fills.push(self.code_fill(ls, block_end));
        let code = next.min(body_end)..trim_newline(b, next.min(body_end), body_end);
        match Lang::from_tag(lang).filter(|_| crate::app::DESKTOP) {
            Some(lang) if !self.src[code.clone()].trim().is_empty() => {
                // The run bar takes the room the gap would have reserved below the block.
                if ls > 0 {
                    self.out.gaps.push(ls - 1);
                }
                let key = format!("run-{}", self.out.runnables.len());
                self.out.runnables.push(Runnable { key, lang, code, source: ls..block_end, anchor: block_end });
            }
            _ => self.gap_around(ls, block_end),
        }
        Some(close.map_or(b.len(), |c| next_line_start(b, c.2)))
    }

    /// `$$ … $$` on one line, or `$$` … a line ending in `$$`.
    fn math(&mut self, ls: usize, lead: usize, le: usize) -> Option<usize> {
        let b = self.b;
        let t = trim_end(b, lead, le);
        let line = &b[lead..t];
        if !line.starts_with(b"$$") {
            return None;
        }
        let (close_lo, end) = if line.len() >= 4 && line.ends_with(b"$$") {
            (t - 2, le)
        } else if line.len() == 2 || !line.ends_with(b"$$") {
            let mut pos = next_line_start(b, le);
            let mut found = None;
            for _ in 0..MATH_SCAN_LINES {
                if pos >= b.len() {
                    break;
                }
                let e = line_end(b, pos);
                let te = trim_end(b, pos, e);
                if b[pos..te].ends_with(b"$$") {
                    found = Some((te - 2, e));
                    break;
                }
                pos = next_line_start(b, e);
            }
            found?
        } else {
            return None;
        };
        self.close_quote();
        if self.block(BlockKind::Math, ls, end) {
            let dim = self.dim();
            self.push(lead, lead + 2, dim);
            self.push(lead + 2, close_lo, Style::mono());
            self.push(close_lo, close_lo + 2, dim);
            self.out.fills.push(self.code_fill(ls, end));
        }
        Some(next_line_start(b, end))
    }

    fn table(&mut self, ls: usize, le: usize, next: usize) -> Option<usize> {
        let b = self.b;
        if next >= b.len() || b[ls] == b'>' || !b[ls..le].contains(&b'|') {
            return None;
        }
        let sep_e = line_end(b, next);
        let sep_s = skip_ws(b, next, sep_e);
        if sep_s >= sep_e || !is_table_sep(b, sep_s, trim_end(b, sep_s, sep_e)) {
            return None;
        }
        let mut end = sep_e;
        let mut pos = next_line_start(b, sep_e);
        while pos < b.len() {
            let e = line_end(b, pos);
            if skip_ws(b, pos, e) >= e || !b[pos..e].contains(&b'|') {
                break;
            }
            end = e;
            pos = next_line_start(b, e);
        }
        self.close_quote();
        if self.block(BlockKind::Table, ls, end) {
            self.table_source(ls, end, next);
        }
        Some(next_line_start(b, end))
    }

    fn table_source(&mut self, start: usize, end: usize, sep: usize) {
        let b = self.b;
        let mut pos = start;
        while pos <= end && pos < b.len() {
            let le = line_end(b, pos);
            self.marks.clear();
            if pos == sep {
                let dim = self.dim();
                self.push(pos, le, dim);
            } else {
                let mut base = Style::mono();
                if pos == start {
                    base.weight = Some(STRONG_WEIGHT);
                }
                let lead = skip_ws(b, pos, le);
                self.inline(lead, le, true);
                self.flatten(pos, le, base);
            }
            pos = next_line_start(b, le);
        }
    }

    fn code_lang(&mut self, start: usize, mut end: usize, lang: &str) {
        let b = self.b;
        if end > start && b[end - 1] == b'\n' {
            end -= 1;
        }
        if end > start && b[end - 1] == b'\r' {
            end -= 1;
        }
        if start >= end {
            return;
        }
        let mono = Style::mono();
        if lang.is_empty() || lang.eq_ignore_ascii_case("mermaid") {
            self.push(start, end, mono);
            return;
        }
        let theme = self.syntax;
        let src = self.src;
        let highlights = Highlighter::builtin().highlight(Some(lang), &src[start..end]);
        let mut cur = start;
        for (r, paint) in highlights.iter() {
            let a = (start + r.start).max(cur);
            let z = (start + r.end).min(end);
            if a >= z || !src.is_char_boundary(a) || !src.is_char_boundary(z) {
                continue;
            }
            self.push(cur, a, mono);
            let mut s = mono.color(theme.paint(*paint));
            if let Paint::Kind(k) = paint {
                s.weight = theme.weight(*k);
            }
            self.push(a, z, s);
            cur = z;
        }
        self.push(cur, end, mono);
    }

    // ---- lines -------------------------------------------------------------------------------

    /// Styles one ordinary line; returns where the next unprocessed line starts.
    fn line(&mut self, ls: usize, le: usize, next: usize) -> usize {
        let b = self.b;
        let f = self.f;
        self.marks.clear();
        let p = parse_prefix(b, ls, le);
        let mut base = Style::default();
        let mut inline_start = p.lead;
        let mut inline_end = le;

        let after_quote = p.quote.is_none() && self.quote.is_some();
        match p.quote {
            Some(q) => {
                if p.lead >= le {
                    // A fully hidden line has no extent, so the quote's fill would stop above it.
                    self.replace(ls, le, "\u{200B}".to_string());
                } else {
                    self.hide(ls, q);
                }
                match &mut self.quote {
                    Some((_, e, _)) => *e = le,
                    None => {
                        let tag = if p.lead < le { callout_tag(b, p.lead, le) } else { None };
                        let tint = tag.map(|(_, idx)| self.callout_color(idx));
                        self.quote = Some((ls, le, tint));
                        if let (Some((close, idx)), Some(c)) = (tag, tint) {
                            let (_, icon, label) = CALLOUTS[idx];
                            let mut after = close;
                            if after < le && (b[after] == b'+' || b[after] == b'-') {
                                self.hide(after, after + 1);
                                after += 1;
                            }
                            let titled = skip_ws(b, after, le) < le;
                            let text = if titled { icon.to_string() } else { format!("{icon} {label}") };
                            self.replace(p.lead, close, text);
                            base = Style { weight: Some(CALLOUT_WEIGHT), color: Some(c), ..Style::default() };
                            if titled {
                                self.inline(after, le, false);
                            }
                            self.flatten(ls, le, base);
                            return next;
                        }
                    }
                }
                if self.quote.is_some_and(|q| q.2.is_none()) {
                    base.color = Some(f.subtext0);
                }
            }
            None => self.close_quote(),
        }

        if p.lead >= le {
            if after_quote && ls == le && next > le && !self.touches(ls, le) {
                // Markdown needs this blank line to end the quote, but the block's own gap already
                // separates it, so drawn at full height it reads as a double gap.
                self.hide(le, next);
                return next;
            }
            if TIGHTEN_BLANK_LINES && p.quote.is_none() && ls == le && next > le && !self.touches(ls, next) {
                self.push(le, next, Style { size: Some(BLANK_LINE_SIZE), ..Style::default() });
            }
            return next;
        }

        let lead = p.lead;
        match p.marker {
            Marker::Rule => {
                self.mark(lead, le, DIM);
                inline_end = inline_start;
                self.lists.clear();
            }
            Marker::Heading { level, text, spaced } => {
                self.lists.clear();
                base = Style {
                    weight: Some(HEADING_WEIGHT),
                    size: Some(heading_size(level)),
                    color: Some(if level <= 2 { f.text } else { f.subtext1 }),
                    ..Style::default()
                };
                self.mark(lead, lead + level, DIM);
                if spaced {
                    self.hide(ls, text);
                }
                inline_start = text;
                let t = trim_end(b, text, le);
                let mut h = t;
                while h > text && b[h - 1] == b'#' {
                    h -= 1;
                }
                if spaced && h < t && (h == text || b[h - 1] == b' ' || b[h - 1] == b'\t') {
                    let w = trim_end(b, text, h);
                    if self.touches(ls, le) {
                        self.mark(h, t, DIM);
                    } else {
                        self.hide(w, t);
                    }
                    inline_end = w;
                }
            }
            Marker::Bullet { end, text } => {
                let level = self.list_level(p.indent);
                let glyph = BULLETS[level % BULLETS.len()];
                let rend = bullet_replace_end(b, end);
                let with = if rend > end { format!("{glyph} ") } else { glyph.to_string() };
                self.replace(lead, rend, with);
                self.mark(lead, rend, BULLET);
                inline_start = text;
            }
            Marker::Ordered { end, text } => {
                self.list_level(p.indent);
                self.mark(lead, end, ORDERED);
                inline_start = text;
            }
            Marker::Task { bullet, end, open, checked } => {
                self.list_level(p.indent);
                if bullet {
                    self.hide(lead, open);
                } else {
                    self.mark(lead, end, ORDERED);
                }
                self.replace(open, open + 3, (if checked { BOX_DONE } else { BOX_OPEN }).to_string());
                self.mark(open, open + 3, if checked { TASK_DONE } else { TASK_OPEN });
                self.out.tasks.push(Task { marker: open..open + 3, checked });
                if checked {
                    base.color = Some(f.overlay1);
                }
                inline_start = open + 3;
            }
            Marker::None => {
                if p.quote.is_none() {
                    if p.indent == 0 {
                        self.lists.clear();
                    }
                    if p.indent <= 3
                        && next < b.len()
                        && let ul_e = line_end(b, next)
                        && let Some(level) = setext_level(b, next, ul_e)
                    {
                        return self.setext(ls, le, next, ul_e, level);
                    }
                }
            }
        }

        if inline_start < inline_end {
            self.inline(inline_start, inline_end, false);
        }
        self.flatten(ls, le, base);
        next
    }

    fn setext(&mut self, ls: usize, le: usize, ul: usize, ul_e: usize, level: usize) -> usize {
        let b = self.b;
        self.lists.clear();
        let base = Style {
            weight: Some(HEADING_WEIGHT),
            size: Some(heading_size(level)),
            color: Some(self.f.text),
            ..Style::default()
        };
        let lead = skip_ws(b, ls, le);
        self.inline(lead, le, false);
        self.flatten(ls, le, base);
        if self.touches(ls, ul_e) {
            let dim = self.dim();
            self.push(ul, ul_e, dim);
        } else {
            self.hide(le, ul_e);
        }
        next_line_start(b, ul_e)
    }

    // ---- inline ------------------------------------------------------------------------------

    fn inline(&mut self, s: usize, e: usize, table: bool) {
        let b = self.b;
        self.delims.clear();
        let mut i = s;
        let mut link: Option<(usize, usize)> = None;
        let mut no_ticks: u32 = 0;
        while i < e {
            if let Some((cb, after)) = link
                && i >= cb
            {
                i = after;
                link = None;
                continue;
            }
            let limit = link.map_or(e, |l| l.0);
            let c = b[i];
            match c {
                b'\\' => {
                    if i + 1 < limit && is_punct(b[i + 1]) {
                        self.markers(i, i + 2, &[(i, i + 1)]);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                b'`' => {
                    let n = run(b, i, limit, b'`');
                    let memo = link.is_none() && n < 32;
                    if memo && no_ticks & (1 << n) != 0 {
                        i += n;
                        continue;
                    }
                    match find_ticks(b, i + n, limit, n) {
                        Some(close) => {
                            self.markers(i, close + n, &[(i, i + n), (close, close + n)]);
                            self.mark(i + n, close, CODE);
                            i = close + n;
                        }
                        None => {
                            if memo {
                                no_ticks |= 1 << n;
                            }
                            i += n;
                        }
                    }
                }
                b'!' if link.is_none() && i + 1 < limit && b[i + 1] == b'[' => {
                    if let Some(l) = self.try_link(i, i + 1, limit, true) {
                        link = Some(l);
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                b'[' if link.is_none() => {
                    link = self.try_link(i, i, limit, false);
                    i += 1;
                }
                b'<' => i = self.try_angle(i, limit).unwrap_or(i + 1),
                b'h' if i == s || !b[i - 1].is_ascii_alphanumeric() => match bare_url(b, i, limit) {
                    Some(end) => {
                        self.mark(i, end, AUTOLINK);
                        self.out.links.push((i..end, self.src[i..end].to_string()));
                        i = end;
                    }
                    None => i += 1,
                },
                b'*' | b'_' | b'~' | b'=' => {
                    let n = run(b, i, limit, c);
                    let prev = if i == s { b' ' } else { b[i - 1] };
                    let next = if i + n >= e { b' ' } else { b[i + n] };
                    let left = !is_ws(next) && (!is_punct(next) || is_ws(prev) || is_punct(prev));
                    let right = !is_ws(prev) && (!is_punct(prev) || is_ws(next) || is_punct(next));
                    let (open, close) = if c == b'_' {
                        (left && (!right || is_punct(prev)), right && (!left || is_punct(next)))
                    } else {
                        (left, right)
                    };
                    if open || close {
                        self.delims.push(Delim { ch: c, lo: i, hi: i + n, open, close });
                    }
                    i += n;
                }
                b'|' if table => {
                    self.mark(i, i + 1, DIM);
                    i += 1;
                }
                _ => i += 1,
            }
        }
        self.emphasis();
    }

    /// A `[text](url)` / `![alt](src)` starting at `open` (bracket at `br`); returns the closing
    /// bracket and the byte after `)`.
    fn try_link(&mut self, open: usize, br: usize, limit: usize, image: bool) -> Option<(usize, usize)> {
        let b = self.b;
        let ts = br + 1;
        let cap = limit.min(ts + LINK_TEXT_CAP);
        let mut j = ts;
        let mut depth = 1;
        while j < cap {
            match b[j] {
                b'\\' => {
                    j += 2;
                    continue;
                }
                b'`' => {
                    let n = run(b, j, cap, b'`');
                    j = find_ticks(b, j + n, cap, n).map_or(j + n, |c| c + n);
                    continue;
                }
                b'[' => depth += 1,
                b']' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            j += 1;
        }
        if j >= cap || j + 1 >= limit || b[j + 1] != b'(' {
            return None;
        }
        let us = j + 2;
        let ucap = limit.min(us + URL_CAP);
        let mut k = us;
        let mut depth = 1;
        while k < ucap {
            match b[k] {
                b'\\' => {
                    k += 2;
                    continue;
                }
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            k += 1;
        }
        if k >= ucap {
            return None;
        }
        // Empty link text stays revealed: hiding everything would make the link invisible.
        if ts < j && !self.touches(open, k + 1) {
            self.hide(open, ts);
            self.hide(j, k + 1);
        } else {
            self.mark(open, ts, DIM);
            self.mark(j, us, DIM);
            self.mark(us, k, URL);
            self.mark(k, k + 1, DIM);
        }
        self.mark(ts, j, if image { IMAGE } else { LINK });
        if !image {
            self.out.links.push((ts..j, link_url(&self.src[us..k])));
        }
        Some((j, k + 1))
    }

    /// Autolink `<scheme:...>` / `<a@b.c>` or an inline HTML tag at `i`; returns the byte after.
    fn try_angle(&mut self, i: usize, limit: usize) -> Option<usize> {
        let b = self.b;
        let j0 = i + 1;
        if j0 >= limit {
            return None;
        }
        let c = b[j0];
        let cap = limit.min(i + ANGLE_CAP);
        if c.is_ascii_alphabetic() {
            let mut j = j0;
            while j < cap && b[j] != b'>' && b[j] != b'<' && !is_ws(b[j]) {
                j += 1;
            }
            if j < cap && b[j] == b'>' {
                let scheme = is_scheme_uri(&b[j0..j]);
                if scheme || is_email(&b[j0..j]) {
                    self.markers(i, j + 1, &[(i, j0), (j, j + 1)]);
                    self.mark(j0, j, AUTOLINK);
                    let text = &self.src[j0..j];
                    let url = if scheme { text.to_string() } else { format!("mailto:{text}") };
                    self.out.links.push((j0..j, url));
                    return Some(j + 1);
                }
            }
        }
        let tag = c.is_ascii_alphabetic()
            || c == b'!'
            || (c == b'/' && j0 + 1 < limit && b[j0 + 1].is_ascii_alphabetic());
        if tag {
            let mut j = j0;
            while j < cap && b[j] != b'>' && b[j] != b'<' {
                j += 1;
            }
            if j < cap && b[j] == b'>' {
                self.mark(i, j + 1, HTML);
                return Some(j + 1);
            }
        }
        None
    }

    fn emphasis(&mut self) {
        let mut bottom = [0usize; 4];
        let slot = |c: u8| match c {
            b'*' => 0,
            b'_' => 1,
            b'~' => 2,
            _ => 3,
        };
        for ci in 0..self.delims.len() {
            if !self.delims[ci].close {
                continue;
            }
            let ch = self.delims[ci].ch;
            let si = slot(ch);
            loop {
                let crem = self.delims[ci].hi - self.delims[ci].lo;
                if crem == 0 {
                    break;
                }
                let mut found = None;
                let mut oi = ci;
                while oi > bottom[si] {
                    oi -= 1;
                    let o = &self.delims[oi];
                    if o.ch == ch && o.open && o.hi > o.lo {
                        found = Some(oi);
                        break;
                    }
                }
                let Some(oi) = found else {
                    bottom[si] = ci;
                    break;
                };
                let orem = self.delims[oi].hi - self.delims[oi].lo;
                let (n, kind) = match ch {
                    b'~' | b'=' if orem < 2 || crem < 2 => break,
                    b'~' => (2, STRIKE),
                    b'=' => (2, HILITE),
                    _ if orem >= 2 && crem >= 2 => (2, STRONG),
                    _ => (1, EM),
                };
                let ohi = self.delims[oi].hi;
                let clo = self.delims[ci].lo;
                self.markers(ohi - n, clo + n, &[(ohi - n, ohi), (clo, clo + n)]);
                self.mark(ohi, clo, kind);
                self.delims[oi].hi -= n;
                self.delims[ci].lo += n;
                for d in &mut self.delims[oi + 1..ci] {
                    d.open = false;
                    d.close = false;
                }
            }
        }
    }

    /// Emits disjoint spans over `ls..le`: `base` layered with this line's marks.
    fn flatten(&mut self, ls: usize, le: usize, base: Style) {
        if self.marks.is_empty() {
            self.push(ls, le, base);
            return;
        }
        self.events.clear();
        for &(s, e, k) in &self.marks {
            self.events.push((s, true, k));
            self.events.push((e, false, k));
        }
        self.events.sort_unstable_by_key(|e| e.0);
        let mut counts = [0u16; KINDS];
        let mut pos = ls;
        let mut i = 0;
        while pos < le {
            while i < self.events.len() && self.events[i].0 <= pos {
                let (_, on, k) = self.events[i];
                let c = &mut counts[k as usize];
                *c = if on { c.saturating_add(1) } else { c.saturating_sub(1) };
                i += 1;
            }
            let next = if i < self.events.len() { self.events[i].0.min(le) } else { le };
            let style = self.style(base, &counts);
            self.push(pos, next, style);
            pos = next;
        }
    }

    fn style(&self, base: Style, n: &[u16; KINDS]) -> Style {
        let f = self.f;
        let on = |k: u8| n[k as usize] > 0;
        let mut s = base;
        if on(STRONG) {
            s.weight = Some(s.weight.map_or(STRONG_WEIGHT, |w| w.max(STRONG_WEIGHT)));
        }
        if on(EM) {
            s.italic = true;
        }
        if on(HILITE) {
            s.bg = Some(f.yellow.alpha(0.3));
            s.bg_pad = 1.0;
        }
        if on(STRIKE) {
            s.color = Some(f.overlay1);
        }
        if on(IMAGE) {
            s.color = Some(f.teal);
            s.italic = true;
        }
        if on(LINK) || on(AUTOLINK) {
            s.color = Some(f.blue);
            s.underline = Some(f.blue);
        }
        if on(URL) {
            s.color = Some(f.overlay1);
            s.underline = None;
        }
        if on(HTML) {
            s.color = Some(f.overlay1);
        }
        if on(BULLET) {
            s.color = Some(f.peach);
        }
        if on(ORDERED) || on(TASK_OPEN) {
            s.color = Some(f.overlay1);
        }
        if on(TASK_DONE) {
            s.color = Some(f.mauve);
        }
        if on(CODE) {
            s.mono = true;
            s.color = Some(f.flamingo);
            s.bg = Some(f.surface0);
            s.bg_pad = 2.0;
            s.underline = None;
        }
        if on(DIM) {
            s.color = Some(f.overlay0);
            s.bg = None;
            s.bg_pad = 0.0;
            s.underline = None;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fl() -> &'static Flavor {
        crate::theme::mocha()
    }

    fn proj(src: &str, caret: usize) -> Live {
        let l = project(src, (caret, caret), fl());
        check_invariants(src, &l);
        l
    }

    fn check_invariants(src: &str, l: &Live) {
        let cb = |i: usize| i <= src.len() && src.is_char_boundary(i);
        let mut prev = 0u32;
        for s in &l.spans {
            assert!(s.start < s.end, "empty span {s:?}");
            assert!(s.start >= prev, "unsorted/overlapping span {s:?} after {prev}");
            assert!(cb(s.start as usize) && cb(s.end as usize), "span off boundary {s:?}");
            prev = s.end;
        }
        let mut prev_end = None;
        for r in &l.conceal {
            assert!(r.start < r.end, "empty conceal {r:?}");
            if let Some(p) = prev_end {
                assert!(r.start > p, "conceal not merged/sorted {r:?} after {p}");
            }
            assert!(cb(r.start) && cb(r.end), "conceal off boundary {r:?}");
            prev_end = Some(r.end);
        }
        let mut prev = 0;
        for (r, s) in &l.replace {
            assert!(r.start < r.end && !s.is_empty());
            assert!(r.start >= prev, "replace overlap {r:?}");
            assert!(cb(r.start) && cb(r.end));
            assert!(
                l.conceal.iter().all(|c| c.end <= r.start || c.start >= r.end),
                "replace {r:?} overlaps conceal"
            );
            prev = r.end;
        }
        for x in &l.fills {
            assert!(x.start <= x.end && cb(x.start as usize) && cb(x.end as usize));
        }
        let mut prev = 0;
        for t in &l.tasks {
            assert!(t.marker.start >= prev && cb(t.marker.start) && cb(t.marker.end));
            prev = t.marker.end;
        }
        let mut prev = 0;
        for b in &l.blocks {
            assert!(b.source.start >= prev && b.source.start <= b.source.end);
            assert!(cb(b.source.start) && cb(b.source.end) && cb(b.anchor));
            prev = b.source.end;
        }
        let mut prev = 0;
        for (r, _) in &l.links {
            assert!(r.start >= prev && r.start <= r.end && cb(r.start) && cb(r.end));
            prev = r.end;
        }
    }

    /// The text as displayed: concealed bytes dropped, replacements substituted.
    fn view(src: &str, l: &Live) -> String {
        let mut out = String::new();
        let (mut ci, mut ri) = (0, 0);
        let mut i = 0;
        while i < src.len() {
            if ci < l.conceal.len() && l.conceal[ci].start == i {
                i = l.conceal[ci].end;
                ci += 1;
                continue;
            }
            if ri < l.replace.len() && l.replace[ri].0.start == i {
                out.push_str(&l.replace[ri].1);
                i = l.replace[ri].0.end;
                ri += 1;
                continue;
            }
            let ch = src[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
        out
    }

    fn span_at(l: &Live, at: usize) -> Option<&Span> {
        l.spans.iter().find(|s| (s.start as usize) <= at && at < s.end as usize)
    }

    #[test]
    fn heading_prefix_always_hidden() {
        let src = "## Title\nbody";
        let l = proj(src, 5);
        assert_eq!(view(src, &l), "Title\nbody");
        let s = span_at(&l, 3).unwrap();
        assert_eq!(s.size, Some(heading_size(2)));
        assert_eq!(s.weight, Some(HEADING_WEIGHT));
        assert_eq!(s.color, Some(fl().text));
        assert_eq!(span_at(&proj("### T", 0), 4).unwrap().color, Some(fl().subtext1));

        let empty = "## ";
        assert_eq!(view(empty, &proj(empty, 3)), "");
        for src in ["#tag", "##", "####### seven"] {
            assert_eq!(view(src, &proj(src, 0)), src);
        }
        let closed = "# Title ##\nx";
        assert_eq!(view(closed, &proj(closed, closed.len())), "Title\nx");
        assert_eq!(view(closed, &proj(closed, 4)), "Title ##\nx");
    }

    #[test]
    fn bold_markers_hidden_unless_caret_touches() {
        let src = "a **b** c";
        let l = proj(src, 0);
        assert_eq!(view(src, &l), "a b c");
        assert_eq!(span_at(&l, 4).unwrap().weight, Some(STRONG_WEIGHT));
        for caret in [2, 4, 7] {
            let l = proj(src, caret);
            assert_eq!(view(src, &l), src, "caret {caret}");
            assert_eq!(span_at(&l, 2).unwrap().color, Some(fl().overlay0));
        }
        let l = project(src, (0, 5), fl());
        assert_eq!(view(src, &l), src, "selection end inside reveals");

        let mixed = "*i* ~~s~~ `c` ==h== __u__ \\*";
        assert_eq!(view(mixed, &proj(mixed, mixed.len() + 5)), "i s c h u \\*");
        let far = format!("{mixed} end");
        assert_eq!(view(&far, &proj(&far, far.len())), "i s c h u * end");
        let l = proj(&far, far.len());
        assert!(span_at(&l, far.find('c').unwrap()).unwrap().mono);
        assert!(span_at(&l, 1).unwrap().italic);
    }

    #[test]
    fn links_hidden_and_recorded() {
        let src = "see [docs](https://x.io \"t\") or <https://y.io> or https://z.io/a. ![alt](i.png)";
        let l = proj(src, 0);
        assert_eq!(view(src, &l), "see docs or https://y.io or https://z.io/a. alt");
        let docs = src.find("docs").unwrap();
        assert_eq!(l.links[0], (docs..docs + 4, "https://x.io".to_string()));
        assert_eq!(l.links[1].1, "https://y.io");
        assert_eq!(l.links[2].1, "https://z.io/a");
        assert_eq!(l.links.len(), 3);
        assert_eq!(span_at(&l, docs).unwrap().underline, Some(fl().blue));
        assert_eq!(span_at(&l, src.find("alt").unwrap()).unwrap().color, Some(fl().teal));
        let l = proj(src, docs + 1);
        assert!(view(src, &l).starts_with("see [docs](https://x.io \"t\") or"));
        assert_eq!(span_at(&l, src.find("x.io").unwrap()).unwrap().color, Some(fl().overlay1));
    }

    #[test]
    fn tasks_replaced_and_recorded() {
        let src = "- [ ] todo\n- [x] done\n1. [X] num";
        let l = proj(src, src.len());
        assert_eq!(view(src, &l), "☐ todo\n☑ done\n1. ☑ num");
        assert_eq!(l.tasks.len(), 3);
        assert_eq!(l.tasks[0], Task { marker: 2..5, checked: false });
        assert_eq!(l.tasks[1], Task { marker: 13..16, checked: true });
        assert!(l.tasks[2].checked);
        assert_eq!(span_at(&l, 13).unwrap().color, Some(fl().mauve));
        assert_eq!(span_at(&l, 2).unwrap().color, Some(fl().overlay1));
        assert_eq!(span_at(&l, src.find("done").unwrap()).unwrap().color, Some(fl().overlay1));
    }

    #[test]
    fn bullets_replaced_by_level() {
        let src = "- a\n  - b\n    - c\n      - d\n* e\n+\tf\n-\n1. g";
        let l = proj(src, 0);
        assert_eq!(view(src, &l), "• a\n  ◦ b\n    ▪ c\n      • d\n• e\n•\tf\n-\n1. g");
        assert_eq!(span_at(&l, 0).unwrap().color, Some(fl().peach));
        assert_eq!(span_at(&l, src.find("1.").unwrap()).unwrap().color, Some(fl().overlay1));
    }

    #[test]
    fn quotes_hidden_with_bar() {
        let src = "> quoted\n> > more\n\nafter";
        let l = proj(src, 0);
        assert_eq!(view(src, &l), "quoted\nmore\nafter");
        assert_eq!(l.fills.len(), 1);
        assert_eq!(l.fills[0].start, 0);
        assert_eq!(l.fills[0].end as usize, src.find("\n\n").unwrap());
        assert_eq!(l.fills[0].left_bar, Some((QUOTE_BAR, fl().overlay0)));
        assert_eq!(span_at(&l, 2).unwrap().color, Some(fl().subtext0));
        let list = "> - [ ] t\n> # H";
        assert_eq!(view(list, &proj(list, 0)), "☐ t\nH");
    }

    #[test]
    fn filled_blocks_reserve_a_gap_above_and_below() {
        let src = "> [!NOTE]\n> body\n\n> plain quote\n```\ncode\n```\nafter";
        let l = proj(src, src.len());
        let note_end = src.find("body").unwrap() + 4;
        let above_fence = src.find("```").unwrap() - 1;
        let fence_end = src.rfind("```").unwrap() + 3;
        assert_eq!(l.gaps, vec![note_end, above_fence, fence_end]);
    }

    #[test]
    fn adjacent_filled_blocks_share_one_gap() {
        let src = "```\na\n```\n```\nb\n```";
        let l = proj(src, src.len());
        let first_end = src.find("```\n```").unwrap() + 3;
        assert_eq!(l.gaps, vec![first_end, src.len()]);
    }

    #[test]
    fn code_blocks_are_runnable_and_their_bar_replaces_the_gap_below() {
        let src = "```js\nconsole.log(1)\n```\n\n```TypeScript\nlet x: number\n```\n```json\n{}\n```\n```ts\n  \n```";
        for caret in [0, src.len()] {
            let l = proj(src, caret);
            let keys: Vec<_> = l.runnables.iter().map(|r| (r.key.as_str(), r.lang)).collect();
            assert_eq!(keys, vec![("run-0", Lang::Js), ("run-1", Lang::Ts)], "empty blocks and data don't run");
            assert_eq!(&src[l.runnables[0].code.clone()], "console.log(1)");
            assert_eq!(&src[l.runnables[1].code.clone()], "let x: number");
            let first_end = src.find("```\n\n").unwrap() + 3;
            assert_eq!(l.runnables[0].anchor, first_end);
            assert_eq!(l.runnables[0].source, 0..first_end);
            assert!(!l.gaps.contains(&first_end), "no gap under a runnable block: {:?}", l.gaps);
        }
        let open = "```ts\nconsole.log(1)\n";
        let l = proj(open, open.len());
        assert_eq!(&open[l.runnables[0].code.clone()], "console.log(1)");
        assert_eq!(l.runnables[0].anchor, open.len());
    }

    #[test]
    fn callouts_replaced_and_tinted() {
        let src = "> [!NOTE]\n> body\n\n> [!warning]- Careful now\n> x";
        let l = proj(src, 0);
        assert_eq!(view(src, &l), "ⓘ Note\nbody\n⚠ Careful now\nx");
        assert_eq!(l.fills.len(), 2);
        assert_eq!(l.fills[0].left_bar, None);
        assert!(l.fills[0].bg.is_some());
        assert_eq!(l.fills[1].left_bar, None);
        let s = span_at(&l, 2).unwrap();
        assert_eq!(s.color, Some(fl().blue));
        assert_eq!(s.weight, Some(CALLOUT_WEIGHT));
        let plain = "> [!BOGUS]\n> x";
        assert_eq!(view(plain, &proj(plain, 0)), "[!BOGUS]\nx");
    }

    #[test]
    fn callouts_found_outside_code() {
        let f = fl();
        let src = "# T\n\n> [!TIP]\n> one\n>\n> > nested\nafter\n\n```\n> [!NOTE]\n```\n> [!warning]- Mind the gap\n> x";
        let c = callouts(src, f);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].icon, c[0].title.as_str(), c[0].color), ("✓", "Tip", f.green));
        assert_eq!(c[0].body, "one\n\n> nested\n");
        assert_eq!(&src[c[0].source.clone()], "> [!TIP]\n> one\n>\n> > nested");
        assert_eq!(c[1].title, "Mind the gap");
        assert_eq!(c[1].body, "x\n");
        assert!(callouts("> [!BOGUS]\n> x\n> > [!NOTE]", f).is_empty());
    }

    #[test]
    fn callout_body_offsets_map_into_the_note() {
        let src = "> [!TIP]\n> - [ ] a\n>   - [ ] b\n";
        let c = &callouts(src, fl())[0];
        for task in ["[ ] a", "[ ] b"] {
            let at = c.body.find(task).unwrap();
            assert_eq!(&src[c.note_offset(at)..][..task.len()], task);
        }
    }

    #[test]
    fn code_fences_hidden_outside_revealed_inside() {
        let src = "a\n```rust\nlet x = 1;\n```\nb";
        let l = proj(src, 0);
        assert_eq!(view(src, &l), "a\nrust\nlet x = 1;\nb");
        let label = span_at(&l, src.find("rust").unwrap()).unwrap();
        assert_eq!(label.size, Some(LANG_LABEL_SIZE));
        assert!(span_at(&l, src.find("let").unwrap()).unwrap().mono);
        assert_eq!(l.fills.len(), 1);
        assert_eq!(l.fills[0].start, 2);
        assert_eq!(l.fills[0].end as usize, src.rfind("```").unwrap() + 3);
        assert!(l.fills[0].bg.is_some());
        for caret in [2, src.find("x =").unwrap(), src.rfind("```").unwrap() + 3] {
            let l = proj(src, caret);
            assert_eq!(view(src, &l), src, "caret {caret}");
            assert_eq!(span_at(&l, 2).unwrap().color, Some(fl().overlay0));
        }
        let bare = "a\n```\nx\n```\nb";
        assert_eq!(view(bare, &proj(bare, 0)), "a\nx\nb");
        let unclosed = "a\n```py\n# not a heading\n- nor a list";
        assert_eq!(view(unclosed, &proj(unclosed, 0)), "a\npy\n# not a heading\n- nor a list");
    }

    #[test]
    fn lone_images_become_blocks() {
        let src = "intro\n![cat](https://x.test/cat.png)\nafter";
        let start = 6;
        let end = src.find("\nafter").unwrap();
        let shown = proj(src, 0);
        assert_eq!(
            shown.blocks,
            vec![Block { key: "blk-image-0".into(), kind: BlockKind::Image, source: start..end, anchor: 5, editing: false }]
        );
        assert_eq!(view(src, &shown), "intro\nafter");
        let editing = proj(src, start + 3);
        assert!(editing.blocks[0].editing);
        assert!(view(src, &editing).contains("cat"));
        for inline in ["see ![cat](a.png) here", "![cat](a.png) and text", "![a](b) ![c](d)"] {
            assert!(proj(inline, 0).blocks.is_empty(), "{inline}");
        }
    }

    #[test]
    fn tables_become_blocks() {
        let src = "intro\n| a | b |\n|---|---|\n| 1 | 2 |\nafter";
        let start = 6;
        let end = src.find("\nafter").unwrap();
        let l = proj(src, 0);
        assert_eq!(
            l.blocks,
            vec![Block { key: "blk-table-0".into(), kind: BlockKind::Table, source: start..end, anchor: 5, editing: false }]
        );
        assert_eq!(view(src, &l), "intro\nafter");
        let l = proj(src, start + 2);
        assert!(l.blocks[0].editing);
        assert_eq!(l.blocks[0].anchor, end);
        assert_eq!(view(src, &l), src);
        let head = span_at(&l, start + 2).unwrap();
        assert!(head.mono && head.weight == Some(STRONG_WEIGHT));
        assert_eq!(span_at(&l, start).unwrap().color, Some(fl().overlay0));
        assert_eq!(span_at(&l, src.find("1 |").unwrap()).unwrap().weight, None);
    }

    #[test]
    fn mermaid_math_divider_blocks() {
        let src = "x\n```mermaid\ngraph TD\n```\n\n$$\na^2\n$$\n$$b$$\n\n***\ny";
        let l = proj(src, 0);
        let kinds: Vec<_> = l.blocks.iter().map(|b| (b.kind, b.key.as_str())).collect();
        assert_eq!(
            kinds,
            vec![
                (BlockKind::Mermaid, "blk-mermaid-0"),
                (BlockKind::Math, "blk-math-0"),
                (BlockKind::Math, "blk-math-1"),
                (BlockKind::Divider, "blk-divider-0"),
            ]
        );
        let m = &l.blocks[0];
        assert_eq!(m.source, 2..src.find("```\n\n").unwrap() + 3);
        assert_eq!(m.anchor, 1);
        assert!(!m.editing);
        assert_eq!(view(src, &l), "x\n\n\ny");
        let caret = src.find("graph").unwrap();
        let l = proj(src, caret);
        assert!(l.blocks[0].editing && !l.blocks[1].editing);
        assert_eq!(l.blocks[0].anchor, l.blocks[0].source.end);
        assert!(view(src, &l).starts_with("x\n```mermaid\ngraph TD\n```\n"));
        let one = src.find("$$b$$").unwrap();
        let l = proj(src, one + 5);
        assert!(l.blocks[2].editing);
        assert_eq!(l.blocks[2].source, one..one + 5);
        assert_eq!(span_at(&l, one).unwrap().color, Some(fl().overlay0));
        let caret = src.find("***").unwrap();
        let l = proj(src, caret);
        assert!(l.blocks[3].editing);
        assert!(view(src, &l).ends_with("\n***\ny"));
        let latex = "```latex\nx\n```";
        assert_eq!(proj(latex, 99).blocks[0].kind, BlockKind::Math);
    }

    #[test]
    fn block_at_document_start() {
        let src = "***\nb";
        let l = proj(src, src.len());
        assert_eq!(l.blocks[0].source, 0..3);
        assert_eq!(l.blocks[0].anchor, 0);
        assert_eq!(l.conceal, vec![0..3]);
        assert_eq!(view(src, &l), "\nb");
        let crlf = "a\r\n***\r\nb";
        let l = proj(crlf, crlf.len());
        assert_eq!(l.blocks[0].source, 3..6);
        assert_eq!(l.blocks[0].anchor, 1);
        assert_eq!(view(crlf, &l), "a\r\nb");
    }

    #[test]
    fn front_matter_and_setext() {
        let src = "---\ntitle: x\n---\nbody";
        let l = proj(src, src.len());
        assert!(l.blocks.is_empty() && l.conceal.is_empty());
        assert_eq!(span_at(&l, 0).unwrap().color, Some(fl().overlay0));
        let setext = "Title\n---\nnext";
        let l = proj(setext, setext.len());
        assert!(l.blocks.is_empty());
        assert_eq!(view(setext, &l), "Title\nnext");
        assert_eq!(span_at(&l, 0).unwrap().size, Some(heading_size(2)));
        assert_eq!(view(setext, &proj(setext, 0)), setext);
    }

    #[test]
    fn snap_caret_cases() {
        let src = "## Title\n- [ ] task\n- item\n> quote\n> - q\nplain\n```\n# code\n```\n1. [x] n";
        let at = |needle: &str| src.find(needle).unwrap();
        assert_eq!(snap_caret(src, 0), 3);
        assert_eq!(snap_caret(src, 1), 3);
        assert_eq!(snap_caret(src, 3), 3);
        assert_eq!(snap_caret(src, 5), 5);
        let task = at("- [ ]");
        assert_eq!(snap_caret(src, task), task + 6);
        assert_eq!(snap_caret(src, task + 3), task + 6);
        assert_eq!(snap_caret(src, task + 6), task + 6);
        let item = at("- item");
        assert_eq!(snap_caret(src, item), item + 2);
        assert_eq!(snap_caret(src, item + 1), item + 2);
        let quote = at("> quote");
        assert_eq!(snap_caret(src, quote), quote + 2);
        let qb = at("> - q");
        assert_eq!(snap_caret(src, qb), qb + 4);
        assert_eq!(snap_caret(src, qb + 2), qb + 4);
        assert_eq!(snap_caret(src, at("plain")), at("plain"));
        assert_eq!(snap_caret(src, at("# code")), at("# code"));
        let ord = at("1. [x]");
        assert_eq!(snap_caret(src, ord), ord);
        assert_eq!(snap_caret(src, ord + 3), ord + 7);
        assert_eq!(snap_caret("#tag", 0), 0);
        assert_eq!(snap_caret("## ", 0), 3);
        assert_eq!(snap_caret("---\n# yaml\n---\n# H", 4), 4);
        assert_eq!(snap_caret("---\n# yaml\n---\n# H", 15), 17);
        assert_eq!(snap_caret("x", 99), 1);
    }

    const MIXED: &str = "---\nk: v\n---\n# 見出し 🎉 **太字** #\n\
                         > [!TIP] 😀\n> 引用 *斜体* `コード`\n\
                         - [x] 完了 ~~消す~~ 🚀\n  - ü [リンク](https://例え.jp/パス) <https://x.y>\n\
                         1. https://ü.de/ä. <a@b.cc>\n\n\
                         | 表 | 🍣 |\n|---|---|\n| *a* | `b` |\n\
                         ```python\nprint(\"こんにちは 🐍\") # **no**\n```\n\
                         ```\nplain ü\n```\n\
                         ```mermaid\ngraph TD; A-->B\n```\n\
                         $$\n∑ ü\n$$\n\n***\n見出し\n===\n\
                         \\*esc\\* <b>html</b> ==mark== _ü_ **unclosed `tick ]( [x\n\
                         ```js\nunclosed 🎈";

    #[test]
    fn invariants_every_caret_small_doc() {
        let src = "# 見 **太** #\n> [!NOTE] ü\n- [ ] 🚀 `c`\n| a |\n|---|\n```\nü\n```\n***\n[l](u) é";
        for caret in 0..=src.len() {
            if src.is_char_boundary(caret) {
                proj(src, caret);
                let snapped = snap_caret(src, caret);
                assert!(src.is_char_boundary(snapped) && snapped >= caret);
            }
        }
        for caret in (0..=MIXED.len()).filter(|&c| MIXED.is_char_boundary(c)).step_by(7) {
            proj(MIXED, caret);
            project(MIXED, (0, caret), fl());
        }
    }

    #[test]
    fn invariants_every_prefix_of_mixed_doc() {
        let l = proj(MIXED, 0);
        assert_eq!(l.blocks.len(), 4);
        assert_eq!(l.tasks.len(), 1);
        assert!(l.links.len() >= 4);
        let long = format!("a https://{} b", "ü".repeat(1500));
        assert!(proj(&long, 0).links.len() == 1);
        for cut in 0..=MIXED.len() {
            if MIXED.is_char_boundary(cut) {
                let s = &MIXED[..cut];
                proj(s, cut);
                proj(s, 0);
            }
        }
    }

    #[test]
    fn performance_smoke_50kb() {
        let chunk = "# Heading **bold** and `code`\n\
                     Some paragraph text with *emphasis*, a [link](https://example.com) and ~~strike~~ ✨.\n\
                     - [ ] task item with _italic_\n  - nested bullet\n\
                     > quote line with https://example.org/path\n\
                     | a | b |\n|---|---|\n| 1 | 2 |\n\
                     ```rust\nfn main() { println!(\"hi\"); }\n```\n\n---\n\n";
        let mut src = String::new();
        while src.len() < 50_000 {
            src.push_str(chunk);
        }
        src.push_str(&"[`*_~=<$$ a\n".repeat(500));
        let t = std::time::Instant::now();
        let l = project(&src, (100, 100), fl());
        let el = t.elapsed();
        check_invariants(&src, &l);
        assert!(!l.spans.is_empty() && !l.blocks.is_empty());
        eprintln!("projected {} bytes: {} spans, {} conceal in {:?}", src.len(), l.spans.len(), l.conceal.len(), el);
        assert!(el.as_millis() < 500, "too slow: {el:?}");
    }
}
