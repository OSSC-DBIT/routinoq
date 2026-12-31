//! Colours and glyphs. The first theme is the web dashboard's palette (crates/rdash/assets/style.css), the
//! second the world of the Berserker, the third for light terminals, and the last uses only the
//! terminal's own 16 colours, for one without true colour. After these come some that many people know from
//! their editor, and one with as much contrast as there is.
//!
//! What a colour means is the same in all of them: blue is download and the warm one is upload, only in
//! graphs and their keys; the colour of a box's icon only groups; green, yellow and red are for good, warning and
//! trouble, always with words next to them. Each download/upload pair was checked for colour blindness (distance at
//! least 11.7) and for contrast against its background. The brightest and darkest ends of the bars come closer (7.0
//! at the least), but there the place tells too: download is above the line and upload below it.

use ratatui::style::Color;

#[derive(Clone, Copy)]
pub struct Theme {
    pub name: &'static str,
    pub bg: Color,
    pub ink: Color,
    pub muted: Color,
    /// The boxes: there, but quiet. What a box is about is said by its icon's colour (`world`, `net`, `dev`, `sys`).
    pub line: Color,
    /// Grid lines and the selected row.
    pub faint: Color,
    /// The unlit part of a meter.
    pub off: Color,
    pub world: Color,
    pub net: Color,
    pub dev: Color,
    pub sys: Color,
    pub down: Color,
    pub up: Color,
    /// Bars get brighter with height: from, to.
    pub down_ramp: [Color; 2],
    pub up_ramp: [Color; 2],
    pub good: Color,
    pub warn: Color,
    pub bad: Color,
    pub on_bad: Color,
    /// The big name at the top: from, to.
    pub banner: [Color; 2],
}

const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const ROUTER: usize = 0;
pub const BERSERKER: usize = 1;
pub const TERMINAL: usize = 3;

pub static THEMES: [Theme; 10] = [
    Theme {
        name: "router",
        bg: rgb(0x0b0d13),
        ink: rgb(0xe3e7ef),
        muted: rgb(0x929bae),
        line: rgb(0x363e52),
        faint: rgb(0x1f2430),
        off: rgb(0x2d3446),
        world: rgb(0x4fb286),
        net: rgb(0x6c86f2),
        dev: rgb(0xd4709f),
        sys: rgb(0xc9b653),
        down: rgb(0x3f9bea),
        up: rgb(0xdb5fa6),
        down_ramp: [rgb(0x2a63c9), rgb(0x62d6fa)],
        up_ramp: [rgb(0xb03f92), rgb(0xff94cb)],
        good: rgb(0x5fd38d),
        warn: rgb(0xf0c040),
        bad: rgb(0xe5484d),
        on_bad: rgb(0xffffff),
        banner: [rgb(0x5fd38d), rgb(0x3f9bea)],
    },
    Theme {
        name: "berserker",
        bg: rgb(0x0a0709),
        ink: rgb(0xebe5df),
        muted: rgb(0x9f9390),
        line: rgb(0x4a373d),
        faint: rgb(0x261b1e),
        off: rgb(0x3a2b30),
        world: rgb(0xd0343c),
        net: rgb(0x8497bd),
        dev: rgb(0xc97339),
        sys: rgb(0xa8977f),
        down: rgb(0x6f8fd0),
        up: rgb(0xd9691e),
        down_ramp: [rgb(0x43578c), rgb(0xb4c8f5)],
        up_ramp: [rgb(0x9a4312), rgb(0xffb054)],
        good: rgb(0x86b46a),
        warn: rgb(0xf0c040),
        bad: rgb(0xe0242b),
        on_bad: rgb(0xffffff),
        banner: [rgb(0xff2b2b), rgb(0x6d1016)],
    },
    Theme {
        name: "paper",
        bg: rgb(0xf7f5ef),
        ink: rgb(0x1c2230),
        muted: rgb(0x5d6575),
        line: rgb(0xc4beac),
        faint: rgb(0xe3dfd3),
        off: rgb(0xcfcabb),
        world: rgb(0x2f7d56),
        net: rgb(0x4f63c4),
        dev: rgb(0xa34f78),
        sys: rgb(0x857726),
        down: rgb(0x1f6fc4),
        up: rgb(0xc2337f),
        down_ramp: [rgb(0x5a98dc), rgb(0x164f96)],
        up_ramp: [rgb(0xd873ab), rgb(0x9c1f61)],
        good: rgb(0x1b7f43),
        warn: rgb(0x8f5f00),
        bad: rgb(0xc62828),
        on_bad: rgb(0xffffff),
        banner: [rgb(0x2f7d56), rgb(0x1f6fc4)],
    },
    Theme {
        name: "terminal",
        bg: Color::Reset,
        ink: Color::Reset,
        muted: Color::DarkGray,
        line: Color::DarkGray,
        faint: Color::DarkGray,
        off: Color::DarkGray,
        world: Color::Green,
        net: Color::Blue,
        dev: Color::Magenta,
        sys: Color::Yellow,
        down: Color::Blue,
        up: Color::Magenta,
        down_ramp: [Color::Blue, Color::LightBlue],
        up_ramp: [Color::Magenta, Color::LightMagenta],
        good: Color::Green,
        warn: Color::Yellow,
        bad: Color::Red,
        on_bad: Color::White,
        banner: [Color::Green, Color::Cyan],
    },
    Theme {
        name: "nord",
        bg: rgb(0x2e3440),
        ink: rgb(0xeceff4),
        muted: rgb(0xabb4c4),
        line: rgb(0x56627a),
        faint: rgb(0x3b4252),
        off: rgb(0x4c566a),
        world: rgb(0xa3be8c),
        net: rgb(0x88a9d0),
        dev: rgb(0xc297ba),
        sys: rgb(0xebcb8b),
        down: rgb(0x88c0d0),
        up: rgb(0xe08f78),
        down_ramp: [rgb(0x5e81ac), rgb(0xa9dfee)],
        up_ramp: [rgb(0xb0604d), rgb(0xf7b39d)],
        good: rgb(0xa3be8c),
        warn: rgb(0xebcb8b),
        bad: rgb(0xe06c75),
        on_bad: rgb(0x20242c),
        banner: [rgb(0x8fbcbb), rgb(0x81a1c1)],
    },
    Theme {
        name: "gruvbox",
        bg: rgb(0x282828),
        ink: rgb(0xebdbb2),
        muted: rgb(0xb0a08c),
        line: rgb(0x5a514b),
        faint: rgb(0x3c3836),
        off: rgb(0x504945),
        world: rgb(0xb8bb26),
        net: rgb(0x83a598),
        dev: rgb(0xd3869b),
        sys: rgb(0xfabd2f),
        down: rgb(0x83b5a8),
        up: rgb(0xfe8019),
        down_ramp: [rgb(0x458588), rgb(0xa7dccd)],
        up_ramp: [rgb(0xb8530a), rgb(0xffa852)],
        good: rgb(0xb8bb26),
        warn: rgb(0xfabd2f),
        bad: rgb(0xfb5c4a),
        on_bad: rgb(0x1d2021),
        banner: [rgb(0xfabd2f), rgb(0xfe8019)],
    },
    Theme {
        name: "dracula",
        bg: rgb(0x282a36),
        ink: rgb(0xf8f8f2),
        muted: rgb(0xa9b2d0),
        line: rgb(0x555a75),
        faint: rgb(0x373a4b),
        off: rgb(0x4a4d63),
        world: rgb(0x50fa7b),
        net: rgb(0xbd93f9),
        dev: rgb(0xff79c6),
        sys: rgb(0xf1fa8c),
        down: rgb(0x8be9fd),
        up: rgb(0xff79c6),
        down_ramp: [rgb(0x4a9fc4), rgb(0xa8f1ff)],
        up_ramp: [rgb(0xb8478a), rgb(0xff9fd6)],
        good: rgb(0x50fa7b),
        warn: rgb(0xf1fa8c),
        bad: rgb(0xff6464),
        on_bad: rgb(0x1c1d26),
        banner: [rgb(0xbd93f9), rgb(0xff79c6)],
    },
    Theme {
        name: "mocha",
        bg: rgb(0x1e1e2e),
        ink: rgb(0xcdd6f4),
        muted: rgb(0xa6adc8),
        line: rgb(0x4b4d64),
        faint: rgb(0x313244),
        off: rgb(0x45475a),
        world: rgb(0xa6e3a1),
        net: rgb(0x89b4fa),
        dev: rgb(0xf5c2e7),
        sys: rgb(0xf9e2af),
        down: rgb(0x89b4fa),
        up: rgb(0xfab387),
        down_ramp: [rgb(0x4f76c0), rgb(0xa9caff)],
        up_ramp: [rgb(0xc0744a), rgb(0xffc8a4)],
        good: rgb(0xa6e3a1),
        warn: rgb(0xf9e2af),
        bad: rgb(0xf38ba8),
        on_bad: rgb(0x1e1e2e),
        banner: [rgb(0xcba6f7), rgb(0x89b4fa)],
    },
    Theme {
        name: "tokyo",
        bg: rgb(0x1a1b26),
        ink: rgb(0xc0caf5),
        muted: rgb(0x9aa5ce),
        line: rgb(0x414868),
        faint: rgb(0x292e42),
        off: rgb(0x3b4261),
        world: rgb(0x9ece6a),
        net: rgb(0x7aa2f7),
        dev: rgb(0xbb9af7),
        sys: rgb(0xe0af68),
        down: rgb(0x7dcfff),
        up: rgb(0xff9e64),
        down_ramp: [rgb(0x3d7ab8), rgb(0xa4ddff)],
        up_ramp: [rgb(0xc06030), rgb(0xffbd92)],
        good: rgb(0x9ece6a),
        warn: rgb(0xe0af68),
        bad: rgb(0xf7768e),
        on_bad: rgb(0x16161e),
        banner: [rgb(0x7aa2f7), rgb(0xbb9af7)],
    },
    Theme {
        name: "contrast",
        bg: rgb(0x000000),
        ink: rgb(0xffffff),
        muted: rgb(0xd0d0d0),
        line: rgb(0x9a9a9a),
        faint: rgb(0x383838),
        off: rgb(0x5a5a5a),
        world: rgb(0x3dff9e),
        net: rgb(0x6cb8ff),
        dev: rgb(0xff9ade),
        sys: rgb(0xffe14d),
        down: rgb(0x4db8ff),
        up: rgb(0xffa21f),
        down_ramp: [rgb(0x2b86d6), rgb(0x8fd4ff)],
        up_ramp: [rgb(0xd67c00), rgb(0xffc56e)],
        good: rgb(0x3dff9e),
        warn: rgb(0xffe100),
        bad: rgb(0xff6b6b),
        on_bad: rgb(0x000000),
        banner: [rgb(0xffffff), rgb(0x4db8ff)],
    },
];

/// A colour of the theme that can be replaced by one's own.
pub struct Role {
    pub name: &'static str,
    set: fn(&mut Theme, Color),
}

pub static ROLES: [Role; 15] = [
    Role { name: "background", set: |t, c| t.bg = c },
    Role { name: "text", set: |t, c| t.ink = c },
    Role { name: "quiet", set: |t, c| t.muted = c },
    Role { name: "boxes", set: |t, c| t.line = c },
    Role { name: "chosen", set: |t, c| t.faint = c },
    Role { name: "unlit", set: |t, c| t.off = c },
    // the bars go from a darker to a brighter one of the same kind
    Role { name: "download", set: |t, c| (t.down, t.down_ramp) = (c, around(c)) },
    Role { name: "upload", set: |t, c| (t.up, t.up_ramp) = (c, around(c)) },
    Role { name: "good", set: |t, c| t.good = c },
    Role { name: "warning", set: |t, c| t.warn = c },
    Role { name: "bad", set: |t, c| (t.bad, t.on_bad) = (c, against(c)) },
    Role { name: "internet", set: |t, c| t.net = c },
    Role { name: "devices", set: |t, c| t.dev = c },
    Role { name: "services", set: |t, c| t.world = c },
    Role { name: "router", set: |t, c| (t.sys, t.banner) = (c, [c, c]) },
];

fn around(c: Color) -> [Color; 2] {
    [mix(c, Color::Rgb(0, 0, 0), 0.3), mix(c, Color::Rgb(255, 255, 255), 0.35)]
}

/// Black or white, whichever can be read on it.
fn against(c: Color) -> Color {
    if light(c) > 0.18 { Color::Rgb(0, 0, 0) } else { Color::Rgb(255, 255, 255) }
}

/// How bright a colour is (WCAG's relative luminance, 0 to 1).
fn light(c: Color) -> f64 {
    let Color::Rgb(r, g, b) = c else { return 0.0 };
    let part = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
}

/// The colour `k` (0..=1) of the way from `a` to `b`; named colours cannot be mixed, so the nearer one.
pub fn mix(a: Color, b: Color, k: f64) -> Color {
    let k = k.clamp(0.0, 1.0);
    match (a, b) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            let m = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * k).round() as u8;
            Color::Rgb(m(ar, br), m(ag, bg), m(ab, bb))
        }
        _ if k < 0.5 => a,
        _ => b,
    }
}

impl Theme {
    /// With some colours of one's own.
    pub fn with(mut self, own: &[(&'static Role, Color)]) -> Theme {
        own.iter().for_each(|(r, c)| (r.set)(&mut self, *c));
        self
    }

    /// btop's meter: green, then yellow, then red; `k` is how far along the meter.
    pub fn heat(&self, k: f64) -> Color {
        if k < 0.6 { mix(self.good, self.warn, k / 0.6) } else { mix(self.warn, self.bad, (k - 0.6) / 0.4) }
    }
}

// ------------------------------------------------------------------ glyphs

/// What the terminal's font can show. It cannot be asked, least of all over SSH, so it is a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyphs {
    /// Icons from a Nerd Font, braille graphs, round boxes.
    Nerd,
    /// The same without the icons.
    Unicode,
    /// Nothing but ASCII (see `ascii`).
    Ascii,
}

#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Router,
    Internet,
    Devices,
    History,
    Services,
    Wifi,
    Ads,
    Dns,
    Vpn,
    Speed,
    Cpu,
    Memory,
    Temp,
    Pause,
    Tux,
    Settings,
}

impl Glyphs {
    /// The icon and two spaces (many are drawn two cells wide, over the first of them), or nothing. Only glyphs that have the same code in every Nerd Font version
    /// (the Font Awesome 4 block).
    pub fn icon(self, i: Icon) -> &'static str {
        if self != Glyphs::Nerd {
            return "";
        }
        match i {
            Icon::Router => "\u{f233}  ",
            Icon::Internet => "\u{f0ac}  ",
            Icon::Devices => "\u{f109}  ",
            Icon::History => "\u{f1da}  ",
            Icon::Services => "\u{f013}  ",
            Icon::Wifi => "\u{f1eb}  ",
            Icon::Ads => "\u{f132}  ",
            Icon::Dns => "\u{f002}  ",
            Icon::Vpn => "\u{f023}  ",
            Icon::Speed => "\u{f0e4}  ",
            Icon::Cpu => "\u{f085}  ",
            Icon::Memory => "\u{f2db}  ",
            Icon::Temp => "\u{f2c9}  ",
            Icon::Pause => "\u{f04c}  ",
            Icon::Tux => "\u{f17c}  ",
            Icon::Settings => "\u{f1de}  ",
        }
    }
}

/// One cell of the finished screen in ASCII. Done last, on every cell, so nothing can be forgotten; a
/// network name in another script becomes question marks.
pub fn ascii(symbol: &str) -> char {
    let Some(c) = symbol.chars().next() else { return ' ' };
    match c {
        ' '..='~' => c,
        '─' => '-',
        '│' => '|',
        '╭' | '╮' | '╰' | '╯' | '├' | '┤' | '┬' | '┴' | '┌' | '┐' | '└' | '┘' | '╔' | '╗' | '╚' | '╝' | '┏' | '┓' | '┗' | '┛' => '+',
        '═' => '=',
        '║' | '┃' => '|',
        '\u{2800}'..='\u{28ff}' => match (c as u32 & 0xff).count_ones() {
            0 => ' ',
            1..=2 => '.',
            3..=5 => ':',
            _ => '#',
        },
        '▁' | '▂' => '.',
        '▃' | '▄' | '▅' => ':',
        '▆' | '▇' | '█' | '━' => '#',
        '▀' => '"',
        '↓' => 'v',
        '↑' => '^',
        '←' => '<',
        '→' => '>',
        '●' => '*',
        '▲' => '!',
        '▼' => 'v',
        '▶' | '›' => '>',
        '–' | '·' => '-',
        '…' => '.',
        '°' => ' ',
        _ => '?',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_mix_or_pick_the_nearer() {
        assert_eq!(mix(rgb(0x000000), rgb(0xff8000), 0.5), rgb(0x804000));
        assert_eq!(mix(Color::Blue, Color::LightBlue, 0.4), Color::Blue);
        assert_eq!(mix(Color::Blue, Color::LightBlue, 0.6), Color::LightBlue);
        let t = &THEMES[ROUTER];
        assert_eq!((t.heat(0.0), t.heat(0.6), t.heat(1.0)), (t.good, t.warn, t.bad));
    }

    #[test]
    fn themes_have_the_indexes_the_code_uses() {
        assert_eq!([ROUTER, BERSERKER, TERMINAL].map(|i| THEMES[i].name), ["router", "berserker", "terminal"]);
    }

    /// Everything can be read in every theme, and what is next to each other can be told apart.
    #[test]
    fn every_theme_can_be_read() {
        let contrast = |a, b| {
            let (a, b) = (light(a) + 0.05, light(b) + 0.05);
            if a > b { a / b } else { b / a }
        };
        for t in THEMES.iter().filter(|t| t.bg != Color::Reset) {
            for (what, c, least) in [("ink", t.ink, 7.0), ("muted", t.muted, 4.5), ("good", t.good, 4.5), ("warn", t.warn, 4.5), ("bad", t.bad, 3.0), ("down", t.down, 3.0), ("up", t.up, 3.0), ("net", t.net, 3.0), ("line", t.line, 1.5), ("off", t.off, 1.25)] {
                assert!(contrast(c, t.bg) >= least, "{}: {what} has {:.2}", t.name, contrast(c, t.bg));
            }
            assert!(contrast(t.ink, t.faint) >= 6.0 && contrast(t.muted, t.faint) >= 3.0, "{}: the chosen row: {:.1} {:.1}", t.name, contrast(t.ink, t.faint), contrast(t.muted, t.faint));
            assert!(contrast(t.on_bad, t.bad) >= 3.5, "{}: on_bad {:.2}", t.name, contrast(t.on_bad, t.bad));
            assert!(contrast(t.bg, t.net) >= 3.0, "{}: the open tab", t.name);
        }
    }

    #[test]
    fn colours_of_ones_own() {
        let role = |n| ROLES.iter().find(|r| r.name == n).unwrap();
        let t = THEMES[ROUTER].with(&[(role("download"), rgb(0x808080)), (role("bad"), rgb(0xffff00))]);
        assert_eq!((t.down, t.down_ramp[0], t.on_bad, t.up), (rgb(0x808080), rgb(0x5a5a5a), rgb(0), THEMES[ROUTER].up));
        assert_eq!(against(rgb(0x800000)), rgb(0xffffff));
    }
}
