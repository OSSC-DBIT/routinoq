//! A small picture to draw on: filled rectangles, polygons, other pictures turned and scaled, and see-through
//! colours. Whole pixels only, no soft edges.

/// Red, green, blue, opacity.
pub type Rgba = [u8; 4];

pub const fn hex(v: u32) -> Rgba {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
}

/// To the nearest whole number, halves up.
pub fn round(v: f64) -> f64 {
    (v + 0.5).floor()
}

#[derive(Clone, Copy)]
struct State {
    /// x' = a x + c y + e, y' = b x + d y + f
    m: [f64; 6],
    alpha: f64,
}

const PLAIN: State = State { m: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], alpha: 1.0 };

pub struct Canvas {
    w: usize,
    h: usize,
    px: Vec<Rgba>,
    s: State,
    kept: Vec<State>,
}

impl Canvas {
    /// Empty: nothing is painted anywhere.
    pub fn new(w: usize, h: usize) -> Canvas {
        Canvas { w, h, px: vec![[0; 4]; w * h], s: PLAIN, kept: Vec::new() }
    }

    pub fn width(&self) -> f64 {
        self.w as f64
    }
    pub fn height(&self) -> f64 {
        self.h as f64
    }
    pub fn pixels(&self) -> &[Rgba] {
        &self.px
    }

    // -------------------------------------------------------------- where things go

    pub fn save(&mut self) {
        self.kept.push(self.s);
    }
    pub fn restore(&mut self) {
        self.s = self.kept.pop().unwrap_or(PLAIN);
    }
    /// How light the picture is, 0 to 255.
    pub fn light(&self) -> f64 {
        let sum: u64 = self.pixels().iter().map(|p| u64::from(p[0]) + u64::from(p[1]) + u64::from(p[2])).sum();
        sum as f64 / 3.0 / self.pixels().len().max(1) as f64
    }
    /// All of it darker, `k` from 0 to 1.
    pub fn dim(&mut self, k: f64) {
        let k = (k.clamp(0.0, 1.0) * 256.0) as u32;
        for p in &mut self.px {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * k) >> 8) as u8;
            }
        }
    }
    /// Everything moved by whole pixels, and nothing else.
    pub fn moved(&mut self, x: f64, y: f64) {
        self.s.m = [1.0, 0.0, 0.0, 1.0, x, y];
    }
    /// Everything that is painted already moved by `by`, and what is at a place also up by `lift` (x, y). What comes in from
    /// outside looks like the edge.
    pub fn bend(&mut self, by: (i64, i64), lift: impl Fn(usize, usize) -> i64) {
        let old = self.px.clone();
        let (w, h) = (self.w as i64, self.h as i64);
        for (i, p) in self.px.iter_mut().enumerate() {
            let (x, y) = (i % self.w, i / self.w);
            let (from, row) = ((x as i64 - by.0).clamp(0, w - 1), (y as i64 - by.1).clamp(0, h - 1));
            let row = (row + lift(from as usize, row as usize)).clamp(0, h - 1);
            *p = old[(row * w + from) as usize];
        }
    }
    pub fn alpha(&mut self, a: f64) {
        self.s.alpha = a.clamp(0.0, 1.0);
    }
    pub fn translate(&mut self, x: f64, y: f64) {
        self.then([1.0, 0.0, 0.0, 1.0, x, y]);
    }
    pub fn scale(&mut self, x: f64, y: f64) {
        self.then([x, 0.0, 0.0, y, 0.0, 0.0]);
    }
    pub fn rotate(&mut self, a: f64) {
        let (s, c) = a.sin_cos();
        self.then([c, s, -s, c, 0.0, 0.0]);
    }

    fn then(&mut self, n: [f64; 6]) {
        let m = self.s.m;
        self.s.m = [
            m[0] * n[0] + m[2] * n[1],
            m[1] * n[0] + m[3] * n[1],
            m[0] * n[2] + m[2] * n[3],
            m[1] * n[2] + m[3] * n[3],
            m[0] * n[4] + m[2] * n[5] + m[4],
            m[1] * n[4] + m[3] * n[5] + m[5],
        ];
    }

    fn at(&self, x: f64, y: f64) -> (f64, f64) {
        let m = &self.s.m;
        (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
    }

    /// The whole pixels between two corners, inside the picture: x from, x to, y from, y to.
    fn clip(&self, a: (f64, f64), b: (f64, f64)) -> (usize, usize, usize, usize) {
        let side = |p: f64, q: f64, most: usize| ((p.min(q).round().max(0.0) as usize).min(most), (p.max(q).round().max(0.0) as usize).min(most));
        let ((x0, x1), (y0, y1)) = (side(a.0, b.0, self.w), side(a.1, b.1, self.h));
        (x0, x1, y0, y1)
    }

    // -------------------------------------------------------------- painting

    pub fn fill(&mut self, c: Rgba, x: f64, y: f64, w: f64, h: f64) {
        let (x0, x1, y0, y1) = self.clip(self.at(x, y), self.at(x + w, y + h));
        let alpha = self.s.alpha;
        for row in y0..y1 {
            let line = &mut self.px[row * self.w + x0..row * self.w + x1];
            if alpha >= 0.999 && c[3] == 255 {
                line.fill(c);
            } else {
                line.iter_mut().for_each(|p| blend(p, c, alpha));
            }
        }
    }

    pub fn clear(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let (x0, x1, y0, y1) = self.clip(self.at(x, y), self.at(x + w, y + h));
        for row in y0..y1 {
            self.px[row * self.w + x0..row * self.w + x1].fill([0; 4]);
        }
    }

    /// Everything that is painted gets this colour: the shape stays.
    pub fn tint(&mut self, c: Rgba) {
        for p in &mut self.px {
            *p = [c[0], c[1], c[2], p[3]];
        }
    }

    /// A copy of `p`, which has to be as big as this one.
    pub fn copy(&mut self, p: &Canvas) {
        self.px.copy_from_slice(&p.px);
    }

    /// A filled triangle, each row where its middle is inside.
    pub fn triangle(&mut self, c: Rgba, corners: [(f64, f64); 3]) {
        let t = corners.map(|(x, y)| self.at(x, y));
        let alpha = self.s.alpha;
        for row in 0..self.h {
            let y = row as f64 + 0.5;
            let (mut from, mut to) = (f64::INFINITY, f64::NEG_INFINITY);
            for i in 0..3 {
                let (a, b) = (t[i], t[(i + 1) % 3]);
                if (a.1 <= y) != (b.1 <= y) {
                    let x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                    (from, to) = (from.min(x), to.max(x));
                }
            }
            if from < to {
                let (x0, x1) = ((from.round().max(0.0) as usize).min(self.w), (to.round().max(0.0) as usize).min(self.w));
                self.px[row * self.w + x0..row * self.w + x1].iter_mut().for_each(|p| blend(p, c, alpha));
            }
        }
    }

    pub fn image(&mut self, p: &Canvas, x: f64, y: f64) {
        self.part(p, [0.0, 0.0, p.width(), p.height()], [x, y, p.width(), p.height()]);
    }

    /// The part `from` of a picture, stretched over `to`: both x, y, width, height.
    pub fn part(&mut self, p: &Canvas, from: [f64; 4], to: [f64; 4]) {
        let ([sx, sy, sw, sh], [x, y, w, h]) = (from, to);
        let State { m, alpha } = self.s;
        let det = m[0] * m[3] - m[1] * m[2];
        if w == 0.0 || h == 0.0 || det.abs() < 1e-9 || !(det + sx + sy + sw + sh + x + y + w + h).is_finite() {
            return;
        }
        // the box around the four corners, then for each of its pixels the one it shows
        let c = [self.at(x, y), self.at(x + w, y), self.at(x, y + h), self.at(x + w, y + h)];
        let low = c.iter().fold(c[0], |a, b| (a.0.min(b.0), a.1.min(b.1)));
        let high = c.iter().fold(c[0], |a, b| (a.0.max(b.0), a.1.max(b.1)));
        let (x0, x1, y0, y1) = self.clip(low, high);
        for row in y0..y1 {
            for col in x0..x1 {
                let (dx, dy) = (col as f64 + 0.5 - m[4], row as f64 + 0.5 - m[5]);
                let (fu, fv) = (((m[3] * dx - m[2] * dy) / det - x) / w, ((m[0] * dy - m[1] * dx) / det - y) / h);
                if !(0.0..1.0).contains(&fu) || !(0.0..1.0).contains(&fv) {
                    continue;
                }
                let (px, py) = ((sx + fu * sw).floor(), (sy + fv * sh).floor());
                if px < 0.0 || py < 0.0 || px >= p.width() || py >= p.height() {
                    continue;
                }
                let c = p.px[py as usize * p.w + px as usize];
                if c[3] > 0 {
                    blend(&mut self.px[row * self.w + col], c, alpha);
                }
            }
        }
    }
}

/// `c` over what is there.
fn blend(under: &mut Rgba, c: Rgba, alpha: f64) {
    let a = f64::from(c[3]) / 255.0 * alpha;
    if a >= 0.999 {
        *under = [c[0], c[1], c[2], 255];
    } else if a > 0.0 {
        let have = f64::from(under[3]) / 255.0;
        let out = a + have * (1.0 - a);
        for i in 0..3 {
            under[i] = ((f64::from(c[i]) * a + f64::from(under[i]) * have * (1.0 - a)) / out).round() as u8;
        }
        under[3] = (out * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rgba = hex(0xff0000);
    const B: Rgba = hex(0x0000ff);

    fn show(c: &Canvas) -> Vec<String> {
        c.px.chunks(c.w).map(|r| r.iter().map(|p| if p[3] == 0 { '.' } else if *p == R { 'R' } else if *p == B { 'B' } else { '?' }).collect()).collect()
    }

    fn two() -> Canvas {
        let mut p = Canvas::new(2, 2);
        p.fill(R, 0.0, 0.0, 1.0, 2.0);
        p.fill(B, 1.0, 1.0, 1.0, 1.0);
        p
    }

    #[test]
    fn pictures_turn_and_grow() {
        let mut c = Canvas::new(4, 4);
        c.image(&two(), 1.0, 1.0);
        assert_eq!(show(&c), ["....", ".R..", ".RB.", "...."]);
        let mut c = Canvas::new(4, 4);
        c.translate(3.0, 0.0);
        c.scale(-1.0, 1.0);
        c.image(&two(), 0.0, 0.0);
        assert_eq!(show(&c), ["..R.", ".BR.", "....", "...."], "mirrored");
        let mut c = Canvas::new(4, 4);
        c.scale(2.0, 2.0);
        c.image(&two(), 0.0, 0.0);
        assert_eq!(show(&c), ["RR..", "RR..", "RRBB", "RRBB"]);
        let mut c = Canvas::new(4, 4);
        c.translate(2.0, 1.0);
        c.rotate(std::f64::consts::FRAC_PI_2);
        c.image(&two(), 0.0, 0.0);
        assert_eq!(show(&c), ["....", "RR..", "B...", "...."], "on its side");
    }

    #[test]
    fn edges_are_kept_and_colours_mix() {
        let mut c = Canvas::new(3, 2);
        c.fill(R, -5.0, -5.0, 100.0, 6.0);
        c.fill(B, 2.0, 0.0, f64::NAN, 1.0);
        assert_eq!(show(&c), ["RRR", "..."]);
        c.fill([0, 0, 255, 128], 0.0, 0.0, 1.0, 1.0);
        assert_eq!(c.px[0], [127, 0, 128, 255]);
        c.tint(B);
        assert_eq!(show(&c), ["BBB", "..."]);
    }
}
