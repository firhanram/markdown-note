//! The `/` command catalog: what can be inserted, filtering, and expansion into Markdown.
#![allow(dead_code)]

use std::ops::Range;

use rune::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group { Text, Lists, Blocks, Diagrams, Insert }

impl Group {
    pub const ALL: [Group; 5] = [Group::Text, Group::Lists, Group::Blocks, Group::Diagrams, Group::Insert];

    pub fn label(self) -> &'static str {
        match self {
            Group::Text => "Text",
            Group::Lists => "Lists",
            Group::Blocks => "Blocks",
            Group::Diagrams => "Diagrams",
            Group::Insert => "Insert",
        }
    }
}

#[derive(Debug)]
pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub group: Group,
    pub keywords: &'static [&'static str],
    /// A single glyph shown in the row's icon tile, e.g. "H1", "≡", "{}", "◇".
    pub icon: &'static str,
    /// Short Markdown hint shown at the row's trailing edge, e.g. "#", "- [ ]", "```".
    pub hint: &'static str,
    /// Longer description shown in the preview pane.
    pub description: &'static str,
    /// The Markdown inserted. `$0` marks where the caret lands; `${sel}`-free.
    pub snippet: &'static str,
    /// Block-level commands always start on their own line.
    pub block: bool,
}

/// An active `/query` before the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// Byte offset of the `/`.
    pub start: usize,
    /// Text typed after `/` up to the caret.
    pub query: String,
}

/// Result of expanding a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Insertion {
    /// Byte range of the source to replace (covers the `/query`).
    pub replace: Range<usize>,
    pub text: String,
    /// Absolute byte offset of the caret after the replacement.
    pub caret: usize,
}

const MAX_QUERY: usize = 32;
const CARET: &str = "$0";
/// Replaced with today's date (UTC, `YYYY-MM-DD`) at expansion time.
const DATE: &str = "{{date}}";

#[allow(clippy::too_many_arguments)]
const fn cmd(
    id: &'static str,
    title: &'static str,
    subtitle: &'static str,
    group: Group,
    keywords: &'static [&'static str],
    icon: &'static str,
    hint: &'static str,
    description: &'static str,
    snippet: &'static str,
    block: bool,
) -> Command {
    Command { id, title, subtitle, group, keywords, icon, hint, description, snippet, block }
}

macro_rules! mermaid {
    ($($line:literal),+ $(,)?) => {
        concat!("```mermaid\n", $($line, "\n",)+ "```")
    };
}

use Group::*;

static COMMANDS: &[Command] = &[
    // Text
    cmd("h1", "Heading 1", "Big section heading", Text, &["title", "h1", "header"], "H1", "#",
        "A top-level heading, usually the note's title.", "# $0", true),
    cmd("h2", "Heading 2", "Medium section heading", Text, &["subtitle", "h2", "header"], "H2", "##",
        "A second-level heading for major sections.", "## $0", true),
    cmd("h3", "Heading 3", "Small section heading", Text, &["subheading", "h3", "header"], "H3", "###",
        "A third-level heading for subsections.", "### $0", true),
    cmd("h4", "Heading 4", "Minor heading", Text, &["subheading", "h4", "header"], "H4", "####",
        "A fourth-level heading for fine-grained structure.", "#### $0", true),
    cmd("quote", "Quote", "Capture a quotation", Text, &["blockquote", "cite", "citation"], "❝", ">",
        "A block quote: each line starts with `>`.", "> $0", true),
    cmd("note", "Note callout", "Highlight useful information", Text, &["callout", "alert", "info", "admonition"], "i", "[!NOTE]",
        "A GitHub-style note alert for information readers should notice even when skimming.",
        "> [!NOTE]\n> $0", true),
    cmd("tip", "Tip callout", "Helpful advice", Text, &["callout", "alert", "hint", "admonition"], "✓", "[!TIP]",
        "A GitHub-style tip alert for optional advice that helps the reader do things better.",
        "> [!TIP]\n> $0", true),
    cmd("important", "Important callout", "Key information", Text, &["callout", "alert", "admonition"], "!", "[!IMPORTANT]",
        "A GitHub-style important alert for information the reader needs to succeed.",
        "> [!IMPORTANT]\n> $0", true),
    cmd("warning", "Warning callout", "Needs attention", Text, &["callout", "alert", "caution", "admonition"], "⚠", "[!WARNING]",
        "A GitHub-style warning alert for urgent information that needs immediate attention.",
        "> [!WARNING]\n> $0", true),
    cmd("caution", "Caution callout", "Risks and consequences", Text, &["callout", "alert", "danger", "admonition"], "✕", "[!CAUTION]",
        "A GitHub-style caution alert about the risks or negative outcomes of an action.",
        "> [!CAUTION]\n> $0", true),
    cmd("bold", "Bold", "Strong emphasis", Text, &["strong", "emphasis"], "B", "**",
        "Bold text wrapped in `**`.", "**$0**", false),
    cmd("italic", "Italic", "Emphasis", Text, &["emphasis", "em", "slanted"], "I", "*",
        "Italic text wrapped in `*`.", "*$0*", false),
    cmd("strike", "Strikethrough", "Cross text out", Text, &["strike", "delete", "del"], "S", "~~",
        "Struck-through text wrapped in `~~`.", "~~$0~~", false),
    cmd("inline_code", "Inline code", "Code within a sentence", Text, &["monospace", "backtick", "snippet"], "`", "`",
        "A short code span wrapped in backticks.", "`$0`", false),
    // Lists
    cmd("bullet", "Bulleted list", "Simple unordered list", Lists, &["unordered", "ul", "points", "bullets"], "•", "-",
        "An unordered list item; press Enter to continue the list.", "- $0", true),
    cmd("numbered", "Numbered list", "Ordered list", Lists, &["ordered", "ol", "steps"], "1.", "1.",
        "An ordered list item, numbered from 1.", "1. $0", true),
    cmd("task", "Task list", "Checklist with checkboxes", Lists, &["todo", "checkbox", "checklist"], "☑", "- [ ]",
        "A list item with a checkbox you can tick off.", "- [ ] $0", true),
    cmd("toggle", "Toggle", "Collapsible section", Lists, &["details", "summary", "collapse", "expand", "fold"], "▸", "<details>",
        "A collapsible section built from `<details>` and `<summary>`; content goes below the summary.",
        "<details>\n<summary>$0</summary>\n\n</details>\n", true),
    // Blocks
    cmd("code", "Code block", "Fenced code", Blocks, &["fence", "snippet", "pre", "monospace"], "{}", "```",
        "A fenced code block; type a language name after the opening fence for highlighting.",
        "```\n$0\n```", true),
    cmd("code_rust", "Rust code", "Fenced Rust block", Blocks, &["code", "rs", "fence"], "rs", "```rust",
        "A fenced code block highlighted as Rust.", "```rust\n$0\n```", true),
    cmd("code_js", "JavaScript code", "Fenced JavaScript block", Blocks, &["code", "js", "fence"], "js", "```js",
        "A fenced code block highlighted as JavaScript.", "```js\n$0\n```", true),
    cmd("code_ts", "TypeScript code", "Fenced TypeScript block", Blocks, &["code", "ts", "fence"], "ts", "```ts",
        "A fenced code block highlighted as TypeScript.", "```ts\n$0\n```", true),
    cmd("code_python", "Python code", "Fenced Python block", Blocks, &["code", "py", "fence"], "py", "```python",
        "A fenced code block highlighted as Python.", "```python\n$0\n```", true),
    cmd("code_shell", "Shell", "Terminal commands", Blocks, &["code", "bash", "sh", "terminal", "console", "fence"], "$_", "```sh",
        "A fenced code block for shell commands.", "```sh\n$0\n```", true),
    cmd("code_json", "JSON", "Structured data", Blocks, &["code", "data", "fence"], "{:}", "```json",
        "A fenced code block highlighted as JSON.", "```json\n$0\n```", true),
    cmd("table", "Table", "Grid with a header row", Blocks, &["grid", "gfm", "columns", "rows"], "▦", "| |",
        "A three-column GitHub-flavored table with a header row and one empty row.",
        "| Column | Column | Column |\n| ------ | ------ | ------ |\n| $0 |  |  |\n", true),
    cmd("divider", "Divider", "Horizontal rule", Blocks, &["hr", "rule", "separator", "line"], "—", "---",
        "A horizontal rule that visually separates sections.", "---\n$0", true),
    cmd("math", "Math block", "LaTeX equation", Blocks, &["latex", "katex", "equation", "formula", "tex"], "∑", "```math",
        "A display math block written in LaTeX.", "```math\n$0\n```", true),
    // Diagrams
    cmd("flowchart", "Flowchart", "Boxes and arrows", Diagrams, &["diagram", "chart", "graph", "mermaid", "flow"], "◇", "mermaid",
        "A Mermaid flowchart with a start node, a decision and two branches.",
        mermaid!(
            "flowchart TD",
            "  A[Start] --> B{Decision}",
            "  B -->|Yes| C[Do it]",
            "  B -->|No| D[Skip]$0",
        ), true),
    cmd("sequence", "Sequence diagram", "Messages between actors", Diagrams, &["diagram", "mermaid", "interaction", "uml"], "⇄", "mermaid",
        "A Mermaid sequence diagram showing messages exchanged between two participants.",
        mermaid!(
            "sequenceDiagram",
            "  participant A as Alice",
            "  participant B as Bob",
            "  A->>B: Hello Bob",
            "  B-->>A: Hi Alice$0",
        ), true),
    cmd("class", "Class diagram", "Types and relationships", Diagrams, &["diagram", "mermaid", "uml", "oop"], "▤", "mermaid",
        "A Mermaid class diagram with a class, its members and an inheritance link.",
        mermaid!(
            "classDiagram",
            "  class Animal {",
            "    +String name",
            "    +speak()",
            "  }",
            "  class Dog",
            "  Animal <|-- Dog$0",
        ), true),
    cmd("state", "State diagram", "States and transitions", Diagrams, &["diagram", "mermaid", "fsm", "machine"], "◎", "mermaid",
        "A Mermaid state diagram with start and end states and labelled transitions.",
        mermaid!(
            "stateDiagram-v2",
            "  [*] --> Idle",
            "  Idle --> Running: start",
            "  Running --> Idle: stop",
            "  Running --> [*]$0",
        ), true),
    cmd("er", "ER diagram", "Entities and relations", Diagrams, &["diagram", "mermaid", "database", "schema", "entity"], "⋈", "mermaid",
        "A Mermaid entity-relationship diagram with cardinalities between entities.",
        mermaid!(
            "erDiagram",
            "  CUSTOMER ||--o{ ORDER : places",
            "  ORDER ||--|{ LINE_ITEM : contains$0",
        ), true),
    cmd("gantt", "Gantt chart", "Project schedule", Diagrams, &["diagram", "mermaid", "timeline", "schedule", "plan"], "≣", "mermaid",
        "A Mermaid Gantt chart with a section and two dependent tasks.",
        mermaid!(
            "gantt",
            "  title Project plan",
            "  dateFormat YYYY-MM-DD",
            "  section Phase 1",
            "  Research :a1, 2025-01-01, 7d",
            "  Design :after a1, 5d$0",
        ), true),
    cmd("pie", "Pie chart", "Proportions of a whole", Diagrams, &["diagram", "mermaid", "chart", "percent"], "◔", "mermaid",
        "A Mermaid pie chart with labelled slices.",
        mermaid!(
            "pie title Pets",
            "  \"Dogs\" : 40",
            "  \"Cats\" : 35",
            "  \"Birds\" : 25$0",
        ), true),
    cmd("mindmap", "Mindmap", "Branching ideas", Diagrams, &["diagram", "mermaid", "brainstorm", "tree"], "✶", "mermaid",
        "A Mermaid mindmap with a central topic and branches defined by indentation.",
        mermaid!(
            "mindmap",
            "  root((Topic))",
            "    Idea A",
            "    Idea B$0",
        ), true),
    cmd("timeline", "Timeline", "Events in order", Diagrams, &["diagram", "mermaid", "history", "events"], "→", "mermaid",
        "A Mermaid timeline listing events by period.",
        mermaid!(
            "timeline",
            "  title History",
            "  2024 : Started",
            "  2025 : Launched$0",
        ), true),
    cmd("gitgraph", "Git graph", "Branches and commits", Diagrams, &["diagram", "mermaid", "git", "branch", "commit"], "⑂", "mermaid",
        "A Mermaid git graph with a feature branch merged back into main.",
        mermaid!(
            "gitGraph",
            "  commit",
            "  branch feature",
            "  commit",
            "  checkout main",
            "  merge feature$0",
        ), true),
    cmd("quadrant", "Quadrant chart", "Two-axis comparison", Diagrams, &["diagram", "mermaid", "matrix", "priority"], "⊞", "mermaid",
        "A Mermaid quadrant chart plotting items on two labelled axes.",
        mermaid!(
            "quadrantChart",
            "  title Reach and engagement",
            "  x-axis Low Reach --> High Reach",
            "  y-axis Low Engagement --> High Engagement",
            "  quadrant-1 Expand",
            "  quadrant-2 Promote",
            "  quadrant-3 Re-evaluate",
            "  quadrant-4 Improve",
            "  Campaign A: [0.3, 0.6]",
            "  Campaign B: [0.45, 0.23]$0",
        ), true),
    cmd("xychart", "XY chart", "Bars and lines", Diagrams, &["diagram", "mermaid", "chart", "bar", "line", "plot"], "▂▆", "mermaid",
        "A Mermaid XY chart with a bar series and a line series.",
        mermaid!(
            "xychart-beta",
            "  title \"Sales\"",
            "  x-axis [jan, feb, mar, apr]",
            "  y-axis \"Revenue\" 0 --> 100",
            "  bar [30, 50, 70, 60]",
            "  line [30, 50, 70, 60]$0",
        ), true),
    // Insert
    cmd("link", "Link", "Web or note link", Insert, &["url", "href", "anchor"], "↗", "[]()",
        "A Markdown link; type the label, then the address in parentheses.", "[$0](https://)", false),
    cmd("image", "Image", "Embed a picture", Insert, &["picture", "img", "photo"], "⊡", "![]()",
        "An image embed; type the alt text, then the image address.", "![$0](https://)", false),
    cmd("footnote", "Footnote", "Reference to a note", Insert, &["reference", "citation", "fn"], "¹", "[^]",
        "A footnote reference; define it elsewhere with a `[^label]: text` line.", "[^$0]", false),
    cmd("date", "Date", "Today's date", Insert, &["today", "now", "day"], "31", "YYYY-MM-DD",
        "Today's date in ISO format (UTC).", "{{date}}$0", false),
];

pub fn all() -> &'static [Command] { COMMANDS }

pub fn by_id(id: &str) -> Option<&'static Command> {
    COMMANDS.iter().find(|c| c.id == id)
}

/// `Some` when the caret sits right after `/query`, where `/` is at line start or after
/// whitespace, and `query` has no whitespace and is at most 32 bytes.
pub fn trigger(text: &str, caret: usize) -> Option<Trigger> {
    let mut caret = caret.min(text.len());
    while !text.is_char_boundary(caret) {
        caret -= 1;
    }
    let before = &text[..caret];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    let slash = line_start + before[line_start..].rfind('/')?;
    let query = &before[slash + 1..];
    if query.len() > MAX_QUERY || query.chars().any(char::is_whitespace) {
        return None;
    }
    if slash > line_start && !matches!(text.as_bytes()[slash - 1], b' ' | b'\t') {
        return None;
    }
    if inside_fence(&text[..line_start]) {
        return None;
    }
    Some(Trigger { start: slash, query: query.to_string() })
}

/// Whether the end of `preceding` (whole lines) is inside an unclosed ``` / ~~~ fence.
fn inside_fence(preceding: &str) -> bool {
    let mut open: Option<(u8, usize)> = None;
    for line in preceding.lines() {
        let t = line.trim_start_matches([' ', '\t']);
        let Some(&ch) = t.as_bytes().first() else { continue };
        if ch != b'`' && ch != b'~' {
            continue;
        }
        let run = t.bytes().take_while(|&b| b == ch).count();
        if run < 3 {
            continue;
        }
        match open {
            Some((c, n)) => {
                if c == ch && run >= n && t[run..].trim().is_empty() {
                    open = None;
                }
            }
            None => {
                if ch == b'~' || !t[run..].contains('`') {
                    open = Some((ch, run));
                }
            }
        }
    }
    open.is_some()
}

/// Commands matching `query`, best first; empty query returns all in catalog order.
pub fn filter(query: &str) -> Vec<&'static Command> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return COMMANDS.iter().collect();
    }
    let mut ranked: Vec<((u8, usize, usize), &'static Command)> = COMMANDS
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let (tier, len) = score(c, &q)?;
            Some(((tier, len, i), c))
        })
        .collect();
    ranked.sort_by_key(|(k, _)| *k);
    ranked.into_iter().map(|(_, c)| c).collect()
}

/// Lower is better: (tier, title-length tiebreak). `q` must be lowercase and non-empty.
fn score(c: &Command, q: &str) -> Option<(u8, usize)> {
    let title = c.title.to_lowercase();
    let hint = c.hint.to_lowercase();
    let len = title.chars().count();
    if title.starts_with(q) {
        return Some((0, len));
    }
    if title.split(|ch: char| !ch.is_alphanumeric()).any(|w| !w.is_empty() && w.starts_with(q)) || hint == q {
        return Some((1, len));
    }
    if c.id.starts_with(q) || c.keywords.iter().any(|k| k.starts_with(q)) || hint.starts_with(q) {
        return Some((2, 0));
    }
    if is_subsequence(q, &title) {
        return Some((3, 0));
    }
    None
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut hay = hay.chars();
    needle.chars().all(|n| hay.any(|h| h == n))
}

pub fn expand(cmd: &Command, text: &str, trigger: &Trigger) -> Insertion {
    let start = trigger.start.min(text.len());
    let end = (start + 1 + trigger.query.len()).min(text.len());

    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let mut at_line_start = text[line_start..start].chars().all(|c| c == ' ' || c == '\t');
    // `/` typed as the only content of a list item or heading: a block replaces that prefix
    // instead of leaving an empty item behind.
    let mut start = start;
    let line = crate::rules::line_at(text, start);
    if cmd.block && !at_line_start && line.content_start == start && line.marker != crate::rules::Marker::None {
        start = line.quote_end;
        at_line_start = true;
    }

    let mut out = String::new();
    if cmd.block {
        let needs_blank = cmd.snippet.starts_with('|') || cmd.snippet.starts_with("---");
        if !at_line_start {
            out.push_str(if needs_blank { "\n\n" } else { "\n" });
        } else if needs_blank && line_start > 0 {
            let prev_start = text[..line_start - 1].rfind('\n').map_or(0, |i| i + 1);
            if !text[prev_start..line_start - 1].trim().is_empty() {
                out.push('\n');
            }
        }
    }

    let body = if cmd.snippet.contains(DATE) {
        cmd.snippet.replace(DATE, &today())
    } else {
        cmd.snippet.to_string()
    };
    let (body, caret_rel) = match body.find(CARET) {
        Some(i) => (format!("{}{}", &body[..i], &body[i + CARET.len()..]), i),
        None => {
            let n = body.len();
            (body, n)
        }
    };
    let caret = start + out.len() + caret_rel;
    out.push_str(&body);

    let following = &text[end..];
    if cmd.block
        && cmd.snippet.contains('\n')
        && !cmd.snippet.ends_with(CARET)
        && !following.is_empty()
        && !following.starts_with('\n')
    {
        out.push('\n');
    }

    Insertion { replace: start..end, text: out, caret }
}

impl Command {
    /// Sample text that stands in for `$0` in the preview, so empty snippets still render.
    fn sample(&self) -> &'static str {
        match self.id {
            "h1" => "Heading 1",
            "h2" => "Heading 2",
            "h3" => "Heading 3",
            "h4" => "Heading 4",
            "quote" => "Simplicity is the ultimate sophistication.",
            "note" => "Useful information readers should know.",
            "tip" => "A helpful way to do things better.",
            "important" => "Key information readers need.",
            "warning" => "Urgent info that needs attention.",
            "caution" => "Possible negative outcomes.",
            "bold" => "Bold text",
            "italic" => "Italic text",
            "strike" => "Struck text",
            "inline_code" => "code",
            "bullet" => "List item",
            "numbered" => "First step",
            "task" => "Something to do",
            "toggle" => "Click to expand",
            "code" => "plain text",
            "code_rust" => "fn main() {\n    println!(\"Hello\");\n}",
            "code_js" => "console.log(\"Hello\");",
            "code_ts" => "const greeting: string = \"Hello\";",
            "code_python" => "print(\"Hello\")",
            "code_shell" => "echo \"Hello\"",
            "code_json" => "{ \"hello\": \"world\" }",
            "table" => "Cell",
            "math" => "E = mc^2",
            "link" => "Link text",
            "image" => "Alt text",
            "footnote" => "1",
            _ => "",
        }
    }

    /// Markdown for the "renders as" preview: the snippet with sample content in place of `$0`.
    pub fn preview(&self) -> String {
        let mut md = self.snippet.replace(DATE, &today()).replace(CARET, self.sample());
        if self.id == "footnote" {
            md = format!("Text with a footnote{md}\n\n[^1]: The footnote text.");
        }
        md
    }
}

/// Today's date in UTC as `YYYY-MM-DD`.
pub fn today() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    format_days(secs.div_euclid(86_400) as i64)
}

/// Formats a count of days since 1970-01-01 as `YYYY-MM-DD`.
pub fn format_days(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Howard Hinnant's `civil_from_days`: proleptic Gregorian (year, month, day).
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn ids(q: &str) -> Vec<&'static str> {
        filter(q).iter().map(|c| c.id).collect()
    }

    fn apply(text: &str, ins: &Insertion) -> String {
        format!("{}{}{}", &text[..ins.replace.start], ins.text, &text[ins.replace.end..])
    }

    #[test]
    fn trigger_at_doc_start() {
        assert_eq!(trigger("/hea", 4), Some(Trigger { start: 0, query: "hea".into() }));
        assert_eq!(trigger("/", 1), Some(Trigger { start: 0, query: String::new() }));
    }

    #[test]
    fn trigger_after_space_and_on_new_line() {
        assert_eq!(trigger("hello /ta", 9), Some(Trigger { start: 6, query: "ta".into() }));
        assert_eq!(trigger("a\n/h1", 5), Some(Trigger { start: 2, query: "h1".into() }));
        assert_eq!(trigger("a\t/x", 4), Some(Trigger { start: 2, query: "x".into() }));
    }

    #[test]
    fn trigger_caret_is_clamped() {
        assert_eq!(trigger("/h1", 99), Some(Trigger { start: 0, query: "h1".into() }));
        assert_eq!(trigger("/é", 2), Some(Trigger { start: 0, query: String::new() }));
    }

    #[test]
    fn trigger_rejects_mid_word_and_urls() {
        assert_eq!(trigger("word/ta", 7), None);
        assert_eq!(trigger("see https://example.com/a", 25), None);
        assert_eq!(trigger("a/b", 3), None);
    }

    #[test]
    fn trigger_rejects_whitespace_and_long_queries() {
        assert_eq!(trigger("/foo bar", 8), None);
        let long = format!("/{}", "a".repeat(33));
        assert_eq!(trigger(&long, long.len()), None);
        let max = format!("/{}", "a".repeat(32));
        assert!(trigger(&max, max.len()).is_some());
    }

    #[test]
    fn trigger_rejects_inside_fenced_code() {
        let t = "intro\n```rust\nlet x = 1;\n/h1";
        assert_eq!(trigger(t, t.len()), None);
        let t = "~~~~\n```\n/h1";
        assert_eq!(trigger(t, t.len()), None);
        let t = "```\ncode\n```\n/h1";
        assert_eq!(trigger(t, t.len()), Some(Trigger { start: 13, query: "h1".into() }));
    }

    #[test]
    fn filter_empty_returns_catalog() {
        assert_eq!(filter("").len(), all().len());
        assert_eq!(filter("")[0].id, all()[0].id);
    }

    #[test]
    fn filter_ranks_table_first_for_ta() {
        let r = ids("ta");
        assert_eq!(r[0], "table");
        assert!(r.iter().position(|&i| i == "task").unwrap() < 3);
    }

    #[test]
    fn filter_finds_by_keyword_hint_and_fuzzy() {
        assert_eq!(ids("h2")[0], "h2");
        assert_eq!(ids("flow")[0], "flowchart");
        assert_eq!(ids("##")[0], "h2");
        assert_eq!(ids("#")[0], "h1");
        assert!(ids("mermaid").contains(&"pie"));
        assert!(ids("TBL").contains(&"table"));
        assert!(ids("zzzz").is_empty());
    }

    #[test]
    fn expand_heading_at_line_start() {
        let text = "intro\n/h1";
        let t = trigger(text, text.len()).unwrap();
        let ins = expand(by_id("h1").unwrap(), text, &t);
        assert_eq!(ins.replace, 6..9);
        assert_eq!(ins.text, "# ");
        assert_eq!(apply(text, &ins), "intro\n# ");
        assert_eq!(ins.caret, 8);
    }

    #[test]
    fn expand_table_mid_line_starts_new_block() {
        let text = "hello /table";
        let t = trigger(text, text.len()).unwrap();
        let ins = expand(by_id("table").unwrap(), text, &t);
        let out = apply(text, &ins);
        assert!(out.starts_with("hello \n\n| Column |"));
        assert_eq!(&out[ins.caret - 2..ins.caret], "| ");
    }

    #[test]
    fn expand_table_after_paragraph_line_adds_blank_line() {
        let text = "para\n/table\nnext";
        let t = trigger(text, 11).unwrap();
        let out = apply(text, &expand(by_id("table").unwrap(), text, &t));
        assert!(out.starts_with("para\n\n| Column"));
        assert!(out.ends_with("|  |  |\n\nnext"));
    }

    #[test]
    fn expand_code_block_adds_trailing_newline() {
        let text = "/code";
        let ins = expand(by_id("code").unwrap(), "/codeafter", &trigger(text, 5).unwrap());
        assert_eq!(ins.text, "```\n\n```\n");
        assert_eq!(ins.caret, 4);
    }

    #[test]
    fn expand_inline_in_place() {
        let text = "make it /bold";
        let t = trigger(text, text.len()).unwrap();
        let ins = expand(by_id("bold").unwrap(), text, &t);
        assert_eq!(apply(text, &ins), "make it ****");
        assert_eq!(ins.caret, 10);
    }

    #[test]
    fn expand_date() {
        let ins = expand(by_id("date").unwrap(), "/date", &Trigger { start: 0, query: "date".into() });
        assert_eq!(ins.text.len(), 10);
        assert_eq!(ins.text, today());
        assert_eq!(ins.caret, 10);
    }

    #[test]
    fn civil_dates() {
        assert_eq!(format_days(0), "1970-01-01");
        assert_eq!(format_days(19_782), "2024-02-29");
        assert_eq!(format_days(-1), "1969-12-31");
    }

    #[test]
    fn catalog_is_well_formed() {
        let mut seen = HashSet::new();
        let mut last_group = 0;
        for c in all() {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
            assert_eq!(c.snippet.matches(CARET).count(), 1, "{} needs exactly one $0", c.id);
            let g = Group::ALL.iter().position(|&g| g == c.group).unwrap();
            assert!(g >= last_group, "{} out of group order", c.id);
            last_group = g;
            assert!(!c.title.is_empty() && !c.subtitle.is_empty() && !c.description.is_empty());
            assert!(!c.icon.is_empty() && c.icon.chars().count() <= 3);
            assert!(c.keywords.iter().all(|k| *k == k.to_lowercase()));
        }
    }

    #[test]
    fn every_preview_has_visible_content() {
        for c in all() {
            let md = c.preview();
            assert!(!md.contains(CARET), "{} preview still has $0", c.id);
            let self_contained = c.group == Diagrams || matches!(c.id, "divider" | "date");
            if !self_contained {
                assert!(!c.sample().is_empty(), "{} has no preview sample", c.id);
            }
        }
    }
}
