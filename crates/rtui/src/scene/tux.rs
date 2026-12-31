//! What Tux does. Every act is a function that goes on by one frame at each `frame().await`; what it draws beside
//! him (a guitar, lightning, a spaceship) it puts into the world's slots.

use super::art::{BG, LINE, P, Pose, c, pic, sign, tux, wide};
use super::canvas::{Canvas, Rgba, hex, round};
use super::dark;
use super::world::*;
use crate::sample::NetState;
use std::cell::RefCell;
use std::f64::consts::PI;
use std::rc::Rc;

/// Once around, as good as.
const TURN: f64 = 628.0 / 100.0;

const AIM: Pose = Pose { view: "side", l: "fore", feet: "a", ..P };
const HAPPY: Pose = Pose { eyes: "happy", ..P };
const CHEER: Pose = Pose { eyes: "happy", l: "up", r: "up", ..P };

// ------------------------------------------------------------------ the basics

pub async fn pose(s: &World, n: i64, p: Pose) {
    s.pose.set(p);
    s.prop.none();
    frames(n).await;
}
pub async fn pose_with(s: &World, n: i64, p: Pose, held: &Prop) {
    s.pose.set(p);
    s.prop.put(held.clone());
    frames(n).await;
}

async fn go(s: &World, x: f64, speed: f64) {
    walk_to(s, x, speed, false).await;
}
async fn walk_to(s: &World, x: f64, speed: f64, backwards: bool) {
    let (a, b) = s.stage();
    let to = x.max(a).min(b);
    s.prop.none();
    s.dir.set(if to >= s.x.get() { 1.0 } else { -1.0 });
    let step = s.dir.get() * speed;
    if backwards {
        s.dir.set(-s.dir.get());
    }
    let mut i = 0;
    while (to - s.x.get()).abs() > speed {
        s.x.set(s.x.get() + step);
        s.pose.set(Pose { view: "side", feet: if i % 4 < 2 { "a" } else { "b" }, l: if i % 4 < 2 { "back" } else { "fore" }, ..P });
        s.y.set(if !backwards && i % 4 == 1 { 1.0 } else { 0.0 });
        frame().await;
        i += 1;
    }
    s.y.set(0.0);
    pose(s, 2, P).await;
}

async fn jump(s: &World, high: f64) {
    pose(s, 1, HAPPY).await;
    for i in 1..=9 {
        let k = f64::from(i) / 9.0;
        s.pose.set(Pose { feet: "tuck", ..CHEER });
        s.y.set(round(high * 4.0 * k * (1.0 - k)));
        frame().await;
    }
    s.y.set(0.0);
    s.pose.set(P);
}

fn somewhere(s: &World) -> f64 {
    let (a, b) = s.stage();
    s.between(a, b)
}

// ------------------------------------------------------------------ gags

#[derive(Clone, Copy)]
struct Saucer {
    x: f64,
    y: f64,
    legs: i32,
    /// It leans.
    tilt: f64,
    /// For the way back into space.
    size: f64,
    /// How far the passenger has climbed out of the open dome; `None`: the dome is shut.
    up: Option<f64>,
    empty: bool,
    eyes: &'static str,
}

/// The spaceship with its feet, if they are out, on (x, y).
fn saucer(s: &World, g: &mut Canvas, p: Saucer) {
    const HULL: f64 = 34.0;
    const GLASS: [f64; 12] = [4.0, 6.0, 8.0, 9.0, 10.0, 10.0, 11.0, 11.0, 11.0, 11.0, 11.0, 11.0];
    let mut ship = Canvas::new(48, 48);
    let q = &mut ship;
    for i in 0..p.legs {
        let i = f64::from(i);
        q.fill(c('S'), 12.0 - i, HULL + 8.0 + i, 2.0, 1.0);
        q.fill(c('S'), 34.0 + i, HULL + 8.0 + i, 2.0, 1.0);
    }
    if p.legs > 3 {
        q.fill(c('S'), 7.0, HULL + 12.0, 6.0, 1.0);
        q.fill(c('S'), 35.0, HULL + 12.0, 6.0, 1.0);
    }
    if p.up.is_none() {
        for (i, w) in GLASS.iter().enumerate() {
            q.fill(hex(0x16324a), 24.0 - w, HULL - 11.0 + i as f64, 2.0 * w, 1.0);
        }
    }
    if !p.empty {
        let h = (10.0 + p.up.unwrap_or(0.0)).min(24.0);
        let arms = if p.up.is_some_and(|u| u > 0.0) { "up" } else { "down" };
        q.part(&tux(Pose { eyes: p.eyes, l: arms, r: arms, ..P }, ""), [0.0, 4.0, 28.0, h], [10.0, HULL + 1.0 - h, 28.0, h]);
    }
    if p.up.is_none() {
        q.fill(c('B'), 20.0, HULL - 12.0, 8.0, 1.0);
        for (i, w) in GLASS.iter().enumerate() {
            let edge = if i > 0 && *w != GLASS[i - 1] { w - GLASS[i - 1] } else { 1.0 };
            q.fill(c('B'), 24.0 - w, HULL - 11.0 + i as f64, edge, 1.0);
            q.fill(c('B'), 24.0 + w - edge, HULL - 11.0 + i as f64, edge, 1.0);
        }
        q.fill(c('W'), 16.0, HULL - 7.0, 1.0, 4.0);
        q.fill(c('W'), 17.0, HULL - 8.0, 1.0, 1.0);
    }
    q.image(pic("ship"), 1.0, HULL - 1.0);
    for i in 0..7 {
        q.fill(c(['Y', 'O', 'n'][((i + s.frame.get() / 2) % 3) as usize]), 5.0 + i as f64 * 6.0, HULL + 3.0, 2.0, 2.0);
    }
    // leaning: every column a little higher or lower, so the pixels stay square
    let (n, top) = (round(48.0 * p.size).max(1.0), round(p.y - 46.0 * p.size));
    for i in 0..n as i32 {
        let i = f64::from(i);
        g.part(&ship, [(i / p.size).floor(), 0.0, 1.0, 48.0], [round(p.x - n / 2.0) + i, top + round((i - n / 2.0) * p.tilt), 1.0, n]);
    }
}

/// The strip was opened: Tux comes from space, from the left, and lands in the middle.
pub async fn arrive(s: &World) {
    let ship = cell(Saucer { x: -26.0, y: 0.0, legs: 0, tilt: 0.0, size: 1.0, up: None, empty: false, eyes: "open" });
    let set = |f: &dyn Fn(&mut Saucer)| {
        let mut p = ship.get();
        f(&mut p);
        ship.set(p);
    };
    let picture = paint(with!((ship) move |s, g| saucer(s, g, ship.get())));
    s.hide.set(true);
    s.over.put(picture.clone());
    let air = GROUND - 11.0; // the height of the flight
    for i in 0..=26 {
        let k = f64::from(i) / 26.0;
        s.x.set(s.middle()); // where he will stand: the ads and the words go there
        let x = round(-26.0 + (s.x.get() + 26.0) * (1.0 - (1.0 - k).powi(2)));
        let y = air + round(7.0 * (k * PI * 2.0).sin());
        set(&|p| {
            (p.x, p.y) = (x, y);
            p.tilt = if k < 0.8 { 0.16 * (k * PI * 2.0).cos() } else { -0.12 * (1.0 - k) * 5.0 };
            p.eyes = if i % 13 == 12 { "shut" } else { "right" };
        });
        if i % 2 == 1 {
            let dy = s.between(-3.0, 3.0);
            s.fly("snow", x - 20.0, y - 9.0 + dy, -0.6, s.between(-0.3, 0.1), 9);
        }
        frame().await;
    }
    for i in 0..6 {
        s.x.set(s.middle());
        set(&|p| (p.x, p.y, p.tilt, p.legs, p.eyes) = (s.x.get(), air + if i % 4 < 2 { 0.0 } else { 1.0 }, 0.0, i.min(4), "open"));
        frame().await;
    }
    s.over.put(paint(with!((ship, picture) move |s, g| {
        // the light it stands on
        let p = ship.get();
        for i in 0..(GROUND - p.y).max(0.0) as i32 {
            let half = f64::from(i / 2);
            g.fill([255, 233, 184, (0.3 * (1.0 - f64::from(i) / 14.0) * 255.0).round().clamp(0.0, 255.0) as u8], p.x - 7.0 - half, p.y - 2.0 + f64::from(i), 14.0 + 2.0 * half, 1.0);
        }
        picture(s, g);
    })));
    while ship.get().y < GROUND + 1.0 {
        s.x.set(s.middle());
        set(&|p| (p.x, p.y) = (s.x.get(), (p.y + if GROUND - p.y > 5.0 { 2.0 } else { 1.0 }).min(GROUND + 1.0)));
        frame().await;
    }
    s.over.put(picture.clone());
    s.shake.set(3);
    for i in 0..12 {
        let side = if i % 2 == 1 { 1.0 } else { -1.0 };
        let dx = side * s.between(0.5, 2.0);
        s.fly("snow", ship.get().x + side * 16.0, GROUND - 2.0, dx, s.between(-0.9, -0.2), 11);
    }
    for i in 0..4 {
        set(&|p| (p.y, p.eyes) = (GROUND + 1.0 + if i == 1 { 1.0 } else { 0.0 }, if i < 2 { "shut" } else { "happy" }));
        frame().await;
    }
    // the dome opens and he climbs out, then he jumps down in front of the ship
    for h in [2.0, 5.0, 9.0, 13.0] {
        set(&|p| p.up = Some(h));
        frame().await;
    }
    set(&|p| (p.empty, p.up) = (true, Some(0.0)));
    s.over.none();
    s.fx.put(picture);
    s.hide.set(false);
    for y in [21.0, 24.0, 25.0, 24.0, 21.0, 16.0, 9.0] {
        s.y.set(y);
        s.pose.set(Pose { feet: "tuck", ..CHEER });
        frame().await;
    }
    s.y.set(0.0);
    for x in [-9.0, 9.0] {
        s.fly("snow", s.x.get() + x, GROUND - 1.0, x / 9.0, -0.5, 8);
    }
    pose(s, 3, Pose { l: "out", r: "out", eyes: "shut", ..P }).await;
    // the empty ship flies home on its own: up, then away past the moon, smaller and smaller
    set(&|p| p.up = None);
    for i in 0..8 {
        set(&|p| (p.y, p.legs) = (GROUND + 1.0 - round(f64::from(i * i) / 5.0), (5 - i).max(0)));
        s.pose.set(Pose { r: if i % 4 < 2 { "up" } else { "out" }, eyes: "up", ..P });
        frame().await;
    }
    let (x0, y0, x1) = (ship.get().x, ship.get().y, round(s.w.get() * 0.88) - 12.0);
    for i in 1..=16 {
        let k = (f64::from(i) / 16.0).powi(2);
        set(&|p| (p.x, p.y, p.size, p.tilt) = (round(x0 + (x1 - x0) * k), round(y0 + (12.0 - y0) * k.powf(0.6)), 1.0 - 0.9 * k.powf(0.7), -0.14));
        s.pose.set(Pose { r: if i % 4 < 2 { "up" } else { "out" }, eyes: if i < 12 { "right" } else { "happy" }, ..P });
        if i == 9 {
            // not before: the words would cover the ship
            if s.broken() || s.state() == Some(NetState::Unknown) {
                s.say("Houston, we have a problem.", 4.0);
            } else {
                let mut q = vec!["The penguin has landed.", "One small hop for a penguin.", "Take me to your router.", "I come in peace. And for fish.", "Best parking spot in the galaxy."];
                if s.online() {
                    q.push("Houston, we have internet.");
                }
                s.say_one(&q, 4.0);
            }
        }
        frame().await;
    }
    s.fx.none();
    s.coming.set(false);
    s.fly("star", x1 + 2.0, 12.0, 0.0, -0.3, 6);
    pose(s, 20, HAPPY).await;
}

pub async fn walk(s: &World) {
    go(s, somewhere(s), 1.4).await;
    pose(s, 18, P).await;
    pose(s, 2, Pose { eyes: "shut", ..P }).await;
    pose(s, 18, Pose { eyes: s.pick(&["left", "right", "up"]), ..P }).await;
}

/// Where somebody pointed.
pub async fn go_to(s: &World, x: f64) {
    go(s, x, 2.0).await;
    pose(s, 30, Pose { eyes: s.pick(&["left", "right", "up"]), ..P }).await;
}

fn quip(s: &World) -> String {
    let mut q: Vec<String> = ["Hello, OSSC!", "Free as in freedom.", "Wave back, I can wait.", "Did you star the repo?"].map(String::from).into();
    if let Some(v) = &*s.v.borrow() {
        let n = v.devices.as_ref().map_or(0, Vec::len);
        let many = if n > 1 { "s" } else { "" };
        if n > 0 {
            q.push(format!("{n} device{many} online."));
            q.push(format!("{n} device{many}, one router, no drama."));
        }
        if let Some(ms) = v.ping_ms.filter(|ms| *ms > 0.0) {
            q.push(format!("{} ms to the internet and back.", round(ms)));
        }
        if let Some(d) = v.dns.filter(|d| d.blocking && d.blocked > 0) {
            q.push(format!("{} ads zapped. I counted.", thousands(d.blocked)));
        }
        if let Some(t) = v.temp.filter(|_| !v.hot) {
            q.push(format!("{} °C in here. Nice.", round(t)));
        }
        if v.uptime_s > 86_400 {
            q.push(format!("{} days without a reboot!", v.uptime_s / 86_400));
        }
        let mbit = v.down / 1e6;
        if mbit > 20.0 {
            q.push(format!("{} Mbit/s? Someone is busy.", round(mbit)));
        }
        if n > 0 && mbit < 0.1 {
            q.push("So quiet... is everybody asleep?".into());
        }
    }
    s.pick(&q)
}

pub async fn wave(s: &World) {
    s.say(quip(s), 4.0);
    for i in 0..9 {
        pose(s, 3, Pose { r: if i % 2 == 1 { "out" } else { "up" }, eyes: if i > 5 { "happy" } else { "open" }, ..P }).await;
    }
}

pub async fn dance(s: &World) {
    for i in 0..22 {
        let odd = i % 2 == 1;
        if i % 4 == 0 {
            let x = s.x.get() + s.pick(&[-14.0, 12.0]);
            s.fly("note", x, GROUND - 18.0, s.between(-0.3, 0.3), -0.7, 20);
        }
        s.y.set(f64::from(i % 2));
        pose(s, 3, Pose { l: if odd { "up" } else { "out" }, r: if odd { "out" } else { "up" }, feet: if odd { "left" } else { "right" }, ..HAPPY }).await;
    }
    s.y.set(0.0);
}

pub async fn sleep(s: &World) {
    pose(s, 10, Pose { eyes: "shut", ..P }).await;
    for i in 0..120 {
        if i % 14 == 0 {
            s.fly("Z", s.x.get() + 7.0, GROUND - 19.0, 0.35, -0.45, 26);
        }
        s.pose.set(Pose { eyes: "shut", cap: true, ..P });
        frame().await;
    }
    pose(s, 8, P).await;
}

pub async fn rock(s: &World) {
    if s.rnd() < 0.5 {
        s.say_one(&["This one goes to eleven.", "Unplugged? Never.", "Is the volume OK? No? Good."], 3.0);
    }
    let guitar = prop(|s, g, x, y| {
        let beat = if s.frame.get() % 4 < 2 { 0.0 } else { 1.0 };
        g.fill(c('s'), x - 20.0, y - 1.0, 14.0, 1.0); // the cable to the amp
        g.image(pic("amp"), x - 33.0, y - 13.0 - beat);
        g.image(pic("guitar"), x - 10.0, y - 18.0 + beat);
    });
    for i in 0..26 {
        if i % 3 == 0 {
            let what = s.pick(&["note", "bolt"]);
            let x = s.x.get() + s.pick(&[-26.0, -20.0, 12.0]);
            s.fly(what, x, GROUND - 17.0, s.between(-0.5, 0.5), -0.8, 18);
        }
        let p = Pose { l: "hold", r: if i % 2 == 1 { "hold" } else { "out" }, eyes: if i % 6 < 3 { "happy" } else { "shut" }, feet: if i % 4 < 2 { "stand" } else { "left" }, ..P };
        pose_with(s, 3, p, &guitar).await;
    }
    jump(s, 12.0).await;
    s.fly("star", s.x.get() + 10.0, GROUND - 18.0, 0.5, -0.6, 14);
}

pub async fn code(s: &World) {
    s.say_one(&["git push", "cargo build --release", "It works on my iceberg.", "sudo fish", "Reading the source...", "There is no cloud, only our server.", "One more commit.", "I use Linux, by the way."], 4.0);
    let laptop = prop(|_, g, x, y| g.image(pic("laptop"), x - 7.0, y - 9.0));
    for i in 0..28 {
        pose_with(s, 3, Pose { l: "hold", r: "hold", eyes: if i % 9 == 8 { "shut" } else { "open" }, ..P }, &laptop).await;
    }
    pose(s, 12, CHEER).await;
}

pub async fn fish(s: &World) {
    go(s, s.stage().0 + 20.0 + s.rnd() * 40.0, 1.4).await;
    s.dir.set(1.0);
    let bite = cell(0.0);
    let rod = prop(with!((bite) move |_, g, x, y| {
        for i in 0..12 {
            let i = f64::from(i);
            g.fill(c('n'), x + 6.0 + i, y - 8.0 - round(i * 0.9), 1.0, 1.0);
        }
        g.fill(c('W'), x + 18.0, y - 18.0, 1.0, 17.0 + bite.get());
        g.fill(c('b'), x + 13.0, y - 1.0, 11.0, 2.0);
        g.fill(c('R'), x + 17.0, y - 2.0 + bite.get(), 3.0, 2.0);
    }));
    for i in 0..70 {
        bite.set(if i > 58 { f64::from(i % 2) } else { 0.0 });
        pose_with(s, 1, Pose { eyes: if i % 20 == 19 { "shut" } else { "open" }, ..AIM }, &rod).await;
    }
    let (what, words) = s.pick(&[("fish", "Lunch!"), ("fish", "Lunch!"), ("boot", "Someone lost a boot."), ("star", "A star! On GitHub?")]);
    s.fly(what, s.x.get() + 15.0, GROUND - 4.0, -0.7, -1.5, 14);
    s.say(words, 3.0);
    jump(s, 7.0).await;
    pose(s, 14, HAPPY).await;
}

pub async fn juggle(s: &World) {
    let k = cell(0);
    let throwing = prop(with!((k) move |_, g, x, y| {
        for i in 0..3 {
            let a = (f64::from(k.get()) / 14.0 + f64::from(i) / 3.0) % 1.0;
            g.image(pic("ball"), round(x - 14.0 + a * 25.0), round(y - 14.0 - 60.0 * a * (1.0 - a)));
        }
    }));
    for i in 0..84 {
        k.set(i);
        let left = i % 6 < 3;
        pose_with(s, 1, Pose { l: if left { "out" } else { "up" }, r: if left { "up" } else { "out" }, eyes: "up", ..P }, &throwing).await;
    }
}

/// -1 when Tux is far enough to the right to go left.
fn free_side(s: &World) -> f64 {
    if s.x.get() > s.w.get() * 0.33 { -1.0 } else { 1.0 }
}

pub async fn moonwalk(s: &World) {
    walk_to(s, s.x.get() + free_side(s) * s.between(50.0, 90.0), 1.1, true).await;
    pose(s, 10, Pose { r: "up", ..HAPPY }).await;
}

pub async fn hop(s: &World) {
    for _ in 0..5 {
        let d = free_side(s) * 1.4;
        for k in 1..=8 {
            s.x.set(s.x.get() + d);
            s.y.set(round(f64::from(k * (8 - k)) / 2.2));
            s.pose.set(Pose { feet: "tuck", l: "out", r: "out", ..HAPPY });
            frame().await;
        }
        s.y.set(0.0);
        frame().await;
    }
}

pub async fn spin(s: &World) {
    let side = Pose { view: "side", ..P };
    for _ in 0..4 {
        pose(s, 2, P).await;
        s.dir.set(1.0);
        pose(s, 2, side).await;
        pose(s, 2, Pose { view: "back", eyes: "none", ..P }).await;
        s.dir.set(-1.0);
        pose(s, 2, side).await;
    }
    pose(s, 18, Pose { eyes: "dizzy", ..P }).await;
    s.pose.set(P);
}

pub async fn trip(s: &World) {
    go(s, somewhere(s), 2.4).await;
    s.fall.set(true);
    for i in 0..26 {
        if i % 8 == 0 {
            s.fly("star", s.x.get() + s.between(-10.0, 10.0), GROUND - 12.0, 0.0, -0.4, 12);
        }
        s.pose.set(Pose { eyes: "dizzy", ..P });
        frame().await;
    }
    s.fall.set(false);
    s.say_one(&["I meant to do that.", "Nobody saw that.", "Segmentation fault."], 3.0);
    pose(s, 20, P).await;
}

pub async fn surf(s: &World) {
    go(s, s.stage().0, 2.6).await;
    s.say(format!("Surfing at {} Mbit/s!", round(s.mbit())), 4.0);
    let cube = prop(|_, g, x, y| g.image(pic("cube"), x - 10.0, y - 1.0));
    s.dir.set(1.0);
    while s.x.get() < s.stage().1 - 4.0 {
        s.x.set(s.x.get() + 2.6);
        s.y.set(7.0 + round((s.frame.get() as f64 / 3.0).sin()));
        pose_with(s, 1, Pose { l: if s.frame.get() % 8 < 4 { "out" } else { "up" }, r: "out", ..HAPPY }, &cube).await;
    }
    s.prop.none();
    s.y.set(0.0);
    jump(s, 10.0).await;
}

pub async fn cool(s: &World) {
    let window = s.live(|v| v.temp).flatten().map_or("Open a window!".into(), |t| format!("{} degrees? Open a window!", round(t)));
    s.say_one(&["I am a penguin. This is too hot.", "Who moved the iceberg?", &window], 4.0);
    let fan = prop(|s, g, x, y| {
        let blow = s.frame.get() % 4 < 2;
        g.image(pic(if blow { "fan1" } else { "fan2" }), x + 14.0, y - 12.0);
        if blow {
            g.fill(c('W'), x + 9.0, y - 6.0, 3.0, 1.0);
            g.fill(c('W'), x + 10.0, y - 3.0, 3.0, 1.0);
        }
    });
    for i in 0..40 {
        let arm = if i % 2 == 1 { "out" } else { "down" };
        pose_with(s, 2, Pose { l: arm, r: arm, eyes: "shut", ..P }, &fan).await;
    }
}

/// No ads for a while: wooden dummies. Nothing of it is counted.
pub async fn train(s: &World, which: Option<Move>) {
    go(s, 140.0, 3.0).await;
    s.dir.set(-1.0);
    // somebody wants to see this one: the real ads have to wait
    let chosen = which.is_some();
    let which = which.unwrap_or_else(|| s.plan(s.rnd()));
    let pack: Vec<Rc<Bug>> = (0..3).map(|i| Bug::dummy(s.x.get() - 42.0 - i as f64 * 12.0, i, which.level())).collect();
    s.bugs.borrow_mut().extend(pack.iter().cloned());
    for b in &pack {
        s.burst("star", b.x.get(), 2, 1.2, 1.4, 8);
    }
    s.say_one(&["No ads around? Training time.", "Practice makes penguin.", "Nobody to fight. Dummies it is."], 2.6);
    s.pose.set(Pose { eyes: "left", ..P });
    for _ in 0..30 {
        if !chosen && !s.waiting().is_empty() {
            pack.iter().for_each(|b| b.dead.set(true));
            s.say("Real ones! Finally.", 2.0);
            return;
        }
        frame().await;
    }
    attack(s, &pack, which, true).await;
}

// ------------------------------------------------------------------ things that happen on the router

pub async fn hello(s: &World, n: &[u32]) {
    go(s, s.stage().1, 2.6).await;
    s.say(if n.len() > 1 { format!("Hi, {} new devices!", n.len()) } else { format!("Hi, device {}!", n[0]) }, 4.0);
    s.fly("heart", s.x.get() + 9.0, GROUND - 20.0, 0.5, -0.5, 26);
    for i in 0..8 {
        pose(s, 3, Pose { r: if i % 2 == 1 { "out" } else { "up" }, ..HAPPY }).await;
    }
}

pub async fn bye(s: &World, n: &[u32]) {
    s.say(if n.len() > 1 { format!("Bye, {} devices!", n.len()) } else { format!("Bye, device {}!", n[0]) }, 3.0);
    for i in 0..6 {
        pose(s, 3, Pose { l: if i % 2 == 1 { "out" } else { "up" }, ..P }).await;
    }
}

pub async fn score(s: &World, rate: &str) {
    s.say(format!("New record: {rate}!"), 5.0);
    jump(s, 14.0).await;
    dance(s).await;
}

/// A wave of ads came down the line. The more there are, the higher its level and the stronger the attack.
pub async fn zap(s: &World) {
    let pack = s.waiting();
    let n = ads(&pack);
    s.remember(n);
    if s.suit.get() {
        return dark::hunt(s, &pack, false).await;
    }
    let which = if s.flooded() { Move::Berserk } else { s.plan(s.bigness(n)) };
    s.dir.set(-1.0);
    attack(s, &pack, which, false).await;
    pose(s, 8, HAPPY).await;
}

pub async fn level_up(s: &World, n: u64) {
    s.say(format!("Level up! Tux is now level {n}."), 4.0);
    for _ in 0..10 {
        let x = s.x.get() + s.between(-12.0, 12.0);
        s.fly("star", x, GROUND - s.between(2.0, 18.0), 0.0, -0.8, 16);
    }
    jump(s, 12.0).await;
    pose(s, 12, CHEER).await;
}

/// The internet's state is not known: no games until it is.
pub async fn puzzled(s: &World) {
    s.say("Is the internet there? Nobody tells me.", 5.0);
    let mut i = 0;
    while s.state() == Some(NetState::Unknown) {
        if i % 3 == 0 {
            s.fly_in("?", s.x.get() + if i % 2 == 1 { 8.0 } else { -10.0 }, GROUND - 21.0, (0.0, -0.4), 22, c('Y'));
        }
        pose(s, 10, Pose { eyes: ["left", "up", "right", "up"][i % 4], r: if i % 4 == 1 { "up" } else { "down" }, ..P }).await;
        i += 1;
    }
}

pub async fn back(s: &World) {
    s.say("The internet is back!", 5.0);
    jump(s, 14.0).await;
    jump(s, 14.0).await;
}

pub async fn repair(s: &World) {
    s.say(if s.state() == Some(NetState::NoUplink) { "Who pulled the plug?!" } else { "No internet! I'm on it." }, 6.0);
    go(s, s.gap() - 14.0, 3.0).await;
    s.dir.set(1.0);
    let mut n = 0;
    while s.broken() {
        for i in 0..10 {
            if i % 3 == 0 {
                let x = s.gap() + s.between(-3.0, 3.0);
                s.fly("star", x, GROUND - 4.0, s.between(-0.4, 0.4), -0.6, 8);
            }
            pose(s, 3, Pose { l: if i % 2 == 1 { "fore" } else { "mid" }, ..AIM }).await;
        }
        if n % 4 == 2 {
            s.say_one(&["Have you tried turning it off and on?", "Still no internet...", "It's always DNS. Is it DNS?"], 4.0);
        }
        for i in 0..6 {
            let odd = i % 2 == 1;
            pose(s, 3, Pose { l: if odd { "up" } else { "out" }, r: if odd { "out" } else { "up" }, eyes: "dizzy", ..P }).await;
        }
        n += 1;
    }
}

// ------------------------------------------------------------------ the attacks

async fn attack(s: &World, pack: &Pack, which: Move, training: bool) {
    *s.fight.borrow_mut() = Some(Rc::new(Fight { lv: which.level(), hp: 1.0.into(), pack: pack.to_vec(), training, own: None.into() }));
    let now = s.frame.get();
    match which {
        Move::Ultimate => s.due_boss.set(now + (s.between(9.0, 11.0) * MIN as f64).ceil() as i64),
        Move::Berserk => s.due_storm.set(now + 20 * MIN),
        _ => {
            s.bouts.set(s.bouts.get() + 1);
            s.last.borrow_mut()[which as usize] = Some(s.bouts.get());
            let mut bag = s.bag.borrow_mut();
            bag.retain(|m| *m != which);
            if bag.is_empty() {
                *bag = SEVEN.to_vec();
            }
        }
    }
    s.flip();
    match which {
        Move::Gun => gun(s, pack).await,
        Move::Thunder => thunder(s, pack).await,
        Move::Launcher => launcher(s, pack).await,
        Move::Purple => purple(s, pack).await,
        Move::Slash => slash(s, pack).await,
        Move::Arise => arise(s, pack).await,
        Move::Gear5 => gear5(s, pack).await,
        Move::Ultimate => ultimate(s, pack).await,
        Move::Berserk => dark::berserk(s, pack).await,
    }
    *s.fight.borrow_mut() = None;
    if matches!(which, Move::Gear5 | Move::Ultimate | Move::Berserk) {
        feast(s, which).await;
    }
    s.fought.set(s.frame.get());
}

/// A jagged line of lightning, new in every frame.
fn zig(s: &World, g: &mut Canvas, a: (f64, f64), b: (f64, f64), jag: f64, thick: f64) {
    let n = round((b.0 - a.0).hypot(b.1 - a.1) / 8.0).max(2.0) as i32;
    let mut at = vec![a];
    for i in 1..=n {
        let k = f64::from(i);
        let off = || if i < n { s.between(-jag, jag) } else { 0.0 };
        let x = a.0 + (b.0 - a.0) * k / f64::from(n) + off();
        at.push((x, a.1 + (b.1 - a.1) * k / f64::from(n) + off()));
    }
    for (colour, w) in [(c('Y'), thick + 2.0), (c('W'), thick)] {
        for p in at.windows(2) {
            let ((ax, ay), (bx, by)) = (p[0], p[1]);
            let k = (bx - ax).abs().max((by - ay).abs()).max(1.0).ceil();
            for q in 0..=k as i32 {
                let q = f64::from(q);
                g.fill(colour, round(ax + (bx - ax) * q / k - w / 2.0), round(ay + (by - ay) * q / k - w / 2.0), w, w);
            }
        }
    }
}

fn sheathed() -> Prop {
    prop(|_, g, x, y| {
        line(g, (x - 3.0, y - 6.0), (x + 13.0, y - 2.0), c('s'));
        line(g, (x - 3.0, y - 5.0), (x + 13.0, y - 1.0), c('N'));
        line(g, (x - 9.0, y - 8.0), (x - 4.0, y - 7.0), c('Y'));
        line(g, (x - 4.0, y - 9.0), (x - 4.0, y - 5.0), c('W'));
    })
}

/// Flames around Tux.
fn aura(s: &World, g: &mut Canvas, c1: Rgba, c2: Rgba, high: f64) {
    for i in 0..16 {
        let a = i - 8;
        let h = round((15 + (i * 7 + s.frame.get() * 3) % 9 + 8 - a.abs()) as f64 * high);
        g.fill(if i % 3 != 0 { c1 } else { c2 }, round(s.x.get() + a as f64 * 1.5), GROUND + 2.0 - s.y.get() - h, (1 + i % 2) as f64, h);
    }
}

/// A box with round corners and a dark edge.
fn block(g: &mut Canvas, x: f64, y: f64, w: f64, h: f64, colour: Rgba) {
    for (q, k) in [(c('K'), 0.0), (colour, 1.0)] {
        g.fill(q, x + k + 2.0, y + k, w - 2.0 * k - 4.0, h - 2.0 * k);
        g.fill(q, x + k, y + k + 2.0, w - 2.0 * k, h - 2.0 * k - 4.0);
        g.fill(q, x + k + 1.0, y + k + 1.0, w - 2.0 * k - 2.0, h - 2.0 * k - 2.0);
    }
}

/// The ground under another sky.
fn floor(s: &World, g: &mut Canvas) {
    g.fill(BG, 0.0, GROUND, s.w.get(), H);
    g.fill(LINE, 0.0, GROUND, s.w.get(), 1.0);
}

pub async fn far(s: &World) {
    if s.x.get() < 130.0 {
        go(s, 130.0, 3.0).await;
        s.dir.set(-1.0);
    }
}

fn shot(g: &mut Canvas, x: f64, y: f64) {
    disc(g, x, y, 3.0, c('R'));
    disc(g, x, y, 1.0, c('Y'));
}

/// The bugs hit back: Tux lies on the floor with almost no life left.
pub async fn knocked(s: &World, pack: &Pack) {
    let from = lead(pack) + 8.0;
    s.pose.set(AIM);
    s.prop.none();
    for i in 1..=8 {
        s.fx.put(paint(move |s, g| shot(g, from + (s.x.get() - from) * f64::from(i) / 8.0, GROUND - 9.0)));
        frame().await;
    }
    s.hush();
    s.fall.set(true);
    s.pose.set(Pose { eyes: "dizzy", ..P });
    s.shake.set(8);
    s.bright.set(0.3);
    s.burst("star", s.x.get(), 6, 1.6, 1.8, 12);
    if s.training() {
        s.say("It hit back?!", 1.2);
    }
    for i in 0..16 {
        let left = f64::from((22 - i * 3).max(1));
        s.fx.put(paint(move |s, g| {
            let (x, y) = (round(s.x.get()) - 12.0, GROUND - 23.0);
            g.fill(c('s'), x, y, 24.0, 3.0);
            g.fill(c('K'), x + 1.0, y + 1.0, 22.0, 1.0);
            g.fill(c(if left > 11.0 { 'L' } else { 'R' }), x + 1.0, y + 1.0, left, 1.0);
        }));
        s.dark.set((f64::from(i) * 0.05).min(0.7));
        frame().await;
    }
}

fn hit(pack: &Pack) {
    pack.iter().for_each(|b| b.hit.set(true));
}

/// Level 1: the snowball submachine gun.
async fn gun(s: &World, pack: &Pack) {
    let kick = cell(0.0);
    let held = prop(with!((kick) move |_, g, x, y| {
        g.image(pic("gun"), x - 20.0 + kick.get(), y - 10.0);
        if kick.get() > 0.0 {
            g.fill(c('Y'), x - 23.0, y - 8.0, 3.0, 3.0);
            g.fill(c('Y'), x - 25.0, y - 7.0, 2.0, 1.0);
            g.fill(c('Y'), x - 22.0, y - 10.0, 1.0, 7.0);
            g.fill(c('W'), x - 22.0, y - 7.0, 2.0, 1.0);
        }
    }));
    if s.rnd() < 0.35 {
        s.say_one(&["No ads today!", "Not on my Wi-Fi.", "Brrrrrrrt!"], 3.0);
    }
    pose_with(s, 4, AIM, &held).await;
    for b in pack {
        for i in 0..4 {
            if i == 3 {
                b.hit.set(true);
            }
            let (x0, share, to) = (s.x.get() - 21.0, 0.25 / pack.len() as f64, b.clone());
            let land = move |s: &World| {
                s.hurt(share, if i % 2 == 1 { 10 + s.below(9) } else { 0 });
                s.burst("snow", to.x.get(), 2, 1.2, 1.4, 7);
                if i == 3 {
                    s.finish(&[to]);
                }
            };
            s.balls.borrow_mut().push(Ball { x0, n: 0, t: round((x0 - b.x.get()) / 8.0).max(2.0) as i64, to: b.clone(), big: false, land: Some(Box::new(land)) });
            s.fly("ice", s.x.get() - 8.0, GROUND - 5.0, s.between(-0.3, 0.3), -0.4, 7);
            kick.set(1.0);
            frame().await;
            kick.set(0.0);
            frame().await;
        }
        frames(2).await;
    }
    pose_with(s, 5, AIM, &held).await;
}

/// Level 2: the launcher, one giant snowball.
async fn launcher(s: &World, pack: &Pack) {
    let (kick, loaded, down) = (cell(0.0), cell(true), cell(false));
    let held = prop(with!((kick, loaded) move |_, g, x, y| {
        g.image(pic("launcher"), x - 19.0 + kick.get(), y - 12.0);
        if loaded.get() {
            g.image(pic("giant"), x - 25.0, y - 14.0);
        }
    }));
    if s.rnd() < 0.5 {
        s.say("Say hello to my little snowball!", 3.0);
    }
    pose_with(s, 10, AIM, &held).await;
    hit(pack);
    loaded.set(false);
    let (x0, all) = (s.x.get() - 21.0, pack.to_vec());
    let land = with!((down) move |s: &World| {
        down.set(true);
        s.shake.set(5);
        s.hurt(1.0, 150 + s.below(60));
        s.burst("snow", all[0].x.get(), 16, 2.0, 1.8, 16);
        s.finish(&all);
    });
    s.balls.borrow_mut().push(Ball { x0, n: 0, t: round((x0 - pack[0].x.get()) / 3.0).max(3.0) as i64, to: pack[0].clone(), big: true, land: Some(Box::new(land)) });
    for _ in 0..3 {
        // out of the back
        let dx = s.between(0.6, 1.6);
        s.fly("star", s.x.get() + 8.0, GROUND - 7.0, dx, s.between(-0.5, 0.1), 7);
    }
    for k in [4.0, 3.0, 2.0, 1.0] {
        kick.set(k);
        frame().await;
    }
    kick.set(0.0);
    while !down.get() {
        frame().await;
    }
    pose_with(s, 12, AIM, &held).await;
}

/// Level 2, in turns with the launcher: asleep, a breath, one flash, and everything falls. Tux remembers nothing.
async fn thunder(s: &World, pack: &Pack) {
    far(s).await;
    let drawn = prop(|_, g, x, y| {
        line(g, (x - 7.0, y - 7.0), (x - 25.0, y - 12.0), c('W'));
        line(g, (x - 7.0, y - 6.0), (x - 24.0, y - 11.0), c('G'));
        line(g, (x - 3.0, y - 6.0), (x - 7.0, y - 7.0), c('Y'));
    });
    let asleep = Pose { eyes: "shut", ..AIM };
    s.say("Zzz... thunder breathing... first form...", 2.6);
    s.pose.set(asleep);
    s.prop.put(sheathed());
    for i in 0..30 {
        s.dark.set((f64::from(i) * 0.04).min(0.72));
        s.fx.none();
        if i >= 10 {
            s.fx.put(paint(|s, g| {
                for _ in 0..2 {
                    let x = s.x.get() + s.between(-13.0, 13.0);
                    let top = GROUND - s.between(12.0, 24.0);
                    zig(s, g, (x, top), (x + s.between(-7.0, 7.0), GROUND), 2.0, 0.0);
                }
            }));
        }
        frame().await;
    }
    hit(pack);
    let (from, to, y) = (s.x.get(), (SERVER + 28.0).max(lead(pack) - 48.0), GROUND - 7.0);
    s.hush();
    s.bright.set(0.55);
    s.hide.set(true);
    s.fx.put(paint(move |s, g| zig(s, g, (from, y), (to, y), 7.0, 3.0)));
    frames(2).await;
    s.x.set(to);
    s.hide.set(false);
    s.prop.put(drawn);
    s.pose.set(AIM);
    for i in 0..7 {
        s.fx.put(paint(move |s, g| zig(s, g, (from, y), (to, y), 5.0 - f64::from(i) * 0.6, if i < 3 { 1.0 } else { 0.0 })));
        frame().await;
    }
    s.fx.none();
    pose_with(s, 9, asleep, &sheathed()).await; // the click of the sword, then
    s.hurt(1.0, 850 + s.below(100));
    s.shake.set(7);
    s.bright.set(0.3);
    for b in pack {
        s.burst("bolt", b.x.get(), 4, 1.8, 2.0, 14);
    }
    let cut: Rc<[f64]> = pack.iter().map(|b| b.x.get()).collect();
    s.finish(pack);
    for i in 0..6 {
        s.fx.put(paint(with!((cut) move |s, g| {
            for x in &*cut {
                zig(s, g, (x + 7.0, GROUND - 24.0), (x - 6.0, GROUND), 2.0, if i < 3 { 1.0 } else { 0.0 });
            }
        })));
        s.dark.set(0.72 - f64::from(i) * 0.12);
        frame().await;
    }
    s.fx.none();
    s.dark.set(0.0);
    pose(s, 10, Pose { eyes: "shut", ..P }).await;
    s.say_one(&["Huh? Who did that?", "I was asleep. What happened?"], 3.0);
    pose(s, 8, Pose { eyes: "left", ..P }).await;
    pose(s, 8, Pose { eyes: "right", ..P }).await;
    s.dir.set(1.0);
}

/// Level 3: a cut through the world, and everything on it.
async fn slash(s: &World, pack: &Pack) {
    far(s).await;
    let up = prop(|_, g, x, y| {
        for (k, ch) in [(-1.0, 'W'), (0.0, 'K'), (1.0, 'K'), (2.0, 'M')] {
            line(g, (x - 10.0 + k, y - 9.0), (x - 26.0 + k, y - 25.0), c(ch));
        }
        line(g, (x - 13.0, y - 7.0), (x - 6.0, y - 12.0), c('Y'));
    });
    let low = prop(|_, g, x, y| {
        line(g, (x - 8.0, y - 8.0), (x - 27.0, y - 2.0), c('W'));
        line(g, (x - 8.0, y - 7.0), (x - 27.0, y - 1.0), c('K'));
        line(g, (x - 8.0, y - 6.0), (x - 27.0, y), c('M'));
        line(g, (x - 9.0, y - 9.0), (x - 7.0, y - 4.0), c('Y'));
    });
    s.say("Dark magic: dimension slash!", 2.6);
    s.pose.set(AIM);
    s.prop.put(up);
    for i in 0..26 {
        s.dark.set((f64::from(i) * 0.04).min(0.6));
        s.fx.put(paint(move |s, g| aura(s, g, hex(0x2c1c4c), hex(0x6d45a8), (0.3 + f64::from(i) / 20.0).min(1.0))));
        if i % 2 == 1 {
            s.fly("dark", s.x.get() + s.between(-14.0, 14.0), GROUND, 0.0, -1.6, 12);
        }
        frame().await;
    }
    hit(pack);
    s.hush();
    s.fx.none();
    s.prop.put(low);
    let x0 = lead(pack) - 10.0;
    let m = (GROUND - 13.0) / (x0 - s.w.get());
    for d in [0, 0, 0, 1, 3, 5, 6, 6, 6, 6, 6, 6, 6, 5, 3, 1] {
        if d == 1 && s.rift.get().is_none_or(|r| r.d == 0.0) {
            s.shake.set(9);
            s.hurt(0.6, 4000 + s.below(900));
        }
        s.rift.set(Some(Rift { x: x0, y: GROUND - 5.0, m, d: f64::from(d) }));
        if d > 3 {
            for _ in 0..3 {
                let x = s.between(10.0, s.w.get());
                let dx = s.between(-0.4, 0.4);
                s.fly("dark", x, GROUND - 5.0 + (x - x0) * m, dx, s.between(-1.0, 0.6), 9);
            }
        }
        frame().await;
    }
    s.rift.set(None);
    s.bright.set(0.3);
    s.shake.set(5);
    s.hurt(1.0, 6000 + s.below(900));
    s.burst("dark", x0, 14, 2.0, 2.0, 14);
    s.finish(pack);
    for i in 0..8 {
        s.dark.set((0.6 - f64::from(i) * 0.1).max(0.0));
        frame().await;
    }
    pose_with(s, 8, Pose { eyes: "shut", ..AIM }, &sheathed()).await;
    s.say_one(&["Surpassed my limits. Again.", "Clean cut.", "Wrong dimension, ads."], 3.0);
    pose(s, 12, P).await;
}

/// Level 3, in turns with the slash: nothing gets through to Tux, then another space, then blue and red make purple.
async fn purple(s: &World, pack: &Pack) {
    const SPACE: Rgba = hex(0x04040c);
    far(s).await;
    s.form.set("blind");
    s.pose.set(Pose { r: "hold", eyes: "none", ..P });
    s.bright.set(0.2);
    let (from, stop) = (lead(pack) + 8.0, s.x.get() - 19.0);
    for i in 0..40 {
        s.dark.set((f64::from(i) * 0.03).min(0.45));
        s.fx.put(paint(move |s, g| {
            for k in 0..3 {
                let (t, y) = (f64::from(i - k * 5) / 7.0, GROUND - 7.0 - f64::from(k * 6) + f64::from((i - 32).max(0) * 2));
                if t <= 0.0 || y > GROUND - 2.0 {
                    continue;
                }
                // it hangs there, trembling
                let held = t > 1.0 && i < 32;
                let x = from + (stop - from) * (1.0 - (1.0 - t.min(1.0)).powi(2)) + if held { (s.frame.get() % 2) as f64 } else { 0.0 };
                if held {
                    for q in -3..=3 {
                        for w in [4, 7] {
                            if (i64::from(q) + s.frame.get() + i64::from(w)) % 3 != 0 {
                                g.fill(c('B'), round(x + f64::from(w) - f64::from(q * q) * 0.3), round(y + f64::from(q * w) / 4.0), 1.0, 1.0);
                            }
                        }
                    }
                }
                disc(g, x, y, 2.0, c('R'));
                disc(g, x, y, 1.0, c('Y'));
            }
        }));
        if i == 15 {
            s.say("Nah. I'd win.", 2.0);
        }
        frame().await;
    }
    // the blindfold comes off
    hit(pack);
    s.form.set("gojo");
    s.pose.set(Pose { r: "up", ..P });
    s.bright.set(0.55);
    s.dark.set(0.0);
    s.fx.none();
    // the other space is rare: it has a clock of its own, most of the time there is only purple
    let open = s.frame.get() >= s.due_domain.get();
    if open {
        s.due_domain.set(s.frame.get() + (s.between(14.0, 18.0) * MIN as f64).ceil() as i64);
    }
    s.say(if open { "Domain expansion." } else { "Red and blue make..." }, 2.2);
    if open {
        s.sky.put(paint(|s, g| {
            let (x, y) = (round(s.x.get()), GROUND - 14.0);
            g.fill(SPACE, 0.0, 0.0, s.w.get(), GROUND);
            for i in 0..90 {
                let (a, q) = (i as f64 * 2.4, (20 + (i * 37 + s.frame.get() * 6) % 190) as f64);
                let e = q + 1.0 + q / 40.0;
                let colour = [c('W'), c('B'), c('M'), hex(0x3a4a8c)][i as usize % 4];
                line(g, (x + a.cos() * q * 1.3, y + a.sin() * q * 0.6), (x + a.cos() * e * 1.3, y + a.sin() * e * 0.6), colour);
            }
            disc(g, x, y, 21.0, c('B'));
            disc(g, x, y, 20.0, c('W'));
            disc(g, x, y, 18.0, SPACE);
            floor(s, g);
        }));
    }
    for i in 0..if open { 28 } else { 8 } {
        if open && i % 8 == 4 {
            s.fly_in("?", pack[(i >> 3) % pack.len()].x.get() - 1.0, GROUND - 22.0, (0.0, -0.4), 10, c('B'));
        }
        if !open {
            s.dark.set(i as f64 * 0.08);
        }
        frame().await;
    }
    if open {
        s.hurt(0.3, 3000 + s.below(900));
    }
    let (r, apart, ball) = (cell(0.0), cell(1.0), cell(None::<f64>));
    let (start, y) = (s.x.get() - 20.0, GROUND - 11.0);
    s.pose.set(Pose { l: "out", r: "out", ..P });
    s.over.put(paint(with!((r, apart, ball) move |s, g| {
        let r = r.get();
        let Some(x) = ball.get() else {
            for (k, ch) in [(-1.0, 'B'), (1.0, 'R')] {
                let (at, h) = (start + (s.x.get() + k * 22.0 - start) * apart.get(), y - 6.0 * apart.get());
                disc(g, at, h, round(r) + 1.0, c(ch));
                disc(g, at, h, (round(r) - 1.0).max(0.0), c('W'));
            }
            return;
        };
        // whatever it passes is gone for a moment
        g.fill(SPACE, round(x), y - 10.0, round(start - x).max(0.0), 22.0);
        let t = s.frame.get();
        let mut i = 0;
        while (i as f64) < start - x {
            g.fill(c('M'), round(x) + i as f64, y - 10.0 + ((i * 5 + t) % 2) as f64, 2.0, 1.0);
            g.fill(c('M'), round(x) + i as f64, y + 11.0 - ((i * 7 + t) % 2) as f64, 2.0, 1.0);
            i += 3;
        }
        disc(g, x, y, round(r) + 2.0, hex(0x5a2ea6));
        disc(g, x, y, round(r), c('M'));
        disc(g, x, y, round(r / 2.0), c('W'));
        for i in 0..4 {
            let a = s.between(0.0, TURN);
            let e = a + 0.5;
            line(g, (x + a.cos() * r, y + a.sin() * r), (x + e.cos() * (r + 5.0), y + e.sin() * (r + 5.0)), c(if i % 2 == 1 { 'W' } else { 'M' }));
        }
    })));
    for i in 0..14 {
        r.set(f64::from(i) / 3.0);
        frame().await;
    }
    for i in 0..9 {
        apart.set(1.0 - (f64::from(i) / 8.0).powi(2));
        frame().await;
    }
    let mut x = start;
    ball.set(Some(x));
    r.set(6.0);
    s.bright.set(0.45);
    s.shake.set(26);
    s.pose.set(AIM);
    s.say("Hollow purple.", 2.2);
    for i in 0..8 {
        r.set(6.0 + f64::from(i) / 2.0);
        frame().await;
    }
    let mut i = 0.0;
    while x > SERVER + 30.0 {
        x -= 4.0 + i / 3.0;
        ball.set(Some(x));
        for b in pack.iter().filter(|b| !b.dead.get() && b.x.get() > x - 4.0) {
            b.dead.set(true);
            s.burst("dark", b.x.get(), 6, 2.0, 2.0, 12);
            s.hurt(0.3, 0);
        }
        frame().await;
        i += 1.0;
    }
    for b in pack {
        b.x.set(b.x.get().max(SERVER + 40.0));
    }
    s.hurt(1.0, 7000 + s.below(900));
    s.finish(pack);
    s.bright.set(0.5);
    s.over.none();
    s.sky.none();
    s.dark.set(0.0);
    s.form.set("blind");
    pose(s, 10, Pose { eyes: "none", ..P }).await;
    s.say_one(&["On this network, I alone am the firewall.", "Nothing gets through. Nothing.", "Was that all of them?"], 3.4);
    pose(s, 20, Pose { r: "hold", eyes: "none", ..P }).await;
}

#[derive(Clone, Copy)]
struct Soldier {
    x: f64,
    up: f64,
    run: bool,
    gone: bool,
}

/// Level 4, in turns with Gear 5: an army of shadows, and the beaten ads have to join it.
async fn arise(s: &World, pack: &Pack) {
    const GLOW: Rgba = hex(0x5b46c9);
    if s.x.get() < 130.0 || s.x.get() > 150.0 {
        go(s, 140.0, 3.0).await;
        s.dir.set(-1.0);
    }
    let army = Rc::new(RefCell::new([-17.0, 16.0, 30.0, 44.0].map(|k| Soldier { x: s.x.get() + k, up: 0.0, run: false, gone: false })));
    let troop = paint(with!((army) move |s, g| {
        aura(s, g, hex(0x1f1850), GLOW, 0.9);
        let t = s.frame.get();
        for a in army.borrow().iter().filter(|a| a.up > 0.0 && !a.gone) {
            let (h, x) = (round(24.0 * a.up.min(1.0)), round(a.x));
            let p = tux(Pose { feet: if a.run && t % 4 < 2 { "b" } else { "a" }, ..AIM }, "soldier");
            g.fill(GLOW, x - 11.0, GROUND, 22.0, 1.0);
            // smoke
            for k in 0..7 {
                let q = ((k * 5 + t * 2) % 9) as f64;
                g.fill(if k % 2 == 1 { GLOW } else { hex(0x2a2060) }, round(x - 9.0 + k as f64 * 3.0), GROUND - (h - 14.0).max(0.0) - q, 1.0, 4.0 + q);
            }
            g.save();
            g.translate(x, GROUND + 1.0);
            g.scale(-1.0, 1.0);
            g.part(&p, [0.0, 0.0, p.width(), h], [-14.0, 1.0 - h, p.width(), h]);
            g.restore();
        }
    }));
    s.form.set("monarch");
    s.pose.set(Pose { eyes: "shut", ..P });
    s.fx.put(troop.clone());
    for i in 0..16 {
        s.dark.set((f64::from(i) * 0.05).min(0.62));
        frame().await;
    }
    s.pose.set(Pose { r: "out", ..P });
    s.bright.set(0.25);
    s.say("Arise.", 2.4);
    for i in 0..34 {
        for (k, a) in army.borrow_mut().iter_mut().enumerate() {
            a.up = (f64::from(i) - k as f64 * 4.0) / 14.0;
        }
        if i % 2 == 1 {
            let x = s.pick(&*army.borrow()).x;
            s.fly("dark", x + s.between(-8.0, 8.0), GROUND, 0.0, -1.4, 10);
        }
        frame().await;
    }
    hit(pack);
    s.pose.set(AIM);
    let mut i = 0;
    while army.borrow().iter().any(|a| !a.gone) {
        for (_, a) in army.borrow_mut().iter_mut().enumerate().filter(|(k, a)| !a.gone && i >= k * 6) {
            a.run = true;
            a.x -= 7.0;
            if a.x < lead(pack) - 4.0 {
                a.gone = true;
                s.hurt(0.17, 10_000 + s.below(2900));
                s.shake.set(4);
                s.burst("dark", a.x, 8, 2.0, 2.0, 12);
            }
        }
        frame().await;
        i += 1;
    }
    // Tux goes last, too fast to see
    let (home, mid) = (s.x.get(), lead(pack) - 11.0);
    s.hide.set(true);
    s.fx.none();
    s.bright.set(0.2);
    s.shake.set(14);
    for i in 0..14 {
        let cuts: [((f64, f64), (f64, f64)); 3] = std::array::from_fn(|_| {
            let a = (mid + s.between(-26.0, 0.0), GROUND - s.between(0.0, 22.0));
            (a, (mid + s.between(0.0, 26.0), GROUND - s.between(0.0, 22.0)))
        });
        s.over.put(paint(move |_, g| {
            for (a, b) in cuts {
                line(g, (a.0, a.1 + 1.0), (b.0, b.1 + 1.0), hex(0x7f6bff));
                line(g, a, b, c('W'));
            }
        }));
        if i % 5 == 4 {
            s.hurt(0.09, 14_000 + s.below(2900));
        }
        frame().await;
    }
    s.over.none();
    s.hide.set(false);
    s.x.set(home);
    s.pose.set(Pose { l: "back", ..AIM });
    s.fx.put(troop.clone());
    frames(3).await;
    s.hurt(1.0, 45_000 + s.below(2900));
    s.shake.set(6);
    s.bright.set(0.3);
    let fallen: Rc<[f64]> = pack.iter().enumerate().map(|(i, b)| b.x.get() + 3.0 - i as f64 * 4.0).collect();
    let n = ads(pack);
    s.finish(pack);
    frames(12).await;
    // the ads change sides
    s.pose.set(Pose { r: "out", ..P });
    s.say_one(&["You work for me now.", "Welcome to the good side."], 3.4);
    let text: Rc<str> = if s.training() { "TRAINING DONE".into() } else { format!("{n} AD{} BLOCKED", if n == 1 { "" } else { "S" }).into() };
    let w = wide(&text).max(wide("SYSTEM")) + 9.0;
    for i in 0..44 {
        let h = round(9.0 * (f64::from(i) / 10.0).min(f64::from(43 - i) / 6.0).min(1.0));
        let hop = if i > 14 && i < 36 && i % 6 < 3 { 1.0 } else { 0.0 };
        s.fx.put(paint(with!((troop, fallen) move |s, g| {
            troop(s, g);
            if h > 0.0 {
                let p = pic("shadow");
                for x in &*fallen {
                    g.fill(GLOW, round(*x) - 6.0, GROUND, 13.0, 1.0);
                    g.part(p, [0.0, 0.0, p.width(), h], [round(*x) - 5.0, GROUND + 1.0 - h - hop, p.width(), h]);
                }
            }
        })));
        if i == 8 {
            s.over.put(paint(with!((text) move |s, g| {
                let (x, y) = ((s.w.get() - w - 4.0).min(home + 42.0), 7.0);
                g.fill(c('B'), x, y, w, 19.0);
                g.fill(hex(0x0b1730), x + 1.0, y + 1.0, w - 2.0, 17.0);
                sign(g, "SYSTEM", x + 5.0, y + 3.0, c('B'));
                sign(g, &text, x + 5.0, y + 11.0, c('W'));
            })));
        }
        s.dark.set((0.62 - f64::from(i) * 0.015).max(0.0));
        frame().await;
    }
    s.over.none();
    s.fx.none();
    s.dark.set(0.0);
    s.form.set("");
    pose(s, 8, P).await;
}

/// The cloud that hangs around him in Gear 5.
fn scarf(s: &World, g: &mut Canvas) {
    for i in 0..=8 {
        let n = f64::from(i);
        let a = PI * (1.12 - n * 0.155);
        let (x, y, q) = (s.x.get() + a.cos() * 15.0 * s.sx.get(), GROUND - s.y.get() - 11.0 * s.sy.get() - a.sin() * 15.0 + (s.frame.get() as f64 / 3.0 + n).sin(), if i % 2 == 1 { 1.0 } else { 2.0 });
        disc(g, x, y, q + 1.0, c('M'));
        disc(g, x, y, q, c('W'));
    }
}

/// Level 4: knocked out, then the drums, then Gear 5: Tux all in white, and the world is a cartoon.
async fn gear5(s: &World, pack: &Pack) {
    far(s).await;
    knocked(s, pack).await;
    let ring = cell(0.0);
    s.fx.put(paint(with!((ring) move |s, g| {
        for k in 0..if ring.get() > 0.0 { 40 } else { 0 } {
            let a = f64::from(k) / 6.37;
            g.fill(c('E'), round(s.x.get() + a.cos() * ring.get()), round(GROUND - 7.0 + a.sin() * ring.get() * 0.6), 1.0, 1.0);
        }
    })));
    for i in 0..40 {
        let word = match i % 20 {
            0 => "DOOM",
            7 => "DUT",
            10 | 13 => "DA",
            _ => "",
        };
        if word.is_empty() {
            ring.set(if ring.get() > 0.0 && ring.get() < 26.0 { ring.get() + 4.0 } else { 0.0 });
            s.y.set(0.0);
        } else {
            s.fly_in(word, s.x.get() - 8.0 + f64::from(i % 20) * 1.5, GROUND - 20.0, (0.0, -0.6), 11, c('E'));
            ring.set(6.0);
            s.y.set(1.0);
        }
        frame().await;
    }
    // awake
    s.fall.set(false);
    s.form.set("white");
    s.y.set(0.0);
    s.dark.set(0.0);
    s.bright.set(0.6);
    s.sky.put(paint(|s, g| {
        let (x, y, w) = (round(s.x.get()), GROUND - 12.0, s.w.get());
        g.fill(hex(0x6b4413), 0.0, 0.0, w, GROUND);
        for i in 0..12 {
            let a = f64::from(i) * PI / 6.0 + s.frame.get() as f64 / 50.0;
            let b = a + 0.26;
            g.triangle(hex(0x8f5c18), [(x, y), (x + a.cos() * w, y + a.sin() * w), (x + b.cos() * w, y + b.sin() * w)]);
        }
        disc(g, x, y, 25.0, c('O'));
        disc(g, x, y, 23.0, c('Y'));
        floor(s, g);
    }));
    s.fx.put(paint(scarf));
    s.burst("star", s.x.get(), 12, 2.4, 2.4, 16);
    s.say("Ahahaha! Gear 5!", 3.0);
    for i in 0..32 {
        let q = (f64::from(i) / 32.0 * PI * 8.0).sin();
        let arm = if q > 0.0 { "up" } else { "out" };
        s.y.set(round(q.max(0.0) * 7.0));
        s.sy.set(1.0 + q * 0.22);
        s.sx.set(1.0 - q * 0.2);
        s.pose.set(Pose { l: arm, r: arm, feet: if q > 0.0 { "tuck" } else { "stand" }, ..HAPPY });
        frame().await;
    }
    hit(pack);
    // shots bounce off a body of rubber
    s.y.set(0.0);
    s.sx.set(1.0);
    s.sy.set(1.0);
    s.pose.set(Pose { l: "out", r: "out", ..HAPPY });
    let from = lead(pack) + 8.0;
    for _ in 0..2 {
        for i in 1..=12 {
            let at = from + (s.x.get() - 8.0 - from) * f64::from(if i <= 6 { i } else { 12 - i }) / 6.0;
            s.fx.put(paint(move |s, g| {
                scarf(s, g);
                shot(g, at, GROUND - 9.0);
            }));
            let (sx, sy) = match i {
                6 => (0.55, 1.3),
                7 => (1.5, 0.75),
                8 => (0.8, 1.15),
                9 => (1.15, 0.9),
                _ => (1.0, 1.0),
            };
            s.sx.set(sx);
            s.sy.set(sy);
            if i == 6 {
                s.say("Boing!", 1.0);
            }
            frame().await;
        }
        s.hurt(0.15, 8000 + s.below(900));
        s.shake.set(4);
        s.burst("star", lead(pack), 4, 1.6, 1.6, 9);
    }
    // a bolt out of the sky, by hand
    s.pose.set(Pose { l: "up", r: "out", feet: "tuck", ..P });
    for i in 0..12 {
        s.y.set(f64::from(i * 3).min(14.0));
        s.fx.put(paint(move |s, g| {
            scarf(s, g);
            if i >= 3 {
                zig(s, g, (s.x.get() - 12.0 + s.between(-9.0, 9.0), 0.0), (s.x.get() - 11.0, GROUND - s.y.get() - 15.0), 4.0, 1.0);
            }
        }));
        frame().await;
    }
    s.hurt(0.3, 15_000 + s.below(900));
    s.shake.set(7);
    let front = lead(pack);
    s.burst("bolt", front, 6, 2.0, 2.0, 12);
    s.pose.set(Pose { l: "out", r: "up", feet: "tuck", ..HAPPY });
    for i in 0..6 {
        s.fx.put(paint(move |s, g| {
            scarf(s, g);
            zig(s, g, (s.x.get() - 12.0, GROUND - s.y.get() - 13.0), (front - 6.0, GROUND - 4.0), 4.0, if i < 4 { 1.0 } else { 0.0 });
        }));
        frame().await;
    }
    s.fx.put(paint(scarf));
    while s.y.get() > 0.0 {
        frame().await;
        s.y.set((s.y.get() - 4.0).max(0.0));
    }
    // the arm goes up and out of the picture, and comes down again, bigger
    s.say("Gum-Gum... GIANT FLIPPER!", 2.4);
    let cx = round(front) - 11.0;
    let (reach, low) = (cell(0.0), cell(None::<f64>));
    s.pose.set(Pose { l: "none", r: "out", ..HAPPY });
    s.over.put(paint(with!((reach, low) move |s, g| {
        let (x, y) = (round(s.x.get()) - 13.0, GROUND - 9.0);
        let top = round(y - reach.get());
        if reach.get() > 0.0 {
            block(g, x, top, 7.0, y - top + 3.0, c('W'));
            block(g, x - 2.0, top - 4.0, 11.0, 9.0, c('W'));
        }
        let Some(b) = low.get().map(round) else { return };
        if b > 24.0 {
            block(g, cx - 9.0, -4.0, 18.0, b - 18.0, c('W'));
            g.fill(c('G'), cx + 4.0, 0.0, 3.0, (b - 24.0).max(0.0));
        }
        block(g, cx - 23.0, b - 27.0, 46.0, 28.0, c('W'));
        g.fill(c('G'), cx - 20.0, b - 3.0, 40.0, 2.0);
        g.fill(c('G'), cx + 19.0, b - 23.0, 2.0, 20.0);
        for k in [-12.0, -1.0, 10.0] {
            g.fill(c('K'), cx + k, b - 13.0, 1.0, 12.0);
        }
    })));
    for i in 0..12 {
        reach.set(f64::from(i * 7).min(60.0));
        s.sy.set(1.0 - (f64::from(i) * 0.03).min(0.2));
        frame().await;
    }
    for i in 1..=6 {
        low.set(Some(GROUND * (f64::from(i) / 6.0).powi(2)));
        frame().await;
    }
    s.flat.set(true);
    s.bright.set(0.45);
    s.shake.set(16);
    s.sy.set(1.2);
    s.hurt(1.0, 48_000 + s.below(1900));
    s.burst("snow", cx - 20.0, 10, 2.6, 2.0, 14);
    s.burst("star", cx + 20.0, 10, 2.6, 2.0, 14);
    s.sy.set(1.0);
    frames(9).await;
    for i in 1..=7 {
        low.set(Some(GROUND - f64::from(i * 9)));
        reach.set(f64::from(60 - i * 9).max(0.0));
        frame().await;
    }
    s.over.none();
    s.pose.set(CHEER);
    frames(7).await;
    s.finish(pack);
    frames(10).await;
    s.bright.set(0.4);
    s.sky.none();
    s.fx.none();
    s.form.set("");
    s.flat.set(false);
    pose(s, 12, Pose { eyes: "shut", ..P }).await;
}

#[derive(Clone, Copy)]
struct Fish {
    x: f64,
    /// Its place in the heap, from the ground up.
    y: f64,
    at: i32,
    now: Option<f64>,
}

/// After the biggest fights Tux is starving: he wants meat and gets fish, a mountain of it.
async fn feast(s: &World, after: Move) {
    let n = ((s.router() - s.stage().0 - 24.0) / 10.0).floor().clamp(1.0, 4.0) as i32;
    let mut all = Vec::new();
    for row in 0..n {
        for i in 0..n - row {
            all.push(Fish { x: f64::from(16 + i * 10 + row * 5), y: f64::from(row * 5), at: all.len() as i32 * 2, now: None });
        }
    }
    let heap = Rc::new(RefCell::new(all));
    let home = s.x.get().min(s.router() - 26.0 - f64::from(n * 10)).max(s.stage().0);
    pose(s, 8, Pose { eyes: "shut", ..P }).await;
    s.say(
        match after {
            Move::Gear5 => "MEAT! Where is my meat?!",
            Move::Ultimate => "Saving the internet makes me SO hungry.",
            _ => "Need... food...",
        },
        2.8,
    );
    pose(s, 10, Pose { eyes: "open", ..CHEER }).await;
    go(s, home + 34.0, 3.4).await;
    s.fly_in("?", s.x.get() + 9.0, GROUND - 21.0, (0.2, -0.5), 14, c('Y'));
    pose(s, 8, Pose { eyes: "right", ..P }).await;
    go(s, home, 3.4).await;
    s.fly_in("?", s.x.get() - 12.0, GROUND - 21.0, (-0.2, -0.5), 14, c('Y'));
    pose(s, 6, Pose { eyes: "left", ..P }).await;
    // it rains fish
    let x0 = s.x.get();
    let food = paint(with!((heap) move |_, g| {
        for f in &*heap.borrow() {
            if let Some(y) = f.now {
                g.image(pic("fish"), round(x0 + f.x), round(y));
            }
        }
    }));
    s.fx.put(food.clone());
    s.dir.set(1.0);
    let mut i = 0;
    while heap.borrow().iter().any(|f| f.now != Some(GROUND - 6.0 - f.y)) {
        for f in heap.borrow_mut().iter_mut().filter(|f| i >= f.at) {
            f.now = Some((GROUND - 6.0 - f.y).min(-8.0 + f64::from(i - f.at).powi(2) * 1.3));
        }
        if i == 5 {
            s.say(if after == Move::Gear5 { "FISH! Even better!" } else { "FISH!" }, 2.4);
        }
        s.pose.set(if i < 5 { Pose { eyes: "up", ..P } } else { Pose { feet: if i % 4 < 2 { "left" } else { "right" }, ..CHEER } });
        frame().await;
        i += 1;
    }
    let mut k = 1;
    loop {
        let Some(f) = heap.borrow_mut().pop() else { break };
        let (x, y) = (x0 + f.x, f.now.unwrap_or(0.0));
        for i in [0.5, 1.0] {
            s.fx.put(paint(with!((food) move |s, g| {
                food(s, g);
                g.image(pic("fish"), round(x + (x0 + 2.0 - x) * i), round(y + (GROUND - 17.0 - y) * i));
            })));
            s.pose.set(Pose { r: "up", ..P });
            frame().await;
        }
        s.fx.put(food.clone());
        let dx = -s.between(0.7, 1.7);
        s.fly("bone", s.x.get() - 6.0, GROUND - 16.0, dx, -s.between(0.9, 1.5), 16);
        if k % 3 == 1 {
            let x = s.x.get() + s.pick(&[-20.0, 8.0]);
            s.fly_in("NOM", x, GROUND - 22.0, (s.between(-0.2, 0.2), -0.6), 10, c('E'));
        }
        s.sx.set(1.0 + (f64::from(k) * 0.04).min(0.4));
        for eyes in ["shut", "happy"] {
            s.pose.set(Pose { l: "hold", r: "hold", eyes, ..P });
            frame().await;
        }
        k += 1;
    }
    s.fx.none();
    s.say_one(&["Burp. Thanks for the meal!", "So full. Nobody make me run.", "Best. Fish. Ever."], 3.0);
    pose(s, 24, Pose { l: "hold", r: "hold", ..HAPPY }).await;
    while s.sx.get() > 1.0 {
        s.sx.set((s.sx.get() - 0.05).max(1.0));
        frame().await;
    }
}

/// Level 5: the boss. The snow gun only tickles it, so Tux goes over 9000.
async fn ultimate(s: &World, pack: &Pack) {
    far(s).await;
    let all: Rc<[Rc<Bug>]> = pack.to_vec().into();
    let boss = |all: &Pack| lead(all) - 5.0;
    let (glow, power) = (cell([c('Y'), c('O')]), cell(0.3));
    let gold = paint(with!((glow, power) move |s, g| aura(s, g, glow.get()[0], glow.get()[1], power.get())));
    let held = prop(|s, g, x, y| g.image(pic("gun"), x - 20.0 + (s.frame.get() % 2) as f64, y - 10.0));
    s.pose.set(AIM);
    s.prop.put(held.clone());
    for i in 0..8 {
        let x0 = s.x.get() - 21.0;
        let land = with!((all) move |s: &World| {
            s.hurt(0.002, i64::from(i % 3 == 0));
            s.burst("snow", boss(&all) + 8.0, 1, 1.2, 1.4, 7);
        });
        s.balls.borrow_mut().push(Ball { x0, n: 0, t: round((x0 - boss(pack)) / 8.0).max(2.0) as i64, to: pack[0].clone(), big: false, land: Some(Box::new(land)) });
        frames(2).await;
    }
    s.say("Uh-oh.", 1.4);
    pose_with(s, 12, AIM, &held).await;
    knocked(s, pack).await;
    // golden
    s.fall.set(false);
    s.fx.put(gold.clone());
    for i in 0..40 {
        s.form.set(if i > 22 || (i > 6 && i % 8 < 4) { "gold" } else { "" });
        power.set(0.3 + (f64::from(i) / 34.0).min(0.9));
        s.y.set(round(f64::from((i - 24).max(0)) * 0.7));
        s.pose.set(Pose { l: "out", r: "out", eyes: if i < 23 { "shut" } else { "open" }, feet: if s.y.get() > 0.0 { "tuck" } else { "stand" }, ..P });
        if i == 23 {
            s.bright.set(0.55);
            s.shake.set(12);
            s.burst("star", s.x.get(), 14, 2.6, 2.6, 16);
            s.say("It's over 9000!", 2.6);
        }
        if i % 2 == 1 {
            s.fly("ice", s.x.get() + s.between(-24.0, 24.0), GROUND, 0.0, -1.5, 14);
        }
        frame().await;
    }
    hit(pack);
    s.pose.set(Pose { l: "up", r: "up", feet: "tuck", ..P });
    for _ in 0..3 {
        s.fx.put(paint(with!((gold, all) move |s, g| {
            gold(s, g);
            let x = boss(&all);
            zig(s, g, (x + s.between(-14.0, 14.0), 0.0), (x, GROUND - 12.0), 6.0, 1.0);
        })));
        s.hurt(0.15, 9001 + s.below(990));
        s.shake.set(5);
        s.burst("bolt", boss(pack), 3, 1.8, 2.0, 12);
        frames(5).await;
        s.fx.put(gold.clone());
        frames(4).await;
    }
    // it strikes back, but now nothing hits any more
    let (spot, from) = (s.x.get(), lead(pack) + 8.0);
    s.form.set("instinct");
    glow.set([c('W'), c('B')]);
    s.bright.set(0.55);
    s.shake.set(8);
    power.set(0.9);
    s.say("Ultra instinct.", 2.6);
    s.pose.set(Pose { feet: "tuck", ..P });
    for i in 0..12 {
        if i % 2 == 1 {
            s.fly("snow", s.x.get() + s.between(-20.0, 20.0), GROUND, 0.0, -1.4, 12);
        }
        frame().await;
    }
    for side in [12.0, -10.0, 13.0, 0.0] {
        let was = s.x.get();
        for i in 1..=6 {
            s.x.set(was + (spot + side - was) * (f64::from(i) / 2.0).min(1.0));
            s.pose.set(Pose { view: "side", l: if side > 0.0 { "back" } else { "mid" }, feet: if i < 3 { "b" } else { "a" }, ..P });
            s.fx.put(paint(with!((gold) move |s, g| {
                gold(s, g);
                // where he was a moment ago
                let p = tux(s.pose.get(), "instinct");
                for (k, a) in [(0.35, 0.5), (0.7, 0.25)] {
                    g.save();
                    g.alpha(if i < 5 { a } else { 0.0 });
                    g.translate(round(s.x.get() + (was - s.x.get()) * k), GROUND + 1.0 - s.y.get());
                    g.scale(-1.0, 1.0);
                    g.image(&p, -14.0, -23.0);
                    g.restore();
                }
                shot(g, from + (spot + 70.0 - from) * f64::from(i) / 6.0, GROUND - s.y.get() - 9.0);
            })));
            frame().await;
        }
    }
    s.x.set(spot);
    // back on the ground for the beam
    s.say("Ka... me... ha... me... BRRR!", 3.4);
    s.dir.set(-1.0);
    s.pose.set(AIM);
    let (r, on) = (cell(0.0), cell(false));
    s.fx.put(paint(with!((gold, r, on) move |s, g| {
        gold(s, g);
        let (at, y, end) = (s.x.get() - 14.0, GROUND - s.y.get() - 8.0, SERVER + 20.0);
        if on.get() {
            let h = 5.0 + (s.frame.get() % 2) as f64;
            for (ch, k) in [('b', h + 1.0), ('B', h), ('W', 2.0)] {
                g.fill(c(ch), end, y - k, at - end, 2.0 * k + 1.0);
            }
            disc(g, end, y, h + 4.0, c('B'));
            disc(g, end, y, h + 1.0, c('W'));
        }
        if r.get() > 0.0 {
            disc(g, at, y, round(r.get()) + 1.0, c('B'));
            disc(g, at, y, round(r.get()), c('W'));
        }
    })));
    for i in 0..28 {
        s.y.set((s.y.get() - 1.0).max(0.0));
        r.set(f64::from(i) / 5.0);
        let a = s.between(0.0, TURN);
        s.fly("ice", s.x.get() - 14.0 + a.cos() * 14.0, GROUND - s.y.get() - 8.0 + a.sin() * 9.0, -a.cos() * 1.6, -a.sin(), 8);
        frame().await;
    }
    on.set(true);
    s.shake.set(18);
    for i in 0..18 {
        if i % 6 == 0 {
            s.hurt(0.12, 20_000 + s.below(990));
        }
        s.burst("ice", lead(pack), 1, 1.5, 1.5, 9);
        frame().await;
    }
    on.set(false);
    r.set(0.0);
    // and the last word
    s.say("sudo rm -rf /ads", 2.6);
    s.pose.set(Pose { l: "up", r: "up", ..P });
    frames(16).await;
    let berg = cell(-6.0);
    s.over.put(paint(with!((berg, all) move |_, g| g.image(pic("berg"), round(boss(&all) - 13.0), round(berg.get() - 20.0)))));
    for i in 0..=8 {
        berg.set(-6.0 + (GROUND + 8.0) * (f64::from(i) / 8.0).powi(2));
        frame().await;
    }
    s.bright.set(0.5);
    s.shake.set(14);
    s.hurt(1.0, 99_999);
    s.finish(pack);
    s.burst("snow", boss(pack), 30, 3.0, 2.6, 20);
    for i in 0..16 {
        s.dark.set((0.7 - f64::from(i) * 0.06).max(0.0));
        frame().await;
    }
    s.burst("ice", boss(pack), 14, 1.6, 1.8, 14);
    s.burst("snow", boss(pack), 12, 2.0, 1.6, 14);
    s.over.none();
    for i in 0..8 {
        power.set(1.0 - f64::from(i) / 8.0);
        frame().await;
    }
    s.fx.none();
    s.dark.set(0.0);
    s.form.set("");
    s.say_one(&["GG.", "Game over, ads.", "Achievement unlocked."], 3.0);
    pose(s, 16, CHEER).await;
}
