//! The weight of a blow. Every act says how hard something hit (`World::shake`); here that becomes a picture that stops
//! for a moment, shakes and dies away, a wave that runs along the street and lifts what stands on it, ground that is
//! thrown up and falls down again, dust, and cracks after the heaviest. The web page has none of this.

use super::canvas::{Canvas, Rgba, hex};
use super::world::{GROUND, SERVER, World, disc, lead, line};

/// What a blow does to the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effects {
    /// It never shakes, and flashes only faintly.
    Calm,
    /// With all its weight.
    Strong,
    /// One dot to and fro, and white flashes: pixel by pixel what the web page does.
    Web,
}

/// How fast falling things get faster, in pixels a frame.
const PULL: f64 = 0.42;
/// How fast a wave runs, and how wide it is.
const RUNS: f64 = 15.0;
const WIDE: f64 = 13.0;
/// Over this height the sky begins: a wave does not lift it.
const SKY: f64 = 16.0;
/// So many frames from one stop to the next, at least: a row of blows must not stutter.
const REST: i32 = 14;
const MOST: usize = 90;

struct Wave {
    x: f64,
    power: f64,
    age: f64,
}

struct Chunk {
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    size: f64,
    colour: Rgba,
    /// A spark: it leaves a line behind it, and goes out.
    hot: bool,
    life: i32,
}

struct Puff {
    x: f64,
    y: f64,
    dx: f64,
    r: f64,
    life: i32,
    of: i32,
}

struct Crack {
    at: Vec<(f64, f64)>,
    life: i32,
}

#[derive(Default)]
pub struct Weight {
    waves: Vec<Wave>,
    chunks: Vec<Chunk>,
    dust: Vec<Puff>,
    cracks: Vec<Crack>,
    /// Where the last heavy blow was and how hard, for the light around it, and for how many pictures more.
    glow: Option<(f64, f64, i32)>,
    /// How far the picture shakes, in pixels; where it is now.
    jolt: f64,
    off: (i64, i64),
    side: bool,
    /// So many pictures more nothing moves; frames since the last time.
    hold: i32,
    rested: i32,
}

/// What was before the act went on: to see from it what it did.
pub struct Before {
    shake: i32,
    hp: f64,
}

impl Weight {
    /// Nothing is left of any blow.
    #[cfg(test)]
    pub fn still(&self) -> bool {
        self.waves.is_empty() && self.chunks.is_empty() && self.dust.is_empty() && self.cracks.is_empty() && self.off == (0, 0) && self.glow.is_none()
    }

    #[cfg(test)]
    pub fn holds(&self) -> bool {
        self.hold > 0
    }

    /// How far the wave lifts the street at `x`.
    fn lift(&self, x: f64) -> f64 {
        self.waves
            .iter()
            .map(|w| {
                let (far, reach) = ((x - w.x).abs(), 45.0 + w.power * 9.0);
                // the crest, and a smaller one that follows it
                let crest = |back: f64| (1.0 - ((far - w.age * RUNS + back) / WIDE).abs()).max(0.0);
                (w.power / 4.6).min(5.5) * (-far / reach).exp() * (crest(0.0) + 0.45 * crest(2.6 * WIDE))
            })
            .fold(0.0, f64::max)
    }
}

impl World {
    fn strong(&self) -> bool {
        self.effects.get() == Effects::Strong
    }

    /// A blow has just landed: whoever is there stands still for a moment, while the ground flies and the picture shakes.
    pub fn held(&self) -> bool {
        let mut k = self.weight.borrow_mut();
        if k.hold == 0 || !self.strong() {
            return false;
        }
        k.hold -= 1;
        drop(k);
        // the light does not wait
        self.bright.set((self.bright.get() - 0.2).max(0.0));
        self.settle();
        true
    }

    pub fn before(&self) -> Before {
        // one less: that is what is left of it in the next frame
        Before { shake: (self.shake.get() - 1).max(0), hp: self.fight.borrow().as_ref().map_or(0.0, |f| f.hp.get()) }
    }

    /// After the act: did something hit?
    pub fn felt(&self, was: &Before) {
        let n = self.shake.get();
        if !self.strong() || n <= was.shake {
            return;
        }
        let (mut power, big) = (f64::from(n), self.big());
        // the blow that ends them is a heavy one, whatever it is
        let left = self.fight.borrow().as_ref().map_or(0.0, |f| f.hp.get());
        if was.hp > 0.0 && left <= 0.0 {
            power = (power + 5.0).max(10.0);
        }
        // where: among those that lost something by it, or where he is
        let at = self.fight.borrow().as_ref().filter(|f| f.hp.get() < was.hp).map(|f| {
            let (a, b) = (lead(&f.pack), f.pack.iter().map(|b| b.x.get()).fold(f64::NEG_INFINITY, f64::max));
            if b.is_finite() { (a + b) / 2.0 } else { a }
        });
        let at = at.unwrap_or(self.x.get() + if big { self.dir.get() * 20.0 } else { 0.0 }).clamp(4.0, self.w.get() - 4.0);
        // the ground trembles on and on (a roar, something heavy that comes): no blow
        if was.shake > 0 && n - was.shake <= 1 {
            let mut k = self.weight.borrow_mut();
            k.jolt = k.jolt.max((0.5 + power / 12.0).min(1.6));
            drop(k);
            if self.frame.get() % 3 == 0 {
                let x = at + self.between(-46.0, 46.0);
                self.throw(x, 1, 2.0, false);
            }
            return;
        }
        self.land(at, power);
    }

    fn land(&self, x: f64, power: f64) {
        {
            let mut k = self.weight.borrow_mut();
            k.jolt = k.jolt.max((0.6 + power / 8.0).min(4.0));
            if power >= 5.0 {
                k.waves.push(Wave { x, power, age: 0.0 });
            }
            if power >= 9.0 && k.rested >= REST {
                (k.hold, k.rested) = (if power >= 22.0 { 3 } else if power >= 14.0 { 2 } else { 1 }, 0);
            }
            if power >= 7.0 {
                k.glow = Some((x, power, 3));
            }
        }
        if power < 4.0 {
            return;
        }
        self.throw(x, (power * 1.2) as i32, power, false);
        if power >= 7.0 {
            self.throw(x, (power * 0.7) as i32, power, true);
            for i in 0..(power / 2.0) as i32 {
                let (side, of) = (if i % 2 == 0 { 1.0 } else { -1.0 }, 11 + self.below(6) as i32);
                let p = Puff { x: x + side * 3.0, y: GROUND - self.between(0.0, 3.0), dx: side * self.between(0.8, 1.4 + power * 0.16), r: self.between(1.5, 3.0), life: of, of };
                let mut k = self.weight.borrow_mut();
                if k.dust.len() < MOST / 2 {
                    k.dust.push(p);
                }
            }
        }
        if power >= 16.0 {
            for side in [-1.0, 1.0] {
                let (mut at, mut p) = (vec![(x, GROUND + 1.0)], (x, GROUND + 1.0));
                while (p.0 - x).abs() < power * 1.7 {
                    p = (p.0 + side * self.between(3.0, 7.0), GROUND + self.between(0.5, 4.0));
                    at.push(p);
                }
                self.weight.borrow_mut().cracks.push(Crack { at, life: 48 });
            }
        }
    }

    /// Pieces of the ground go up, or sparks.
    fn throw(&self, x: f64, n: i32, power: f64, hot: bool) {
        for _ in 0..n {
            let (wide, high) = (0.8 + power * 0.12, (2.1 + power * 0.18).min(5.6));
            let colour = if hot {
                hex(self.pick(&[0xffe9b0, 0xffb347, 0xff7a2f]))
            } else {
                hex(self.pick(&[0x8d7f6c, 0x6b604f, 0xb5a78c, 0x574d40]))
            };
            let size = if !hot && power >= 9.0 && self.rnd() < 0.5 { if power >= 14.0 && self.rnd() < 0.4 { 3.0 } else { 2.0 } } else { 1.0 };
            let (dx, dy) = (self.between(-wide, wide) * if hot { 1.7 } else { 1.0 }, -self.between(0.35, 1.0) * high);
            let piece = Chunk { x: x + self.between(-4.0, 4.0), y: GROUND - 1.0, dx, dy, size, colour, hot, life: if hot { 13 } else { 60 } };
            let mut k = self.weight.borrow_mut();
            if k.chunks.len() < MOST {
                k.chunks.push(piece);
            }
        }
    }

    /// The shaking, which goes on while everything else stands still.
    fn tremble(&self) {
        let (a, b) = (self.between(0.55, 1.0), self.between(0.4, 0.8));
        let mut k = self.weight.borrow_mut();
        k.side = !k.side;
        let way = if k.side { 1.0 } else { -1.0 };
        k.off = ((way * a * k.jolt).round() as i64, (-way * b * k.jolt).round() as i64);
        k.jolt = if k.jolt < 0.5 { 0.0 } else { k.jolt * if k.hold > 0 { 0.92 } else { 0.78 } };
        k.glow = k.glow.map(|(x, p, n)| (x, p, n - 1)).filter(|g| g.2 > 0);
    }

    /// One frame of all that was thrown up.
    pub fn settle(&self) {
        self.tremble();
        let wide = self.w.get();
        let mut k = self.weight.borrow_mut();
        k.rested = (k.rested + 1).min(REST);
        k.waves.retain_mut(|w| {
            w.age += 1.0;
            w.age * RUNS < 45.0 + w.power * 16.0
        });
        k.chunks.retain_mut(|c| {
            c.life -= 1;
            c.dy += PULL;
            (c.x, c.y) = (c.x + c.dx, c.y + c.dy);
            if c.y >= GROUND - 1.0 && c.dy > 0.0 {
                c.y = GROUND - 1.0;
                // heavy things hardly jump up again; then they lie there for a moment
                if c.dy > 1.3 {
                    (c.dx, c.dy) = (c.dx * 0.5, c.dy * -0.32);
                } else {
                    (c.dx, c.dy) = (0.0, 0.0);
                    c.life = c.life.min(9);
                }
            }
            c.life > 0 && (-4.0..wide + 4.0).contains(&c.x)
        });
        k.dust.retain_mut(|p| {
            p.life -= 1;
            (p.x, p.y, p.dx, p.r) = (p.x + p.dx, p.y - 0.12, p.dx * 0.88, p.r + 0.28);
            p.life > 0
        });
        k.cracks.retain_mut(|c| {
            c.life -= 1;
            c.life > 0
        });
    }

    /// What lies and flies there, over everything that stands in the street; it shakes with it, but no wave bends it.
    pub fn draw_debris(&self, g: &mut Canvas) {
        let k = self.weight.borrow();
        g.moved(k.off.0 as f64, k.off.1 as f64);
        let clear = |c: Rgba, a: f64| [c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0) as u8];
        for c in &k.cracks {
            // it glows first and then is only dark
            let hot = ((f64::from(c.life) - 24.0) / 24.0).max(0.0);
            let colour = [(70.0 + 185.0 * hot) as u8, (48.0 + 90.0 * hot) as u8, (44.0 - 10.0 * hot) as u8, (f64::from(c.life.min(16)) / 16.0 * 255.0) as u8];
            c.at.windows(2).for_each(|p| line(g, p[0], p[1], colour));
        }
        if let Some((x, power, n)) = k.glow {
            // brightest in the middle, and nothing below the ground
            let (r, y0) = (8.0 + power * 1.1, GROUND - 3.0);
            for y in (y0 - r) as i64..GROUND as i64 {
                for dx in -(r as i64)..=r as i64 {
                    let far = ((dx * dx) as f64 + (y as f64 - y0).powi(2)).sqrt() / r;
                    if far < 1.0 {
                        g.fill(clear(hex(0xffdf9e), (1.0 - far).powf(1.6) * 0.28 * f64::from(n)), x.round() + dx as f64, y as f64, 1.0, 1.0);
                    }
                }
            }
        }
        for p in &k.dust {
            disc(g, p.x, p.y - p.r * 0.5, p.r, clear(hex(0xa39a8c), 0.42 * f64::from(p.life) / f64::from(p.of)));
        }
        for c in &k.chunks {
            if c.hot {
                line(g, (c.x - c.dx, c.y - c.dy), (c.x, c.y), clear(c.colour, f64::from(c.life) / 8.0));
            } else {
                g.fill(c.colour, c.x.round(), (c.y - c.size + 1.0).round(), c.size, c.size);
            }
        }
        g.moved(0.0, 0.0);
    }

    /// When all of it is drawn: the whole picture shakes, and the street moves under everything.
    pub fn jolt(&self, g: &mut Canvas) {
        let k = self.weight.borrow();
        if k.off == (0, 0) && k.waves.is_empty() {
            return;
        }
        let mut lift: Vec<f64> = (0..self.w.get() as usize).map(|x| k.lift(x as f64)).collect();
        // what stands there jumps as a whole; only the ground bends
        let mut stiff = |from: f64, to: f64| {
            let (a, b) = ((from.max(0.0) as usize).min(lift.len()), (to.max(0.0) as usize).min(lift.len()));
            let most = lift[a..b].iter().copied().fold(0.0, f64::max);
            lift[a..b].fill(most);
        };
        let r = self.router();
        stiff(SERVER - 1.0, SERVER + 16.0);
        stiff(r - 1.0, r + 26.0);
        let n = self.live(|v| v.devices.as_ref().map_or(0, |d| d.len())).unwrap_or(0).min(self.room());
        (0..n).for_each(|i| stiff(self.phone_x(i) - 1.0, self.phone_x(i) + 9.0));
        let half = if self.big() { 24.0 } else { 13.0 };
        stiff(self.x.get() - half, self.x.get() + half);
        // neither the sky nor the names under the ground
        g.bend(k.off, |x, y| {
            let names = GROUND as i64 + 3 - y as i64;
            ((lift[x] * ((y as f64 - SKY) / 10.0).clamp(0.0, 1.0)).round() as i64).min(names.max(0))
        });
    }
}
