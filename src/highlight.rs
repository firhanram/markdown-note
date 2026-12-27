//! Live Markdown styling for the source editor: spans and line fills over the raw text.
#![allow(dead_code)]

use rune::{Color, LineFill, Span};
use rune_kit::syntax::{Highlighter, Paint, SyntaxTheme};

use crate::theme::Flavor;

/// Body text size of the editor in points; headings scale from it.
pub const BODY_SIZE: f32 = 15.0;

const HEADING_WEIGHT: f32 = 700.0;
const STRONG_WEIGHT: f32 = 700.0;
const LINK_TEXT_CAP: usize = 1024;
const URL_CAP: usize = 2048;
const ANGLE_CAP: usize = 1024;

#[derive(Default, Debug, Clone)]
pub struct Decorations {
    pub spans: Vec<Span>,
    pub fills: Vec<LineFill>,
}

/// Decorate Markdown `src` for display in a `text_input`.
pub fn decorate(src: &str, f: &Flavor) -> Decorations {
    let syntax = crate::theme::syntax(f);
    decorate_with(src, f, Some(&syntax))
}

/// [`decorate`] with an explicit syntax theme for fenced code; `None` leaves code plain mono.
///
/// Spans come out sorted by start, disjoint, and on UTF-8 char boundaries.
pub fn decorate_with(src: &str, f: &Flavor, syntax: Option<&SyntaxTheme>) -> Decorations {
    let mut d = Decorator {
        src,
        b: src.as_bytes(),
        f,
        syntax,
        out: Decorations { spans: Vec::with_capacity(src.len() / 24 + 8), fills: Vec::new() },
        last: Style::default(),
        marks: Vec::new(),
        events: Vec::new(),
        delims: Vec::new(),
        fence: None,
        quote: None,
        prev_table: false,
    };
    d.run();
    d.out
}

/// Heading size in points for ATX level `level` (1..=6).
pub fn heading_size(level: usize) -> f32 {
    BODY_SIZE
        * match level {
            1 => 1.6,
            2 => 1.35,
            3 => 1.15,
            _ => 1.0,
        }
}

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
const BULLET: u8 = 10;
const TASK_OPEN: u8 = 11;
const TASK_DONE: u8 = 12;
const HTML: u8 = 13;
const KINDS: usize = 14;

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

struct Fence {
    ch: u8,
    len: usize,
    block_start: usize,
    code_start: usize,
    lang: (usize, usize),
}

struct Decorator<'a> {
    src: &'a str,
    b: &'a [u8],
    f: &'a Flavor,
    syntax: Option<&'a SyntaxTheme>,
    out: Decorations,
    last: Style,
    marks: Vec<(usize, usize, u8)>,
    events: Vec<(usize, bool, u8)>,
    delims: Vec<Delim>,
    fence: Option<Fence>,
    quote: Option<(usize, usize)>,
    prev_table: bool,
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

/// Start of the next run of exactly `n` backticks in `from..limit`.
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

impl Decorator<'_> {
    fn run(&mut self) {
        let len = self.b.len();
        let mut pos = self.front_matter();
        while pos < len {
            let nl = self.src[pos..].find('\n').map_or(len, |k| pos + k);
            let le = if nl > pos && self.b[nl - 1] == b'\r' { nl - 1 } else { nl };
            let next = if nl < len { nl + 1 } else { len };
            self.line(pos, le, next);
            pos = next;
        }
        if let Some(fence) = self.fence.take() {
            self.code(fence.code_start, len, Some(fence.lang));
            self.out.fills.push(self.code_fill(fence.block_start, len));
        }
        self.close_quote();
    }

    fn code_fill(&self, start: usize, end: usize) -> LineFill {
        LineFill::new(start, end).bg(self.f.surface0.alpha(0.45)).radius(6.0)
    }

    fn line_end(&self, start: usize) -> usize {
        let nl = self.src[start..].find('\n').map_or(self.b.len(), |k| start + k);
        if nl > start && self.b[nl - 1] == b'\r' { nl - 1 } else { nl }
    }

    /// YAML front matter between `---` lines at the very top; returns where body lines start.
    fn front_matter(&mut self) -> usize {
        let b = self.b;
        let first = self.line_end(0);
        if &b[..trim_end(b, 0, first)] != b"---" || first >= b.len() {
            return 0;
        }
        let body = self.next_line_start(first);
        let mut pos = body;
        while pos < b.len() {
            let le = self.line_end(pos);
            let t = &b[pos..trim_end(b, pos, le)];
            if t == b"---" || t == b"..." {
                let dim = Style::mono().color(self.f.overlay0);
                self.push(0, first, dim);
                self.code_lang(body, pos, "yaml");
                self.push(pos, le, dim);
                return self.next_line_start(le);
            }
            pos = self.next_line_start(le);
        }
        0
    }

    fn next_line_start(&self, le: usize) -> usize {
        let b = self.b;
        let mut i = le;
        if i < b.len() && b[i] == b'\r' {
            i += 1;
        }
        if i < b.len() && b[i] == b'\n' {
            i += 1;
        }
        i
    }

    fn push(&mut self, start: usize, end: usize, s: Style) {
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

    #[inline]
    fn mark(&mut self, start: usize, end: usize, kind: u8) {
        if start < end {
            self.marks.push((start, end, kind));
        }
    }

    fn close_quote(&mut self) {
        if let Some((s, e)) = self.quote.take() {
            self.out.fills.push(LineFill::new(s, e).left_bar(3.0, self.f.lavender));
        }
    }

    fn line(&mut self, ls: usize, le: usize, next: usize) {
        let b = self.b;
        if let Some(fence) = &self.fence {
            let lead = skip_ws(b, ls, le);
            let n = run(b, lead, le, fence.ch);
            if n >= fence.len && skip_ws(b, lead + n, le) == le {
                let fence = self.fence.take().expect("fence is open");
                self.code(fence.code_start, ls, Some(fence.lang));
                self.push(lead, le, Style::mono().color(self.f.overlay0));
                self.out.fills.push(self.code_fill(fence.block_start, le));
            }
            return;
        }

        self.marks.clear();
        let mut base = Style::default();
        let mut table = false;

        let mut c = skip_ws(b, ls, le);
        let mut quoted = false;
        while c < le && b[c] == b'>' {
            quoted = true;
            self.mark(c, c + 1, DIM);
            c = skip_ws(b, c + 1, le);
        }
        if quoted {
            base.color = Some(self.f.subtext0);
            match &mut self.quote {
                Some((_, e)) => *e = le,
                None => self.quote = Some((ls, le)),
            }
        } else {
            self.close_quote();
        }

        let lead = if quoted { c } else { skip_ws(b, ls, le) };
        let indent = lead - if quoted { c } else { ls };

        if lead >= le {
            self.prev_table = false;
            self.flatten(ls, le, base);
            return;
        }

        let ch = b[lead];
        if !quoted && (ch == b'`' || ch == b'~') {
            let n = run(b, lead, le, ch);
            if n >= 3 {
                let info_s = skip_ws(b, lead + n, le);
                let info_e = trim_end(b, info_s, le);
                if ch != b'`' || !b[info_s..info_e].contains(&b'`') {
                    let lang_e = b[info_s..info_e]
                        .iter()
                        .position(|&x| is_ws(x) || x == b'{' || x == b',')
                        .map_or(info_e, |k| info_s + k);
                    self.prev_table = false;
                    self.push(lead, le, Style::mono().color(self.f.overlay0));
                    self.fence = Some(Fence {
                        ch,
                        len: n,
                        block_start: ls,
                        code_start: next,
                        lang: (info_s, lang_e),
                    });
                    return;
                }
            }
        }

        let mut inline_start = lead;
        let mut inline_end = le;

        if ch == b'#' && indent <= 3 && let Some(level) = self.heading_level(lead, le) {
            base = Style {
                weight: Some(HEADING_WEIGHT),
                size: Some(heading_size(level)),
                color: Some(self.heading_color(level)),
                ..Style::default()
            };
            self.mark(lead, lead + level, DIM);
            inline_start = lead + level;
            let t = trim_end(b, inline_start, le);
            let mut h = t;
            while h > inline_start && b[h - 1] == b'#' {
                h -= 1;
            }
            if h < t && (h == inline_start || b[h - 1] == b' ' || b[h - 1] == b'\t') {
                self.mark(h, t, DIM);
                inline_end = h;
            }
        } else if indent <= 3 && is_hr(b, lead, le) {
            self.mark(lead, le, DIM);
            inline_end = inline_start;
        } else if ch == b'|' {
            table = true;
            base.mono = true;
            if is_table_sep(b, lead, le) {
                self.mark(lead, le, DIM);
                inline_end = inline_start;
            } else if !self.prev_table && next < b.len() {
                let ne = self.line_end(next);
                let ns = skip_ws(b, next, ne);
                if ns < ne && b[ns] == b'|' && is_table_sep(b, ns, ne) {
                    base.weight = Some(STRONG_WEIGHT);
                }
            }
        } else if let Some(after) = self.list_marker(lead, le) {
            self.mark(lead, after, BULLET);
            let t = skip_ws(b, after, le);
            inline_start = t;
            if t + 3 <= le
                && b[t] == b'['
                && b[t + 2] == b']'
                && matches!(b[t + 1], b' ' | b'x' | b'X')
                && (t + 3 == le || is_ws(b[t + 3]))
            {
                if b[t + 1] == b' ' {
                    self.mark(t, t + 3, TASK_OPEN);
                } else {
                    self.mark(t, t + 3, TASK_DONE);
                    base.color = Some(self.f.overlay1);
                }
                inline_start = t + 3;
            }
        }
        self.prev_table = table;

        if inline_start < inline_end {
            self.inline(inline_start, inline_end, table);
        }
        self.flatten(ls, le, base);
    }

    fn heading_level(&self, lead: usize, le: usize) -> Option<usize> {
        let n = run(self.b, lead, le, b'#');
        ((1..=6).contains(&n) && (lead + n == le || self.b[lead + n] == b' ' || self.b[lead + n] == b'\t'))
            .then_some(n)
    }

    fn heading_color(&self, level: usize) -> Color {
        let f = self.f;
        match level {
            1 => f.red,
            2 => f.peach,
            3 => f.yellow,
            4 => f.green,
            5 => f.sapphire,
            _ => f.lavender,
        }
    }

    /// End of a list marker (`-`, `*`, `+`, `1.`, `1)`) at `lead`, if it is one.
    fn list_marker(&self, lead: usize, le: usize) -> Option<usize> {
        let b = self.b;
        let after = match b[lead] {
            b'-' | b'*' | b'+' => lead + 1,
            b'0'..=b'9' => {
                let d = lead + b[lead..le].iter().take_while(|c| c.is_ascii_digit()).count();
                if d - lead > 9 || d >= le || (b[d] != b'.' && b[d] != b')') {
                    return None;
                }
                d + 1
            }
            _ => return None,
        };
        (after == le || b[after] == b' ' || b[after] == b'\t').then_some(after)
    }

    fn code(&mut self, start: usize, end: usize, lang: Option<(usize, usize)>) {
        let src = self.src;
        let lang = lang.map_or("", |(a, z)| &src[a..z]);
        self.code_lang(start, end, lang);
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
        let theme = match self.syntax {
            Some(t) if !lang.is_empty() && !lang.eq_ignore_ascii_case("mermaid") => *t,
            _ => {
                self.push(start, end, mono);
                return;
            }
        };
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
                        self.mark(i, i + 1, DIM);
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
                            self.mark(i, i + n, DIM);
                            self.mark(i + n, close, CODE);
                            self.mark(close, close + n, DIM);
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

    /// Marks a `[text](url)` / `![alt](src)` starting at `open` (bracket at `br`); returns the
    /// closing bracket and the byte after `)`.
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
        self.mark(open, ts, DIM);
        self.mark(ts, j, if image { IMAGE } else { LINK });
        self.mark(j, us, DIM);
        self.mark(us, k, URL);
        self.mark(k, k + 1, DIM);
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
            if j < cap && b[j] == b'>' && (is_scheme_uri(&b[j0..j]) || is_email(&b[j0..j])) {
                self.mark(i, j0, DIM);
                self.mark(j0, j, AUTOLINK);
                self.mark(j, j + 1, DIM);
                return Some(j + 1);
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
                self.mark(ohi - n, ohi, DIM);
                self.mark(ohi, clo, kind);
                self.mark(clo, clo + n, DIM);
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
        if on(TASK_OPEN) {
            s.color = Some(f.mauve);
            s.mono = true;
        }
        if on(TASK_DONE) {
            s.color = Some(f.green);
            s.mono = true;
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

    fn c(rgb: u32) -> Color {
        Color::srgb(rgb)
    }

    fn flavor() -> Flavor {
        Flavor {
            name: "test",
            family: "test",
            title: "Test",
            variant: "Test",
            dark: true,
            rosewater: c(0x010101),
            flamingo: c(0x020202),
            pink: c(0x030303),
            mauve: c(0x040404),
            red: c(0x050505),
            maroon: c(0x060606),
            peach: c(0x070707),
            yellow: c(0x080808),
            green: c(0x090909),
            teal: c(0x0a0a0a),
            sky: c(0x0b0b0b),
            sapphire: c(0x0c0c0c),
            blue: c(0x0d0d0d),
            lavender: c(0x0e0e0e),
            text: c(0x0f0f0f),
            subtext1: c(0x101010),
            subtext0: c(0x111111),
            overlay2: c(0x121212),
            overlay1: c(0x131313),
            overlay0: c(0x141414),
            surface2: c(0x151515),
            surface1: c(0x161616),
            surface0: c(0x171717),
            base: c(0x181818),
            mantle: c(0x191919),
            crust: c(0x1a1a1a),
        }
    }

    fn deco(src: &str) -> Decorations {
        let d = decorate_with(src, &flavor(), None);
        check_invariants(src, &d);
        d
    }

    fn check_invariants(src: &str, d: &Decorations) {
        let mut prev = 0u32;
        for s in &d.spans {
            assert!(s.start < s.end, "empty span {s:?}");
            assert!(s.start >= prev, "unsorted/overlapping span {s:?} after {prev}");
            assert!(s.end as usize <= src.len());
            assert!(src.is_char_boundary(s.start as usize), "start off boundary {s:?}");
            assert!(src.is_char_boundary(s.end as usize), "end off boundary {s:?}");
            prev = s.end;
        }
        for l in &d.fills {
            assert!(l.start <= l.end && l.end as usize <= src.len());
            assert!(src.is_char_boundary(l.start as usize) && src.is_char_boundary(l.end as usize));
        }
    }

    /// The style covering byte `at`, if any.
    fn at(d: &Decorations, at: usize) -> Option<&Span> {
        d.spans.iter().find(|s| (s.start as usize) <= at && at < s.end as usize)
    }

    fn at_str<'a>(src: &str, d: &'a Decorations, needle: &str) -> Option<&'a Span> {
        at(d, src.find(needle).expect("needle in src"))
    }

    #[test]
    fn headings_sized_bold_with_dim_markers() {
        let f = flavor();
        let src = "# Title\n## Sub\n### Third\n#### Four\nnot#heading\n";
        let d = deco(src);
        let h1 = at_str(src, &d, "Title").unwrap();
        assert_eq!(h1.size, Some(BODY_SIZE * 1.6));
        assert_eq!(h1.weight, Some(HEADING_WEIGHT));
        assert_eq!(h1.color, Some(f.red));
        let m = at(&d, 0).unwrap();
        assert_eq!(m.color, Some(f.overlay0));
        assert_eq!(m.size, Some(BODY_SIZE * 1.6));
        assert_eq!(m.end, 1);
        assert_eq!(at_str(src, &d, "Sub").unwrap().size, Some(BODY_SIZE * 1.35));
        assert_eq!(at_str(src, &d, "Third").unwrap().size, Some(BODY_SIZE * 1.15));
        assert_eq!(at_str(src, &d, "Four").unwrap().size, Some(BODY_SIZE));
        assert!(at_str(src, &d, "not#").is_none());
    }

    #[test]
    fn heading_inline_code_inherits_size() {
        let src = "## Use `foo` now";
        let d = deco(src);
        let code = at_str(src, &d, "foo").unwrap();
        assert!(code.mono);
        assert_eq!(code.size, Some(BODY_SIZE * 1.35));
        assert_eq!(code.weight, Some(HEADING_WEIGHT));
    }

    #[test]
    fn bold_italic_strike_markers_dimmed() {
        let f = flavor();
        let src = "a **bold** and *it* and _em_ and ***both*** and ~~gone~~ and ==hi==";
        let d = deco(src);
        let bold = at_str(src, &d, "bold").unwrap();
        assert_eq!(bold.weight, Some(STRONG_WEIGHT));
        assert!(!bold.italic);
        assert_eq!(bold.end as usize, src.find("bold").unwrap() + 4);
        let open = at_str(src, &d, "**bold").unwrap();
        assert_eq!(open.color, Some(f.overlay0));
        assert_eq!(open.end - open.start, 2);
        let it = at_str(src, &d, "it*").unwrap();
        assert!(it.italic && it.weight.is_none());
        assert!(at_str(src, &d, "em_").unwrap().italic);
        let both = at_str(src, &d, "both").unwrap();
        assert!(both.italic && both.weight == Some(STRONG_WEIGHT));
        assert_eq!(at_str(src, &d, "gone").unwrap().color, Some(f.overlay1));
        assert_eq!(at_str(src, &d, "~~gone").unwrap().color, Some(f.overlay0));
        assert!(at_str(src, &d, "hi==").unwrap().bg.is_some());
        assert!(at_str(src, &d, "a ").is_none());
    }

    #[test]
    fn intraword_underscore_and_spaced_stars_are_plain() {
        let src = "snake_case_name and 2 * 3 * 4";
        let d = deco(src);
        assert!(d.spans.is_empty(), "{:?}", d.spans);
    }

    #[test]
    fn inline_code_mono_and_opaque() {
        let f = flavor();
        let src = "x `a **b** c` y";
        let d = deco(src);
        let code = at_str(src, &d, "a **").unwrap();
        assert!(code.mono);
        assert_eq!(code.bg, Some(f.surface0));
        assert_eq!(code.color, Some(f.flamingo));
        assert_eq!(code.start as usize, src.find('a').unwrap());
        assert_eq!(code.end as usize, src.rfind('`').unwrap());
        assert_eq!(at_str(src, &d, "`a").unwrap().color, Some(f.overlay0));
        assert!(d.spans.iter().all(|s| s.weight.is_none()));
    }

    #[test]
    fn links_and_autolinks() {
        let f = flavor();
        let src = "see [the **docs**](https://x.io/a_(b)) or <https://y.io> or https://z.io/p_q. ![alt](i.png)";
        let d = deco(src);
        let text = at_str(src, &d, "the").unwrap();
        assert_eq!(text.color, Some(f.blue));
        assert_eq!(text.underline, Some(f.blue));
        assert_eq!(at_str(src, &d, "docs").unwrap().weight, Some(STRONG_WEIGHT));
        assert_eq!(at_str(src, &d, "x.io").unwrap().color, Some(f.overlay1));
        assert_eq!(at_str(src, &d, "](").unwrap().color, Some(f.overlay0));
        assert_eq!(at_str(src, &d, "y.io").unwrap().underline, Some(f.blue));
        let bare = at_str(src, &d, "z.io").unwrap();
        assert_eq!(bare.underline, Some(f.blue));
        assert!(!bare.italic, "underscore inside URL must not start emphasis");
        assert_eq!(bare.end as usize, src.find("p_q").unwrap() + 3);
        assert_eq!(at_str(src, &d, "alt").unwrap().color, Some(f.teal));
    }

    #[test]
    fn fenced_code_fill_and_no_inline_parsing() {
        let f = flavor();
        let src = "intro\n```rust\nlet **x** = `y`;\n# not heading\n```\nafter **b**\n";
        let d = deco(src);
        let start = src.find("```").unwrap();
        let close = src.rfind("```").unwrap() + 3;
        assert_eq!(d.fills.len(), 1);
        assert_eq!(d.fills[0].start as usize, start);
        assert_eq!(d.fills[0].end as usize, close);
        assert!(d.fills[0].bg.is_some());
        let code_s = src.find("let").unwrap();
        let code_e = src.find("heading").unwrap() + 7;
        for s in d.spans.iter().filter(|s| (s.start as usize) < code_e && s.end as usize > code_s) {
            assert!(s.mono, "{s:?}");
            assert!(s.weight.is_none() && s.size.is_none() && s.bg.is_none());
        }
        assert_eq!(at(&d, start).unwrap().color, Some(f.overlay0));
        assert_eq!(at_str(src, &d, "b**\n").unwrap().weight, Some(STRONG_WEIGHT));
    }

    #[test]
    fn unclosed_fence_runs_to_end() {
        let src = "a\n~~~\ncode **x**\nmore";
        let d = deco(src);
        assert_eq!(d.fills.len(), 1);
        assert_eq!(d.fills[0].end as usize, src.len());
        assert!(d.spans.iter().all(|s| s.mono || (s.start as usize) < 2));
        assert!(d.spans.iter().all(|s| s.weight.is_none()));
    }

    #[test]
    fn task_items_and_lists() {
        let f = flavor();
        let src = "- [ ] todo\n- [x] done\n* plain\n12. num\n";
        let d = deco(src);
        let open_box = at_str(src, &d, "[ ]").unwrap();
        assert_eq!(open_box.color, Some(f.mauve));
        assert_eq!(open_box.end - open_box.start, 3);
        assert_eq!(at_str(src, &d, "[x]").unwrap().color, Some(f.green));
        assert_eq!(at_str(src, &d, "done").unwrap().color, Some(f.overlay1));
        assert!(at_str(src, &d, "todo").is_none());
        assert_eq!(at_str(src, &d, "- [ ]").unwrap().color, Some(f.peach));
        assert_eq!(at_str(src, &d, "* plain").unwrap().color, Some(f.peach));
        let num = at_str(src, &d, "12.").unwrap();
        assert_eq!(num.color, Some(f.peach));
        assert_eq!(num.end - num.start, 3);
    }

    #[test]
    fn tables_mono_with_bold_header_and_dim_pipes() {
        let f = flavor();
        let src = "| Name | Qty |\n|---|:--:|\n| a `b` | 2 |\n";
        let d = deco(src);
        let head = at_str(src, &d, "Name").unwrap();
        assert!(head.mono);
        assert_eq!(head.weight, Some(STRONG_WEIGHT));
        assert_eq!(at(&d, 0).unwrap().color, Some(f.overlay0));
        let sep = at_str(src, &d, "|---").unwrap();
        assert_eq!(sep.color, Some(f.overlay0));
        assert_eq!(sep.end as usize, src.find(":--:|").unwrap() + 5);
        let cell = at_str(src, &d, "a `").unwrap();
        assert!(cell.mono && cell.weight.is_none());
        assert_eq!(at_str(src, &d, "b`").unwrap().bg, Some(f.surface0));
    }

    #[test]
    fn blockquote_bar_and_hr() {
        let f = flavor();
        let src = "> quoted *x*\n> more\n\n---\ntext\n";
        let d = deco(src);
        assert_eq!(d.fills.len(), 1);
        assert_eq!(d.fills[0].start, 0);
        assert_eq!(d.fills[0].end as usize, src.find("more").unwrap() + 4);
        assert!(d.fills[0].left_bar.is_some());
        assert_eq!(at(&d, 0).unwrap().color, Some(f.overlay0));
        assert_eq!(at_str(src, &d, "quoted").unwrap().color, Some(f.subtext0));
        assert!(at_str(src, &d, "x*").unwrap().italic);
        assert_eq!(at_str(src, &d, "---").unwrap().color, Some(f.overlay0));
    }

    #[test]
    fn crlf_and_front_matter() {
        let f = flavor();
        let src = "---\r\ntitle: x\r\n---\r\n# H\r\nbody **b**\r\n";
        let d = deco(src);
        assert_eq!(at(&d, 0).unwrap().color, Some(f.overlay0));
        assert!(at_str(src, &d, "title").unwrap().mono);
        let h = at_str(src, &d, "H\r").unwrap();
        assert_eq!(h.size, Some(BODY_SIZE * 1.6));
        assert!(h.end as usize <= src.find("H\r").unwrap() + 1);
        assert!(at_str(src, &d, "b**").unwrap().weight.is_some());
    }

    #[test]
    fn invariants_on_mixed_unicode_document() {
        let src = "# 見出し 🎉 **太字**\n\
                   > 引用 *斜体* 😀 `コード`\n\
                   - [x] 完了 ~~消す~~ 🚀\n\
                   1. [リンク](https://例え.jp/パス) <https://x.y> https://ü.de/ä.\n\
                   | 表 | 🍣 |\n|---|---|\n| *a* | `b` |\n\
                   ```python\nprint(\"こんにちは 🐍\") # **no**\n```\n\
                   ```\nplain ü\n```\n\
                   ```mermaid\ngraph TD; A-->B\n```\n\
                   ***\n\\*esc\\* <b>html</b> ==mark== _ü_ **unclosed `tick ]( [x\n\
                   ```js\nunclosed 🎈";
        let d = deco(src);
        assert!(!d.spans.is_empty());
        assert_eq!(d.fills.iter().filter(|l| l.bg.is_some()).count(), 4);
        for cut in 0..=src.len() {
            if src.is_char_boundary(cut) {
                let s = &src[..cut];
                check_invariants(s, &decorate_with(s, &flavor(), None));
            }
        }
    }

    #[test]
    fn performance_smoke_50kb() {
        let chunk = "# Heading **bold** and `code`\n\
                     Some paragraph text with *emphasis*, a [link](https://example.com) and ~~strike~~ ✨.\n\
                     - [ ] task item with _italic_\n\
                     > quote line with https://example.org/path\n\
                     | a | b |\n|---|---|\n| 1 | 2 |\n\
                     ```rust\nfn main() { println!(\"hi\"); }\n```\n\n";
        let mut src = String::new();
        while src.len() < 50_000 {
            src.push_str(chunk);
        }
        let pathological = "[`*_~=<".repeat(2_000);
        src.push_str(&pathological);
        let t = std::time::Instant::now();
        let d = decorate_with(&src, &flavor(), None);
        let el = t.elapsed();
        check_invariants(&src, &d);
        assert!(!d.spans.is_empty());
        eprintln!("decorated {} bytes into {} spans in {:?}", src.len(), d.spans.len(), el);
    }
}
