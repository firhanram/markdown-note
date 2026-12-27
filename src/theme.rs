//! Color themes mapped onto Rune and rune-kit tokens.
//!
//! Every theme fills the 26 roles of a Catppuccin flavor (https://catppuccin.com/palette), which
//! the views draw with: `base`/`mantle`/`crust` backgrounds, the `surface*` and `overlay*`
//! neutrals, `text`/`subtext*`, and fourteen accents (`mauve` is the UI accent, `lavender` the
//! focus ring, `rosewater` the caret). Themes with fewer named colours keep their official
//! colour wherever one fits a role and blend the remaining neutrals between their background and
//! text, the way Catppuccin's ramp is spaced.
#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

use rune::Color;
use rune_kit::syntax::{Syntax, SyntaxTheme};
use rune_kit::{Kit, MarkdownStyle, PaletteFocus, PaletteSeed, StateColors, TextRoles};

/// One theme variant in Catppuccin's 26 roles.
#[derive(Clone, Copy, Debug)]
pub struct Flavor {
    /// Stable id, stored in settings (`catppuccin-mocha`, `tokyonight-storm`, ...).
    pub name: &'static str,
    /// The [`Family`] id it belongs to.
    pub family: &'static str,
    /// Display name (`Catppuccin Mocha`, `Tokyo Night Storm`, ...).
    pub title: &'static str,
    /// The name within its family (`Mocha`, `Storm`, ...).
    pub variant: &'static str,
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

/// Where each blended neutral sits between `base` (0) and `text` (1), measured on Catppuccin:
/// surface0, surface1, surface2, overlay0, overlay1, overlay2, subtext0, subtext1.
const DARK_RAMP: [f32; 8] = [0.12, 0.25, 0.37, 0.49, 0.60, 0.71, 0.81, 0.90];
const LIGHT_RAMP: [f32; 8] = [0.19, 0.29, 0.38, 0.48, 0.60, 0.69, 0.79, 0.90];

/// A flavor with neutrals blended from `base` and `text`. Accents start as `base`, so one a
/// theme forgets to set is invisible (and fails the contrast test) rather than plausible.
fn blend(
    (name, family, title, variant): (&'static str, &'static str, &'static str, &'static str),
    dark: bool,
    base: Color,
    text: Color,
) -> Flavor {
    let r = |t: f32| wash(base, text, t);
    let [s0, s1, s2, o0, o1, o2, t0, t1] = if dark { DARK_RAMP } else { LIGHT_RAMP };
    let (mantle, crust) = if dark {
        (wash(base, Color::BLACK, 0.12), wash(base, Color::BLACK, 0.27))
    } else {
        (r(0.04), r(0.08))
    };
    Flavor {
        name, family, title, variant, dark,
        rosewater: text, flamingo: base, pink: base, mauve: base,
        red: base, maroon: base, peach: base, yellow: base,
        green: base, teal: base, sky: base, sapphire: base,
        blue: base, lavender: base,
        text, subtext1: r(t1), subtext0: r(t0),
        overlay2: r(o2), overlay1: r(o1), overlay0: r(o0),
        surface2: r(s2), surface1: r(s1), surface0: r(s0),
        base, mantle, crust,
    }
}

macro_rules! theme {
    ($name:literal, $family:literal, $title:literal, $variant:literal, $dark:literal, $base:literal, $text:literal, { $($field:ident: $hex:literal),* $(,)? }) => {{
        #[allow(unused_mut)]
        let mut f = blend(($name, $family, $title, $variant), $dark, Color::srgb($base), Color::srgb($text));
        $( f.$field = Color::srgb($hex); )*
        f
    }};
}

/// A theme family. `Auto` (its id) follows the system between `dark` and `light`.
#[derive(Debug)]
pub struct Family {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: &'static str,
    pub light: Option<&'static str>,
}

pub const DEFAULT: &str = "catppuccin";

pub static FAMILIES: &[Family] = &[
    Family { id: "catppuccin", name: "Catppuccin", dark: "catppuccin-mocha", light: Some("catppuccin-latte") },
    Family { id: "rose-pine", name: "Rosé Pine", dark: "rose-pine-main", light: Some("rose-pine-dawn") },
    Family { id: "tokyonight", name: "Tokyo Night", dark: "tokyonight-night", light: Some("tokyonight-day") },
    Family { id: "dracula", name: "Dracula", dark: "dracula-classic", light: Some("dracula-alucard") },
    Family { id: "nord", name: "Nord", dark: "nord-dark", light: None },
    Family { id: "solarized", name: "Solarized", dark: "solarized-dark", light: Some("solarized-light") },
    Family { id: "tomorrow", name: "Tomorrow", dark: "tomorrow-night", light: Some("tomorrow-light") },
    Family { id: "iceberg", name: "Iceberg", dark: "iceberg-dark", light: Some("iceberg-light") },
    Family { id: "onehalf", name: "One Half", dark: "onehalf-dark", light: Some("onehalf-light") },
];

static THEMES: LazyLock<Vec<Flavor>> = LazyLock::new(|| {
    vec![
        // https://catppuccin.com/palette
        theme!("catppuccin-latte", "catppuccin", "Catppuccin Latte", "Latte", false, 0xeff1f5, 0x4c4f69, {
            rosewater: 0xdc8a78, flamingo: 0xdd7878, pink: 0xea76cb, mauve: 0x8839ef,
            red: 0xd20f39, maroon: 0xe64553, peach: 0xfe640b, yellow: 0xdf8e1d,
            green: 0x40a02b, teal: 0x179299, sky: 0x04a5e5, sapphire: 0x209fb5,
            blue: 0x1e66f5, lavender: 0x7287fd,
            subtext1: 0x5c5f77, subtext0: 0x6c6f85,
            overlay2: 0x7c7f93, overlay1: 0x8c8fa1, overlay0: 0x9ca0b0,
            surface2: 0xacb0be, surface1: 0xbcc0cc, surface0: 0xccd0da,
            mantle: 0xe6e9ef, crust: 0xdce0e8,
        }),
        theme!("catppuccin-frappe", "catppuccin", "Catppuccin Frappé", "Frappé", true, 0x303446, 0xc6d0f5, {
            rosewater: 0xf2d5cf, flamingo: 0xeebebe, pink: 0xf4b8e4, mauve: 0xca9ee6,
            red: 0xe78284, maroon: 0xea999c, peach: 0xef9f76, yellow: 0xe5c890,
            green: 0xa6d189, teal: 0x81c8be, sky: 0x99d1db, sapphire: 0x85c1dc,
            blue: 0x8caaee, lavender: 0xbabbf1,
            subtext1: 0xb5bfe2, subtext0: 0xa5adce,
            overlay2: 0x949cbb, overlay1: 0x838ba7, overlay0: 0x737994,
            surface2: 0x626880, surface1: 0x51576d, surface0: 0x414559,
            mantle: 0x292c3c, crust: 0x232634,
        }),
        theme!("catppuccin-macchiato", "catppuccin", "Catppuccin Macchiato", "Macchiato", true, 0x24273a, 0xcad3f5, {
            rosewater: 0xf4dbd6, flamingo: 0xf0c6c6, pink: 0xf5bde6, mauve: 0xc6a0f6,
            red: 0xed8796, maroon: 0xee99a0, peach: 0xf5a97f, yellow: 0xeed49f,
            green: 0xa6da95, teal: 0x8bd5ca, sky: 0x91d7e3, sapphire: 0x7dc4e4,
            blue: 0x8aadf4, lavender: 0xb7bdf8,
            subtext1: 0xb8c0e0, subtext0: 0xa5adcb,
            overlay2: 0x939ab7, overlay1: 0x8087a2, overlay0: 0x6e738d,
            surface2: 0x5b6078, surface1: 0x494d64, surface0: 0x363a4f,
            mantle: 0x1e2030, crust: 0x181926,
        }),
        theme!("catppuccin-mocha", "catppuccin", "Catppuccin Mocha", "Mocha", true, 0x1e1e2e, 0xcdd6f4, {
            rosewater: 0xf5e0dc, flamingo: 0xf2cdcd, pink: 0xf5c2e7, mauve: 0xcba6f7,
            red: 0xf38ba8, maroon: 0xeba0ac, peach: 0xfab387, yellow: 0xf9e2af,
            green: 0xa6e3a1, teal: 0x94e2d5, sky: 0x89dceb, sapphire: 0x74c7ec,
            blue: 0x89b4fa, lavender: 0xb4befe,
            subtext1: 0xbac2de, subtext0: 0xa6adc8,
            overlay2: 0x9399b2, overlay1: 0x7f849c, overlay0: 0x6c7086,
            surface2: 0x585b70, surface1: 0x45475a, surface0: 0x313244,
            mantle: 0x181825, crust: 0x11111b,
        }),
        // https://rosepinetheme.com/palette: love, gold, rose, pine, foam, iris; highlight
        // low/med/high as surfaces, muted and subtle as the overlays.
        theme!("rose-pine-main", "rose-pine", "Rosé Pine", "Main", true, 0x191724, 0xe0def4, {
            rosewater: 0xebbcba, flamingo: 0xebbcba, pink: 0xebbcba, mauve: 0xc4a7e7,
            red: 0xeb6f92, maroon: 0xeb6f92, peach: 0xf6c177, yellow: 0xf6c177,
            green: 0x31748f, teal: 0x31748f, sky: 0x9ccfd8, sapphire: 0x9ccfd8,
            blue: 0x9ccfd8, lavender: 0xc4a7e7,
            surface0: 0x26233a, surface1: 0x403d52, surface2: 0x524f67,
            overlay0: 0x6e6a86, overlay2: 0x908caa,
        }),
        theme!("rose-pine-moon", "rose-pine", "Rosé Pine Moon", "Moon", true, 0x232136, 0xe0def4, {
            rosewater: 0xea9a97, flamingo: 0xea9a97, pink: 0xea9a97, mauve: 0xc4a7e7,
            red: 0xeb6f92, maroon: 0xeb6f92, peach: 0xf6c177, yellow: 0xf6c177,
            green: 0x3e8fb0, teal: 0x3e8fb0, sky: 0x9ccfd8, sapphire: 0x9ccfd8,
            blue: 0x9ccfd8, lavender: 0xc4a7e7,
            surface0: 0x393552, surface1: 0x44415a, surface2: 0x56526e,
            overlay0: 0x6e6a86, overlay2: 0x908caa,
        }),
        theme!("rose-pine-dawn", "rose-pine", "Rosé Pine Dawn", "Dawn", false, 0xfaf4ed, 0x575279, {
            rosewater: 0xd7827e, flamingo: 0xd7827e, pink: 0xd7827e, mauve: 0x907aa9,
            red: 0xb4637a, maroon: 0xb4637a, peach: 0xea9d34, yellow: 0xea9d34,
            green: 0x286983, teal: 0x286983, sky: 0x56949f, sapphire: 0x56949f,
            blue: 0x56949f, lavender: 0x907aa9,
            surface0: 0xdfdad9, surface1: 0xcecacd,
            overlay0: 0x9893a5, overlay2: 0x797593,
        }),
        // https://github.com/folke/tokyonight.nvim/tree/main/lua/tokyonight/colors
        theme!("tokyonight-night", "tokyonight", "Tokyo Night", "Night", true, 0x1a1b26, 0xc0caf5, {
            rosewater: 0x7aa2f7, flamingo: 0x73daca, pink: 0xbb9af7, mauve: 0xbb9af7,
            red: 0xf7768e, maroon: 0xe0af68, peach: 0xff9e64, yellow: 0xe0af68,
            green: 0x9ece6a, teal: 0x1abc9c, sky: 0x89ddff, sapphire: 0x2ac3de,
            blue: 0x7aa2f7, lavender: 0x7dcfff,
            mantle: 0x16161e, crust: 0x0c0e14,
            surface0: 0x292e42, surface1: 0x3b4261, surface2: 0x414868,
            overlay0: 0x545c7e, overlay1: 0x737aa2, subtext0: 0xa9b1d6,
        }),
        theme!("tokyonight-storm", "tokyonight", "Tokyo Night Storm", "Storm", true, 0x24283b, 0xc0caf5, {
            rosewater: 0x7aa2f7, flamingo: 0x73daca, pink: 0xbb9af7, mauve: 0xbb9af7,
            red: 0xf7768e, maroon: 0xe0af68, peach: 0xff9e64, yellow: 0xe0af68,
            green: 0x9ece6a, teal: 0x1abc9c, sky: 0x89ddff, sapphire: 0x2ac3de,
            blue: 0x7aa2f7, lavender: 0x7dcfff,
            mantle: 0x1f2335, crust: 0x1b1e2d,
            surface0: 0x292e42, surface1: 0x3b4261, surface2: 0x414868,
            overlay0: 0x545c7e, overlay1: 0x737aa2, subtext0: 0xa9b1d6,
        }),
        theme!("tokyonight-moon", "tokyonight", "Tokyo Night Moon", "Moon", true, 0x222436, 0xc8d3f5, {
            rosewater: 0x82aaff, flamingo: 0x4fd6be, pink: 0xfca7ea, mauve: 0xc099ff,
            red: 0xff757f, maroon: 0xffc777, peach: 0xff966c, yellow: 0xffc777,
            green: 0xc3e88d, teal: 0x4fd6be, sky: 0x89ddff, sapphire: 0x65bcff,
            blue: 0x82aaff, lavender: 0x86e1fc,
            mantle: 0x1e2030, crust: 0x191b29,
            surface0: 0x2f334d, surface1: 0x3b4261, surface2: 0x444a73,
            overlay0: 0x545c7e, overlay1: 0x737aa2, overlay2: 0x828bb8,
        }),
        // Day is Night with lightness inverted upstream; these are its published values.
        theme!("tokyonight-day", "tokyonight", "Tokyo Night Day", "Day", false, 0xe1e2e7, 0x3760bf, {
            rosewater: 0x2e7de9, flamingo: 0x387068, pink: 0x118c74, mauve: 0x9854f1,
            red: 0xf52a65, maroon: 0x8c6c3e, peach: 0xb15c00, yellow: 0x8c6c3e,
            green: 0x587539, teal: 0x118c74, sky: 0x006a83, sapphire: 0x188092,
            blue: 0x2e7de9, lavender: 0x007197,
            surface0: 0xc4c8da, surface1: 0xa8aecb, surface2: 0xa1a6c5,
            subtext0: 0x6172b0,
        }),
        // https://draculatheme.com/spec
        theme!("dracula-classic", "dracula", "Dracula", "Dracula", true, 0x282a36, 0xf8f8f2, {
            rosewater: 0xf8f8f2, flamingo: 0x50fa7b, pink: 0xff79c6, mauve: 0xbd93f9,
            red: 0xff5555, maroon: 0xffb86c, peach: 0xffb86c, yellow: 0xf1fa8c,
            green: 0x50fa7b, teal: 0x8be9fd, sky: 0xff79c6, sapphire: 0x8be9fd,
            blue: 0x8be9fd, lavender: 0xbd93f9,
            mantle: 0x21222c, crust: 0x191a21,
            surface0: 0x343746, surface1: 0x44475a, overlay0: 0x6272a4,
        }),
        theme!("dracula-alucard", "dracula", "Alucard", "Alucard", false, 0xfffbeb, 0x1f1f1f, {
            rosewater: 0x1f1f1f, flamingo: 0x14710a, pink: 0x14710a, mauve: 0x644ac9,
            red: 0xcb3a2a, maroon: 0xa34d14, peach: 0xa34d14, yellow: 0x846e15,
            green: 0x14710a, teal: 0x036a96, sky: 0xa3144d, sapphire: 0x036a96,
            blue: 0x036a96, lavender: 0x644ac9,
            mantle: 0xefeddc, crust: 0xece9df,
            surface0: 0xdedccf, surface1: 0xcecdc0, surface2: 0xbcbab3,
        }),
        // https://www.nordtheme.com/docs/colors-and-palettes: Polar Night, Snow Storm, Frost, Aurora.
        theme!("nord-dark", "nord", "Nord", "Nord", true, 0x2e3440, 0xd8dee9, {
            rosewater: 0xd8dee9, flamingo: 0x8fbcbb, pink: 0xb48ead, mauve: 0x88c0d0,
            red: 0xbf616a, maroon: 0xd08770, peach: 0xb48ead, yellow: 0xebcb8b,
            green: 0xa3be8c, teal: 0x8fbcbb, sky: 0x81a1c1, sapphire: 0x88c0d0,
            blue: 0x81a1c1, lavender: 0x88c0d0,
            surface0: 0x3b4252, surface1: 0x434c5e, surface2: 0x4c566a,
        }),
        // https://ethanschoonover.com/solarized/
        theme!("solarized-dark", "solarized", "Solarized Dark", "Dark", true, 0x002b36, 0x839496, {
            rosewater: 0x93a1a1, flamingo: 0xd33682, pink: 0xd33682, mauve: 0x6c71c4,
            red: 0xdc322f, maroon: 0xcb4b16, peach: 0xcb4b16, yellow: 0xb58900,
            green: 0x859900, teal: 0x2aa198, sky: 0x2aa198, sapphire: 0x2aa198,
            blue: 0x268bd2, lavender: 0x268bd2,
            surface0: 0x073642, overlay1: 0x586e75,
        }),
        theme!("solarized-light", "solarized", "Solarized Light", "Light", false, 0xfdf6e3, 0x657b83, {
            rosewater: 0x586e75, flamingo: 0xd33682, pink: 0xd33682, mauve: 0x6c71c4,
            red: 0xdc322f, maroon: 0xcb4b16, peach: 0xcb4b16, yellow: 0xb58900,
            green: 0x859900, teal: 0x2aa198, sky: 0x2aa198, sapphire: 0x2aa198,
            blue: 0x268bd2, lavender: 0x268bd2,
            surface0: 0xeee8d5, overlay1: 0x93a1a1,
        }),
        // https://github.com/chriskempson/tomorrow-theme
        theme!("tomorrow-light", "tomorrow", "Tomorrow", "Tomorrow", false, 0xffffff, 0x4d4d4c, {
            rosewater: 0x4d4d4c, flamingo: 0x3e999f, pink: 0x3e999f, mauve: 0x8959a8,
            red: 0xc82829, maroon: 0xf5871f, peach: 0xf5871f, yellow: 0xeab700,
            green: 0x718c00, teal: 0x3e999f, sky: 0x3e999f, sapphire: 0x3e999f,
            blue: 0x4271ae, lavender: 0x4271ae,
            surface0: 0xd6d6d6,
        }),
        theme!("tomorrow-night", "tomorrow", "Tomorrow Night", "Night", true, 0x1d1f21, 0xc5c8c6, {
            rosewater: 0xc5c8c6, flamingo: 0x8abeb7, pink: 0x8abeb7, mauve: 0xb294bb,
            red: 0xcc6666, maroon: 0xde935f, peach: 0xde935f, yellow: 0xf0c674,
            green: 0xb5bd68, teal: 0x8abeb7, sky: 0x8abeb7, sapphire: 0x8abeb7,
            blue: 0x81a2be, lavender: 0x81a2be,
            surface0: 0x282a2e, surface1: 0x373b41,
        }),
        theme!("tomorrow-night-eighties", "tomorrow", "Tomorrow Night Eighties", "Night Eighties", true, 0x2d2d2d, 0xcccccc, {
            rosewater: 0xcccccc, flamingo: 0x66cccc, pink: 0x66cccc, mauve: 0xcc99cc,
            red: 0xf2777a, maroon: 0xf99157, peach: 0xf99157, yellow: 0xffcc66,
            green: 0x99cc99, teal: 0x66cccc, sky: 0x66cccc, sapphire: 0x66cccc,
            blue: 0x6699cc, lavender: 0x6699cc,
            surface0: 0x393939, surface1: 0x515151,
        }),
        theme!("tomorrow-night-blue", "tomorrow", "Tomorrow Night Blue", "Night Blue", true, 0x002451, 0xffffff, {
            rosewater: 0xffffff, flamingo: 0x99ffff, pink: 0x99ffff, mauve: 0xebbbff,
            red: 0xff9da4, maroon: 0xffc58f, peach: 0xffc58f, yellow: 0xffeead,
            green: 0xd1f1a9, teal: 0x99ffff, sky: 0x99ffff, sapphire: 0x99ffff,
            blue: 0xbbdaff, lavender: 0xbbdaff,
            surface0: 0x00346e, surface1: 0x003f8e,
        }),
        theme!("tomorrow-night-bright", "tomorrow", "Tomorrow Night Bright", "Night Bright", true, 0x000000, 0xeaeaea, {
            rosewater: 0xeaeaea, flamingo: 0x70c0b1, pink: 0x70c0b1, mauve: 0xc397d8,
            red: 0xd54e53, maroon: 0xe78c45, peach: 0xe78c45, yellow: 0xe7c547,
            green: 0xb9ca4a, teal: 0x70c0b1, sky: 0x70c0b1, sapphire: 0x70c0b1,
            blue: 0x7aa6da, lavender: 0x7aa6da,
            surface1: 0x2a2a2a, surface2: 0x424242,
        }),
        // https://github.com/cocopon/iceberg.vim/blob/master/colors/iceberg.vim
        theme!("iceberg-dark", "iceberg", "Iceberg Dark", "Dark", true, 0x161821, 0xc6c8d1, {
            rosewater: 0xc6c8d1, flamingo: 0x89b8c2, pink: 0x89b8c2, mauve: 0x84a0c6,
            red: 0xe27878, maroon: 0xe2a478, peach: 0xa093c7, yellow: 0xe2a478,
            green: 0xb4be82, teal: 0x89b8c2, sky: 0x89b8c2, sapphire: 0x89b8c2,
            blue: 0x84a0c6, lavender: 0xa093c7,
            surface0: 0x272c42, surface1: 0x3d425b, surface2: 0x444b71, overlay0: 0x6b7089,
        }),
        theme!("iceberg-light", "iceberg", "Iceberg Light", "Light", false, 0xe8e9ec, 0x33374c, {
            rosewater: 0x33374c, flamingo: 0x3f83a6, pink: 0x3f83a6, mauve: 0x2d539e,
            red: 0xcc517a, maroon: 0xc57339, peach: 0x7759b4, yellow: 0xc57339,
            green: 0x668e3d, teal: 0x3f83a6, sky: 0x3f83a6, sapphire: 0x3f83a6,
            blue: 0x2d539e, lavender: 0x7759b4,
            surface0: 0xc9cdd7, overlay0: 0x8389a3,
        }),
        // https://github.com/sonph/onehalf
        theme!("onehalf-dark", "onehalf", "One Half Dark", "Dark", true, 0x282c34, 0xdcdfe4, {
            rosewater: 0xa3b3cc, flamingo: 0x98c379, pink: 0x98c379, mauve: 0xc678dd,
            red: 0xe06c75, maroon: 0xe06c75, peach: 0xe5c07b, yellow: 0xe5c07b,
            green: 0x98c379, teal: 0x56b6c2, sky: 0x56b6c2, sapphire: 0x56b6c2,
            blue: 0x61afef, lavender: 0x61afef,
            surface0: 0x313640, surface1: 0x474e5d,
        }),
        theme!("onehalf-light", "onehalf", "One Half Light", "Light", false, 0xfafafa, 0x383a42, {
            rosewater: 0x383a42, flamingo: 0x50a14f, pink: 0x50a14f, mauve: 0xa626a4,
            red: 0xe45649, maroon: 0xe45649, peach: 0xc18401, yellow: 0xc18401,
            green: 0x50a14f, teal: 0x0997b3, sky: 0x0997b3, sapphire: 0x0997b3,
            blue: 0x0184bc, lavender: 0x0184bc,
            overlay0: 0xa0a1a7,
        }),
    ]
});

/// Every theme variant, grouped by family in [`FAMILIES`] order.
pub fn all() -> &'static [Flavor] { &THEMES }

/// The variant called `name` (case-insensitive).
pub fn by_name(name: &str) -> Option<&'static Flavor> {
    all().iter().find(|f| f.name.eq_ignore_ascii_case(name))
}

fn variant(name: &str) -> &'static Flavor {
    by_name(name).unwrap_or_else(|| panic!("unknown theme {name}"))
}

pub fn latte() -> &'static Flavor { variant("catppuccin-latte") }
pub fn frappe() -> &'static Flavor { variant("catppuccin-frappe") }
pub fn macchiato() -> &'static Flavor { variant("catppuccin-macchiato") }
pub fn mocha() -> &'static Flavor { variant("catppuccin-mocha") }

pub fn family(id: &str) -> Option<&'static Family> {
    FAMILIES.iter().find(|f| f.id == id)
}

/// What a theme setting draws with: a variant id is that variant; a family id follows the system
/// between its dark and light variants; anything else is the default.
pub fn resolve(id: &str, system_dark: bool) -> &'static Flavor {
    if let Some(f) = by_name(id) {
        return f;
    }
    let fam = family(id).unwrap_or(&FAMILIES[0]);
    match fam.light {
        Some(light) if !system_dark => variant(light),
        _ => variant(fam.dark),
    }
}

/// Mocha when `dark`, Latte otherwise: the default theme.
pub fn flavor(dark: bool) -> &'static Flavor { resolve(DEFAULT, dark) }

/// The appearance a theme setting pins the window to: `None` when it follows the system.
pub fn fixed_dark(id: &str) -> Option<bool> {
    match by_name(id) {
        Some(f) => Some(f.dark),
        None => match family(id).unwrap_or(&FAMILIES[0]).light {
            Some(_) => None,
            None => Some(true),
        },
    }
}

/// One option of the theme setting.
#[derive(Clone, Copy, Debug)]
pub enum Choice {
    /// A family's dark and light variants, following the system.
    Auto(&'static Family),
    Fixed(&'static Flavor),
}

impl Choice {
    /// The value stored in settings.
    pub fn id(self) -> &'static str {
        match self {
            Choice::Auto(fam) => fam.id,
            Choice::Fixed(f) => f.name,
        }
    }

    pub fn family(self) -> &'static Family {
        match self {
            Choice::Auto(fam) => fam,
            Choice::Fixed(f) => family(f.family).expect("variant's family is listed"),
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Choice::Auto(fam) => fam.name,
            Choice::Fixed(f) => f.title,
        }
    }

    /// The name within its family, for a card under the family's heading.
    pub fn short(self) -> &'static str {
        match self {
            Choice::Auto(_) => "Auto",
            Choice::Fixed(f) => f.variant,
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Choice::Auto(_) => "Follows system",
            Choice::Fixed(f) if f.dark => "Dark",
            Choice::Fixed(_) => "Light",
        }
    }

    /// The variants a swatch shows: dark first, then light for [`Choice::Auto`].
    pub fn swatches(self) -> Vec<&'static Flavor> {
        match self {
            Choice::Auto(fam) => [Some(fam.dark), fam.light].into_iter().flatten().map(variant).collect(),
            Choice::Fixed(f) => vec![f],
        }
    }
}

/// Every option, by family: `Auto` (when it has light and dark variants), then each variant.
pub fn choices() -> Vec<Choice> {
    let mut out = Vec::new();
    for fam in FAMILIES {
        if fam.light.is_some() {
            out.push(Choice::Auto(fam));
        }
        out.extend(all().iter().filter(|f| f.family == fam.id).map(Choice::Fixed));
    }
    out
}

/// The setting's canonical id: itself when known, otherwise [`DEFAULT`].
pub fn canonical(id: &str) -> &'static str {
    by_name(id).map(|f| f.name).or_else(|| family(id).map(|f| f.id)).unwrap_or(DEFAULT)
}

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

/// Inline code's ink: the theme's warm accent for code spans.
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

    fn contrast(a: Color, b: Color) -> f32 {
        let (la, lb) = (a.luminance() + 0.05, b.luminance() + 0.05);
        la.max(lb) / la.min(lb)
    }

    fn lightness(c: Color) -> f32 { c.to_oklab()[0] }

    #[test]
    fn flavors_match_official_hex() {
        assert_eq!(rgb(mocha().base), "#1e1e2e");
        assert_eq!(rgb(mocha().mauve), "#cba6f7");
        assert_eq!(rgb(macchiato().crust), "#181926");
        assert_eq!(rgb(frappe().text), "#c6d0f5");
        assert_eq!(rgb(latte().base), "#eff1f5");
        assert_eq!(rgb(latte().blue), "#1e66f5");
        assert_eq!(rgb(variant("rose-pine-moon").base), "#232136");
        assert_eq!(rgb(variant("tokyonight-storm").blue), "#7aa2f7");
        assert_eq!(rgb(variant("dracula-classic").mauve), "#bd93f9");
        assert_eq!(rgb(variant("nord-dark").base), "#2e3440");
        assert_eq!(rgb(variant("solarized-light").base), "#fdf6e3");
    }

    #[test]
    fn darkness() {
        assert!(!latte().dark);
        assert!(frappe().dark && macchiato().dark && mocha().dark);
        assert!(std::ptr::eq(flavor(true), mocha()));
        assert!(std::ptr::eq(flavor(false), latte()));
        assert!(std::ptr::eq(by_name("Catppuccin-Mocha").unwrap(), mocha()));
    }

    #[test]
    fn every_family_lists_its_variants() {
        let mut ids: Vec<&str> = all().iter().map(|f| f.name).collect();
        ids.extend(FAMILIES.iter().map(|f| f.id));
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(unique.len(), ids.len(), "theme and family ids are distinct");
        for fam in FAMILIES {
            assert!(variant(fam.dark).dark, "{} dark", fam.id);
            assert_eq!(variant(fam.dark).family, fam.id);
            if let Some(light) = fam.light {
                assert!(!variant(light).dark, "{} light", fam.id);
                assert_eq!(variant(light).family, fam.id);
            }
        }
        for f in all() {
            assert!(family(f.family).is_some(), "{} has a family", f.name);
        }
        let grouped: Vec<&str> = choices().iter().filter_map(|c| match c { Choice::Fixed(f) => Some(f.name), _ => None }).collect();
        assert_eq!(grouped.len(), all().len(), "every variant is offered once");
    }

    #[test]
    fn every_theme_is_legible() {
        for f in all() {
            // Solarized's body text is 4.1:1 by design.
            assert!(contrast(f.text, f.base) >= 4.0, "{} text {:.2}", f.name, contrast(f.text, f.base));
            let accents = [
                ("rosewater", f.rosewater), ("flamingo", f.flamingo), ("pink", f.pink), ("mauve", f.mauve),
                ("red", f.red), ("maroon", f.maroon), ("peach", f.peach), ("yellow", f.yellow),
                ("green", f.green), ("teal", f.teal), ("sky", f.sky), ("sapphire", f.sapphire),
                ("blue", f.blue), ("lavender", f.lavender),
            ];
            for (role, c) in accents {
                assert!(contrast(c, f.base) >= 1.6, "{} {role} {:.2}", f.name, contrast(c, f.base));
            }
        }
    }

    #[test]
    fn neutrals_step_from_base_to_text() {
        for f in all() {
            let ramp = [
                f.base, f.surface0, f.surface1, f.surface2, f.overlay0, f.overlay1, f.overlay2, f.subtext0,
                f.subtext1, f.text,
            ];
            let l: Vec<f32> = ramp.iter().map(|&c| lightness(c)).collect();
            for w in l.windows(2) {
                let ok = if f.dark { w[1] > w[0] } else { w[1] < w[0] };
                assert!(ok, "{} neutrals out of order: {l:?}", f.name);
            }
            let (b, m, c) = (lightness(f.base), lightness(f.mantle), lightness(f.crust));
            assert!(c <= m + 1e-4 && m <= b + 1e-4, "{} mantle/crust darker than base: {b} {m} {c}", f.name);
        }
    }

    #[test]
    fn resolves_settings() {
        assert!(std::ptr::eq(resolve("catppuccin", true), mocha()));
        assert!(std::ptr::eq(resolve("catppuccin", false), latte()));
        assert_eq!(resolve("tokyonight", false).name, "tokyonight-day");
        assert_eq!(resolve("tokyonight-storm", false).name, "tokyonight-storm");
        assert_eq!(resolve("nord", false).name, "nord-dark");
        assert!(std::ptr::eq(resolve("", false), latte()));
        assert!(std::ptr::eq(resolve("no-such-theme", true), mocha()));
        assert_eq!(fixed_dark("catppuccin"), None);
        assert_eq!(fixed_dark("solarized-light"), Some(false));
        assert_eq!(fixed_dark("nord"), Some(true));
        assert_eq!(canonical("bogus"), DEFAULT);
        assert_eq!(canonical("iceberg-light"), "iceberg-light");
    }

    #[test]
    fn choices_label_variants_within_their_family() {
        let labels: Vec<(&str, &str)> = choices().iter().map(|c| (c.family().id, c.short())).collect();
        assert_eq!(labels[..5], [("catppuccin", "Auto"), ("catppuccin", "Latte"), ("catppuccin", "Frappé"), ("catppuccin", "Macchiato"), ("catppuccin", "Mocha")]);
        assert!(labels.contains(&("rose-pine", "Main")) && labels.contains(&("tokyonight", "Storm")));
        assert!(!labels.contains(&("nord", "Auto")), "Nord has no light variant to follow the system with");
        assert!(all().iter().all(|f| !f.variant.is_empty()));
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
    fn syntax_uses_theme_code_colours() {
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
