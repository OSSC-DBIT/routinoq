//! Tux and everything around him as rows of colour letters, and what makes pictures of them.

use super::canvas::{Canvas, Rgba, hex, round};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::LazyLock;

/// The colours by their letters.
pub const fn c(letter: char) -> Rgba {
    hex(match letter {
        'K' => 0x11141c,
        'D' => 0x465066,
        'W' => 0xf4f6fa,
        'G' => 0xaeb7c6,
        'O' => 0xff9d2e,
        'Y' => 0xf0c040,
        'R' => 0xee5a5f,
        'P' => 0xffa3b5,
        'B' => 0x4db5f5,
        'b' => 0x2a63c9,
        'U' => 0xee72b6,
        'T' => 0x177f86,
        't' => 0x0d5257,
        'N' => 0xa8652f,
        'n' => 0x6b3d1c,
        'S' => 0x8d97aa,
        's' => 0x475064,
        'L' => 0x5fd38d,
        'M' => 0xb57bf2,
        'E' => 0xffe9b8,
        'q' => 0x8a1f25,
        'e' => 0x43090f,
        'z' => 0x5b2f2d,
        'Z' => 0x87524a,
        _ => return [0; 4],
    })
}
pub const BG: Rgba = hex(0x0b0d13);
pub const TOWN: Rgba = hex(0x131721);
pub const LINE: Rgba = hex(0x2b3243);
pub const LABEL: Rgba = hex(0x929bae);

/// Rows of letters to a small picture, one pixel of room around it; with `outline` a line of that colour runs
/// around the figure.
fn sprite<S: AsRef<str>>(rows: &[S], outline: Option<Rgba>) -> Canvas {
    let rows: Vec<Vec<Rgba>> = rows.iter().map(|r| r.as_ref().chars().map(c).collect()).collect();
    let (w, h) = (rows.iter().map(Vec::len).max().unwrap_or(0) as i32, rows.len() as i32);
    let mut g = Canvas::new(w as usize + 2, h as usize + 2);
    let on = |x: i32, y: i32| y >= 0 && x >= 0 && rows.get(y as usize).and_then(|r| r.get(x as usize)).is_some_and(|p| p[3] > 0);
    for y in -1..=h {
        for x in -1..=w {
            let at = (f64::from(x + 1), f64::from(y + 1));
            if on(x, y) {
                g.fill(rows[y as usize][x as usize], at.0, at.1, 1.0, 1.0);
            } else if let Some(o) = outline.filter(|_| on(x - 1, y) || on(x + 1, y) || on(x, y - 1) || on(x, y + 1)) {
                g.fill(o, at.0, at.1, 1.0, 1.0);
            }
        }
    }
    g
}

/// A 3 by 5 alphabet for the signs in the world.
fn letter(ch: char) -> &'static str {
    match ch {
        'A' => "010101111101101",
        'B' => "110101110101110",
        'C' => "011100100100011",
        'D' => "110101101101110",
        'E' => "111100110100111",
        'F' => "111100110100100",
        'G' => "011100101101011",
        'H' => "101101111101101",
        'I' => "111010010010111",
        'K' => "101101110101101",
        'L' => "100100100100111",
        'M' => "101111111101101",
        'N' => "110101101101101",
        'O' => "010101101101010",
        'P' => "110101110100100",
        'R' => "110101110101101",
        'S' => "011100010001110",
        'T' => "111010010010010",
        'U' => "101101101101111",
        'V' => "101101101101010",
        'W' => "101101111111101",
        'X' => "101101010101101",
        'Y' => "101101010010010",
        'Z' => "111001010100111",
        '0' => "111101101101111",
        '1' => "010110010010111",
        '2' => "110001010100111",
        '3' => "110001010001110",
        '4' => "101101111001001",
        '5' => "111100110001110",
        '6' => "011100111101111",
        '7' => "111001010010010",
        '8' => "111101111101111",
        '9' => "111101111001110",
        '+' => "000010111010000",
        '!' => "010010010000010",
        '?' => "110001010000010",
        '-' => "000000111000000",
        _ => "",
    }
}
pub fn wide(s: &str) -> f64 {
    s.chars().count() as f64 * 4.0 - 1.0
}
pub fn sign(g: &mut Canvas, s: &str, x: f64, y: f64, colour: Rgba) {
    for (i, ch) in s.chars().enumerate() {
        for (n, b) in letter(ch).bytes().enumerate() {
            if b == b'1' {
                g.fill(colour, round(x) + (i * 4 + n % 3) as f64, round(y) + (n / 3) as f64, 1.0, 1.0);
            }
        }
    }
}

// ------------------------------------------------------------------ Tux: a body, eyes, feet and two flippers

const FRONT: &[&str] = &[
    ".....KKKKKK.....",
    "....KKKKKKKK....",
    "...KKKKKKKKKK...",
    "...KKKKKKKKKK...",
    "...KKKKKKKKKK...",
    "...KKKKKKKKKK...",
    "...KKYYYYYYKK...",
    "...KKOOOOOOKK...",
    "....KWOOOOWK....",
    "...KKWWWWWWKK...",
    "..KKWWWWWWWWKK..",
    "..KWWWWWWWWWWK..",
    "..KWWWWWWWWWWK..",
    "..KWWWWWWWWWWK..",
    "..KKWWWWWWWWKK..",
    "...KKWWWWWWKK...",
];
const SIDE: &[&str] = &[
    "......KKKKK.....",
    "....KKKKKKKK....",
    "....KKKKKKKKK...",
    "....KKKKKKKKK...",
    "....KKKKKKKKK...",
    "....KKKKKKKKK...",
    "....KKKKKKYYYY..",
    "....KKKKKKOOOOO.",
    ".....KKKKWWOO...",
    "....KKKKWWWWK...",
    "...KKKKWWWWWWK..",
    "...KKKKWWWWWWK..",
    "..KKKKKWWWWWWK..",
    "..KKKKKWWWWWWK..",
    ".KKKKKKWWWWWKK..",
    ".KK.KKKKWWWKK...",
];
/// Three rows of three, put on the face at rows 3 to 5.
fn eyes(name: &str) -> &'static [&'static str] {
    match name {
        "shut" => &["KKK", "KKK", "WWW"],
        "happy" => &["KWK", "WKW", "KKK"],
        "dizzy" => &["WKW", "KWK", "WKW"],
        "left" => &["WWW", "KWW", "WWW"],
        "right" => &["WWW", "WWK", "WWW"],
        "up" => &["WKW", "WWW", "WWW"],
        "none" => &["KKK", "KKK", "KKK"],
        _ => &["WWW", "WKW", "WWW"],
    }
}
/// Two rows under the body.
fn feet(name: &str) -> &'static [&'static str] {
    match name {
        "a" => &["....OOO...OOO...", "...OOOO...OOOO.."],
        "b" => &["......OOOO......", "......OOOOO....."],
        "left" => &["..OOOOK..K......", ".OOOOOO...OOOOO."],
        "right" => &["......K..KOOOO..", ".OOOOO...OOOOOO."],
        "tuck" => &["...OOOO..OOOO...", "................"],
        _ => &["..OOOOK..KOOOO..", ".OOOOOO..OOOOOO."],
    }
}
/// Flipper pixels for the left side of the front view (the right one is mirrored).
fn flipper(name: &str) -> &'static [(i32, i32)] {
    match name {
        "up" => &[(1, 10), (0, 10), (1, 9), (0, 9), (-1, 9), (0, 8), (-1, 8), (-1, 7), (-2, 7), (-2, 6)],
        "out" => &[(1, 10), (0, 10), (-1, 10), (-2, 10), (1, 11), (0, 11), (-1, 11), (-2, 9)],
        "none" => &[],
        "hold" => &[(1, 10), (1, 11), (2, 12), (3, 12), (4, 13), (5, 13), (1, 12)],
        _ => &[(1, 10), (1, 11), (0, 11), (0, 12), (1, 12), (0, 13), (1, 13), (0, 14)],
    }
}
/// The one flipper that is seen from the side.
fn swing(name: &str) -> &'static [(i32, i32)] {
    match name {
        "back" => &[(6, 10), (5, 11), (4, 12), (4, 13)],
        "fore" => &[(7, 10), (8, 10), (8, 11), (9, 11), (9, 12), (10, 12), (10, 13)],
        _ => &[(6, 10), (6, 11), (6, 12), (6, 13)],
    }
}

/// Tux's other forms: hair, from four rows above the head.
fn hair(form: &str) -> &'static [&'static str] {
    match form {
        "white" => &[".......WW.......", ".....W.WWW.W....", "....WW.WWWWW....", "....WWWWWWWW...."],
        "gold" => &["...Y....YY......", "...YY..YYY..Y...", "..YYY.YYYY.YY...", "..YYYYYYYYYYY..Y", ".YYYOYYYYOYYYYY.", "..YYYYOYYYYYYY..", "...YOYYOYYOYY..."],
        "blind" => &["...W...WW..W....", "..WW..WWW.WW.W..", "..WWWWWWWWWWWW..", ".WWWWGWWWWGWWWW.", ".WWWGWWWWWGWWWW.", "..WWGWWGWWWGWW..", "..WG.WWG.WG.GW..", "...ssssssssss...", "...sSSSSSSSSs...", "...ssssssssss..."],
        "gojo" => &["...W...WW..W....", "..WW..WWW.WW.W..", "..WWWWWWWWWWWW..", ".WWWWGWWWWGWWWW.", ".WWWGWWWWWGWWWW.", "..WWGWWGWWWGWW..", "..WG.WWG.WG.GW.."],
        "instinct" => &["...W....WW......", "...WW..WWW..W...", "..WWW.WWWW.WW...", "..WWWWWWWWWWW..W", ".WWWSWWWWSWWWWW.", "..WWWWSWWWWWWW..", "...WSWWSWWSWW..."],
        "guts" => &["....K....K......", "...KK.K.KK.K....", "...KKKKKKKKK.K..", "..KKKKKKKKKKKK..", "...KKKWWKKKKKK..", "...KKKKWWKKKK..."],
        _ => &[],
    }
}
/// Their eyes, where they are not the usual ones.
fn form_eyes(form: &str, eyes: &str) -> Option<&'static [&'static str]> {
    Some(match (form, eyes) {
        ("white", "open") => &[".R.", "RKR", ".R."],
        ("white", "shut") => &["...", "...", "KKK"],
        ("white", "happy") => &[".K.", "K.K", "..."],
        ("gojo", "open") => &["BBB", "BWB", "BBB"],
        ("instinct", "open") => &["SSS", "SWS", "SSS"],
        ("guts", "open") => &["KKK", "WWK", "KRW"],
        ("guts", "shut") => &["KKK", "KKK", "WWK"],
        ("monarch", "open") => &["B..", "WBB", "..."],
        ("soldier", "open") => &["B..", "BBB", "..."],
        _ => return None,
    })
}

// ------------------------------------------------------------------ things

const THINGS: &[(&str, &[&str])] = &[
    ("server", &[
        "ssssssssssssssss",
        "sSSSSSSSSSSSSSSs",
        "sKKKKKKKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKKKKKKKKKKKKKKs",
        "sSSSSSSSSSSSSSSs",
        "sKKKKKKKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKKKKKKKKKKKKKKs",
        "sSSSSSSSSSSSSSSs",
        "sKKKKKKKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKKKKKKKKKKKKKKs",
        "sSSSSSSSSSSSSSSs",
        "sKKKKKKKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKKKKKKKKKKKKKKs",
        "sSSSSSSSSSSSSSSs",
        "sKKKKKKKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKssKssKKKKKKKKs",
        "sKKKKKKKKKKKKKKs",
        "sSSSSSSSSSSSSSSs",
        "ssssssssssssssss",
        ".ss..........ss.",
    ]),
    ("board", &[
        "......................s...",
        "......................s...",
        "......................s...",
        "......................s...",
        "TTTTTTTTTTTTTTTTTTTTTTsTTT",
        "TtTTTTTTTTTTTTTTTTTTTsssTT",
        "TTKKKKKKKKKKKKKKKTTTTTTTTT",
        "TTKKKKKKKKKKKKKKKTTKKKKKTT",
        "TTKKKKKKKKKKKKKKKTTKSSSKTT",
        "SSKKKKKKKKKKKKKKKTTKSSSKTT",
        "SSKKKKKKKKKKKKKKKTTKKKKKTT",
        "SSKKKKKKKKKKKKKKKTTTTTTTTT",
        "SSKKKKKKKKKKKKKKKTTYTYTYTT",
        "TTKKKKKKKKKKKKKKKTTTTTTTTT",
        "TTKKKKKKKKKKKKKKKTTYTYTYTT",
        "TTKKKKKKKKKKKKKKKTTTTTTTTT",
        "TtTTTTTTTTTTTTTTTTTTTTTTtT",
        "TTTTTTTTTTTTTTTTTTTTTTTTTT",
        "..SS..................SS..",
    ]),
    ("led", &[
        "...OOO...",
        "..O.O.O..",
        "..OWWWO..",
        ".OO...OO.",
        "OO.....OO",
        "OO.....OO",
        ".OO...OO.",
        ".WWW.WWW.",
    ]),
    ("phone", &[
        ".ssssss.",
        "sKKKKKKs",
        "sKKKKKKs",
        "sKKKKKKs",
        "sKKKKKKs",
        "sKKKKKKs",
        "sKKKKKKs",
        "sKKKKKKs",
        "sKKKKKKs",
        ".ssssss.",
    ]),
    ("bug1", &[
        "R.......R",
        ".R.....R.",
        "..RRRRR..",
        ".RWKRWKR.",
        "RRRRRRRRR",
        ".RRKKKRR.",
        "R.R.R.R.R",
    ]),
    ("bug2", &[
        ".R.....R.",
        ".R.....R.",
        "..RRRRR..",
        ".RWKRWKR.",
        "RRRRRRRRR",
        ".RRKKKRR.",
        ".R.R.R.R.",
    ]),
    ("boss", &[
        "......Y..Y..Y......",
        "......YYYYYYY......",
        ".R....YYRYRYY....R.",
        ".RR..RRRRRRRRR..RR.",
        "..RRRRRRRRRRRRRRR..",
        "...RRWWWRRRWWWRR...",
        "R..RRWKKRRRKKWRR..R",
        "RRRRRWKKRRRKKWRRRRR",
        "...RRRRRRRRRRRRR...",
        "RRRRRKWKWKWKWKRRRRR",
        "R..RRKKKKKKKKKRR..R",
        "...RRKWKWKWKWKRR...",
        "..RRRRRRRRRRRRRRR..",
        ".RR..RR.....RR..RR.",
        "RR...RR.....RR...RR",
    ]),
    ("berg", &[
        "...........WW...........",
        "..........WWWW..........",
        ".........WWWWWG.........",
        "........WWWWWWGG........",
        ".......WWWWWWWGG...W....",
        "......WWWWWWWWGGG.WWG...",
        ".....WWWWWWWWWGGGWWWGG..",
        "....WWWWWWWWWWGGGWWWGG..",
        "...WWWWWWWWWWGGGGWWWGGG.",
        "..WWWWWWWWWWWGGGGWWWGGG.",
        ".WWWWWWWWWWWWGGGGGWWGGGG",
        "BBWWWWBBWWWWBBGGGBBBGGBB",
        ".BBBBBBBBBBBBBBBBBBBBBB.",
        ".bBBBBBBBBBBBBBBBBBBBBb.",
        "..bbBBBBBBBBBBBBBBBBbb..",
        "....bbbBBBBBBBBBBbbb....",
        "......bbbbBBBBbbbb......",
        "..........bbbb..........",
    ]),
    ("heart", &[
        ".RR.RR.",
        "RPRRRRR",
        "RRRRRRR",
        ".RRRRR.",
        "..RRR..",
        "...R...",
    ]),
    ("note", &[
        "..YYY",
        "..Y.Y",
        "..Y..",
        "YYY..",
        "YY...",
    ]),
    ("fish", &[
        "..BBBB..b",
        ".BBBBBBbb",
        "BKBBBBBbb",
        ".BBBBBBbb",
        "..BBBB..b",
    ]),
    ("bone", &[
        ".WW.W.W.W",
        "WKWWWWWW.",
        ".WW.W.W.W",
    ]),
    ("boot", &[
        ".NNNN.",
        ".NnnN.",
        ".NNNN.",
        "NNNNN.",
        "NNNNN.",
        "nnnnn.",
    ]),
    ("guitar", &[
        "....................ss",
        "..................sNNN",
        ".................NNNNs",
        "...............nnNN...",
        ".............nnnn.....",
        "...........nnnn.......",
        "........RRnnn.........",
        "......RRRRKSRR........",
        "...RRRRRRKSWRR........",
        ".RRRRRRRKSWWRR........",
        "RRRRRRRSSWWRRR........",
        "RRRRR...RRRRRR........",
        "........RRRRR.........",
        "........RRRRR.........",
        ".......RRRRR..........",
        ".......RRRR...........",
        ".......RRR............",
    ]),
    ("amp", &[
        "sssssssssssss",
        "sKKYKYKYKKRKs",
        "sssssssssssss",
        "sDKDKDKDKDKDs",
        "sKDKDKDKDKDKs",
        "sDKDKKKKKDKDs",
        "sKDKKsssKKDKs",
        "sDKDKKKKKDKDs",
        "sKDKDKDKDKDKs",
        "sDKDKDKDKDKDs",
        "sssssssssssss",
        ".ss.......ss.",
    ]),
    ("bolt", &[
        "...YY",
        "..YY.",
        ".YYYY",
        "..YY.",
        ".YY..",
        ".Y...",
    ]),
    ("gun", &[
        "...........s......",
        "ssSsSsSSSSSSSSS...",
        "ssSsSsSSSSSSSSSNN.",
        ".....BWB..SS.NNNNN",
        "....BWWWB..S...NNN",
        "....BWWWB.........",
        ".....BBB..........",
    ]),
    ("launcher", &[
        "SS....................SS",
        "SSTTTTTTTTTTTTTTTTTTTTSS",
        "SSTTYYTTTTTTTTTTTTTYYTSS",
        "SSTttttttttttttttttttTSS",
        "SS.....ss.....ss......SS",
        ".......ss.....ss........",
    ]),
    ("pellet", &[
        "WW",
        "WG",
    ]),
    ("snow", &[
        "W",
    ]),
    ("ice", &[
        "BB",
    ]),
    ("dark", &[
        "MM",
        "M.",
    ]),
    ("giant", &[
        "...WWWW...",
        ".WWWWWWWW.",
        ".WWWWWWWG.",
        "WWWWWWWWWG",
        "WWWWWWWWGG",
        "WWWWWWWWGG",
        "WWWWWWWGGG",
        ".WWWWGGGG.",
        ".WWGGGGGG.",
        "...GGGG...",
    ]),
    ("laptop", &[
        "ssssssssssss",
        "sKKKKKKKKKKs",
        "sKLLLKLLKKKs",
        "sKLLKLLLLKKs",
        "sKLLLLKKKKKs",
        "sKKKKKKKKKKs",
        "SSSSSSSSSSSS",
    ]),
    ("ball", &[
        ".WW.",
        "WWWG",
        "WWGG",
        ".GG.",
    ]),
    ("star", &[
        "..Y..",
        ".YYY.",
        "YYYYY",
        ".YYY.",
        "..Y..",
    ]),
    ("plug", &[
        "...SSSSS",
        "WWWSSSSS",
        "...SSSSS",
        "...SSSSS",
        "WWWSSSSS",
        "...SSSSS",
    ]),
    ("socket", &[
        "SSSSS",
        "SSKKK",
        "SSSSS",
        "SSSSS",
        "SSKKK",
        "SSSSS",
    ]),
    ("cube", &[
        "BBBBBBBBBBBBBBBBBB",
        "BWWBBBBBBBBBBBBBBb",
        "BWBBBBBBBBBBBBBBBb",
        "BBBBBBBBBBBBBBBBBb",
        "BbbbbbbbbbbbbbbbBb",
        "bbbbbbbbbbbbbbbbbb",
    ]),
    ("fan1", &[
        ".SSSSSSS.",
        "S.WW....S",
        "S.WWW...S",
        "S..WW.WWS",
        "S...R...S",
        "SWW.WW..S",
        "S...WWW.S",
        "S....WW.S",
        ".SSSSSSS.",
        "....s....",
        "..sssss..",
    ]),
    ("fan2", &[
        ".SSSSSSS.",
        "S....WW.S",
        "S...WWW.S",
        "SWW.WW..S",
        "S...R...S",
        "S..WW.WWS",
        "S.WWW...S",
        "S.WW....S",
        ".SSSSSSS.",
        "....s....",
        "..sssss..",
    ]),
];
/// The left half of the big one; the right one is its mirror.
const APOSTLE_HALF: &[&str] = &[
    "..S...................",
    ".SS...................",
    ".Ss...................",
    "SSs..........K........",
    "SSs.........KqK......K",
    "SSss.......KqqK.....Kq",
    ".SSss....KKqqqKKKKKKqq",
    ".SSSssKKKqqqqqqqqqqqqq",
    "..SSSssqqqqqqqqqqqqqqq",
    "...KSSsqqKKKqqqqqqqqqq",
    "....KKqqKeeeKKKqqqqqqq",
    "....KqqqKYYeeeeKKKqqqq",
    "....KqqqqKWYYYeeeeKqqq",
    "....KqqqqqKeYYYYYeKqqq",
    "....KRqqqqqKKeeeeKqqqK",
    "..KKKRRqqqqqqKKKKqqqKe",
    ".KqqKRRRqKKKKKKKKKKKKK",
    "KqqqqKRRKKWWKKWWKKWWKK",
    "KqRqqKRRKeKWWeKWWeKWWe",
    "KqRRqKRRKeeKWeeKWeeKWe",
    "KqRRqKRKeeeeeeeeeeeeee",
    "KqRRqKRKeeeeeeeeeeeeee",
    "KqqRqKRKeeeeeeeeeeeeee",
    "KqqRqKRKeeWeeeWeeeWeee",
    "KqqRqKRRKeWKeeWKeeWKee",
    "KqqRqKRRKKWWKKWWKKWWKK",
    "KqqqqKKRRKWWKKWWKKWWKK",
    "KqqqqKKRRqKKKKKKKKKKKK",
    "KqqqKqKqRRRRqqqqqqqqqq",
    ".KqqKqKqqqRRRRRRRRRRRR",
    "KWKWKWKKqqqqqqqqqqqqqq",
    "KWKWKWK.KqqqqKKKKKqqqK",
    ".W.W.W..KWKWKW..KWKWKW",
];
/// A dummy to train with.
const WOOD: &[&str] = &[
    "..NNNNN..",
    ".NWWWWWN.",
    ".NWRRRWN.",
    ".NWRYRWN.",
    ".NWRRRWN.",
    ".NWWWWWN.",
    "..NNNNN..",
    "....n....",
    "..nnnnn..",
];

// ------------------------------------------------------------------ pictures

fn swap(rows: &[&str], from: &str, to: &str) -> Vec<String> {
    rows.iter().map(|r| r.chars().map(|ch| from.find(ch).map_or(ch, |i| to.as_bytes()[i] as char)).collect()).collect()
}

fn thing(name: &str) -> &'static [&'static str] {
    THINGS.iter().find(|t| t.0 == name).map_or(&[], |t| t.1)
}

/// Everything that is always there, by its name.
static PICTURES: LazyLock<HashMap<&'static str, Canvas>> = LazyLock::new(|| {
    const DARK_EDGE: [&str; 17] = ["heart", "note", "fish", "guitar", "laptop", "ball", "bug1", "bug2", "fan1", "fan2", "amp", "bolt", "gun", "launcher", "giant", "boss", "berg"];
    let edge = Some(c('K'));
    let mut p: HashMap<&'static str, Canvas> = THINGS.iter().map(|(name, rows)| (*name, sprite(rows, edge.filter(|_| DARK_EDGE.contains(name))))).collect();
    let (bug1, bug2, boss) = (thing("bug1"), thing("bug2"), thing("boss"));
    // the ads get another colour with every level
    for (names, to) in [(["ads1a", "ads1b"], "R"), (["ads2a", "ads2b"], "O"), (["ads3a", "ads3b"], "M"), (["ads4a", "ads4b"], "L")] {
        p.insert(names[0], sprite(&swap(bug1, "R", to), edge));
        p.insert(names[1], sprite(&swap(bug2, "R", to), edge));
    }
    p.insert("demon1", sprite(&swap(bug1, "RW", "qY"), edge));
    p.insert("demon2", sprite(&swap(bug2, "RW", "qY"), edge));
    p.insert("shade", sprite(&swap(bug1, "RW", "KK"), None));
    p.insert("shadow", sprite(&swap(bug1, "RW", "KB"), Some(hex(0x7f6bff))));
    p.insert("dummy", sprite(WOOD, edge));
    p.insert("dummy boss", sprite(&swap(boss, "RY", "NO"), edge));
    // what is left of them in Berserk mode, and the big one
    p.insert("top", sprite(&swap(&bug1[..4], "RW", "qY"), edge));
    p.insert("low", sprite(&swap(&bug1[4..], "RW", "qY"), edge));
    p.insert("topw", sprite(&WOOD[..4], edge));
    p.insert("loww", sprite(&WOOD[4..], edge));
    p.insert("gore", sprite(&["qR", "q."], None));
    p.insert("chip", sprite(&["Nn"], None));
    p.insert("smoke", sprite(&[".zz.", "zZzz", ".zz."], None));
    p.insert("ember", sprite(&["O"], None));
    p.insert("spark", sprite(&["E"], None));
    p.insert("plate", sprite(&["sD", "DK", "K."], edge));
    p.insert("apostle", sprite(&APOSTLE_HALF.iter().map(|x| x.chars().chain(x.chars().rev()).collect::<String>()).collect::<Vec<_>>(), edge));
    // Tux's spaceship, without its glass dome: the hull as rows of width and colour
    const HULL: [(usize, &str); 9] = [(19, "s"), (29, "G"), (37, "S"), (41, "S"), (43, "s"), (41, "S"), (33, "S"), (23, "s"), (13, "s")];
    p.insert("ship", sprite(&HULL.map(|(n, ch)| format!("{:.>1$}", ch.repeat(n), 21 + n.div_ceil(2))), edge));
    p
});

pub fn known(name: &str) -> Option<&'static Canvas> {
    PICTURES.get(name)
}

/// A picture that is always there; an unknown name is a mistake the tests find.
pub fn pic(name: &str) -> &'static Canvas {
    static NONE: LazyLock<Canvas> = LazyLock::new(|| Canvas::new(1, 1));
    debug_assert!(known(name).is_some(), "no picture called {name}");
    known(name).unwrap_or(&NONE)
}

/// How Tux stands: the names are those in the tables above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pose {
    /// "front", "side" or "back".
    pub view: &'static str,
    pub eyes: &'static str,
    pub feet: &'static str,
    pub l: &'static str,
    pub r: &'static str,
    pub cap: bool,
}

pub const P: Pose = Pose { view: "front", eyes: "open", feet: "stand", l: "down", r: "down", cap: false };

/// One picture of Tux. The body starts at (5, 4) in it, the feet stand on row 21.
pub fn tux(p: Pose, form: &'static str) -> Rc<Canvas> {
    thread_local!(static KEPT: RefCell<HashMap<(Pose, &'static str), Rc<Canvas>>> = RefCell::default());
    KEPT.with(|k| k.borrow_mut().entry((p, form)).or_insert_with(|| Rc::new(build(p, form))).clone())
}

fn build(p: Pose, form: &str) -> Canvas {
    let mut g = vec![vec!['.'; 26]; 22];
    let mut dot = |x: i32, y: i32, ch: char| {
        if ch != '.' {
            if let Some(cell) = g.get_mut((y + 4) as usize).and_then(|r| r.get_mut((x + 5) as usize)) {
                *cell = ch;
            }
        }
    };
    let paint = |ch: char| match (form, ch) {
        ("white", 'K') => 'W',
        ("white", 'D') => 'G',
        ("white", 'W') => 'E',
        ("soldier", 'W' | 'D' | 'Y' | 'O') => 'K',
        _ => ch,
    };
    let body = if p.view == "side" { SIDE } else { FRONT };
    for (y, row) in body.iter().chain(feet(p.feet)).enumerate() {
        for (x, ch) in row.chars().enumerate() {
            // from behind there is no face and no belly
            let ch = if p.view == "back" && (6..16).contains(&y) && "WYO".contains(ch) { 'K' } else { ch };
            dot(x as i32, y as i32, paint(ch));
        }
    }
    let look = form_eyes(form, p.eyes).unwrap_or_else(|| eyes(p.eyes));
    if p.view == "side" {
        for (y, e) in look.iter().enumerate() {
            e.chars().enumerate().for_each(|(x, ch)| dot(9 + x as i32, 3 + y as i32, ch));
        }
        for (x, y) in swing(p.l) {
            dot(*x, *y, paint(if p.l == "fore" { 'K' } else { 'D' }));
        }
    } else {
        if p.view == "front" {
            for (y, e) in look.iter().enumerate() {
                let e: Vec<char> = e.chars().collect();
                for x in 0..3 {
                    dot(4 + x as i32, 3 + y as i32, e[x]);
                    dot(9 + x as i32, 3 + y as i32, if matches!(p.eyes, "left" | "right") { e[x] } else { e[2 - x] });
                }
            }
        }
        flipper(p.l).iter().for_each(|(x, y)| dot(*x, *y, paint('K')));
        flipper(p.r).iter().for_each(|(x, y)| dot(15 - x, *y, paint('K')));
    }
    if p.cap {
        for (y, row) in ["....BBBB", "..BBBBBBBB", ".BBBBBBBBBB", ".WWWWWWWWWW"].iter().enumerate() {
            row.chars().enumerate().for_each(|(x, ch)| dot(2 + x as i32, y as i32 - 2, ch));
        }
        for (x, y, ch) in [(13, 0, 'B'), (14, 1, 'B'), (14, 2, 'W'), (15, 2, 'W'), (14, 3, 'W'), (15, 3, 'W')] {
            dot(x, y, ch);
        }
    }
    for (y, row) in hair(form).iter().enumerate() {
        row.chars().enumerate().for_each(|(x, ch)| dot(x as i32, y as i32 - 4, ch));
    }
    let edge = match form {
        "white" => c('K'),
        "guts" => hex(0xb9777a),
        "monarch" => hex(0x7f6bff),
        "soldier" => hex(0x5b46c9),
        _ => c('W'),
    };
    sprite(&g.iter().map(|r| r.iter().collect::<String>()).collect::<Vec<_>>(), Some(edge))
}
