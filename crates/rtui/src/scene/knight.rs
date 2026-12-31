//! Tux in the black armour, for Berserk mode: twice his size, a wolf's helm, a torn cape, an iron arm with a
//! cannon in it, and a slab of a sword that is longer than he is tall. Only the drawing is here; what he does is
//! in `dark`. He is built anew for every frame from joints (feet, hips, shoulders, hands), so he can really swing
//! that thing. Everything is drawn facing right; (0, 0) is the ground between his feet.

use super::canvas::{Canvas, Rgba, hex, round};
use std::f64::consts::PI;
use std::sync::LazyLock;

type Pt = (f64, f64);

const fn c(letter: char) -> Rgba {
    hex(match letter {
        'k' => 0x07070c,
        'd' => 0x191c28,
        'm' => 0x333a4d,
        'l' => 0x5f6b86,
        'h' => 0xa3b0c8,
        'w' => 0xeef2f8,
        'r' => 0xff2b2b,
        'q' => 0xa3141b,
        'o' => 0xc8641c,
        'O' => 0xff9d2e,
        'n' => 0x4a2f22,
        'N' => 0x7a5236,
        'c' => 0x0c0a10,
        'C' => 0x1d1620,
        'x' => 0x33202a,
        's' => 0x838ea6,
        'S' => 0xb4bfd2,
        't' => 0x4b546a,
        'b' => 0x6d1016,
        _ => return [0; 4],
    })
}

const FW: f64 = 170.0;
const FH: f64 = 110.0;
const OX: f64 = 85.0;
const OY: f64 = 88.0;

/// The two sheets he is drawn on before he is put into the picture: himself, and his shape in one colour.
pub struct Pen {
    fig: Canvas,
    ink: Canvas,
}

impl Pen {
    pub fn new() -> Pen {
        Pen { fig: Canvas::new(FW as usize, FH as usize), ink: Canvas::new(FW as usize, FH as usize) }
    }
}

/// How he stands. Hands and feet are seen from the ground between his feet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stance {
    /// The sword hand, and the angle of the blade (`None`: no sword).
    pub hand: Pt,
    pub blade: Option<f64>,
    /// Both hands on it.
    pub two: bool,
    /// The iron arm's hand.
    pub arm: Pt,
    /// It is folded open.
    pub cannon: bool,
    /// The near one first.
    pub feet: [Pt; 2],
    /// The upper body forward.
    pub lean: f64,
    /// How low he crouches.
    pub drop: f64,
    /// His breath.
    pub lift: f64,
    pub nod: f64,
    /// 0 to 1.
    pub wind: f64,
    /// 0 to 3.
    pub jaw: f64,
    /// 0 to 1.
    pub eye: f64,
    pub blood: bool,
}

pub const REST: Stance =
    Stance { hand: (4.0, -18.0), blade: Some(-2.6), two: false, arm: (10.0, -9.0), cannon: false, feet: [(-7.0, 0.0), (7.0, 0.0)], lean: 0.0, drop: 0.0, lift: 0.0, nod: 0.0, wind: 0.2, jaw: 0.0, eye: 1.0, blood: false };

impl Stance {
    /// On the way to `to`: `k` from 0 to 1. What is no number changes at once.
    pub fn toward(self, to: Stance, k: f64) -> Stance {
        let n = |a: f64, b: f64| a + (b - a) * k;
        let p = |a: Pt, b: Pt| (n(a.0, b.0), n(a.1, b.1));
        Stance {
            hand: p(self.hand, to.hand),
            blade: match (self.blade, to.blade) {
                (Some(a), Some(b)) => Some(n(a, b)),
                (_, b) => b,
            },
            arm: p(self.arm, to.arm),
            feet: [p(self.feet[0], to.feet[0]), p(self.feet[1], to.feet[1])],
            lean: n(self.lean, to.lean),
            drop: n(self.drop, to.drop),
            lift: n(self.lift, to.lift),
            nod: n(self.nod, to.nod),
            wind: n(self.wind, to.wind),
            jaw: n(self.jaw, to.jaw),
            eye: n(self.eye, to.eye),
            // a drop of blood is there from the first moment
            blood: self.blood && k < 1.0 || to.blood,
            ..to
        }
    }
}

/// A filled shape on whole pixels, without soft edges.
pub fn poly(g: &mut Canvas, pts: &[Pt], colour: Rgba) {
    let top = pts.iter().fold(f64::INFINITY, |a, p| a.min(p.1));
    let end = pts.iter().fold(f64::NEG_INFINITY, |a, p| a.max(p.1));
    let mut y = top.floor();
    let mut at = Vec::with_capacity(4);
    while y <= end.ceil() {
        let m = y + 0.5;
        at.clear();
        for (i, a) in pts.iter().enumerate() {
            let b = pts[(i + 1) % pts.len()];
            if (a.1 <= m) != (b.1 <= m) {
                at.push(a.0 + (m - a.1) / (b.1 - a.1) * (b.0 - a.0));
            }
        }
        at.sort_by(f64::total_cmp);
        for p in at.chunks_exact(2) {
            let (a, b) = (round(p[0]), round(p[1]));
            if b > a {
                g.fill(colour, a, y, b - a, 1.0);
            }
        }
        y += 1.0;
    }
}

const HELM: [&str; 14] = [
    "h.....................",
    "lh.....h..............",
    ".lm....lh.............",
    ".dlm...dlm............",
    "..dlmm.ddlm...........",
    "...ddmmddmmlll........",
    "....dddmmdmmlhhl......",
    "...ddddmmmmmmllhhm....",
    "...dddmmkkkmmmmllhhm..",
    "..ddddmkkkkkkkdmmmllhm",
    "..ddddmdkkkkkkkkddmmlh",
    "..dddddmmddkkkkkkddmmm",
    "...dddddmmmmdddmmmmmmk",
    "...kddddddmkwkkwkwkwk.",
];
/// The lower jaw; behind the teeth is still a penguin.
const JAW: [&str; 3] = ["....koOkkkwkwkwk..", "...dddmoOOmmmmm...", "....kddddmmmmd...."];
const CHEST: [&str; 15] = [
    "....mmmllllmmm......",
    "..mmmllhhhllllmmm...",
    ".dmmllhhhlllllmmmd..",
    ".dmmllhhllllllmmmdd.",
    ".ddmmlllllllmmmmddd.",
    ".kdddmmmmmmmmmddddk.",
    "..kddkkkkkkkkkkddk..",
    "..dmmmlllllmmmmddk..",
    "..kddkkkkkkkkkkddk..",
    "...dmmmllllmmmddk...",
    "...kkkkkkkkkkkkkk...",
    "...nNNNnnhhhnnNNn...",
    "..dmmmdkmmmmkdmmmd..",
    "..dmmddkdmmdkddmmd..",
    "...ddd..dddd..ddd...",
];
const PAULDRON: [&str; 10] = ["h...........", "lh...h......", ".lm..lh..h..", ".dlm.dlm.lm.", "..dllhhhllm.", ".dllhhhhlmmm", "dmllhhllllmm", "dmmllllllmmd", "kddmmmmmmddk", ".kkkddddkkk."];
const BOOT: [&str; 5] = [".dmll.....", "ddmmlll...", "ddmmmmllm.", "ddmmmmmlmh", "kkdkkmkkmk"];
const FIST: [&str; 5] = [".mml.", "dmllm", "dmmlm", "kdmmk", ".kkk."];

/// His pieces as pictures, made once.
struct Pieces {
    helm: Canvas,
    jaw: Canvas,
    chest: Vec<Canvas>,
    pauldron: Canvas,
    boot: Canvas,
    fist: Canvas,
    /// The beast's head: nearly black.
    dark_helm: Canvas,
    dark_jaw: Canvas,
}

static PIECES: LazyLock<Pieces> = LazyLock::new(|| {
    let paint = |art: &[&str], other: Option<Rgba>| {
        let mut p = Canvas::new(art.iter().map(|r| r.len()).max().unwrap_or(0), art.len());
        for (j, row) in art.iter().enumerate() {
            for (i, ch) in row.chars().enumerate().filter(|(_, ch)| c(*ch)[3] > 0) {
                let k = other.map_or(c(ch), |o| if ch == 'w' { hex(0xc4aaa2) } else { o });
                p.fill(k, i as f64, j as f64, 1.0, 1.0);
            }
        }
        p
    };
    let dark = Some(hex(0x050205));
    Pieces {
        helm: paint(&HELM, None),
        jaw: paint(&JAW, None),
        chest: CHEST.iter().map(|r| paint(&[r], None)).collect(),
        pauldron: paint(&PAULDRON, None),
        boot: paint(&BOOT, None),
        fist: paint(&FIST, None),
        dark_helm: paint(&HELM, dark),
        dark_jaw: paint(&JAW, dark),
    }
});

fn put(g: &mut Canvas, p: &Canvas, x: f64, y: f64) {
    g.image(p, round(x), round(y));
}

/// A piece of an arm or a leg: a plate with light on its upper edge.
fn limb(g: &mut Canvas, a: Pt, b: Pt, w: f64, colours: [char; 3]) {
    let len = (b.0 - a.0).hypot(b.1 - a.1);
    let n = if len == 0.0 { 1.0 } else { len };
    let (px, py) = (-(b.1 - a.1) / n, (b.0 - a.0) / n);
    let up = if py > 0.0 || (py == 0.0 && px > 0.0) { -1.0 } else { 1.0 };
    let mut strip = |p: f64, q: f64, ch: char| poly(g, &[(a.0 + px * p, a.1 + py * p), (b.0 + px * p, b.1 + py * p), (b.0 + px * q, b.1 + py * q), (a.0 + px * q, a.1 + py * q)], c(ch));
    strip(-w / 2.0, w / 2.0, colours[0]);
    strip(up * (w / 2.0 - w * 0.7), up * w / 2.0, colours[1]);
    strip(up * (w / 2.0 - 1.0), up * w / 2.0, colours[2]);
}

/// The joint between two points for two bones of these lengths; `side` says to which side it bends.
fn bend(a: Pt, b: Pt, p: f64, q: f64, side: f64) -> Pt {
    let d = (b.0 - a.0).hypot(b.1 - a.1).min(p + q - 0.01);
    let d = if d == 0.0 { 0.01 } else { d };
    let along = (p * p - q * q + d * d) / (2.0 * d);
    let h = (p * p - along * along).max(0.0).sqrt();
    let (ux, uy) = ((b.0 - a.0) / d, (b.1 - a.1) / d);
    (a.0 + ux * along - uy * h * side, a.1 + uy * along + ux * h * side)
}

const BLADE: f64 = 45.0;
/// From his hand to the tip of the sword.
pub const REACH: f64 = 6.0 + BLADE;

/// The sword: from the hand at (x, y) along the angle `a`.
pub fn sword(g: &mut Canvas, x: f64, y: f64, a: f64, blood: bool) {
    let (cos, sin) = (a.cos(), a.sin());
    let at = |r: f64, k: f64| (x + cos * r - sin * k, y + sin * r + cos * k);
    let mut part = |r0: f64, r1: f64, k0: f64, k1: f64, ch: char| poly(g, &[at(r0, k0), at(r1, k0), at(r1, k1), at(r0, k1)], c(ch));
    part(-7.0, 6.0, -1.0, 1.0, 'N');
    for i in [-5.0, -2.0, 1.0, 4.0] {
        part(i, i + 1.0, -1.0, 1.0, 'n');
    }
    part(-9.0, -7.0, -1.6, 1.6, 'l');
    poly(g, &[at(6.0, -5.0), at(6.0 + BLADE - 8.0, -5.0), at(6.0 + BLADE, 3.0), at(6.0 + BLADE - 2.0, 5.0), at(6.0, 5.0)], c('s'));
    poly(g, &[at(6.0, -5.0), at(6.0 + BLADE - 8.0, -5.0), at(6.0 + BLADE - 6.0, -2.6), at(6.0, -2.6)], c('t'));
    poly(g, &[at(6.0, 3.0), at(6.0 + BLADE - 1.0, 3.0), at(6.0 + BLADE - 2.0, 5.0), at(6.0, 5.0)], c('w'));
    let mut part = |r0: f64, r1: f64, k0: f64, k1: f64, ch: char| poly(g, &[at(r0, k0), at(r1, k0), at(r1, k1), at(r0, k1)], c(ch));
    part(10.0, 34.0, -0.8, 0.6, 'S');
    part(10.0, 34.0, -1.6, -0.8, 't');
    if blood {
        part(26.0, 6.0 + BLADE - 5.0, 0.5, 2.6, 'b');
        part(33.0, 6.0 + BLADE - 3.0, -2.0, 1.0, 'q');
        part(20.0, 27.0, 1.7, 2.6, 'b');
    }
    // the notches of many fights
    for r in [18.0, 27.0, 41.0] {
        part(r, r + 1.6, 3.8, 5.1, 't');
    }
    part(5.0, 8.0, -6.0, 6.0, 'm');
    part(5.0, 6.0, -6.0, 6.0, 'h');
}

/// The cape: strips of cloth from the shoulders, each with its own torn end.
fn cape(g: &mut Canvas, x: f64, y: f64, wind: f64, t: f64, down: f64) {
    const LONG: [f64; 12] = [23.0, 26.0, 22.0, 28.0, 23.0, 31.0, 24.0, 32.0, 25.0, 33.0, 26.0, 29.0];
    const S: usize = 10;
    let mut p = [[(0.0, 0.0); S + 1]; LONG.len()];
    for (k, strip) in p.iter_mut().enumerate() {
        let (long, out) = (LONG[k] + wind * 9.0, k as f64 / 11.0);
        let (mut px, mut py) = (x + 5.0 - k as f64, y + if k > 7 { 1.0 } else { 0.0 });
        for (i, at) in strip.iter_mut().enumerate() {
            *at = (px, py.min(down));
            let f = i as f64 / S as f64;
            let a = PI / 2.0 + out * (0.36 + wind * 1.05) + (t * 0.35 - i as f64 * 0.75 + k as f64 * 0.5).sin() * (0.1 + wind * 0.22) * f;
            px += a.cos() * long / S as f64;
            py += a.sin() * long / S as f64;
        }
    }
    for k in 0..11 {
        let colour = c(if k % 3 == 1 { 'C' } else if k == 10 { 'x' } else { 'c' });
        for i in 0..S {
            if i >= S - 1 {
                poly(g, &[p[k][i], p[k + 1][i], p[k + k % 2][i + 1]], colour);
            } else {
                poly(g, &[p[k][i], p[k + 1][i], p[k + 1][i + 1], p[k][i + 1]], colour);
            }
        }
    }
}

/// Where and how he is shown.
#[derive(Clone, Copy)]
pub struct Show {
    /// 1 or -1.
    pub dir: f64,
    /// The time in frames.
    pub t: f64,
    /// How far below his feet the ground is.
    pub floor: f64,
    /// Only his shape, in this colour.
    pub ink: Option<Rgba>,
    pub size: f64,
}

/// One picture of him; returns where his eye is in the world.
pub fn draw(pen: &mut Pen, g: &mut Canvas, x: f64, y: f64, p: &Stance, show: Show) -> Pt {
    let Show { dir, t, floor, ink, size } = show;
    let Pen { fig: f, ink: shape } = pen;
    let art = &*PIECES;
    let Stance { lean, drop, lift, .. } = *p;
    f.clear(0.0, 0.0, FW, FH);
    f.save();
    f.translate(OX, OY);
    let (hip, sh) = ((0.0, -12.0 + drop), (lean, -25.0 + drop + lift));
    let (near, far, down) = ((sh.0 - 6.0, sh.1 + 3.0), (sh.0 + 7.0, sh.1 + 3.0), floor + 1.0);
    cape(f, sh.0 - 3.0, sh.1 - 1.0, p.wind, t, down);
    let leg = |f: &mut Canvas, at: Pt, h: Pt, colours: [char; 3]| {
        let foot = (at.0, at.1 - 4.0);
        let knee = bend(h, foot, 6.0, 6.0, -1.0);
        limb(f, h, knee, 8.0, colours);
        limb(f, knee, foot, 7.0, colours);
        f.fill(c(colours[2]), round(knee.0), round(knee.1) - 2.0, 3.0, 2.0);
        f.fill(c(colours[2]), round(knee.0) + 3.0, round(knee.1) - 3.0, 1.0, 1.0);
        put(f, &art.boot, at.0 - 4.0, at.1 - 5.0);
    };
    let reach = |f: &mut Canvas, from: Pt, to: Pt, side: f64, colours: [char; 3]| -> Pt {
        let el = bend(from, to, 9.0, 8.0, side);
        let n = (to.0 - from.0).hypot(to.1 - from.1);
        let k = (17.0 / if n == 0.0 { 1.0 } else { n }).min(1.0);
        let end = (from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k);
        limb(f, from, el, 6.0, colours);
        limb(f, el, end, 7.0, colours);
        let o = if side > 0.0 { 1.0 } else { -1.0 };
        f.fill(c(colours[2]), round(el.0) - 1.0, round(el.1) + 3.0 * o, 2.0, 2.0);
        end
    };
    leg(f, p.feet[1], (hip.0 + 4.0, hip.1), ['k', 'd', 'm']);
    let grip = (p.hand.0 + lean, p.hand.1 + drop + lift);
    let iron = match p.blade {
        Some(a) if p.two => (grip.0 + a.cos() * -4.0, grip.1 + a.sin() * -4.0),
        None if p.two => (grip.0 - 4.0, grip.1),
        _ => (p.arm.0 + lean, p.arm.1 + drop + lift),
    };
    let fist = reach(f, far, iron, 1.0, ['k', 'm', 'l']);
    if p.cannon {
        let a = (iron.1 - far.1).atan2(iron.0 - far.0);
        let (cos, sin) = (a.cos(), a.sin());
        let at = |r: f64, k: f64| (fist.0 + cos * r - sin * k, fist.1 + sin * r + cos * k);
        poly(f, &[at(-3.0, -3.0), at(7.0, -3.0), at(7.0, 3.0), at(-3.0, 3.0)], c('d'));
        poly(f, &[at(-3.0, -3.0), at(7.0, -3.0), at(7.0, -1.5), at(-3.0, -1.5)], c('h'));
        poly(f, &[at(6.0, -4.0), at(8.0, -4.0), at(8.0, 4.0), at(6.0, 4.0)], c('l'));
        poly(f, &[at(8.0, -2.0), at(9.0, -2.0), at(9.0, 2.0), at(8.0, 2.0)], c('k'));
        // his hand, folded down
        poly(f, &[at(-1.0, 3.0), at(1.0, 3.0), at(-1.0, 8.0), at(-3.0, 8.0)], c('m'));
    } else {
        put(f, &art.fist, fist.0 - 2.0, fist.1 - 2.0);
    }
    leg(f, p.feet[0], (hip.0 - 4.0, hip.1), ['d', 'm', 'l']);
    for (j, row) in art.chest.iter().enumerate() {
        put(f, row, -10.0 + lean * (1.0 - j as f64 / 15.0), sh.1 - 1.0 + j as f64 - if j > 9 { lift } else { 0.0 });
    }
    // the brand
    let glow = 0.6 + 0.4 * (t * 0.4).sin();
    for (i, j) in BRAND {
        f.fill(c(if glow > 0.5 { 'r' } else { 'q' }), round(lean * 0.7) + 1.0 + i, round(sh.1) + j, 1.0, 1.0);
    }
    // the head
    let (hx, hy) = (round(sh.0 - 7.0), round(sh.1 - 14.0 + p.nod));
    if p.jaw != 0.0 {
        f.fill(c('b'), hx + 9.0, hy + 13.0, 10.0, 1.0 + p.jaw);
    }
    put(f, &art.jaw, hx + 3.0 - if p.jaw > 1.0 { 1.0 } else { 0.0 }, hy + 13.0 + round(p.jaw));
    put(f, &art.helm, hx, hy);
    if p.eye > 0.0 {
        for (i, j, n) in [(8.0, 9.0, 3.0), (9.0, 10.0, 5.0), (12.0, 11.0, 3.0)] {
            f.fill(c(if p.eye > 0.4 { 'r' } else { 'q' }), hx + i, hy + j, n, 1.0);
        }
        if p.eye > 0.8 {
            f.fill(hex(0xffd9c4), hx + 12.0, hy + 10.0, 2.0, 1.0);
        }
    }
    if let Some(a) = p.blade {
        sword(f, grip.0, grip.1, a, p.blood);
    }
    reach(f, near, grip, 1.0, ['d', 'm', 'l']);
    put(f, &art.fist, grip.0 - 2.0, grip.1 - 2.0);
    put(f, &art.pauldron, near.0 - 7.0, near.1 - 7.0);
    f.clear(-OX, floor + 1.0, FW, FH); // what is in the ground is not seen
    f.restore();
    // his shape in one colour, for the dark line around him
    shape.copy(f);
    shape.tint(ink.unwrap_or(c('k')));
    g.save();
    g.translate(round(x), round(y));
    g.scale(dir * size, size);
    for (i, j) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
        g.image(shape, i - OX, j - OY);
    }
    g.image(if ink.is_some() { shape } else { f }, -OX, -OY);
    g.restore();
    (x + dir * size * (hx + 12.0), y + size * (hy + 10.0))
}

/// The mark on his neck.
pub const BRAND: [Pt; 8] = [(0.0, 0.0), (2.0, 0.0), (1.0, 1.0), (1.0, 2.0), (0.0, 3.0), (1.0, 3.0), (2.0, 3.0), (1.0, 4.0)];

/// The beast in him: only the head, a shadow three times as big, with its jaws `open` pixels wide, looking left.
/// (x, y) is its throat.
pub fn beast(pen: &mut Pen, g: &mut Canvas, x: f64, y: f64, open: f64) {
    let Pen { fig: f, ink: shape } = pen;
    f.clear(0.0, 0.0, FW, FH);
    f.fill(hex(0x2a0509), 9.0, 13.0, 11.0, open + 1.0);
    put(f, &PIECES.dark_jaw, 3.0, 13.0 + open);
    put(f, &PIECES.dark_helm, 0.0, 0.0);
    for (i, j, n) in [(8.0, 9.0, 3.0), (9.0, 10.0, 5.0), (12.0, 11.0, 3.0), (5.0, 7.0, 2.0), (6.0, 8.0, 1.0)] {
        f.fill(c('r'), i, j, n, 1.0);
    }
    f.fill(hex(0xffd9c4), 12.0, 10.0, 2.0, 1.0);
    shape.copy(f);
    shape.tint(hex(0xb3261f));
    let mut at = |p: &Canvas, i: f64, j: f64| {
        g.save();
        g.translate(round(x) + i, round(y) + j);
        g.scale(-3.0, 3.0);
        g.part(p, [0.0, 0.0, 24.0, 24.0], [-8.0, -14.0, 24.0, 24.0]);
        g.restore();
    };
    at(shape, -1.0, 0.0);
    at(shape, 1.0, 0.0);
    at(shape, 0.0, -1.0);
    at(f, 0.0, 0.0);
}

/// The feet of a heavy walk; `f` goes from 0 to 1 for two steps.
pub fn steps(f: f64, wide: f64, high: f64) -> [Pt; 2] {
    [0.0, 0.5].map(|o| {
        let a = (f + o) * 2.0 * PI;
        (a.cos() * wide, -a.sin().max(0.0) * high)
    })
}
