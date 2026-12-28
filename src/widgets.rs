//! Rendered block widgets shown inside the live editor (tables, Mermaid diagrams, math, dividers,
//! images).
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use rune::{Color, Cursor, El, TextStyle, col, el, row, text};
use rune_kit::{Markdown, MarkdownStyle};

use crate::live::BlockKind;
use crate::pictures::Pictures;
use crate::theme::{self, Flavor};

const RADIUS: f32 = 8.0;
const CAPTION: f32 = 11.0;

/// Render one block. `key` is unique per block; `source` is the block's Markdown (fences
/// included); `editing` is true while its source is visible above (show a compact live preview
/// then). The caller attaches the press handler that moves the caret into the block.
pub fn block(kind: BlockKind, key: &str, source: &str, editing: bool, pictures: Option<&Pictures>, f: &Flavor) -> El {
    match kind {
        BlockKind::Table => table(key, source, f),
        BlockKind::Mermaid => mermaid(key, source, editing, f),
        BlockKind::Math => math(key, source, editing, f),
        BlockKind::Divider => divider(key, f),
        BlockKind::Image => image(key, source, pictures, f),
    }
}

/// The Markdown style used by every block widget for `f` (cached per flavor on this thread).
pub fn style(f: &Flavor) -> MarkdownStyle {
    thread_local! {
        static STYLES: RefCell<HashMap<&'static str, MarkdownStyle>> = RefCell::new(HashMap::new());
    }
    STYLES.with(|m| {
        m.borrow_mut()
            .entry(f.name)
            .or_insert_with(|| {
                theme::markdown_style(f)
                    .table_radius(6.0)
                    .code_margin(0.0, 0.0)
                    .paragraph_margin(0.0, 0.0)
                    .diagram(f.surface0, f.surface2, f.overlay1)
                    .diagram_surface(Color::TRANSPARENT, Color::TRANSPARENT, f.crust.alpha(0.5))
                    .diagram_note(wash(f.base, f.yellow, 0.18), wash(f.base, f.yellow, 0.45))
                    .diagram_hover(f.lavender, true)
            })
            .clone()
    })
}

/// The lines between a fenced block's opening and closing fence, or between `$$` delimiters.
/// Anything else is returned trimmed of surrounding blank lines.
pub fn block_body(source: &str) -> &str {
    let s = source.trim_matches('\n');
    let trimmed = s.trim_start();
    for fence in ["```", "~~~"] {
        if trimmed.starts_with(fence) {
            let after_open = trimmed.find('\n').map_or("", |i| &trimmed[i + 1..]);
            let body = match after_open.rfind('\n') {
                Some(i) if after_open[i + 1..].trim_start().starts_with(fence) => &after_open[..i],
                None if after_open.trim_start().starts_with(fence) => "",
                _ => after_open,
            };
            return body;
        }
    }
    if let Some(inner) = trimmed.strip_prefix("$$") {
        let inner = inner.trim_end();
        return inner.strip_suffix("$$").unwrap_or(inner).trim_matches('\n');
    }
    s
}

fn surface(key: &str, f: &Flavor) -> El {
    col()
        .key(key)
        .w_full()
        .radius(RADIUS)
        .hover(f.surface0.alpha(0.35))
        .hover_group()
        .cursor(Cursor::Pointer)
}

fn caption(label: &str, c: Color) -> El {
    text(label.to_string()).font(TextStyle::new(CAPTION, 500.0)).color(c)
}

fn edit_chip(f: &Flavor) -> El {
    el().key("edit")
        .pin(None, Some(6.0), Some(6.0), None)
        .px(7.0)
        .py(2.0)
        .radius(5.0)
        .fill(f.mantle)
        .border(1.0, f.surface1)
        .group_opacity(0.0, 1.0)
        .child(caption("Edit", f.subtext0))
}

fn markdown(key: &str, src: &str, f: &Flavor) -> Markdown {
    Markdown::new(src).key(format!("{key}-md")).style(style(f))
}

fn table(key: &str, source: &str, f: &Flavor) -> El {
    surface(key, f).my(6.0).child(markdown(key, source, f).scroll_wide(true).build(&theme::kit(f))).child(edit_chip(f))
}

fn diagram_frame(key: &str, editing: bool, f: &Flavor, body: El) -> El {
    let mut root = surface(key, f).my(6.0).gap(6.0);
    if editing {
        root = root.child(caption("Preview", f.overlay1));
    }
    root.child(
        col().w_full().items_center().padding(12.0).radius(RADIUS).border(1.0, f.surface0).fill(f.mantle).child(body),
    )
}

fn mermaid(key: &str, source: &str, editing: bool, f: &Flavor) -> El {
    let body = block_body(source);
    let card = match mermaid_error(body, f) {
        None => markdown(key, source, f).build(&theme::kit(f)),
        Some(MermaidProblem::Empty) => caption("Empty diagram", f.overlay1),
        Some(MermaidProblem::Invalid(msg)) => col()
            .w_full()
            .gap(4.0)
            .child(
                row().gap(6.0).items_center().child(caption("Diagram error", f.red)).child(
                    text(msg).font(TextStyle::new(CAPTION, 400.0)).color(f.overlay1).wrap().shrink(),
                ),
            )
            .child(if editing { el() } else { markdown(key, source, f).build(&theme::kit(f)) }),
    };
    let root = diagram_frame(key, editing, f, card);
    if editing { root } else { root.child(edit_chip(f)) }
}

fn math(key: &str, source: &str, editing: bool, f: &Flavor) -> El {
    let body = block_body(source);
    let card = if body.trim().is_empty() {
        caption("Empty equation", f.overlay1)
    } else {
        markdown(key, &format!("$$\n{}\n$$\n", body.trim()), f).build(&theme::kit(f))
    };
    let mut root = surface(key, f).my(4.0).gap(4.0);
    if editing {
        root = root.child(caption("Preview", f.overlay1));
    }
    root.child(col().w_full().items_center().py(6.0).child(card))
}

fn image(key: &str, source: &str, pictures: Option<&Pictures>, f: &Flavor) -> El {
    let mut md = Markdown::new(source.trim()).key(format!("{key}-md")).style(style(f).image_margin(6.0, 6.0));
    if let Some(p) = pictures.cloned() {
        md = md.images(move |src| p.get(src));
    }
    col().key(key).w_full().px(crate::live::BLOCK_PAD_X).cursor(Cursor::Pointer).child(md.build(&theme::kit(f)))
}

fn divider(key: &str, f: &Flavor) -> El {
    col().key(key).w_full().py(10.0).cursor(Cursor::Pointer).child(el().w_full().h(1.0).fill(f.surface1))
}

#[derive(Clone, Debug, PartialEq)]
enum MermaidProblem {
    Empty,
    Invalid(String),
}

/// Why `body` draws no diagram, memoised by source so view commits don't reparse it.
fn mermaid_error(body: &str, f: &Flavor) -> Option<MermaidProblem> {
    thread_local! {
        static SEEN: RefCell<HashMap<u64, Option<MermaidProblem>>> = RefCell::new(HashMap::new());
    }
    if body.trim().is_empty() {
        return Some(MermaidProblem::Empty);
    }
    let mut h = DefaultHasher::new();
    body.hash(&mut h);
    let id = h.finish();
    if let Some(hit) = SEEN.with(|m| m.borrow().get(&id).cloned()) {
        return hit;
    }
    let problem = if rune_kit::mermaid::supported(body) {
        None
    } else {
        Some(match rune_kit::mermaid::try_svg_bare(body, &style(f)) {
            // In a browser mermaid.wasm loads after the first frame; remembering this would keep
            // the error after the diagram can draw.
            Err(rune_kit::mermaid::MermaidError::ModuleUnavailable) => return None,
            Err(rune_kit::mermaid::MermaidError::Empty) => MermaidProblem::Empty,
            Err(e) => MermaidProblem::Invalid(e.to_string()),
            Ok(_) => MermaidProblem::Invalid("diagram could not be drawn".into()),
        })
    };
    SEEN.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 512 {
            m.clear();
        }
        m.insert(id, problem.clone());
    });
    problem
}

fn wash(base: Color, hue: Color, t: f32) -> Color {
    let (a, b) = (base.to_oklab(), hue.to_oklab());
    let m = |i: usize| a[i] + (b[i] - a[i]) * t;
    Color::from_oklab([m(0), m(1), m(2), 1.0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    const TABLE: &str = "| Name | Role | Notes |\n| --- | --- | --- |\n| Ada | Engineer | Wrote the first program |\n| Grace | Admiral | COBOL |";
    const WIDE: &str = "| a | b | c | d | e | f | g | h |\n|---|---|---|---|---|---|---|---|\n| a long cell value here | another long cell value | yet another long one | more | and more text | still more text | lots | end of the row |";
    const FLOW: &str = "```mermaid\nflowchart LR\n  A[Write] --> B{Review}\n  B -->|ok| C[Ship]\n  B -->|no| A\n```";
    const BAD: &str = "```mermaid\nthis is not a diagram\n```";
    const MATH: &str = "$$\n\\int_0^1 x^2\\,dx = \\frac{1}{3}\n$$";
    const MATH_FENCE: &str = "```math\nE = mc^2\n```";

    fn blocks() -> Vec<(BlockKind, &'static str, &'static str, bool)> {
        vec![
            (BlockKind::Table, "w-table", TABLE, false),
            (BlockKind::Table, "w-wide", WIDE, false),
            (BlockKind::Divider, "w-rule", "---", false),
            (BlockKind::Mermaid, "w-flow", FLOW, false),
            (BlockKind::Mermaid, "w-flow-edit", FLOW, true),
            (BlockKind::Mermaid, "w-bad", BAD, false),
            (BlockKind::Mermaid, "w-empty", "```mermaid\n```", true),
            (BlockKind::Math, "w-math", MATH, false),
            (BlockKind::Math, "w-math-fence", MATH_FENCE, true),
        ]
    }

    struct Probe {
        dark: bool,
        math: rune_kit::math::Client,
    }

    fn view(s: &Probe, _: &mut rune::Cx<Probe>) -> El {
        let f = theme::flavor(s.dark);
        let mut c = col().key("page").w_full().padding(24.0).gap(8.0).fill(f.base);
        for (kind, key, src, editing) in blocks() {
            c = c.child(block(kind, key, src, editing, None, f));
        }
        col().w_full().h_full().fill(f.base).child(c.max_w(560.0))
    }

    fn runtime(dark: bool) -> Runtime<Probe> {
        let probe = Probe { dark, math: rune_kit::math::Client::default() };
        let mut rt = Runtime::new(probe, view, (608.0, 1400.0), Env { system_dark: dark, scale: 2.0 });
        for i in 0..90 {
            if rt.state.math.changed() {
                rt.invalidate();
            }
            rt.frame(i as f64 / 60.0);
            if i % 6 == 5 {
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
        rt
    }

    #[test]
    fn body_strips_fences_and_dollars() {
        assert_eq!(block_body(FLOW), "flowchart LR\n  A[Write] --> B{Review}\n  B -->|ok| C[Ship]\n  B -->|no| A");
        assert_eq!(block_body(MATH), "\\int_0^1 x^2\\,dx = \\frac{1}{3}");
        assert_eq!(block_body("$$x^2$$"), "x^2");
        assert_eq!(block_body(MATH_FENCE), "E = mc^2");
        assert_eq!(block_body("```mermaid\n```"), "");
        assert_eq!(block_body("```math\nx"), "x");
    }

    #[test]
    fn mermaid_errors_are_classified() {
        let f = theme::mocha();
        assert_eq!(mermaid_error(block_body(FLOW), f), None);
        assert_eq!(mermaid_error("", f), Some(MermaidProblem::Empty));
        assert!(matches!(mermaid_error(block_body(BAD), f), Some(MermaidProblem::Invalid(_))));
    }

    #[test]
    fn every_block_lays_out_within_the_column() {
        let rt = runtime(true);
        let (page, _) = rt.presented("page").expect("page");
        for (_, key, _, _) in blocks() {
            let (r, _) = rt.presented(key).unwrap_or_else(|| panic!("{key} not drawn"));
            assert!(r[3] > 0.0, "{key} has no height: {r:?}");
            assert!(r[2] <= page[2] + 0.5, "{key} overflows the column: {r:?} vs {page:?}");
        }
        assert!(rt.presented("w-table-md").is_some());
        let (rule, _) = rt.presented("w-rule").unwrap();
        assert!((rule[3] - 21.0).abs() < 0.5, "divider is 1pt + 2x10pt: {rule:?}");
    }

    #[test]
    fn edit_chip_shows_on_hover() {
        let mut rt = runtime(true);
        let opacity = |rt: &Runtime<Probe>| rt.presented("w-table/edit").expect("chip").1;
        assert!(opacity(&rt) < 0.01, "hidden at rest");
        let (x, y) = rt.find("w-table").unwrap();
        rt.pointer_move(x, y);
        for i in 0..30 {
            rt.frame(2.0 + i as f64 / 60.0);
        }
        assert!(opacity(&rt) > 0.99, "shown on hover: {}", opacity(&rt));
    }

    #[test]
    #[ignore = "writes PNGs for eyeballing; run with --ignored"]
    fn snapshot_png() {
        let dir = std::env::var("WIDGETS_PNG_DIR").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        for dark in [true, false] {
            let mut rt = runtime(dark);
            let px = rt.capture_subtree_pixels("page").expect("capture");
            let (w, h) = px.size();
            let png = rune::encode_png_rgba8(w, h, &px.rgba()).expect("png");
            std::fs::write(format!("{dir}/widgets-{}.png", if dark { "dark" } else { "light" }), png).unwrap();
        }
    }
}
