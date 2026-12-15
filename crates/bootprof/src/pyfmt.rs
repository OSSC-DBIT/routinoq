//! The two bits of Python formatting that boot-drivers.py's output depends on:
//! `repr(str)` and `str(float)`.

/// Python's `repr()` of a string: single quotes unless the text has a `'` and no `"`; escapes
/// backslash, the quote, `\t \n \r`, other control characters as `\xNN`, and non-printable
/// non-ASCII characters as `\xNN`, `\uNNNN` or `\UNNNNNNNN`.
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) < 0x7f => out.push(c),
            c if printable(c) => out.push(c),
            c if (c as u32) <= 0xff => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if (c as u32) <= 0xffff => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push_str(&format!("\\U{:08x}", c as u32)),
        }
    }
    out.push(quote);
    out
}

/// Python's `str.isprintable()` for one non-ASCII character: false for the control (Cc), format
/// (Cf), separator (Zs/Zl/Zp, other than the ASCII space), private-use (Co) and noncharacter
/// code points. Unassigned code points (Cn) are not tabulated and count as printable; journal
/// text from this board is ASCII, so this never matters in practice.
fn printable(c: char) -> bool {
    let u = c as u32;
    !matches!(u,
        0x80..=0xA0 | 0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x1680
        | 0x180E | 0x2000..=0x200F | 0x2028..=0x202F | 0x205F..=0x2064 | 0x2066..=0x206F | 0x3000
        | 0xE000..=0xF8FF | 0xFEFF | 0xFFF9..=0xFFFB | 0xFFFE..=0xFFFF | 0x110BD | 0x110CD
        | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F
        | 0xF0000..=0x10FFFF)
        && (u & 0xFFFE) != 0xFFFE
}

/// Python's `str(float)`: the shortest text that round-trips, with `.0` on whole numbers and
/// exponent form (`1e-05`, `1e+16`) outside 1e-4 <= |x| < 1e16.
pub fn float(x: f64) -> String {
    if x.is_nan() {
        return "nan".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let a = x.abs();
    if x != 0.0 && !(1e-4..1e16).contains(&a) {
        // Rust gives e.g. "1e-5" / "1.5e16"; Python writes a sign and at least two exponent digits.
        let s = format!("{x:e}");
        let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
        let (sign, digits) = exp.strip_prefix('-').map_or(("+", exp), |d| ("-", d));
        return format!("{mant}e{sign}{digits:0>2}");
    }
    let s = format!("{x}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_matches_python() {
        assert_eq!(repr("Freeing initrd memory: 23908K"), "'Freeing initrd memory: 23908K'");
        assert_eq!(repr("it's"), "\"it's\"");
        assert_eq!(repr("it's \"x\""), "'it\\'s \"x\"'");
        assert_eq!(repr("a\\b\tc\nd\u{1}"), "'a\\\\b\\tc\\nd\\x01'");
        assert_eq!(repr("\u{7f}\u{a0}\u{e9}\u{200b}\u{fffd}"), "'\\x7f\\xa0\u{e9}\\u200b\u{fffd}'");
        assert_eq!(repr("\u{f0000}"), "'\\U000f0000'");
    }

    #[test]
    fn float_matches_python() {
        assert_eq!(float(3.978), "3.978");
        assert_eq!(float(4.0), "4.0");
        assert_eq!(float(0.0), "0.0");
        assert_eq!(float(-2.5), "-2.5");
        assert_eq!(float(1e-5), "1e-05");
        assert_eq!(float(1.5e16), "1.5e+16");
        assert_eq!(float(123456.789), "123456.789");
    }
}
