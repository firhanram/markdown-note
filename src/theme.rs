//! Catppuccin flavors (https://catppuccin.com/palette) mapped onto Rune and rune-kit tokens.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

use rune::Color;
use rune_kit::syntax::{Syntax, SyntaxTheme};
use rune_kit::{Kit, MarkdownStyle, PaletteFocus, PaletteSeed, StateColors, TextRoles};

/// One Catppuccin flavor: all 26 named colours.
#[derive(Clone, Copy, Debug)]
pub struct Flavor {
    pub name: &'static str,
    pub dark: bool,
    pub rosewater: Color, pub flamingo: Color, pub pink: Color, pub mauve: Color,
    pub red: Color, pub maroon: Color, pub peach: Color, pub yellow: Color,
    pub green: Color, pub teal: Color, pub sky: Color, pub sapphire: Color,
    pub blue: Color, pub lavender: Color,
    pub text: Color, pub subtext1: Color, pub subtext0: Color,
    pub overlay2: Color, pub overlay1: Color, pub overlay0: Color,
    pub surface2: Color, pub surface1: Color, pub surface0: Color,
    pub base: Color, pub mantle: Color, pub crust: Color,
}

macro_rules! flavor {
    ($name:literal, $dark:literal, { $($field:ident: $hex:literal),* $(,)? }) => {
        Flavor { name: $name, dark: $dark, $($field: Color::srgb($hex)),* }
    };
}

static LATTE: LazyLock<Flavor> = LazyLock::new(|| flavor!("latte", false, {
    rosewater: 0xdc8a78, flamingo: 0xdd7878, pink: 0xea76cb, mauve: 0x8839ef,
    red: 0xd20f39, maroon: 0xe64553, peach: 0xfe640b, yellow: 0xdf8e1d,
    green: 0x40a02b, teal: 0x179299, sky: 0x04a5e5, sapphire: 0x209fb5,
    blue: 0x1e66f5, lavender: 0x7287fd,
    text: 0x4c4f69, subtext1: 0x5c5f77, subtext0: 0x6c6f85,
    overlay2: 0x7c7f93, overlay1: 0x8c8fa1, overlay0: 0x9ca0b0,
    surface2: 0xacb0be, surface1: 0xbcc0cc, surface0: 0xccd0da,
    base: 0xeff1f5, mantle: 0xe6e9ef, crust: 0xdce0e8,
}));

static FRAPPE: LazyLock<Flavor> = LazyLock::new(|| flavor!("frappe", true, {
    rosewater: 0xf2d5cf, flamingo: 0xeebebe, pink: 0xf4b8e4, mauve: 0xca9ee6,
    red: 0xe78284, maroon: 0xea999c, peach: 0xef9f76, yellow: 0xe5c890,
    green: 0xa6d189, teal: 0x81c8be, sky: 0x99d1db, sapphire: 0x85c1dc,
    blue: 0x8caaee, lavender: 0xbabbf1,
    text: 0xc6d0f5, subtext1: 0xb5bfe2, subtext0: 0xa5adce,
    overlay2: 0x949cbb, overlay1: 0x838ba7, overlay0: 0x737994,
    surface2: 0x626880, surface1: 0x51576d, surface0: 0x414559,
    base: 0x303446, mantle: 0x292c3c, crust: 0x232634,
}));

static MACCHIATO: LazyLock<Flavor> = LazyLock::new(|| flavor!("macchiato", true, {
    rosewater: 0xf4dbd6, flamingo: 0xf0c6c6, pink: 0xf5bde6, mauve: 0xc6a0f6,
    red: 0xed8796, maroon: 0xee99a0, peach: 0xf5a97f, yellow: 0xeed49f,
    green: 0xa6da95, teal: 0x8bd5ca, sky: 0x91d7e3, sapphire: 0x7dc4e4,
    blue: 0x8aadf4, lavender: 0xb7bdf8,
    text: 0xcad3f5, subtext1: 0xb8c0e0, subtext0: 0xa5adcb,
    overlay2: 0x939ab7, overlay1: 0x8087a2, overlay0: 0x6e738d,
    surface2: 0x5b6078, surface1: 0x494d64, surface0: 0x363a4f,
    base: 0x24273a, mantle: 0x1e2030, crust: 0x181926,
}));

static MOCHA: LazyLock<Flavor> = LazyLock::new(|| flavor!("mocha", true, {
    rosewater: 0xf5e0dc, flamingo: 0xf2cdcd, pink: 0xf5c2e7, mauve: 0xcba6f7,
    red: 0xf38ba8, maroon: 0xeba0ac, peach: 0xfab387, yellow: 0xf9e2af,
    green: 0xa6e3a1, teal: 0x94e2d5, sky: 0x89dceb, sapphire: 0x74c7ec,
    blue: 0x89b4fa, lavender: 0xb4befe,
    text: 0xcdd6f4, subtext1: 0xbac2de, subtext0: 0xa6adc8,
    overlay2: 0x9399b2, overlay1: 0x7f849c, overlay0: 0x6c7086,
    surface2: 0x585b70, surface1: 0x45475a, surface0: 0x313244,
    base: 0x1e1e2e, mantle: 0x181825, crust: 0x11111b,
}));

pub fn latte() -> &'static Flavor { &LATTE }
pub fn frappe() -> &'static Flavor { &FRAPPE }
pub fn macchiato() -> &'static Flavor { &MACCHIATO }
pub fn mocha() -> &'static Flavor { &MOCHA }

/// All four flavors, light first.
pub fn all() -> [&'static Flavor; 4] { [latte(), frappe(), macchiato(), mocha()] }

/// The flavor called `name` (`latte`, `frappe`, `macchiato`, `mocha`; case-insensitive).
pub fn by_name(name: &str) -> Option<&'static Flavor> {
    all().into_iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

/// Mocha when `dark`, Latte otherwise.
pub fn flavor(dark: bool) -> &'static Flavor { if dark { mocha() } else { latte() } }

thread_local! {
    static KITS: RefCell<HashMap<&'static str, Rc<Kit>>> = RefCell::new(HashMap::new());
}

/// A rune-kit `Kit` whose semantic palette is the flavor (cached per flavor on this thread).
pub fn kit(f: &Flavor) -> Rc<Kit> {
    if let Some(k) = KITS.with(|m| m.borrow().get(f.name).cloned()) {
        return k;
    }
    let k = Rc::new(build_kit(f));
    KITS.with(|m| m.borrow_mut().insert(f.name, k.clone()));
    k
}

/// `t` of the way from `base` towards `hue` in OKLab, opaque.
fn wash(base: Color, hue: Color, t: f32) -> Color {
    let (a, b) = (base.to_oklab(), hue.to_oklab());
    let m = |i: usize| a[i] + (b[i] - a[i]) * t;
    Color::from_oklab([m(0), m(1), m(2), 1.0])
}

fn state(f: &Flavor, hue: Color) -> StateColors {
    StateColors { bg: wash(f.base, hue, 0.14), fg: hue, border: wash(f.base, hue, 0.4), icon: hue }
}

fn build_kit(f: &Flavor) -> Kit {
    let mut k = Kit::from_palette_focus(PaletteSeed { bg: f.base, fg: f.text, accent: f.mauve }, PaletteFocus::Custom(f.lavender));
    k.dark = f.dark;
    let c = &mut k.c;

    c.page = f.base;
    c.bg_base = f.base;
    c.bg_deep = f.mantle;
    c.layer_01 = f.surface0;
    c.layer_02 = f.surface0;
    c.layer_03 = f.surface1;
    c.layer_04 = f.surface2;
    c.bg_inverse = f.text;
    c.bg_contrast = f.text;
    c.bg_button_neutral = f.surface0;
    c.bg_icon_button_contrast = f.text;
    c.bg_accent = f.mauve;
    c.submit_fg = f.base;
    c.submit_icon = f.base;

    c.text_base = f.text;
    c.text_muted = f.subtext0;
    c.text_faint = f.overlay1;
    c.text_inverse = f.base;
    c.text_contrast = f.base;
    c.text_accent = f.mauve;
    c.text_strong = f.text;
    c.text_weak = f.subtext0;
    c.text_invert_strong = f.text;
    c.std_text = f.text;

    c.icon_base = f.text;
    c.icon_muted = f.subtext0;
    c.icon_faint = f.overlay1;
    c.icon_inverse = f.base;
    c.icon_contrast = f.base;
    c.icon_accent = f.mauve;
    c.icon_weaker = f.overlay0;
    c.std_icon = f.subtext0;
    c.std_icon_invert = f.base;
    c.std_icon_strong = f.text;

    c.border_muted = f.surface1;
    c.border_base = f.surface2;
    c.border_strong = f.overlay0;
    c.border_focus = f.lavender;
    c.border_weak = f.surface1;
    c.border_hover = f.overlay0;
    c.border_active = f.overlay1;
    c.border_disabled = f.surface0;
    c.std_border = f.surface2;

    c.scrim = f.crust.alpha(if f.dark { 0.6 } else { 0.4 });
    c.knob = if f.dark { f.text } else { f.base };
    c.knob_on = f.base;

    c.success = state(f, f.green);
    c.warning = state(f, f.yellow);
    c.danger = state(f, f.red);
    c.info = state(f, f.blue);

    c.surface_base = f.surface0;
    c.surface_weak = f.mantle;
    c.surface_raised = f.mantle;
    c.surface_raised_base = f.mantle;
    c.surface_raised_hover = f.surface0;
    c.surface_float = f.crust;
    c.surface_disabled = f.surface0;

    k.roles = TextRoles {
        meta: Some(f.subtext0),
        link: Some(f.blue),
        code: Some(code_ink(f)),
        added: Some(f.green),
        removed: Some(f.red),
        error: Some(f.red),
    };
    k
}

/// Inline code's ink: Catppuccin's warm accent for code spans.
fn code_ink(f: &Flavor) -> Color { if f.dark { f.flamingo } else { f.pink } }

/// Syntax colours for code (keywords mauve, strings green, numbers peach, ...).
pub fn syntax(f: &Flavor) -> SyntaxTheme {
    let comment = if f.dark { f.overlay2 } else { f.overlay1 };
    SyntaxTheme::from_kit(&kit(f))
        .with(Syntax::Keyword, f.mauve)
        .with(Syntax::String, f.green)
        .with(Syntax::Number, f.peach)
        .with(Syntax::Comment, comment)
        .with(Syntax::Type, f.yellow)
        .with(Syntax::Function, f.blue)
        .with(Syntax::Property, f.lavender)
        .with(Syntax::Punctuation, f.overlay2)
        .with(Syntax::Inserted, f.green)
        .with(Syntax::Deleted, f.red)
        .with(Syntax::Parameter, f.maroon)
        .with(Syntax::Heading, f.red)
        .with(Syntax::Link, f.blue)
        .with(Syntax::Operator, f.sky)
        .with(Syntax::Regex, f.pink)
        .with(Syntax::Attribute, f.teal)
        .with(Syntax::Variable, f.text)
}

/// Style for the rendered Markdown preview (headings, links, code blocks, tables, quotes).
pub fn markdown_style(f: &Flavor) -> MarkdownStyle {
    let k = kit(f);
    MarkdownStyle::from_kit(&k)
        .text(f.text)
        .muted(f.subtext0)
        .heading_color(f.text)
        .link(f.blue)
        .link_hover(f.sapphire)
        .inline_code_bg(f.surface0)
        .inline_code_text(code_ink(f))
        .code_block(f.mantle, f.surface0)
        .code_block_text(f.text)
        .plain_code_text(f.text)
        .quote(f.overlay0, 3.0, 12.0, f.subtext1)
        .rule(f.surface1)
        .strong_color(f.text)
        .table(f.surface1, f.mantle)
        .table_rules(f.surface1)
        .table_header_text(f.text)
        .diff(wash(f.mantle, f.green, 0.16), wash(f.mantle, f.red, 0.16))
        .diff_hunk(f.sapphire)
        .selection(f.overlay2.alpha(if f.dark { 0.3 } else { 0.25 }))
        .syntax_theme(syntax(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(c: Color) -> String { c.hex()[..7].to_string() }

    #[test]
    fn flavors_match_official_hex() {
        assert_eq!(rgb(mocha().base), "#1e1e2e");
        assert_eq!(rgb(mocha().mauve), "#cba6f7");
        assert_eq!(rgb(macchiato().crust), "#181926");
        assert_eq!(rgb(frappe().text), "#c6d0f5");
        assert_eq!(rgb(latte().base), "#eff1f5");
        assert_eq!(rgb(latte().blue), "#1e66f5");
    }

    #[test]
    fn darkness() {
        assert!(!latte().dark);
        assert!(frappe().dark && macchiato().dark && mocha().dark);
        assert!(std::ptr::eq(flavor(true), mocha()));
        assert!(std::ptr::eq(flavor(false), latte()));
        assert!(std::ptr::eq(by_name("Mocha").unwrap(), mocha()));
    }

    #[test]
    fn kit_maps_palette_and_caches() {
        let k = kit(mocha());
        assert!(k.dark);
        assert!(!kit(latte()).dark);
        assert_eq!(rgb(k.c.bg_base), "#1e1e2e");
        assert_eq!(rgb(k.c.border_focus), "#b4befe");
        assert_eq!(rgb(k.c.success.fg), "#a6e3a1");
        assert!(Rc::ptr_eq(&k, &kit(mocha())));
    }

    #[test]
    fn syntax_uses_catppuccin_code_colours() {
        let s = syntax(mocha());
        assert_eq!(rgb(s.color(Syntax::Keyword)), "#cba6f7");
        assert_eq!(rgb(s.color(Syntax::String)), "#a6e3a1");
        assert_eq!(rgb(s.color(Syntax::Number)), "#fab387");
    }

    #[test]
    fn markdown_style_builds() {
        let s = markdown_style(latte());
        assert_eq!(rgb(s.base_text_color()), "#4c4f69");
    }
}
