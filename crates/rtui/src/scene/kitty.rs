//! A picture in the terminal, by the Kitty graphics protocol (Ghostty, Kitty, WezTerm and others): real pixels.
//!
//! The PNG is written by hand: a general compressor would have to find out for every byte that the picture is made of
//! plain areas and that most lines are like the one above, twelve times a second on a router. Here that is known.

use std::fmt::Write;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The number of our first picture in the terminal; each tile has its own.
const ID: u32 = 7_885_001;
/// How many numbers were ever used: on the way out all of them are taken away, whoever knows how many are left.
static USED: AtomicU32 = AtomicU32::new(0);
/// Behind the text, and also behind every cell with a background of its own (the protocol's words: below -2^31 / 2).
const BEHIND: i32 = i32::MIN / 2 - 1;

/// Where it goes, in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub x: u16,
    pub y: u16,
    pub cols: u16,
    pub rows: u16,
}

/// Shows a picture at `at` in place of the one that had the same number: `px` in rows of `wide`, each the number of one
/// of the `colours` (0xRRGGBB, at most 256).
pub fn show(out: &mut Vec<u8>, number: u32, colours: &[u32], px: &[u8], wide: usize, at: Place) {
    USED.fetch_max(number + 1, Relaxed);
    let data = base64(&png(colours, px, wide));
    let mut parts = data.chunks(4096).peekable();
    let mut head = format!("\x1b[{};{}H\x1b_Ga=T,q=2,C=1,i={},p=1,z={BEHIND},f=100,c={},r={},", at.y + 1, at.x + 1, ID + number, at.cols, at.rows);
    while let Some(p) = parts.next() {
        out.extend(head.as_bytes());
        out.extend(if parts.peek().is_some() { b"m=1;" } else { b"m=0;" });
        out.extend(p);
        out.extend(b"\x1b\\");
        head.clear();
        head.push_str("\x1b_G");
    }
}

/// The bytes that take pictures away again.
pub fn remove(numbers: std::ops::Range<u32>) -> String {
    numbers.fold(String::new(), |mut s, n| {
        let _ = write!(s, "\x1b_Ga=d,d=I,q=2,i={}\x1b\\", ID + n);
        s
    })
}

/// The same for every picture there can be; nothing if there was none.
pub fn remove_all() -> String {
    remove(0..USED.load(Relaxed))
}

/// Asks: can you show pictures, how big is a cell, and who are you? Every terminal answers the last one, so there is
/// an end to the waiting.
pub const ASK: &str = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[16t\x1b[c";

/// What came back, so far: is that all of it?
pub fn answered(got: &[u8]) -> bool {
    let s = String::from_utf8_lossy(got);
    s.rfind("\x1b[?").is_some_and(|i| s[i..].contains('c'))
}

/// Pictures or not, and a cell's width and height in pixels if it was said.
pub fn answer(got: &[u8]) -> (bool, Option<(u16, u16)>) {
    let s = String::from_utf8_lossy(got);
    let cell = s.split("\x1b[6;").nth(1).and_then(|t| t.split_once('t')).and_then(|(t, _)| t.split_once(';'));
    let cell = cell.and_then(|(h, w)| Some((w.parse().ok()?, h.parse().ok()?))).filter(|c: &(u16, u16)| c.0 > 0 && c.1 > 0);
    (s.contains("\x1b_Gi=31;OK"), cell)
}

fn base64(data: &[u8]) -> Vec<u8> {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let v = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        out.extend([18, 12, 6, 0].map(|s| ABC[(v >> s) as usize & 63]));
    }
    let end = out.len();
    out[end - (3 - data.len() % 3) % 3..].fill(b'=');
    out
}

// ------------------------------------------------------------------ PNG, for plain areas

/// A PNG with a palette (RFC 2083): one byte a pixel.
fn png(colours: &[u32], px: &[u8], wide: usize) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |name: &[u8; 4], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let from = out.len();
        out.extend(name);
        out.extend(data);
        let sum = out[from..].iter().fold(!0u32, |c, b| CRC[((c ^ u32::from(*b)) & 255) as usize] ^ (c >> 8));
        out.extend((!sum).to_be_bytes());
    };
    let mut head = Vec::new();
    head.extend((wide as u32).to_be_bytes());
    head.extend(((px.len() / wide) as u32).to_be_bytes());
    head.extend([8, 3, 0, 0, 0]); // 8 bits, a palette, nothing special
    chunk(b"IHDR", &head);
    chunk(b"PLTE", &colours.iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8]).collect::<Vec<u8>>());
    chunk(b"IDAT", &zlib(px, wide));
    chunk(b"IEND", &[]);
    out
}

const CRC: [u32; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut c, mut k) = (i as u32, 0);
        while k < 8 {
            c = if c & 1 == 1 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

#[derive(Default)]
struct Bits {
    out: Vec<u8>,
    now: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, v: u32, n: u32) {
        self.now |= u64::from(v) << self.n;
        self.n += n;
        while self.n >= 8 {
            self.out.push(self.now as u8);
            self.now >>= 8;
            self.n -= 8;
        }
    }
}

/// One step of the packed picture (RFC 1951): a symbol with its extra bits, and for a copy how far back, the same way.
type Step = ((u16, u8, u16), Option<(u16, u8, u16)>);

/// `len` bytes again from `dist` bytes back (at least 3, at most 32768).
fn again(to: &mut Vec<Step>, mut len: usize, dist: usize) {
    while len > 0 {
        // never leave a rest shorter than 3
        let l = if len > 258 && len < 261 { 255 } else { len.min(258) };
        len -= l;
        let copy = match l {
            258 => (285, 0, 0),
            3..=10 => (254 + l as u16, 0, 0),
            _ => {
                let v = l as u16 - 3;
                let n = v.ilog2() as u16 - 2;
                (257 + 4 * n + (v >> n), n as u8, v & ((1 << n) - 1))
            }
        };
        let d = (dist - 1) as u16;
        let back = if d < 4 {
            (d, 0, 0)
        } else {
            let n = d.ilog2() as u16 - 1;
            (2 * n + (d >> n), n as u8, d & ((1 << n) - 1))
        };
        to.push((copy, Some(back)));
    }
}

/// How long each symbol's code is, at most `most` bits: Huffman's codes for how often they come.
fn lengths(often: &[u32], most: u8) -> Vec<u8> {
    let mut often: Vec<u32> = often.to_vec();
    // a code needs two symbols
    for i in 0..2 {
        if often.iter().filter(|n| **n > 0).count() < 2 {
            often[i] = often[i].max(1);
        }
    }
    loop {
        // the two rarest are put together until there is one left; `up` is who took each of them
        let mut heap: std::collections::BinaryHeap<_> = often.iter().enumerate().filter(|(_, n)| **n > 0).map(|(i, n)| std::cmp::Reverse((*n, i))).collect();
        let mut up = vec![0; often.len()];
        while let (Some(a), true) = (heap.pop(), !heap.is_empty()) {
            let b = heap.pop().unwrap_or(a);
            up[a.0.1] = up.len();
            up[b.0.1] = up.len();
            heap.push(std::cmp::Reverse((a.0.0 + b.0.0, up.len())));
            up.push(0);
        }
        let mut deep = vec![0u8; up.len()];
        for i in (0..up.len() - 1).rev() {
            if up[i] > 0 {
                deep[i] = deep[up[i]] + 1;
            }
        }
        deep.truncate(often.len());
        if deep.iter().all(|d| *d <= most) {
            return deep;
        }
        often.iter_mut().filter(|n| **n > 0).for_each(|n| *n = *n / 2 + 1);
    }
}

/// The codes for these lengths (RFC 1951, 3.2.2), turned around: they go in from their highest bit.
fn codes(long: &[u8]) -> Vec<(u32, u32)> {
    let mut many = [0u32; 16];
    long.iter().for_each(|n| many[usize::from(*n)] += 1);
    // the first code of each length
    let mut next = [0u32; 16];
    for n in 2..16 {
        next[n] = (next[n - 1] + many[n - 1]) << 1;
    }
    long.iter()
        .map(|n| {
            if *n == 0 {
                return (0, 0);
            }
            let code = next[usize::from(*n)];
            next[usize::from(*n)] += 1;
            (code.reverse_bits() >> (32 - u32::from(*n)), u32::from(*n))
        })
        .collect()
}

/// How many bytes are the same from the start of both, eight at a time.
fn alike(a: &[u8], b: &[u8]) -> usize {
    let n = a.len().min(b.len());
    let eight = |s: &[u8], i: usize| s[i..i + 8].try_into().map_or(0, u64::from_le_bytes);
    let mut i = 0;
    while i + 8 <= n {
        let other = eight(a, i) ^ eight(b, i);
        if other != 0 {
            return i + other.trailing_zeros() as usize / 8;
        }
        i += 8;
    }
    i + a[i..n].iter().zip(&b[i..n]).take_while(|(p, q)| p == q).count()
}

/// One byte a pixel, each line with the PNG's filter byte (0) in front, as a zlib stream.
fn zlib(px: &[u8], wide: usize) -> Vec<u8> {
    let line = wide + 1;
    let mut steps: Vec<Step> = Vec::with_capacity(px.len() / 16 + 64);
    let byte = |v: u8| ((u16::from(v), 0, 0), None);
    let (mut s1, mut s2) = (1u64, 0u64);
    // what a line adds to the check sum: a line that is the same again adds the same
    let (mut plain, mut weighed) = (0u64, 0u64);
    let mut above: Option<&[u8]> = None;
    // bytes that are the same as those one line above, not written down yet: such a run goes on over the lines
    let mut same = 0;
    let at = |i: usize| if i % line == 0 { 0 } else { px[i / line * wide + i % line - 1] };
    for (y, row) in px.chunks_exact(wide).enumerate() {
        if above == Some(row) {
            same += line;
        } else {
            if above.is_some() {
                same += 1;
            } else {
                steps.push(byte(0));
            }
            let mut x = 0;
            while x < wide {
                let up = above.map_or(0, |a| alike(&row[x..], &a[x..]));
                // nothing is longer than the whole rest of the line
                if up == wide - x && (same > 0 || up >= 3) {
                    same += up;
                    break;
                }
                let run = 1 + alike(&row[x + 1..], &row[x..]);
                if up > 0 && (same > 0 || up >= 3 && up >= run.min(258)) {
                    same += up;
                    x += up;
                    continue;
                }
                flush(&mut steps, &mut same, line, y * line + 1 + x, at);
                steps.push(byte(row[x]));
                match run - 1 {
                    more @ 0..=2 => (0..more).for_each(|_| steps.push(byte(row[x]))),
                    more => again(&mut steps, more, 1),
                }
                x += run;
            }
            (plain, weighed) = (0, 0);
            for p in row {
                plain += u64::from(*p);
                weighed += plain;
            }
        }
        // the check sum (Adler-32); its remainders are taken once a line
        (s1, s2) = ((s1 + plain) % 65521, (s2 + s1 * line as u64 + weighed) % 65521);
        above = Some(row);
    }
    flush(&mut steps, &mut same, line, px.len() / wide * line, at);
    steps.push(((256, 0, 0), None));
    let mut b = Bits { out: vec![0x78, 0x01], ..Bits::default() };
    pack(&mut b, &steps);
    b.put(0, 7); // to a whole byte
    b.out.extend(((s2 << 16 | s1) as u32).to_be_bytes());
    b.out
}

/// Writes down the last `same` bytes before `to`, which are the same as one line above: as a copy, or, when that is too
/// short for one, as they are. `at` is any byte of the stream.
fn flush(steps: &mut Vec<Step>, same: &mut usize, line: usize, to: usize, at: impl Fn(usize) -> u8) {
    match std::mem::take(same) {
        n @ 0..=2 => steps.extend((to - n..to).map(|i| ((u16::from(at(i)), 0, 0), None))),
        n => again(steps, n, line),
    }
}

/// The only block, with codes of its own (RFC 1951, 3.2.7).
fn pack(b: &mut Bits, steps: &[Step]) {
    let (mut often, mut far) = ([0u32; 286], [0u32; 30]);
    for (s, d) in steps {
        often[usize::from(s.0)] += 1;
        if let Some(d) = d {
            far[usize::from(d.0)] += 1;
        }
    }
    let (long, dist) = (lengths(&often, 15), lengths(&far, 15));
    // the lengths themselves: as they are, or a run of zeros
    let all: Vec<u8> = long.iter().chain(&dist).copied().collect();
    let mut table: Vec<(u8, u32, u32)> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let none = all[i..].iter().take_while(|l| **l == 0).count().min(138);
        match none {
            0..=2 => table.push((all[i], 0, 0)),
            3..=10 => table.push((17, none as u32 - 3, 3)),
            _ => table.push((18, none as u32 - 11, 7)),
        }
        i += if none > 2 { none } else { 1 };
    }
    let mut often = [0u32; 19];
    table.iter().for_each(|t| often[usize::from(t.0)] += 1);
    let short = lengths(&often, 7);
    b.put(0b101, 3);
    b.put(286 - 257, 5);
    b.put(30 - 1, 5);
    b.put(19 - 4, 4);
    for i in [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15] {
        b.put(short[i].into(), 3);
    }
    let code = codes(&short);
    for (sym, extra, n) in table {
        let (v, l) = code[usize::from(sym)];
        b.put(v, l);
        b.put(extra, n);
    }
    let (code, back) = (codes(&long), codes(&dist));
    for (s, d) in steps {
        for (of, (sym, n, extra)) in [(&code, *s)].into_iter().chain(d.map(|d| (&back, d))) {
            let (v, l) = of[usize::from(sym)];
            b.put(v, l);
            b.put(extra.into(), n.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn noise(n: usize, colours: u32) -> Vec<u8> {
        let mut s = 7u32;
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((s >> 16) % colours) as u8
            })
            .collect()
    }

    /// A real decompressor gets back exactly the picture, and agrees with the check sum.
    #[test]
    fn unpacks_to_the_same_picture() {
        for (wide, high, colours) in [(1, 1, 1), (3, 2, 256), (17, 5, 2), (340, 64, 1), (340, 64, 3), (640, 64, 200), (960, 64, 2), (960, 64, 256)] {
            // every pixel by chance; big dots; and big dots with a little chance, for short repeats of all lengths
            let (all, rare) = (noise(wide * high, colours), noise(wide * high, 97));
            let big = |i: usize| all[i / wide / 5 * 5 * wide + i % wide / 7 * 7];
            let ways: [Vec<u8>; 3] = [all.clone(), (0..all.len()).map(big).collect(), (0..all.len()).map(|i| if rare[i] == 0 { all[i] } else { big(i) }).collect()];
            for (way, px) in ways.iter().enumerate() {
                let want: Vec<u8> = px.chunks(wide).flat_map(|r| std::iter::once(0).chain(r.iter().copied())).collect();
                let packed = zlib(px, wide);
                let mut got = Vec::new();
                flate2::read::ZlibDecoder::new(packed.as_slice()).read_to_end(&mut got).unwrap_or_else(|e| panic!("{wide}x{high} {colours} way {way}: {e}"));
                assert!(got == want, "{wide}x{high} {colours} way {way}");
            }
        }
    }

    #[test]
    fn codes_are_short_enough_and_whole() {
        // as uneven as it gets: without a limit these codes would be 39 bits long
        let (mut often, mut a, mut b) = (Vec::new(), 1u32, 1u32);
        for _ in 0..40 {
            often.push(a);
            (a, b) = (b, a + b);
        }
        for (of, most) in [(often.as_slice(), 15), (&[0, 0, 5][..], 15), (&[0; 30], 15), (&often[..19], 7)] {
            let l = lengths(of, most);
            let sum: f64 = l.iter().filter(|l| **l > 0).map(|l| 0.5f64.powi(i32::from(*l))).sum();
            assert!(l.iter().all(|l| *l <= most) && sum == 1.0, "{of:?}: {l:?}");
            assert!(of.iter().zip(&l).all(|(n, l)| *n == 0 || *l > 0));
        }
    }

    #[test]
    fn letters_for_bytes() {
        for (bytes, words) in [("", ""), ("M", "TQ=="), ("Ma", "TWE="), ("Man", "TWFu"), ("Many", "TWFueQ==")] {
            assert_eq!(base64(bytes.as_bytes()), words.as_bytes());
        }
    }

    #[test]
    fn long_pictures_go_in_parts() {
        let mut out = Vec::new();
        show(&mut out, 4, &[0x0b0d13; 200], &noise(340 * 64, 200), 340, Place { x: 0, y: 2, cols: 150, rows: 14 });
        let out = String::from_utf8(out).unwrap();
        assert!(out.starts_with("\x1b[3;1H\x1b_Ga=T,q=2,C=1,i=7885005,p=1,z=-1073741825,f=100,c=150,r=14,m=1;"), "{}", &out[..120]);
        let parts: Vec<&str> = out.split("\x1b_G").skip(1).collect();
        assert!(parts.len() > 2);
        for (i, p) in parts.iter().enumerate() {
            let (keys, data) = p.strip_suffix("\x1b\\").unwrap().split_once(';').unwrap();
            assert!(data.len() <= 4096 && data.len() % 4 == 0);
            assert_eq!(keys.ends_with("m=0"), i + 1 == parts.len());
        }
    }

    #[test]
    fn reads_the_answers() {
        let ghostty = b"\x1b_Gi=31;OK\x1b\\\x1b[6;34;16t\x1b[?62;22;52c";
        assert!(answered(ghostty) && !answered(&ghostty[..30]));
        assert_eq!(answer(ghostty), (true, Some((16, 34))));
        assert_eq!(answer(b"\x1b[?1;2;4c"), (false, None));
        assert_eq!(answer(b"\x1b_Gi=31;ENOTSUPPORTED:no\x1b\\\x1b[6;0;0t\x1b[?1c"), (false, None));
    }
}
