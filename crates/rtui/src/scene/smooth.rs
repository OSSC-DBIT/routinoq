//! Smooth shapes from big dots. The scene is drawn on a grid 64 dots high and shown four to ten times as big, so every
//! slope would be a staircase. Here each outline is followed along its steps and drawn through their middles instead:
//! what is slanted gets straight, what is round gets round, and what is square stays square. Nothing is blended: the
//! picture has the scene's own colours and no others, which keeps it sharp and small to send.

/// A colour as 0xRRGGBB.
pub type Rgb = u32;

/// The longest straight piece of an outline that is still followed, in dots.
const LONG: i32 = 8;
/// The furthest a cut reaches along an outline.
pub const REACH: f32 = 4.0;

/// The triangle at one corner of a dot that takes the colours next to it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cut {
    /// The dot.
    pub x: i32,
    pub y: i32,
    /// Which of its corners: 1 or -1 to the right or the left, and down or up.
    pub sx: i32,
    pub sy: i32,
    /// How far it reaches from the corner back over the dot, along the row and along the column.
    pub along: f32,
    pub up: f32,
}

pub struct Dots<'a> {
    pub px: &'a [Rgb],
    pub wide: usize,
    pub high: usize,
}

impl Dots<'_> {
    /// Beyond the edge it goes on like the edge.
    pub fn at(&self, x: i32, y: i32) -> Rgb {
        self.px[y.clamp(0, self.high as i32 - 1) as usize * self.wide + x.clamp(0, self.wide as i32 - 1) as usize]
    }

    /// Every corner that is to be cut, row by row.
    pub fn cuts(&self, to: &mut Vec<Cut>) {
        to.clear();
        let w = self.wide;
        for y in 0..self.high {
            let row = &self.px[y * w..][..w];
            let above = &self.px[y.saturating_sub(1) * w..][..w];
            let below = &self.px[(y + 1).min(self.high - 1) * w..][..w];
            for x in 0..w {
                let e = row[x];
                let (left, right) = (row[x.saturating_sub(1)] != e, row[(x + 1).min(w - 1)] != e);
                // nearly all dots are one of a row or a column of the same colour
                if !(left || right) || above[x] == e && below[x] == e {
                    continue;
                }
                for (sx, beside) in [(1, right), (-1, left)] {
                    for (sy, next) in [(1, below[x] != e), (-1, above[x] != e)] {
                        if beside && next {
                            let (x, y) = (x as i32, y as i32);
                            if let Some((along, up)) = corner(&|a, b| self.at(x + a * sx, y + b * sy)) {
                                to.push(Cut { x, y, sx, sy, along, up });
                            }
                        }
                    }
                }
            }
        }
    }
}

/// How different two colours are, roughly as the eye sees it.
fn far(a: Rgb, b: Rgb) -> u32 {
    let part = |shift: u32| (a >> shift & 255).abs_diff(b >> shift & 255);
    2 * part(16) + 4 * part(8) + part(0)
}

/// The same thing in a slightly other shade.
fn like(a: Rgb, b: Rgb) -> bool {
    a == b || far(a, b) < 60
}

/// One side of a corner: how far the outline runs straight, whether it goes on like a stair where it turns, and how
/// long the next step is.
struct Side {
    long: i32,
    stair: bool,
    next: i32,
}

/// From the corner of the dot (0, 0) in the direction `d`, with the other colour `n` on the side `o`.
fn side(p: &impl Fn(i32, i32) -> Rgb, n: Rgb, d: (i32, i32), o: (i32, i32)) -> Side {
    let e = p(0, 0);
    let plain = |long| Side { long, stair: false, next: 0 };
    for k in 1..=LONG {
        let (x, y) = (d.0 * k, d.1 * k);
        if !like(p(x, y), e) {
            return plain(k);
        }
        let other = p(x + o.0, y + o.1);
        if like(other, n) {
            continue;
        }
        if !like(other, e) {
            return plain(k);
        }
        // it turns the other way than at the corner: on to the next step, or back around something thin?
        for j in 1..=LONG {
            let (x, y) = (x + o.0 * (1 + j), y + o.1 * (1 + j));
            if !like(p(x, y), e) {
                return Side { long: k, stair: true, next: j };
            }
            if !like(p(x - d.0, y - d.1), n) {
                return Side { long: k, stair: j > 3, next: j };
            }
        }
        return Side { long: k, stair: true, next: LONG + 1 };
    }
    plain(LONG + 1)
}

/// What to cut off the lower right corner of the dot (0, 0): how far to the left and how far up.
fn corner(p: &impl Fn(i32, i32) -> Rgb) -> Option<(f32, f32)> {
    let (e, right, below) = (p(0, 0), p(1, 0), p(0, 1));
    if like(e, right) || like(e, below) || !like(right, below) {
        return None;
    }
    if like(e, p(1, 1)) {
        // two and two, crosswise. Faint shading made of dots stays what it is, and so does a chequered pattern
        if far(e, right) < 150 || like(p(-1, 1), e) && like(p(1, -1), e) && like(p(-1, 0), right) && like(p(0, -1), right) {
            return None;
        }
        // of the two colours the rarer one is the figure, and a figure hangs together
        let around = || (-2..=3).flat_map(|y| (-2..=3).map(move |x| (x, y))).map(|(x, y)| p(x, y));
        if around().filter(|c| like(*c, right)).count() >= around().filter(|c| like(*c, e)).count() {
            return None;
        }
    }
    let (a, b) = (side(p, below, (-1, 0), (0, 1)), side(p, right, (0, -1), (1, 0)));
    let (mut sa, mut sb) = (a.stair, b.stair);
    let short = a.long.min(b.long);
    if short > 1 {
        // steps of two dots both ways are a slope only if the next ones are alike, and bigger ones are roofs and walls
        let alike = |n: i32, m: i32| (n - m).abs() <= 1 + m / 3;
        if short > 2 || !(sa && alike(a.next, b.long) || sb && alike(b.next, a.long)) {
            (sa, sb) = (false, false);
        }
    }
    // the end of a thin line is not the end of a slope
    if sa && !sb && a.long > b.long || sb && !sa && b.long > a.long {
        (sa, sb) = (false, false);
    }
    // through the middles of both steps; where one of them is a straight side, not far into it
    let (ha, hb) = (a.long as f32 / 2.0, b.long as f32 / 2.0);
    let (along, up) = match (sa, sb) {
        (true, true) => (ha.min(4.0 * hb), hb.min(4.0 * ha)),
        (true, false) => (ha, hb.min(2.0 * ha)),
        (false, true) => (ha.min(2.0 * hb), hb),
        // nobody sees whether something faint is round
        (false, false) if far(e, right) < 150 => return None,
        (false, false) => {
            // a corner: a small thing is rounded, a line only a little, a house not at all
            let r = match short {
                1 => 0.3,
                2..=4 if !like(p(-1, -1), e) => 0.45,
                2 => 0.55,
                3 => 0.8,
                4 => 0.5,
                _ => return None,
            };
            (r, r)
        }
    };
    Some((along.min(REACH), up.min(REACH)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cuts of a picture drawn with letters, `.` is the ground.
    fn cuts(rows: &[&str]) -> Vec<Cut> {
        let of = |c: u8| match c {
            b'.' => 0x0b0d13,
            b'#' => 0xffffff,
            b'o' => 0xff9d2e,
            _ => 0x101015,
        };
        let px: Vec<Rgb> = rows.iter().flat_map(|r| r.bytes().map(of)).collect();
        let mut to = Vec::new();
        Dots { px: &px, wide: rows[0].len(), high: rows.len() }.cuts(&mut to);
        to
    }

    #[test]
    fn a_slope_is_cut_through_the_middles_of_its_steps() {
        let c = cuts(&["............", "..........##", "........####", "......######", "....########", "..##########", "############", "############"]);
        // two along and one down: half of each
        assert!(c.iter().filter(|c| c.along == 1.0 && c.up == 0.5).count() >= 6, "{c:?}");
    }

    #[test]
    fn walls_roofs_and_lines_stay_square() {
        let house = ["................", "..########......", "..########......", "..########......", "..########......", "..########......", "..##############", "..##############", "..##############", "..##############", "..##############", "..##############"];
        assert!(cuts(&house).is_empty(), "{:?}", cuts(&house));
        assert!(cuts(&["........", "........", "########", "........", "........"]).is_empty());
        // nearly the same colour: nobody would see it
        assert!(cuts(&["......", "..,,..", "..,,..", "......"]).is_empty());
        // shading made of dots
        assert!(cuts(&["#.#.#.#.", ".#.#.#.#", "#.#.#.#.", ".#.#.#.#", "#.#.#.#.", ".#.#.#.#"]).iter().all(|c| c.x == 0 || c.y == 0 || c.x == 7 || c.y == 5));
    }

    #[test]
    fn small_things_get_round() {
        let c = cuts(&["......", "......", "..##..", "..##..", "......", "......"]);
        assert_eq!(c.len(), 4);
        assert!(c.iter().all(|c| c.along == 0.55 && c.up == 0.55));
        // never more than half of a dot's side from two corners
        assert!(cuts(&[".....", ".....", "..#..", ".....", "....."]).iter().all(|c| c.along < 0.5));
    }
}
