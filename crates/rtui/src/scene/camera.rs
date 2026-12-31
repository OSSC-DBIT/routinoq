//! Which part of the street is seen: all of it, and then nothing ever moves. Only where Tux is asked for so large that it
//! does not fit (block characters), the camera goes with him, and stands still while he is somewhere in the middle.

use super::{HEIGHT, WIDTH};

/// How far from the middle he may go before the camera does, as a part of what is seen.
const CALM: f64 = 0.17;
/// The most dots it moves in a frame.
const FAST: f64 = 7.0;
/// What is below the ground, with the names of things on it, is seen only if this many rows are.
const NAMES: usize = 42;
/// The fewest rows and columns that are any use.
const LEAST: (usize, usize) = (30, 60);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// What is seen, in dots.
    pub wide: usize,
    pub high: usize,
    /// How wide the street has to be for that.
    pub street: usize,
    /// Its left and upper edge.
    x: f64,
    y: f64,
    /// It is on its way to him.
    going: bool,
    /// Nobody has looked through it yet.
    new: bool,
}

impl Camera {
    /// For a place of this many real pixels, `close` times as near as the whole height.
    pub fn new(wide: f64, high: f64, close: f64) -> Camera {
        let rows = ((HEIGHT as f64 / close.max(1.0)).round() as usize).clamp(LEAST.0, HEIGHT);
        let cols = ((rows as f64 * wide / high.max(1.0)).round() as usize).clamp(LEAST.1, *WIDTH.end());
        Camera { wide: cols, high: rows, street: cols.max(*WIDTH.start()), x: 0.0, y: 0.0, going: false, new: true }
    }

    /// The next frame, with what matters at `x` and up to `top`.
    pub fn follow(&mut self, x: f64, top: f64) {
        let (wide, high) = (self.wide as f64, self.high as f64);
        let most = (self.street - self.wide) as f64;
        let want = (x - wide / 2.0).clamp(0.0, most);
        let rest = if self.high >= NAMES { HEIGHT as f64 - high } else { (56.0 - high).max(0.0) };
        // up when he jumps, but not for the last bit of a hat
        let up = if top - 2.0 < rest { (top - 4.0).max(0.0) } else { rest };
        if std::mem::take(&mut self.new) {
            (self.x, self.y) = (want, up);
            return;
        }
        let off = want - self.x;
        self.going = if self.going { off.abs() > 1.0 } else { off.abs() > wide * CALM };
        if self.going {
            self.x = (self.x + (off * 0.16).clamp(-FAST, FAST)).clamp(0.0, most);
            if (want - self.x).abs() <= 1.0 {
                self.x = want;
            }
        }
        let off = up - self.y;
        self.y = if off.abs() < 1.0 { up } else { self.y + (off * 0.3).clamp(-FAST, FAST) };
    }

    /// The first column and row that are seen.
    pub fn at(&self) -> (usize, usize) {
        ((self.x.round() as usize).min(self.street - self.wide), (self.y.round() as usize).min(HEIGHT - self.high))
    }

    /// The dot of the street at this part of what is seen (0 to 1 both ways).
    pub fn dot(&self, x: f64, y: f64) -> (f64, f64) {
        let at = self.at();
        (at.0 as f64 + x * self.wide as f64, at.1 as f64 + y * self.high as f64)
    }

    /// The other way around; it may lie outside.
    pub fn part(&self, x: f64, y: f64) -> (f64, f64) {
        let at = self.at();
        ((x - at.0 as f64) / self.wide as f64, (y - at.1 as f64) / self.high as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_street_or_a_part_of_it() {
        let whole = Camera::new(1258.0, 259.0, 1.0);
        assert_eq!((whole.wide, whole.high, whole.street, whole.at()), (311, 64, 311, (0, 0)));
        let near = Camera::new(1258.0, 518.0, 1.0);
        assert_eq!((near.wide, near.high, near.street), (155, 64, 280));
        let nearer = Camera::new(1258.0, 259.0, 2.0);
        assert_eq!((nearer.wide, nearer.high, nearer.street), (155, 32, 280));
        for (w, h, close) in [(1.0, 1.0, 1.0), (1e5, 1.0, 9.0), (1.0, 1e5, 0.0), (0.0, 0.0, 2.0)] {
            let mut c = Camera::new(w, h, close);
            for x in [0.0, 1e4, -5.0] {
                c.follow(x, x);
                let (a, b) = c.at();
                assert!(a + c.wide <= c.street && b + c.high <= HEIGHT && WIDTH.contains(&c.street));
            }
        }
    }

    #[test]
    fn it_goes_with_him_and_stands_still_when_he_does() {
        let mut c = Camera::new(1258.0, 518.0, 1.0);
        c.follow(100.0, 31.0);
        assert_eq!(c.at().0, 23, "it begins where he is");
        let mut moved = 0;
        for i in 0..200 {
            let before = c.at();
            let x = 100.0 + f64::from(i).min(70.0);
            c.follow(x, 31.0);
            moved += usize::from(before != c.at());
            let (part, _) = c.part(x, 0.0);
            assert!((0.2..0.8).contains(&part), "step {i}: he is at {part:.2} of the picture");
        }
        assert!((5..120).contains(&moved), "{moved}");
        let still = c;
        c.follow(171.0, 31.0);
        assert_eq!(c, still);
        let (x, y) = c.dot(0.25, 0.5);
        assert_eq!(c.part(x, y), (0.25, 0.5));
    }

    #[test]
    fn it_looks_up_when_he_jumps() {
        let mut c = Camera::new(1258.0, 259.0, 2.0);
        c.follow(140.0, 31.0);
        assert_eq!(c.at().1, 24, "his feet and the ground");
        (0..20).for_each(|_| c.follow(140.0, 9.0));
        assert_eq!(c.at().1, 5);
        (0..20).for_each(|_| c.follow(140.0, 31.0));
        assert_eq!(c.at().1, 24);
    }
}
