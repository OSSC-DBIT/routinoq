//! Berserk mode: what the one in the black armour does. The drawing of him is in `knight`.

use super::art::{P, Pose, c, pic};
use super::canvas::{Canvas, Rgba, hex, round};
use super::knight::{BRAND, REACH, REST, Show, Stance, poly, steps, sword};
use super::tux::{far, knocked, pose, pose_with};
use super::world::*;
use crate::sample::NetState;
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

const BLACK: Rgba = hex(0x050205);
const PINK: Rgba = hex(0xff8d86);

// ------------------------------------------------------------------ how he stands

const GUARD: Stance = Stance { hand: (18.0, -28.0), blade: Some(PI / 2.0), two: true, wind: 0.4, ..REST };
const READY: Stance = Stance { hand: (-9.0, -13.0), blade: Some(-3.4), arm: (16.0, -14.0), feet: [(-11.0, 0.0), (9.0, 0.0)], lean: 4.0, drop: 3.0, wind: 0.5, ..REST };
const HIGH: Stance = Stance { hand: (-6.0, -30.0), blade: Some(-2.85), two: true, feet: [(-11.0, 0.0), (9.0, 0.0)], lean: -2.0, drop: 2.0, wind: 0.5, ..REST };
const CUT: Stance = Stance { hand: (13.0, -15.0), blade: Some(0.16), two: true, feet: [(-14.0, 0.0), (12.0, 0.0)], lean: 6.0, drop: 4.0, wind: 1.0, jaw: 2.0, blood: true, ..REST };
const TAKE_AIM: Stance = Stance { hand: (-11.0, -11.0), blade: Some(-3.5), arm: (23.0, -23.0), feet: [(-12.0, 0.0), (9.0, 0.0)], lean: 1.0, drop: 2.0, wind: 0.4, ..REST };
const LEAP: Stance = Stance { hand: (2.0, -37.0), blade: Some(-2.3), two: true, feet: [(-8.0, -7.0), (7.0, -5.0)], lean: 3.0, wind: 1.0, jaw: 3.0, ..REST };
const DIVE: Stance = Stance { hand: (12.0, -20.0), blade: Some(1.1), two: true, feet: [(-9.0, -4.0), (8.0, -2.0)], lean: 5.0, wind: 0.2, jaw: 3.0, ..REST };
const DOWN: Stance = Stance { hand: (16.0, -18.0), blade: Some(0.42), two: true, feet: [(-13.0, 0.0), (9.0, 0.0)], lean: 6.0, drop: 7.0, wind: 0.8, jaw: 1.0, blood: true, ..REST };
const BLOCK: Stance = Stance { hand: (16.0, -12.0), blade: Some(-1.45), two: true, feet: [(-13.0, 0.0), (9.0, 0.0)], lean: 3.0, drop: 4.0, wind: 0.7, ..REST };
const ROAR: Stance = Stance { hand: (-14.0, -13.0), blade: Some(-3.7), arm: (18.0, -26.0), feet: [(-12.0, 0.0), (11.0, 0.0)], drop: 1.0, jaw: 3.0, nod: -1.0, wind: 1.0, ..REST };
const KNEEL: Stance = Stance { hand: (17.0, -24.0), blade: Some(PI / 2.0), two: true, feet: [(-10.0, 0.0), (9.0, 0.0)], lean: 2.0, drop: 8.0, nod: 2.0, wind: 0.1, eye: 0.3, ..REST };
const RAISE: Stance = Stance { hand: (8.0, -33.0), blade: Some(-1.35), arm: (9.0, -8.0), jaw: 1.0, wind: 0.6, ..REST };
const GRIP: Stance = Stance { hand: (-9.0, -12.0), blade: Some(-3.45), arm: (17.0, -6.0), feet: [(-9.0, 0.0), (11.0, 0.0)], lean: 5.0, drop: 8.0, wind: 0.4, ..REST };

fn now(s: &World) -> Stance {
    s.knight.get().unwrap_or(REST)
}
fn set(s: &World, p: Stance) {
    s.knight.set(Some(p));
}

// ------------------------------------------------------------------ how he moves

/// From what he is doing now to another stance, in `n` frames.
async fn turn(s: &World, n: i32, to: Stance) {
    turn_and(s, n, to, |_| ()).await;
}
async fn turn_and(s: &World, n: i32, to: Stance, mut each: impl FnMut(i32)) {
    let from = now(s);
    for i in 1..=n {
        set(s, from.toward(to, 1.0 - (1.0 - f64::from(i) / f64::from(n)).powi(2)));
        each(i);
        frame().await;
    }
}

fn breath(s: &World) -> f64 {
    if s.frame.get() % 18 < 9 { 0.0 } else { 1.0 }
}

/// He stands there and breathes.
async fn hold(s: &World, n: i32) {
    hold_and(s, n, |_| ()).await;
}
async fn hold_and(s: &World, n: i32, mut each: impl FnMut(i32)) {
    let p = now(s);
    for i in 0..n {
        set(s, Stance { lift: breath(s), ..p });
        each(i);
        frame().await;
    }
    set(s, p);
}

/// The point `r` along the blade, in the world.
fn along(s: &World, r: f64) -> (f64, f64) {
    let p = now(s);
    let a = p.blade.unwrap_or(0.0);
    (s.x.get() + s.dir.get() * (p.hand.0 + p.lean + a.cos() * r), GROUND + 1.0 - s.y.get() + p.hand.1 + p.drop + a.sin() * r)
}

/// The heavy walk.
async fn stride(s: &World, x: f64, speed: f64) {
    stride_and(s, x, speed, REST, || ()).await;
}
async fn stride_and(s: &World, x: f64, speed: f64, p: Stance, mut each: impl FnMut()) {
    let (a, b) = s.stage();
    let to = x.max(a).min(b);
    s.dir.set(if to >= s.x.get() { 1.0 } else { -1.0 });
    let (mut way, mut last) = (0.0, 0.0);
    while (to - s.x.get()).abs() > speed {
        s.x.set(s.x.get() + s.dir.get() * speed);
        let f = -way / 30.0;
        let foot = (-f * 2.0f64).floor();
        if foot != last {
            last = foot;
            if speed < 2.0 {
                s.shake.set(1);
            }
            for q in [-1.0, 1.0] {
                s.fly("smoke", s.x.get() + q * 6.0, GROUND - 1.0, q * 0.3, -0.15, 6);
            }
        }
        set(s, Stance { feet: steps(f, 8.0, 4.0), lean: p.lean + 2.0, lift: if way % 15.0 < 7.0 { 0.0 } else { 1.0 }, wind: (0.3 + speed * 0.2).min(1.0), ..p });
        each();
        frame().await;
        way += speed;
    }
    turn(s, 3, p).await;
}

/// What the blade leaves in the air, between two angles; thin at its beginning.
fn sweep(s: &World, g: &mut Canvas, a0: f64, a1: f64, p: &Stance) {
    let (cx, cy) = (p.hand.0 + p.lean, p.hand.1 + p.drop);
    let n = round((a1 - a0).abs() * 38.0).max(12.0);
    let mut i = 0.0;
    while i <= n {
        let (a, w) = (a0 + (a1 - a0) * i / n, (13.0 * (i / n).powf(1.6)).ceil());
        let mut k = 0.0;
        while k < w {
            let (x, y) = (cx + a.cos() * (REACH + 1.0 - k), cy + a.sin() * (REACH + 1.0 - k) - s.y.get());
            if y <= 0.0 {
                let colour = if k < 2.0 { c('W') } else if k < 5.0 { PINK } else if k < 9.0 { c('R') } else { c('q') };
                g.fill(colour, round(s.x.get() + s.dir.get() * x), round(GROUND + y), 2.0, 2.0);
            }
            k += 1.5;
        }
        i += 1.0;
    }
}
fn show_sweep(s: &World, a0: f64, a1: f64, p: Stance) {
    s.over.put(paint(move |s, g| sweep(s, g, a0, a1, &p)));
}

/// One blow: back with the sword in `wait` frames, through in `n`, and what follows. `hit` is called when it lands.
async fn swing(s: &World, from: Stance, to: Stance, (wait, n, after): (i32, i32, i32), hit: impl FnOnce()) {
    turn(s, wait, from).await;
    let (a0, a1) = (from.blade.unwrap_or(0.0), to.blade.unwrap_or(0.0));
    let mut hit = Some(hit);
    for i in 1..=n {
        let p = from.toward(to, f64::from(i) / f64::from(n));
        set(s, p);
        show_sweep(s, a0, p.blade.unwrap_or(0.0), p);
        if i == n {
            if let Some(hit) = hit.take() {
                hit();
            }
        }
        frame().await;
    }
    for i in 1..=after {
        if i < 5 {
            show_sweep(s, a0 + (a1 - a0) * f64::from(i) / 5.0, a1, to);
        } else {
            s.over.none();
        }
        frame().await;
    }
    s.over.none();
}

fn hit(pack: &Pack) {
    pack.iter().for_each(|b| b.hit.set(true));
}

/// The end of a wave under the sword: two halves of everything.
fn fell(s: &World, pack: &Pack, cut: bool) {
    for b in pack.iter().filter(|b| !b.dead.get()) {
        b.hit.set(true);
        b.dead.set(true);
        let x = b.x.get();
        if cut {
            let dx = s.between(-1.8, -0.6);
            s.fly(if b.dummy { "topw" } else { "top" }, x, GROUND - 6.0, dx, -s.between(1.2, 2.2), 16);
            s.fly(if b.dummy { "loww" } else { "low" }, x, GROUND - 2.0, s.between(0.1, 0.8), -0.7, 16);
        }
        s.burst(if b.dummy { "chip" } else { "gore" }, x, if cut { 6 } else { 10 }, if cut { 2.0 } else { 3.4 }, 2.6, 14);
    }
    s.count(pack, 17.0);
}

/// He waits for them, and they come.
async fn closer(s: &World, pack: &Pack, p: Stance) {
    s.dir.set(-1.0);
    if s.x.get() < s.stage().0 + 46.0 {
        stride(s, s.stage().0 + 58.0, 2.4).await;
        s.dir.set(-1.0);
    }
    turn(s, 4, p).await;
    for _ in 0..40 {
        if lead(pack) >= s.x.get() - 56.0 {
            break;
        }
        frame().await;
    }
}

fn muzzle(s: &World) -> (f64, f64) {
    let p = now(s);
    (s.x.get() + s.dir.get() * (p.arm.0.min(24.0) + p.lean + 8.0), GROUND + 1.0 - s.y.get() + p.arm.1 + p.drop)
}

// ------------------------------------------------------------------ his fights

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blow {
    Bolts,
    Cleave,
    Blast,
    Whirl,
    Slam,
    Rush,
    Apostle,
    Berserk,
}

const HUNT: [Blow; 6] = [Blow::Bolts, Blow::Cleave, Blow::Blast, Blow::Whirl, Blow::Slam, Blow::Rush];

impl Blow {
    pub fn level(self) -> usize {
        [2, 2, 3, 3, 4, 4, 5, 6][self as usize]
    }
}

async fn strike(s: &World, pack: &Pack, which: Blow, training: bool) {
    *s.fight.borrow_mut() = Some(Rc::new(Fight { lv: which.level(), hp: 1.0.into(), pack: pack.to_vec(), training, own: None.into() }));
    match which {
        Blow::Bolts => bolts(s, pack).await,
        Blow::Cleave => cleave(s, pack).await,
        Blow::Blast => blast(s, pack).await,
        Blow::Whirl => whirl(s, pack).await,
        Blow::Slam => slam(s, pack).await,
        Blow::Rush => rush(s, pack).await,
        Blow::Apostle => apostle(s, pack).await,
        Blow::Berserk => berserk(s, pack).await,
    }
    *s.fight.borrow_mut() = None;
    s.fought.set(s.frame.get());
}

/// A wave of ads in Berserk mode. The bigger it is, the worse is what happens to it.
pub async fn hunt(s: &World, pack: &Pack, training: bool) {
    let size = if training { s.rnd() } else { s.bigness(ads(pack)) };
    let want = if size < 1.0 / 3.0 { 2 } else if size < 2.0 / 3.0 { 3 } else { 4 };
    let free: Vec<Blow> = HUNT.into_iter().filter(|m| !s.lately.borrow().contains(m)).collect();
    let mut which = if training {
        s.pick(&free)
    } else {
        let mut far: Vec<(f64, Blow)> = free.iter().map(|m| (m.level().abs_diff(want) as f64 + s.rnd() * 0.9, *m)).collect();
        far.sort_by(|a, b| a.0.total_cmp(&b.0));
        far[0].1
    };
    let t = s.frame.get();
    if !training && s.flooded() {
        which = Blow::Berserk;
        s.due_storm.set(t + 20 * MIN);
    } else if !training && t >= s.due_boss.get() && (size >= 0.5 || t >= s.due_boss.get() + 2 * MIN) {
        which = Blow::Apostle;
        s.due_boss.set(t + (s.between(9.0, 11.0) * MIN as f64).ceil() as i64);
    } else {
        let mut lately = s.lately.borrow_mut();
        lately.push(which);
        if lately.len() > 3 {
            lately.remove(0);
        }
    }
    strike(s, pack, which, training).await;
    if matches!(which, Blow::Berserk | Blow::Apostle) {
        camp(s, true).await;
    }
}

/// One fight by its name, against ads that do not count.
pub async fn show(s: &World, which: Blow) {
    let pack: Vec<Rc<Bug>> = (0..5).map(|i| Bug::new(s.x.get() - 84.0 - i as f64 * 9.0, i, 1)).collect();
    s.bugs.borrow_mut().extend(pack.iter().cloned());
    strike(s, &pack, which, false).await;
}

/// The bow on his iron arm: bolt after bolt.
async fn bolts(s: &World, pack: &Pack) {
    closer(s, pack, TAKE_AIM).await;
    let mut front = pack.to_vec();
    front.sort_by(|p, q| q.x.get().total_cmp(&p.x.get()));
    for b in front {
        for i in 0..3 {
            let ((mx, my), ty) = (muzzle(s), GROUND - 5.0 + f64::from(i));
            set(s, Stance { arm: (20.0, -23.0), lean: 0.0, ..TAKE_AIM });
            s.fx.put(paint(with!((b) move |s, g| {
                line(g, (mx, my), (b.x.get(), ty), c('R'));
                line(g, (mx + s.dir.get() * 7.0, my + 1.0), (b.x.get() + 5.0, ty), c('W'));
                disc(g, mx, my, 2.0, c('Y'));
            })));
            s.hurt(0.33 / pack.len() as f64, if i % 2 == 1 { 0 } else { 90 + s.below(60) });
            s.burst(if b.dummy { "chip" } else { "gore" }, b.x.get(), 2, 1.6, 1.6, 8);
            frame().await;
            s.fx.none();
            set(s, TAKE_AIM);
            frame().await;
        }
        s.shake.set(3);
        fell(s, &[b], false);
        frame().await;
    }
    hold(s, 6).await;
}

/// One step, one cut, and nothing is left standing.
async fn cleave(s: &World, pack: &Pack) {
    closer(s, pack, READY).await;
    hold(s, 5).await;
    let (from, to) = (s.x.get(), (s.stage().0 - 8.0).max(lead(pack) + 34.0));
    turn(s, 2, Stance { drop: 6.0, lean: 7.0, ..READY }).await;
    for i in 1..=3 {
        s.x.set(from + (to - from) * f64::from(i) / 3.0);
        s.fly("smoke", s.x.get() + 12.0, GROUND - 2.0, 1.0, -0.2, 8);
        frame().await;
    }
    swing(s, Stance { drop: 5.0, ..READY }, CUT, (1, 3, 5), || {
        s.stark.set(2);
        s.shake.set(14);
        s.hurt(1.0, 1200 + s.below(700));
    })
    .await;
    hit(pack);
    hold(s, 4).await;
    fell(s, pack, true);
    s.shake.set(5);
    hold(s, 12).await;
    // off with the dirt
    turn_and(s, 3, Stance { blade: Some(0.9), hand: (12.0, -18.0), ..CUT }, |_| {
        let (x, y) = along(s, 38.0);
        s.burst("gore", x, 2, 1.5, 0.8, 8);
        if y > GROUND {
            s.sparks(x, GROUND - 1.0, 2);
        }
    })
    .await;
    turn(s, 5, REST).await;
}

/// The hand of his iron arm folds down, and there is a cannon behind it.
async fn blast(s: &World, pack: &Pack) {
    closer(s, pack, Stance { cannon: true, ..TAKE_AIM }).await;
    if s.rnd() < 0.5 {
        s.say_one(&["Open wide.", "This hand is loaded.", "Stand still."], 2.0);
    }
    for i in 0..12 {
        let (x, y) = muzzle(s);
        s.fx.put(paint(move |s, g| {
            for k in 0..5 {
                let (a, r) = (f64::from(k) * 1.26 + s.frame.get() as f64, f64::from(13 - i));
                g.fill(c(if k % 2 == 1 { 'O' } else { 'R' }), round(x + a.cos() * r), round(y + a.sin() * r), 1.0, 1.0);
            }
            disc(g, x, y, f64::from(i / 5), c(if i % 2 == 1 { 'W' } else { 'O' }));
        }));
        s.dark.set((f64::from(i) * 0.04).min(0.35));
        if i == 9 {
            s.shake.set(4);
        }
        frame().await;
    }
    let ((x, y), end, back) = (muzzle(s), lead(pack), last_x(pack) - 8.0);
    s.dark.set(0.0);
    s.bright.set(0.5);
    s.stark.set(2);
    s.shake.set(22);
    hit(pack);
    for i in 0..11 {
        s.x.set((s.x.get() + f64::from((5 - i).max(0))).min(s.stage().1));
        set(s, Stance { cannon: true, arm: (20.0, f64::from(i.min(4)) - 25.0), lean: f64::from(i) * 0.3 - 3.0, wind: 1.0, ..TAKE_AIM });
        s.fly("smoke", s.x.get() + 8.0, GROUND - 2.0, s.between(0.4, 1.6), -0.2, 9);
        if i > 6 {
            s.fx.none();
        } else {
            s.fx.put(paint(move |_, g| {
                for (ch, q) in [('q', 0.0), ('R', 2.0), ('O', 4.0), ('E', 6.0)] {
                    for k in 0..=14 {
                        let u = f64::from(k) / 14.0;
                        let r = round((2.0 + u * 12.0) * (1.0 - f64::from(i) / 8.0)) - q;
                        if r > 0.0 {
                            disc(g, x + (back - x) * u, y + (GROUND - 7.0 - y) * u, r, c(ch));
                        }
                    }
                }
                for k in if i < 2 { -2..3 } else { 0..0 } {
                    line(g, (x, y), (x + 9.0, y + f64::from(k * 6)), c('Y'));
                }
            }));
        }
        if i == 2 {
            s.hurt(1.0, 3000 + s.below(900));
            fell(s, pack, false);
            for k in 0..14 {
                let (px, py) = (end + s.between(-24.0, 8.0), GROUND - s.between(2.0, 14.0));
                let dx = s.between(-1.4, 0.8);
                s.fly(if k % 2 == 1 { "ember" } else { "smoke" }, px, py, dx, -s.between(0.3, 1.6), 20);
            }
        }
        frame().await;
    }
    for i in 0..12 {
        if i % 2 == 1 {
            let (x, y) = muzzle(s);
            s.fly("smoke", x, y, -0.2, -0.5, 12);
        }
        frame().await;
    }
    turn(s, 4, Stance { arm: (14.0, -26.0), ..TAKE_AIM }).await; // the hand snaps back
    s.fly_in("CLACK", s.x.get() - 34.0, GROUND - 38.0, (-0.1, -0.3), 9, c('G'));
    turn(s, 5, REST).await;
}

/// Round and round, right through them.
async fn whirl(s: &World, pack: &Pack) {
    closer(s, pack, READY).await;
    let (home, to) = (s.x.get(), (s.stage().0 - 20.0).max(last_x(pack) + 4.0));
    hit(pack);
    for i in 0..=22 {
        let (k, a) = (f64::from(i) / 22.0, f64::from(i) * 0.95 - 3.4);
        s.x.set(home + (to - home) * (k * 1.25).min(1.0));
        s.y.set(round(5.0 * (k * PI).sin()));
        let p = Stance { blade: Some(a), hand: (8.0 + 4.0 * a.cos(), -18.0), feet: if i % 4 < 2 { CUT.feet } else { READY.feet }, jaw: 3.0, ..CUT };
        set(s, p);
        show_sweep(s, a - 2.4, a, p);
        let near: Vec<Rc<Bug>> = pack.iter().filter(|b| !b.dead.get() && (b.x.get() - s.x.get()).abs() < 34.0).cloned().collect();
        if !near.is_empty() {
            s.hurt(near.len() as f64 / pack.len() as f64, 700 + s.below(500));
            fell(s, &near, true);
            s.shake.set(9);
        }
        if i % 3 == 0 {
            let x = s.x.get() + s.between(-8.0, 8.0);
            s.fly("smoke", x, GROUND - 2.0, s.between(-1.5, 1.5), -0.3, 9);
        }
        frame().await;
    }
    s.over.none();
    s.y.set(0.0);
    s.shake.set(10);
    let rest: Vec<Rc<Bug>> = pack.iter().filter(|b| !b.dead.get()).cloned().collect();
    fell(s, &rest, true);
    turn_and(s, 3, DOWN, |_| s.sparks(along(s, 30.0).0, GROUND - 1.0, 3)).await;
    hold(s, 14).await;
    turn(s, 6, REST).await;
}

/// Up out of the picture, and down again with all of that iron.
async fn slam(s: &World, pack: &Pack) {
    closer(s, pack, Stance { drop: 6.0, ..HIGH }).await;
    hold(s, 4).await;
    let (from, to) = (s.x.get(), (s.stage().0 - 6.0).max(lead(pack) + 24.0));
    for i in 1..=7 {
        s.y.set(round(74.0 * (f64::from(i) / 7.0 * PI / 2.0).sin()));
        s.x.set(from + (to - from) * f64::from(i) / 9.0);
        set(s, LEAP);
        if i == 1 {
            s.shake.set(6);
            s.burst("smoke", s.x.get(), 8, 2.0, 0.8, 9);
        }
        frame().await;
    }
    s.hide.set(true);
    hit(pack);
    for i in 0..9 {
        s.dark.set(0.1 + f64::from(i) * 0.04);
        let r = 2.0 + f64::from(i) * 2.0;
        // his shadow
        s.fx.put(paint(move |_, g| g.fill(BLACK, round(to - 16.0 - r), GROUND - 1.0, 2.0 * r, 2.0)));
        frame().await;
    }
    s.hide.set(false);
    s.x.set(to);
    set(s, DIVE);
    for y in [40.0, 14.0] {
        s.y.set(y);
        s.over.put(paint(move |_, g| {
            for k in -2..3 {
                let x = to + f64::from(k * 5);
                line(g, (x, 0.0), (x, GROUND - y - 30.0), c(if k == 0 { 'R' } else { 'q' }));
            }
        }));
        frame().await;
    }
    s.y.set(0.0);
    set(s, DOWN);
    s.over.none();
    s.dark.set(0.0);
    s.bright.set(0.5);
    s.stark.set(3);
    s.shake.set(26);
    s.hurt(1.0, 6666);
    fell(s, pack, false);
    let x0 = to - 24.0;
    for i in 0..16 {
        // the ground breaks open to the left and to the right
        s.fx.put(paint(move |_, g| {
            for k in 0..9 {
                let n = f64::from(k);
                for q in [-1.0, 1.0] {
                    let h = round(f64::from(34 - k * 3 - k % 2 * 6) * (((f64::from(i) + 2.0 - n * 0.5) / 9.0).clamp(0.0, 1.0) * PI).sin());
                    let x = x0 + q * (4.0 + n * 8.0);
                    let top = x + q * h * 0.35;
                    if h > 2.0 {
                        poly(g, &[(x - 6.0, GROUND), (x + 6.0, GROUND), (top, GROUND - h)], c('R'));
                        poly(g, &[(x - 4.0, GROUND), (x + 5.0, GROUND), (top, GROUND - h + 3.0)], hex(0x2a0a10));
                        line(g, (x - q * 2.0, GROUND - 2.0), (top, GROUND - h + 2.0), hex(0x87524a));
                    }
                }
            }
        }));
        if i < 6 {
            for q in [-1.0, 1.0] {
                let x = x0 + q * f64::from(i) * 11.0;
                s.fly("ember", x, GROUND - 4.0, q * 0.8, -s.between(1.0, 2.4), 14);
                s.fly("smoke", x, GROUND - 3.0, q * 0.6, -0.5, 12);
            }
        }
        frame().await;
    }
    s.fx.none();
    hold(s, 8).await;
    turn(s, 8, REST).await;
}

/// The lights go out. What moves in there has one red eye.
async fn rush(s: &World, pack: &Pack) {
    closer(s, pack, READY).await;
    for i in 0..10 {
        s.dark.set(f64::from(i) * 0.09);
        frame().await;
    }
    hit(pack);
    let (home, left) = (s.x.get(), (SERVER + 26.0).max(last_x(pack) - 16.0));
    let cuts = Rc::new(RefCell::new(Vec::<((f64, f64), (f64, f64))>::new()));
    s.hide.set(true);
    for k in 0..5 {
        let (a, b) = if k % 2 == 1 { (left, home) } else { (home, left) };
        let from = (a, GROUND - s.pick(&[34.0, 22.0, 10.0]));
        let to = (b, GROUND - s.pick(&[30.0, 18.0, 8.0]));
        cuts.borrow_mut().push((from, to));
        for i in 1..=3 {
            let u = f64::from(i) / 3.0;
            let at = (from.0 + (to.0 - from.0) * u, from.1 + (to.1 - from.1) * u);
            s.over.put(paint(with!((cuts) move |_, g| {
                let cuts = cuts.borrow();
                for (a, b) in &cuts[..cuts.len() - 1] {
                    line(g, *a, *b, c('q'));
                }
                line(g, from, at, c('R'));
                line(g, (from.0, from.1 + 1.0), (at.0, at.1 + 1.0), c('R'));
                disc(g, at.0, at.1, 2.0, c('R'));
                disc(g, at.0, at.1, 1.0, c('W'));
            })));
            frame().await;
        }
        s.hurt(0.19, if k % 2 == 1 { 0 } else { 1000 + s.below(999) });
        s.shake.set(6);
    }
    s.x.set(s.stage().0.max(left + 30.0));
    s.dir.set(1.0);
    s.hide.set(false);
    set(s, CUT);
    s.over.put(paint(move |_, g| cuts.borrow().iter().for_each(|(a, b)| line(g, *a, *b, c('R')))));
    hold(s, 5).await;
    s.over.none();
    turn(s, 5, Stance { wind: 0.8, ..GUARD }).await;
    hold(s, 5).await;
    s.stark.set(2);
    s.dark.set(0.0);
    s.shake.set(14);
    s.hurt(1.0, 9999);
    fell(s, pack, true);
    hold(s, 8).await;
    if s.rnd() < 0.6 {
        s.say_one(&["Too slow.", "They never saw me.", "Next."], 2.0);
    }
    hold(s, 16).await;
    turn(s, 6, REST).await;
}

/// The big one: where it is, how far out of the ground, how far its mouth is open, its trembling, its claw.
#[derive(Clone, Copy)]
struct Thing {
    x: f64,
    up: f64,
    jaw: f64,
    dx: f64,
    claw: i32,
}

/// The boss's place: something with a mouth as big as its hunger. It is cut from top to bottom.
async fn apostle(s: &World, pack: &Pack) {
    closer(s, pack, REST).await;
    hit(pack);
    s.dir.set(-1.0);
    if s.x.get() < 154.0 {
        stride(s, s.stage().1.min(154.0), 2.0).await;
        s.dir.set(-1.0);
    }
    let bx = (SERVER + 46.0).max(s.x.get() - 80.0);
    let b = cell(Thing { x: bx, up: 0.0, jaw: 0.0, dx: 0.0, claw: 0 });
    let own = |high: f64| {
        if let Some(f) = &*s.fight.borrow() {
            f.own.set(Some(high));
        }
    };
    own(42.0);
    for (i, p) in pack.iter().enumerate() {
        p.x.set(bx + 4.0 - i as f64);
    }
    let art = pic("apostle");
    let thing = paint(with!((b) move |_, g| {
        let b = b.get();
        let h = art.height().min(round(b.up));
        let (x, y, j, m) = (round(b.x + b.dx) - 23.0, GROUND + 1.0 - h, round(b.jaw), h.min(21.0));
        if j != 0.0 {
            g.fill(c('e'), x + 9.0, y + 18.0, 28.0, j + 5.0);
        }
        g.part(art, [0.0, 0.0, 46.0, m], [x, y - j, 46.0, m]);
        if h > 21.0 {
            g.part(art, [0.0, 21.0, 46.0, h - 21.0], [x, y + 21.0, 46.0, h - 21.0]);
        }
        for k in 0..if b.claw > 0 { 3 } else { 0 } {
            let (x0, y0) = (x + f64::from(40 + k * 2), GROUND - 30.0 + f64::from(k * 4));
            for i in 0..b.claw * 5 {
                let n = f64::from(i);
                g.fill(c(if i > b.claw * 5 - 5 { 'W' } else { 'R' }), round(x0 + n * 1.3), round(y0 + n * n * 0.02 + n * 0.45), 2.0, 2.0);
            }
        }
    }));
    let change = |f: &dyn Fn(&mut Thing)| {
        let mut v = b.get();
        f(&mut v);
        b.set(v);
    };
    s.fx.put(thing.clone());
    turn(s, 5, READY).await;
    for i in 0..20 {
        change(&|b| (b.up, b.dx) = (f64::from(i) * 1.6, f64::from(i % 2)));
        s.dark.set((f64::from(i) * 0.02).min(0.25));
        if i % 4 == 0 {
            s.shake.set(5);
        }
        for q in [-1.0, 1.0] {
            let x = bx + q * s.between(4.0, 18.0);
            s.fly(if i % 2 == 1 { "gore" } else { "smoke" }, x, GROUND - 2.0, q * 0.8, -s.between(0.6, 2.0), 12);
        }
        if i == 6 {
            s.say_one(&["There you are.", "Finally. A big one.", "You are the one they are afraid of?"], 2.4);
        }
        frame().await;
    }
    change(&|b| (b.up, b.dx) = (99.0, 0.0));
    for i in 0..14 {
        change(&|b| (b.jaw, b.dx) = (f64::from(i.min(6)), if i % 2 == 1 { 1.0 } else { -1.0 }));
        s.shake.set(8);
        set(s, Stance { wind: 1.0, ..READY });
        if i % 7 == 0 {
            s.fly_in("RAAAH", bx + 26.0, GROUND - 38.0, (0.9, -0.2), 12, c('R'));
        }
        frame().await;
    }
    change(&|b| (b.jaw, b.dx) = (1.0, 0.0));
    // its claw, on the flat of the sword
    turn(s, 4, BLOCK).await;
    for i in 1..=4 {
        change(&|b| b.claw = i);
        frame().await;
    }
    s.shake.set(14);
    s.stark.set(1);
    let (sx, sy) = along(s, 24.0);
    s.sparks(sx, sy, 18);
    s.fly("CLANG", s.x.get() - 40.0, GROUND - 46.0, 0.0, -0.4, 10);
    let pushed = s.x.get();
    for i in 1..=8 {
        s.x.set((pushed + 24.0 * (1.0 - (1.0 - f64::from(i) / 8.0).powi(2))).min(s.stage().1));
        change(&|b| b.claw = if i < 3 { 4 } else { 0 });
        s.fly("smoke", s.x.get() - 10.0, GROUND - 1.0, -0.6, -0.3, 8);
        s.fly("ember", s.x.get() - 12.0, GROUND - 1.0, -1.0, -0.8, 8);
        frame().await;
    }
    hold(s, 5).await;
    // a shot into the open mouth
    turn_and(s, 4, Stance { cannon: true, ..TAKE_AIM }, |i| change(&|b| b.jaw = f64::from(1 + i))).await;
    s.say_one(&["Eat this.", "Say aah."], 1.4);
    hold(s, 5).await;
    let (x, y) = muzzle(s);
    s.bright.set(0.4);
    s.shake.set(18);
    s.hurt(0.45, 4000 + s.below(999));
    for i in 0..8 {
        set(s, Stance { cannon: true, arm: (19.0, -26.0), lean: -3.0, wind: 1.0, ..TAKE_AIM });
        s.fx.put(paint(with!((thing) move |s, g| {
            thing(s, g);
            for (ch, q) in [('R', 0), ('O', 2), ('E', 4)] {
                let r = f64::from(9 - i - q);
                if r > 0.0 {
                    for k in 0..9 {
                        let k = f64::from(k) / 8.0;
                        disc(g, x + (bx + 8.0 - x) * k, y + (GROUND - 16.0 - y) * k, round(r / 2.0).max(1.0), c(ch));
                    }
                    disc(g, bx, GROUND - 16.0, r + 3.0, c(ch));
                }
            }
        })));
        change(&|b| b.dx = if i % 2 == 1 { -2.0 } else { -4.0 });
        if i < 5 {
            let at = bx + s.between(-10.0, 10.0);
            s.fly("smoke", at, GROUND - 18.0, s.between(-1.0, 1.0), -1.0, 16);
            let dx = s.between(-2.0, 2.0);
            s.fly("gore", bx, GROUND - 16.0, dx, -s.between(0.6, 2.4), 14);
        }
        frame().await;
    }
    s.fx.put(thing);
    change(&|b| (b.jaw, b.dx) = (4.0, -3.0));
    turn(s, 4, Stance { drop: 6.0, ..HIGH }).await;
    // and now from above
    let (from, to) = (s.x.get(), bx + 34.0);
    for i in 1..=8 {
        let k = f64::from(i) / 8.0;
        s.y.set(round(40.0 * (k * PI * 0.6).sin()));
        s.x.set(from + (to - from) * k);
        set(s, LEAP);
        if i == 1 {
            s.shake.set(6);
        }
        frame().await;
    }
    for i in 1..=2 {
        s.y.set(f64::from(40 - i * 20));
        let p = LEAP.toward(DOWN, f64::from(i) / 2.0);
        set(s, p);
        show_sweep(s, -2.3, p.blade.unwrap_or(0.0), p);
        frame().await;
    }
    s.y.set(0.0);
    set(s, DOWN);
    s.over.none();
    s.stark.set(4);
    s.shake.set(28);
    s.hurt(1.0, 66_666);
    let seam = bx - 3.0;
    for i in 0..9 {
        s.over.put(paint(move |_, g| g.fill(c('W'), round(seam), 0.0, if i < 3 { 2.0 } else { 1.0 }, GROUND)));
        frame().await;
    }
    s.over.none();
    for i in 0..18 {
        s.fx.put(paint(move |_, g| {
            for (q, side) in [(0.0, -1.0), (1.0, 1.0)] {
                let (x, y) = (round(seam - 23.0 + q * 23.0 + side * f64::from(i) * 0.8), GROUND + 1.0 - art.height() + round(f64::from(i * i) * 0.1));
                let h = (GROUND + 1.0 - y).max(1.0);
                g.part(art, [q * 23.0, 0.0, 23.0, h], [x, y, 23.0, h]);
            }
        }));
        for _ in 0..if i < 12 { 3 } else { 0 } {
            let (x, y) = (seam + s.between(-3.0, 3.0), GROUND - s.between(4.0, 26.0));
            let dx = s.between(-1.8, 1.8);
            s.fly("gore", x, y, dx, -s.between(0.8, 2.8), 16);
        }
        if i == 3 {
            s.shake.set(12);
            fell(s, pack, false);
        }
        frame().await;
    }
    s.fx.none();
    s.dark.set(0.0);
    turn(s, 6, Stance { blood: true, ..GUARD }).await;
    s.say_one(&["I have met worse. On Tuesdays.", "Big mouth. Nothing behind it.", "Is that all of you?"], 3.0);
    hold(s, 30).await;
    turn(s, 6, REST).await;
}

/// One of the hundred.
struct Demon {
    x: f64,
    y: f64,
    at: f64,
    dead: bool,
}

/// Level 6, only in a real flood of ads: a hundred of them, and one of him.
pub async fn berserk(s: &World, pack: &Pack) {
    let own = s.suit.get();
    if own {
        closer(s, pack, READY).await;
    } else {
        far(s).await;
    }
    s.doom.set(true);
    let (home, left) = (s.x.get().max(s.stage().0 + 58.0), SERVER + 40.0);
    let horde: Vec<Demon> = (0..40)
        .map(|i| Demon { x: SERVER + 24.0 + f64::from(i * 37 % 40) / 40.0 * (home - SERVER - 74.0).max(20.0), y: [0.0, 5.0, 0.0, 9.0, 3.0, 14.0][i as usize % 6], at: f64::from(i) * 0.6, dead: false })
        .collect();
    let (horde, since) = (Rc::new(RefCell::new(horde)), cell(0));
    s.sky.put(paint(with!((horde, since) move |s, g| {
        let t = s.frame.get();
        for (i, h) in horde.borrow().iter().enumerate().filter(|(_, h)| !h.dead && f64::from(since.get()) > h.at) {
            let i = i as i64;
            g.image(pic(if (t + i * 2) % 6 < 3 { "demon1" } else { "demon2" }), round(h.x) - 5.0, GROUND - 8.0 - h.y - if (t + i) % 9 < 2 { 1.0 } else { 0.0 });
        }
    })));
    if own {
        set(s, READY);
    } else {
        s.pose.set(Pose { view: "side", l: "mid", feet: "a", ..P });
    }
    s.say(if own { "A hundred. Good." } else { "That is not a wave. That is a FLOOD." }, 2.6);
    while since.get() < 28 {
        if since.get() % 5 == 0 {
            s.shake.set(3);
        }
        frame().await;
        since.set(since.get() + 1);
    }
    if !own {
        knocked(s, pack).await;
        s.fx.none();
        s.dark.set(0.0);
        don(s, "BERSERK.").await;
        s.doom.set(true);
    }
    hit(pack);
    let kill = |from: f64, to: f64, group: usize| {
        let mut n = 0;
        for (i, h) in horde.borrow_mut().iter_mut().enumerate() {
            if h.dead || i % 5 > group || h.x < from.min(to) - 26.0 || h.x > from.max(to) + 26.0 {
                continue;
            }
            h.dead = true;
            n += 1;
            let dx = s.between(-2.2, 2.2);
            s.fly(if i % 2 == 1 { "top" } else { "low" }, h.x, GROUND - 5.0 - h.y, dx, -s.between(0.8, 2.8), 14);
            if n < 9 {
                let dx = s.between(-2.0, 2.0);
                s.fly("gore", h.x, GROUND - 5.0 - h.y, dx, -s.between(0.6, 2.4), 12);
            }
        }
    };
    // through them, and back, and again
    for k in 0..4 {
        let (a, b) = (s.x.get(), if k % 2 == 1 { home } else { left });
        s.dir.set(if b < a { -1.0 } else { 1.0 });
        turn(s, 2, Stance { drop: 6.0, lean: 7.0, ..READY }).await;
        for i in 1..=5 {
            let u = f64::from(i) / 5.0;
            s.x.set(a + (b - a) * u);
            s.y.set(round((u * PI).sin() * (2 + k * 3) as f64));
            let p = Stance { wind: 1.0, jaw: 3.0, feet: if i % 2 == 1 { CUT.feet } else { READY.feet }, ..HIGH.toward(CUT, (f64::from(i) / 3.0).min(1.0)) };
            set(s, p);
            show_sweep(s, HIGH.blade.unwrap_or(0.0), p.blade.unwrap_or(0.0), p);
            kill(a, s.x.get(), k);
            frame().await;
        }
        s.y.set(0.0);
        s.hurt(0.15, 66_000 + s.below(6000));
        s.shake.set(11);
        if k % 2 == 1 {
            s.stark.set(1);
        }
        hold(s, 2).await;
        s.over.none();
    }
    s.dir.set(-1.0);
    // the last one comes from above
    turn(s, 3, Stance { drop: 6.0, ..HIGH }).await;
    let (x1, x2) = ((lead(pack) + 26.0).min(home).max(left + 14.0), s.x.get());
    for i in 1..=7 {
        let k = f64::from(i) / 7.0;
        s.y.set(round(72.0 * (k * PI / 2.0).sin()));
        s.x.set(x2 + (x1 - x2) * k);
        set(s, LEAP);
        frame().await;
    }
    for i in 0..7 {
        s.dark.set(f64::from(i) * 0.06);
        frame().await;
    }
    for y in [38.0, 12.0] {
        s.y.set(y);
        set(s, DIVE);
        frame().await;
    }
    s.y.set(0.0);
    set(s, DOWN);
    s.dark.set(0.0);
    s.bright.set(0.5);
    s.stark.set(4);
    s.shake.set(28);
    kill(0.0, s.w.get(), 9);
    s.hurt(1.0, 666_666);
    fell(s, pack, false);
    for i in 0..12 {
        s.over.put(paint(move |_, g| {
            for (k, colour) in [c('W'), PINK, c('R'), c('q')].into_iter().enumerate() {
                let r = f64::from(i * 16) - k as f64 * 9.0;
                for q in if r > 0.0 { &[-1.0, 1.0][..] } else { &[] } {
                    g.fill(colour, round(x1 - 24.0 + q * r), GROUND - 24.0 + f64::from(i), 3.0, f64::from(25 - i));
                }
            }
        }));
        if i < 7 {
            for q in [-1.0, 1.0] {
                s.fly(if i % 2 == 1 { "smoke" } else { "ember" }, x1 - 24.0 + q * f64::from(i) * 14.0, GROUND - 3.0, q * 0.7, -s.between(0.6, 2.0), 14);
            }
        }
        frame().await;
    }
    s.over.none();
    s.sky.none();
    hold(s, 10).await;
    turn(s, 7, Stance { blood: true, ..GUARD }).await;
    s.say_one(&["Too big to be called an ad blocker.", "The flood is over.", "Still standing."], 3.2);
    hold(s, 32).await;
    s.doom.set(false);
    if own {
        turn(s, 6, REST).await;
        return;
    }
    turn(s, 6, KNEEL).await;
    s.bright.set(0.5);
    s.form.set("guts");
    s.knight.set(None);
    plates(s, 14, 16);
    pose_with(s, 24, Pose { eyes: "shut", ..P }, &planted(16.0)).await;
    s.form.set("");
}

// ------------------------------------------------------------------ the armour

/// The armour falls off.
fn plates(s: &World, n: i32, life: i32) {
    for i in 0..n {
        let (x, y) = (s.x.get() + s.between(-9.0, 9.0), GROUND - s.between(4.0, 26.0));
        let dx = s.between(-2.6, 2.6);
        s.fly(if i % 2 == 1 { "plate" } else { "smoke" }, x, y, dx, -s.between(0.6, 2.6), life);
    }
}

/// The sword in the ground, without him.
fn planted(x: f64) -> Prop {
    let mut blade = Canvas::new(16, 36);
    sword(&mut blade, 8.0, 9.0, PI / 2.0, false);
    prop(move |_, g, at, y| g.image(&blade, round(at - x) - 8.0, y - 36.0))
}

/// The armour closes around Tux.
async fn don(s: &World, word: &str) {
    s.doom.set(true);
    s.form.set("guts");
    s.knight.set(None);
    s.fall.set(false);
    s.y.set(0.0);
    s.dir.set(-1.0);
    s.prop.none();
    s.fx.none();
    // the mark on his neck begins to bleed, and the sun goes out
    s.over.put(paint(|s, g| {
        let (x, y) = (round(s.x.get()) - 1.0, GROUND - 9.0);
        for (i, j) in BRAND {
            g.fill(if s.frame.get() % 4 < 2 { c('R') } else { PINK }, x + i, y + j, 1.0, 1.0);
        }
    }));
    for i in 0..26 {
        s.pose.set(Pose { eyes: if !(9..=20).contains(&i) { "shut" } else { "open" }, ..P });
        s.dark.set((f64::from(i) * 0.02).min(0.45));
        if i > 5 && i % 3 == 0 {
            s.fly("gore", s.x.get(), GROUND - 6.0, s.between(-0.3, 0.3), 0.2, 10);
            s.shake.set(2);
        }
        frame().await;
    }
    // plate by plate, and every plate makes him bigger
    s.hide.set(true);
    for i in 0..25 {
        let n = f64::from(i);
        s.over.put(paint(move |s, g| {
            let t = s.frame.get();
            for k in 0..14 {
                let h = round((10 + (k * 7 + t * 5) % 11) as f64 * (1.0 + n / 22.0));
                let a = k as f64 - 6.5;
                g.fill(if k % 4 != 0 { BLACK } else { c('q') }, round(s.x.get() + a * (1.6 + n * 0.06) + ((t + k) as f64).sin() * 1.5), GROUND + 1.0 - h, 2.0, h);
            }
            let p = Stance { drop: 5.0 - n * 0.2, two: false, hand: (-9.0, -12.0), blade: None, wind: ((6.0 + n) / 30.0).min(1.0), ..KNEEL };
            s.draw_knight(g, s.x.get(), GROUND + 1.0, &p, Show { dir: -1.0, t: t as f64, floor: 0.0, ink: Some(BLACK), size: 0.5 + 0.1 * f64::from((i / 5).min(5)) });
        }));
        if i % 5 == 0 {
            s.fly_in("CLANG", s.x.get() + if i % 10 != 0 { 14.0 } else { -36.0 }, GROUND - s.between(14.0, 34.0), (0.0, -0.5), 9, c('G'));
            s.shake.set(7);
            let x = s.x.get() + s.between(-9.0, 9.0);
            s.sparks(x, GROUND - s.between(8.0, 24.0), 5);
        }
        s.dark.set(0.45 + n * 0.015);
        frame().await;
    }
    // a moment of nothing. Then an eye.
    for i in 0..13 {
        s.dark.set(0.95);
        s.over.none();
        if i >= 5 {
            s.over.put(paint(move |s, g| {
                let (x, y) = (round(s.x.get()) - 7.0, GROUND - 28.0);
                g.fill(c('R'), x, y, 5.0, 1.0);
                g.fill(c('R'), x + 3.0, y - 1.0, 3.0, 1.0);
                if i > 6 {
                    g.fill(c('R'), x - 1.0, y + 1.0, 3.0, 1.0);
                    g.fill(c('W'), x + 1.0, y, 2.0, 1.0);
                }
                if i > 8 {
                    g.fill(c('q'), x + 6.0, y - 1.0, f64::from((i - 8) * 5), 1.0);
                }
            }));
        }
        frame().await;
    }
    s.hide.set(false);
    s.form.set("berserk");
    set(s, ROAR);
    s.dark.set(0.0);
    s.stark.set(3);
    s.bright.set(0.5);
    s.gloom.set(1.0);
    s.say(word, 3.0);
    howl(s, 20).await;
    turn(s, 3, HIGH).await;
    swing(s, HIGH, CUT, (1, 3, 7), || {
        s.shake.set(12);
        s.sparks(along(s, REACH).0, GROUND - 1.0, 14);
    })
    .await;
    turn(s, 7, REST).await;
    s.doom.set(false);
}

/// Berserk mode was switched on on the admin page, or its hour is over.
pub async fn armour(s: &World, on: bool) {
    if on {
        pose(s, 3, P).await;
        don(s, "BERSERK.").await;
        s.suit.set(true);
        s.form.set("");
        hold(s, 14).await;
        return;
    }
    turn(s, 8, GUARD).await;
    s.say("The hour is over.", 3.0);
    hold(s, 16).await;
    turn(s, 10, KNEEL).await;
    hold_and(s, 10, |i| {
        if i % 3 == 0 {
            s.shake.set(2);
            let x = s.x.get() + s.between(-8.0, 8.0);
            s.sparks(x, GROUND - s.between(8.0, 24.0), 3);
        }
    })
    .await;
    s.bright.set(0.6);
    s.shake.set(10);
    s.suit.set(false);
    s.knight.set(None);
    s.form.set("guts");
    plates(s, 16, 18);
    let sword = planted(16.0);
    pose_with(s, 16, Pose { eyes: "shut", ..P }, &sword).await;
    s.say_one(&["That thing is heavy.", "I need a fish. And a nap.", "Did we win? We won."], 3.4);
    pose_with(s, 26, Pose { l: "hold", r: "hold", ..P }, &sword).await;
    s.form.set("");
    pose_with(s, 14, Pose { eyes: "happy", ..P }, &sword).await;
    s.burst("smoke", s.x.get() - 16.0, 8, 1.0, 1.4, 12);
    pose(s, 6, Pose { eyes: "happy", ..P }).await;
}

// ------------------------------------------------------------------ what he does while it is on

fn growl(s: &World) -> String {
    let mut q: Vec<String> =
        ["Come.", "Next.", "Bring more.", "Step into my range.", "This sword was made for bigger things.", "I am still standing. Are you?", "No ad gets out of here alive.", "Behind me is a router. You will not touch it."].map(String::from).into();
    if let Some(n) = s.live(|v| v.dns.map(|d| d.blocked)).flatten().filter(|n| *n > 0) {
        q.push(format!("{} of them. I remember none.", thousands(n)));
    }
    s.pick(&q)
}

/// The far end of the stage from here, `edge` pixels before it ends.
fn other_end(s: &World, edge: f64) -> f64 {
    if s.x.get() > s.w.get() * 0.33 { s.stage().0 + edge } else { s.stage().1 - edge }
}

/// Hands on the sword, eyes on the road.
pub async fn guard(s: &World) {
    s.dir.set(-1.0);
    turn_and(s, 7, GUARD, |i| {
        if i == 6 {
            s.shake.set(4);
            s.sparks(s.x.get() - 18.0, GROUND - 1.0, 6);
        }
    })
    .await;
    if s.rnd() < 0.5 {
        s.say(growl(s), 3.0);
    }
    for i in 0..4 {
        hold(s, 18).await;
        set(s, Stance { nod: f64::from(i % 2), ..GUARD });
    }
    turn(s, 6, REST).await;
}

/// Up and down, and the ground feels every step.
pub async fn go_to(s: &World, x: f64) {
    stride(s, x, 1.6).await;
    hold(s, 30).await;
}
pub async fn walk(s: &World) {
    stride(s, other_end(s, 6.0), 1.2).await;
    hold(s, 20).await;
    if s.rnd() < 0.4 {
        s.say(growl(s), 3.0);
    }
    hold(s, 16).await;
}

/// The sword drags behind him and draws a line of sparks.
pub async fn drag(s: &World) {
    let p = Stance { hand: (-12.0, -13.0), blade: Some(-3.55), arm: (11.0, -10.0), lean: 2.0, ..REST };
    turn(s, 5, p).await;
    stride_and(s, other_end(s, 10.0), 1.0, p, || {
        let (dir, x) = (s.dir.get(), s.x.get() - s.dir.get() * 50.0);
        if s.frame.get() % 2 == 1 {
            let dx = -dir * s.between(0.0, 1.0);
            s.fly("ember", x, GROUND - 1.0, dx, -s.between(0.4, 1.6), 9);
            s.fly("spark", x, GROUND - 1.0, dir * 0.3, -0.9, 5);
        }
    })
    .await;
    hold(s, 10).await;
    turn(s, 6, REST).await;
}

/// Three blows at nobody. The air does not enjoy it.
pub async fn kata(s: &World) {
    s.dir.set(if s.x.get() > s.w.get() * 0.3 { -1.0 } else { 1.0 });
    swing(s, HIGH, CUT, (7, 3, 6), || s.shake.set(6)).await;
    swing(s, CUT, Stance { blade: Some(-2.95), jaw: 1.0, ..HIGH }, (2, 4, 5), || ()).await;
    for i in 0..14 {
        let a = f64::from(i) * 0.9 - 2.95;
        let p = Stance { blood: false, blade: Some(a), hand: (8.0 + 4.0 * a.cos(), -18.0), ..CUT };
        set(s, p);
        show_sweep(s, a - 2.2, a, p);
        if i % 3 == 0 {
            let x = s.x.get() + s.between(-9.0, 9.0);
            s.fly("smoke", x, GROUND - 2.0, s.between(-1.6, 1.6), -0.3, 9);
        }
        frame().await;
    }
    s.over.none();
    turn(s, 3, DOWN).await;
    s.shake.set(14);
    s.sparks(along(s, 30.0).0, GROUND - 1.0, 14);
    hold(s, 16).await;
    turn(s, 8, REST).await;
}

pub async fn howl(s: &World, n: i32) {
    let at = s.x.get();
    turn(s, 3, ROAR).await;
    s.fx.put(paint(move |s, g| {
        let y = GROUND - 26.0;
        for k in 0..3 {
            let r = ((s.frame.get() * 5 + k * 17) % 52 + 14) as f64;
            for i in 0..46 {
                let a = f64::from(i) / 46.0 * 2.0 * PI;
                let y1 = y + a.sin() * r * 0.6;
                if y1 < GROUND {
                    g.fill(c(if k > 0 { 'q' } else { 'R' }), round(at + a.cos() * r), round(y1), 2.0, 1.0);
                }
            }
        }
    }));
    for i in 0..n {
        s.shake.set(5);
        set(s, Stance { nod: -f64::from(i % 2), jaw: if i % 4 < 3 { 3.0 } else { 2.0 }, ..ROAR });
        if i % 2 == 1 {
            let x = at + s.between(-26.0, 26.0);
            s.fly("smoke", x, GROUND - 1.0, s.between(-1.6, 1.6), -0.3, 9);
        }
        frame().await;
    }
    s.fx.none();
}

pub async fn roar(s: &World) {
    s.dir.set(-1.0);
    turn(s, 6, Stance { drop: 5.0, ..READY }).await;
    hold(s, 6).await;
    howl(s, 26).await;
    turn(s, 7, REST).await;
}

/// Something else lives in this armour. It would like to come out.
pub async fn beast(s: &World) {
    if s.x.get() > s.router() - 90.0 {
        stride(s, s.router() - 96.0, 1.4).await;
    }
    s.dir.set(-1.0);
    turn(s, 6, Stance { nod: 1.0, eye: 0.3, ..GUARD }).await;
    let (open, seen) = (cell(0.0), cell(0.0));
    // it stands behind him, three times his size, with its jaws around his head
    s.fx.put(paint(with!((open, seen) move |s, g| {
        let t = s.frame.get();
        let (x, y) = (s.x.get() + 46.0 + if t % 8 < 4 { 1.0 } else { 0.0 }, GROUND - 12.0 - 2.0 * round(open.get()));
        g.alpha(seen.get());
        for k in 0..22 {
            let h = (12 + (k * 11 + t * 2) % 17 + k.min(21 - k)) as f64;
            g.fill(BLACK, round(x - 16.0 + k as f64 * 3.0 + (t as f64 * 0.3 + k as f64).sin() * 2.0), GROUND - h, 4.0, h);
        }
        s.draw_beast(g, x, y, round(open.get()));
        g.alpha(1.0);
    })));
    for i in 0..26 {
        seen.set((f64::from(i) * 0.05).min(0.95));
        if i == 14 {
            s.say("...", 1.6);
        }
        frame().await;
    }
    for i in 0..10 {
        open.set(f64::from(i.min(4)));
        s.shake.set(if i > 3 { 9 } else { 2 });
        if i == 4 {
            s.fly_in("GRRR", s.x.get() + 66.0, GROUND - 40.0, (0.3, -0.2), 16, c('R'));
        }
        frame().await;
    }
    for _ in 0..12 {
        s.shake.set(5);
        frame().await;
    }
    turn(s, 2, GUARD).await;
    s.shake.set(12);
    s.sparks(s.x.get() - 18.0, GROUND - 1.0, 10);
    s.say_one(&["Down. This is MY fight.", "Not yet.", "Stay on your chain."], 2.6);
    open.set(0.0);
    for i in 0..9 {
        seen.set((0.95 - f64::from(i) * 0.11).max(0.0));
        frame().await;
    }
    s.fx.none();
    hold(s, 18).await;
    turn(s, 6, REST).await;
}

/// A fire, a fish and the sword within reach.
pub async fn camp(s: &World, hungry: bool) {
    s.dir.set(-1.0);
    turn(s, 8, Stance { eye: 0.5, ..KNEEL }).await;
    let p = Stance { two: false, blade: None, hand: (12.0, -9.0), arm: (14.0, -10.0), eye: 0.35, ..KNEEL };
    let (fish, sword) = (cell(true), planted(-20.0));
    s.prop.put(prop(with!((fish) move |s, g, x, y| {
        sword(s, g, x, y);
        let at = round(x) - 28.0;
        g.fill(c('n'), at - 5.0, y - 2.0, 11.0, 2.0);
        g.fill(c('N'), at - 3.0, y - 3.0, 7.0, 1.0);
        for i in -4..=4i64 {
            let h = (9 - i.abs() * 2 + ((s.frame.get() * 3 + i * 5) & 3)).max(1) as f64;
            for (ch, part) in [('R', 1.0), ('O', 0.7), ('E', 0.3)] {
                let high = (h * part).floor();
                g.fill(c(ch), at + i as f64, y - 2.0 - high, 1.0, high);
            }
        }
        if fish.get() {
            line(g, (x - 15.0, y - 9.0), (at + 1.0, y - 14.0), c('N'));
            g.image(pic("fish"), at - 5.0, y - 18.0);
        }
    })));
    turn(s, 4, p).await;
    if hungry {
        s.say("Meat.", 3.0);
    } else {
        s.say_one(&["Quiet. I do not trust quiet.", "They come back. They always come back.", "Sleep. I am on watch."], 3.0);
    }
    hold_and(s, if hungry { 40 } else { 60 }, |i| {
        if i % 3 == 0 {
            let x = s.x.get() - 28.0 + s.between(-3.0, 3.0);
            s.fly("ember", x, GROUND - 10.0, s.between(-0.2, 0.2), -0.9, 14);
        }
    })
    .await;
    if hungry {
        fish.set(false);
        for i in 0..12 {
            set(s, Stance { jaw: if i % 4 < 2 { 2.0 } else { 0.0 }, arm: (15.0, -21.0), ..p });
            if i % 4 == 0 {
                s.fly("bone", s.x.get() - 14.0, GROUND - 22.0, -0.8, -1.0, 12);
                s.fly_in("CRUNCH", s.x.get() - 42.0, GROUND - 40.0, (-0.1, -0.3), 8, c('E'));
            }
            frame().await;
        }
        hold(s, 10).await;
    }
    s.prop.none();
    set(s, KNEEL);
    s.burst("smoke", s.x.get() - 28.0, 5, 0.6, 1.0, 9);
    turn(s, 8, REST).await;
}

/// `chosen`: somebody wants to see it, and the real ads have to wait.
pub async fn train(s: &World, chosen: bool) {
    stride(s, (s.stage().0 + 58.0).max(150.0), 2.0).await;
    s.dir.set(-1.0);
    let pack: Vec<Rc<Bug>> = (0..4).map(|i| Bug::dummy(s.x.get() - 48.0 - i as f64 * 11.0, i, 1)).collect();
    s.bugs.borrow_mut().extend(pack.iter().cloned());
    for b in &pack {
        s.burst("smoke", b.x.get(), 2, 1.0, 1.0, 8);
    }
    s.say_one(&["Wood. It will have to do.", "Nobody left to fight. Again.", "The sword gets bored."], 2.4);
    for _ in 0..26 {
        if !chosen && !s.waiting().is_empty() {
            pack.iter().for_each(|b| b.dead.set(true));
            return;
        }
        set(s, Stance { lift: breath(s), ..REST });
        frame().await;
    }
    hunt(s, &pack, true).await;
}

// ------------------------------------------------------------------ things that happen on the router

pub async fn hello(s: &World, n: &[u32]) {
    s.dir.set(1.0);
    turn(s, 5, REST).await;
    s.say(if n.len() > 1 { format!("{} new devices. Stay behind me.", n.len()) } else { format!("Device {}. Stay behind me.", n[0]) }, 3.4);
    turn(s, 5, RAISE).await;
    hold(s, 16).await;
    turn(s, 6, REST).await;
}

pub async fn bye(s: &World, n: &[u32]) {
    s.dir.set(1.0);
    s.say(if n.len() > 1 { format!("{} devices left. Alive.", n.len()) } else { format!("Device {} left. Alive.", n[0]) }, 3.0);
    hold(s, 26).await;
}

pub async fn score(s: &World, rate: &str) {
    s.say(format!("{rate}. Faster than ever."), 4.0);
    kata(s).await;
}

pub async fn level_up(s: &World, n: u64) {
    s.say(format!("Level {n}. The sword feels lighter."), 4.0);
    turn(s, 5, RAISE).await;
    for _ in 0..8 {
        let (x, y) = along(s, REACH);
        let x = x + s.between(-2.0, 2.0);
        s.fly("spark", x, y.max(3.0), s.between(-1.0, 1.0), -0.3, 9);
        hold(s, 3).await;
    }
    turn(s, 6, REST).await;
}

pub async fn back(s: &World) {
    s.say("The line lives.", 4.0);
    turn(s, 4, RAISE).await;
    howl(s, 14).await;
    turn(s, 6, REST).await;
}

pub async fn puzzled(s: &World) {
    s.say("No word from the internet. I do not like it.", 5.0);
    s.dir.set(1.0);
    turn(s, 7, GUARD).await;
    let mut i = 0;
    while s.state() == Some(NetState::Unknown) {
        hold(s, 20).await;
        if i % 5 == 4 {
            s.dir.set(-s.dir.get());
        }
        i += 1;
    }
}

pub async fn repair(s: &World) {
    s.say(if s.state() == Some(NetState::NoUplink) { "Somebody pulled the plug. Bad idea." } else { "Something cut the line. I will find it." }, 5.0);
    stride(s, s.gap() - 22.0, 2.4).await;
    s.dir.set(1.0);
    turn(s, 6, GRIP).await;
    let mut n = 0;
    while s.broken() {
        hold_and(s, 24, |i| {
            if i % 3 == 0 {
                s.sparks(s.gap() + s.between(-3.0, 3.0), GROUND - 4.0, 2);
            }
            if i % 8 == 0 {
                s.shake.set(3);
            }
        })
        .await;
        if n % 5 == 3 {
            s.say_one(&["Hold. HOLD.", "Not like this.", "I have held worse things together."], 3.0);
        }
        n += 1;
    }
}
