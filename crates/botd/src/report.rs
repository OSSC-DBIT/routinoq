//! The neutral reply both frontends render: a title, a tone (colour on Discord), lines of rich
//! text and named fields. Text is kept as spans of raw strings; each renderer escapes them for
//! its own markup (Discord markdown, Telegram HTML), so untrusted strings (DHCP host names,
//! SSIDs, peer names, alertd's error texts) can never inject formatting, links or mentions.

pub const FOOTER: &str = "OSSC Router · Managed by Pavan Gowda S K, Mithun Gowda B.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// A command reply (OSSC orange).
    Command,
    /// A routine notification: online, daily summary, new device (OSSC gold).
    Info,
    /// Something went wrong: too hot, WAN down (red).
    Alert,
    /// Back to normal (green).
    Recovery,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Span {
    Plain(String),
    Bold(String),
    Code(String),
    /// A past moment: "<t:…:R>" on Discord (the reader's own time zone), "5 min ago (14:05)" on
    /// Telegram.
    Ago(u64),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Text(pub Vec<Span>);

impl Text {
    pub fn new() -> Text {
        Text(Vec::new())
    }
    pub fn plain(mut self, s: impl Into<String>) -> Text {
        self.0.push(Span::Plain(s.into()));
        self
    }
    pub fn bold(mut self, s: impl Into<String>) -> Text {
        self.0.push(Span::Bold(s.into()));
        self
    }
    pub fn code(mut self, s: impl Into<String>) -> Text {
        self.0.push(Span::Code(s.into()));
        self
    }
    pub fn ago(mut self, unix: u64) -> Text {
        self.0.push(Span::Ago(unix));
        self
    }
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|s| match s {
            Span::Plain(t) | Span::Bold(t) | Span::Code(t) => t.is_empty(),
            Span::Ago(_) => false,
        })
    }
    /// The text without markup (tests, logs).
    pub fn plain_text(&self, now: u64) -> String {
        self.0
            .iter()
            .map(|s| match s {
                Span::Plain(t) | Span::Bold(t) | Span::Code(t) => t.clone(),
                Span::Ago(t) => crate::timefmt::ago(*t, now),
            })
            .collect()
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Text {
        Text::new().plain(s)
    }
}

impl From<String> for Text {
    fn from(s: String) -> Text {
        Text::new().plain(s)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub value: Text,
    pub inline: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub title: String,
    pub tone: Tone,
    pub lines: Vec<Text>,
    pub fields: Vec<Field>,
    /// When the data was read (Unix s): the embed timestamp, and "now" for relative times.
    pub now: u64,
}

impl Report {
    pub fn new(title: impl Into<String>, tone: Tone, now: u64) -> Report {
        Report { title: title.into(), tone, lines: Vec::new(), fields: Vec::new(), now }
    }
    pub fn line(mut self, t: impl Into<Text>) -> Report {
        self.lines.push(t.into());
        self
    }
    pub fn field(mut self, name: impl Into<String>, value: impl Into<Text>, inline: bool) -> Report {
        self.fields.push(Field { name: name.into(), value: value.into(), inline });
        self
    }
    /// Everything as plain text (tests).
    #[cfg(test)]
    pub fn plain_text(&self) -> String {
        let mut out = vec![self.title.clone()];
        out.extend(self.lines.iter().map(|l| l.plain_text(self.now)));
        out.extend(self.fields.iter().map(|f| format!("{}: {}", f.name, f.value.plain_text(self.now))));
        out.join("\n")
    }
}

// ------------------------------------------------------------------ text helpers

/// Untrusted text for display: control characters and newlines become spaces, runs of spaces
/// collapse, at most `n` characters (plus "…"). Escaping happens later, in the renderer.
pub fn clean(s: &str, n: usize) -> String {
    let mut out = String::new();
    let mut space = false;
    for c in s.chars() {
        let c = if c.is_control() || c == '\u{2028}' || c == '\u{2029}' { ' ' } else { c };
        if c == ' ' {
            if !space && !out.is_empty() {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    let out = out.trim_end();
    if out.chars().count() <= n { out.to_string() } else { out.chars().take(n).collect::<String>() + "…" }
}

/// `1.2 GiB`, `340.0 MiB`, `12.0 KiB`, `512 B`
pub fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

/// Bits per second: `12.3 Mbit/s`, `456 kbit/s`, `80 bit/s`
pub fn rate(bits_per_s: f64) -> String {
    let b = if bits_per_s.is_finite() && bits_per_s > 0.0 { bits_per_s } else { 0.0 };
    if b >= 1e9 {
        format!("{:.2} Gbit/s", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} Mbit/s", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.0} kbit/s", b / 1e3)
    } else {
        format!("{b:.0} bit/s")
    }
}

/// `12,345,678`
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `43.2 °C`
pub fn celsius(c: f64) -> String {
    format!("{c:.1} °C")
}

/// The last `shown` bytes of a MAC address: `…:dd:ee:ff` (3), `hidden` (0), the whole address (6).
pub fn mac(m: &str, shown: u8) -> String {
    let parts: Vec<String> = m.split(':').map(|p| p.to_ascii_lowercase()).collect();
    let ok = parts.len() == 6 && parts.iter().all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
    if !ok {
        return "?".into();
    }
    match shown {
        0 => "hidden".into(),
        n if n >= 6 => parts.join(":"),
        n => format!("…:{}", parts[6 - n as usize..].join(":")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_controls_and_clips() {
        assert_eq!(clean("  iPhone\n\t(Ravi)\u{7}  ", 40), "iPhone (Ravi)");
        assert_eq!(clean("abcdefghij", 4), "abcd…");
        assert_eq!(clean("a\u{2028}b", 9), "a b");
    }

    #[test]
    fn numbers() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(3 << 20), "3.0 MiB");
        assert_eq!(bytes(5 << 30), "5.0 GiB");
        assert_eq!(rate(12_345_678.0), "12.3 Mbit/s");
        assert_eq!(rate(456_000.0), "456 kbit/s");
        assert_eq!(rate(-1.0), "0 bit/s");
        assert_eq!(rate(f64::NAN), "0 bit/s");
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1234), "1,234");
        assert_eq!(thousands(12_345_678), "12,345,678");
        assert_eq!(celsius(43.24), "43.2 °C");
    }

    #[test]
    fn mac_display() {
        let m = "AA:BB:CC:dd:ee:ff";
        assert_eq!(mac(m, 3), "…:dd:ee:ff");
        assert_eq!(mac(m, 1), "…:ff");
        assert_eq!(mac(m, 0), "hidden");
        assert_eq!(mac(m, 6), "aa:bb:cc:dd:ee:ff");
        assert_eq!(mac("<b>x</b>", 3), "?");
    }

    #[test]
    fn report_plain_text() {
        let r = Report::new("T", Tone::Command, 1000)
            .line(Text::new().bold("phone").plain(" seen ").ago(940))
            .field("WAN", "up", true);
        assert_eq!(r.plain_text(), "T\nphone seen 60 s ago\nWAN: up");
        assert!(Text::new().plain("").is_empty());
        assert!(!Text::new().ago(1).is_empty());
    }
}
