//! A [`Report`] as Telegram HTML (parse_mode HTML): every string is escaped (`&`, `<`, `>`, `"`),
//! only `<b>`, `<i>` and `<code>` are produced, and the text is split into messages of at most
//! 4000 characters at line boundaries (Telegram's limit is 4096 after parsing).

use crate::report::{FOOTER, Report, Span, Text, Tone};
use crate::timefmt;

pub const LIMIT: usize = 4000;

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// "5 min ago (14:05)": the clock time is added for the last 24 h, at the configured offset.
pub fn ago(t: u64, now: u64, offset_s: i32) -> String {
    let a = timefmt::ago(t, now);
    if now.saturating_sub(t) < 86_400 && t <= now {
        format!("{a} ({})", timefmt::local_hhmm(t, offset_s))
    } else {
        a
    }
}

pub fn text(t: &Text, now: u64, offset_s: i32) -> String {
    t.0.iter()
        .map(|s| match s {
            Span::Plain(p) => escape(p),
            Span::Bold(b) => format!("<b>{}</b>", escape(b)),
            Span::Code(c) => format!("<code>{}</code>", escape(c)),
            Span::Ago(x) => escape(&ago(*x, now, offset_s)),
        })
        .collect()
}

fn marker(t: Tone) -> &'static str {
    match t {
        Tone::Alert => "[!] ",
        Tone::Recovery => "[ok] ",
        Tone::Command | Tone::Info => "",
    }
}

/// The report's pieces in order: (HTML, plain text). Pieces are never split inside.
fn blocks(r: &Report, offset_s: i32) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let title = format!("{}{}", marker(r.tone), r.title);
    v.push((format!("<b>{}</b>", escape(&title)), title));
    for l in &r.lines {
        v.push((text(l, r.now, offset_s), l.plain_text(r.now)));
    }
    for f in &r.fields {
        let sep = if f.value.plain_text(r.now).contains('\n') { ":\n" } else { ": " };
        v.push((
            format!("<b>{}</b>{sep}{}", escape(&f.name), text(&f.value, r.now, offset_s)),
            format!("{}{sep}{}", f.name, f.value.plain_text(r.now)),
        ));
    }
    v.push((format!("<i>{}</i>", escape(FOOTER)), FOOTER.to_string()));
    v
}

/// The messages to send, each at most [`LIMIT`] characters.
pub fn chunks(r: &Report, offset_s: i32) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let len = |s: &str| s.chars().count();
    let push = |piece: String, cur: &mut String, out: &mut Vec<String>| {
        if !cur.is_empty() && len(cur) + 1 + len(&piece) > LIMIT {
            out.push(std::mem::take(cur));
        }
        if !cur.is_empty() {
            cur.push('\n');
        }
        cur.push_str(&piece);
    };
    for (html, plain) in blocks(r, offset_s) {
        if len(&html) <= LIMIT {
            push(html, &mut cur, &mut out);
        } else {
            // a single huge piece: as plain text, cut on character boundaries, then escaped
            let chars: Vec<char> = plain.chars().collect();
            for part in chars.chunks(LIMIT / 6) {
                push(escape(&part.iter().collect::<String>()), &mut cur, &mut out);
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::{FIXTURE_NOW, fixture, fixture_copy, fixture_sources};
    use crate::views;

    #[test]
    fn escapes_and_tags() {
        assert_eq!(escape(r#"<b>&"x"</b>"#), "&lt;b&gt;&amp;&quot;x&quot;&lt;/b&gt;");
        let t = Text::new().bold("a<b").plain(" & ").code("<i>").ago(FIXTURE_NOW - 300);
        assert_eq!(text(&t, FIXTURE_NOW, 19_800), "<b>a&lt;b</b> &amp; <code>&lt;i&gt;</code>5 min ago (10:30)");
        assert_eq!(ago(FIXTURE_NOW - 3 * 86_400, FIXTURE_NOW, 0), "3 d 0 h ago", "no clock for old times");
    }

    #[test]
    fn status_html() {
        let r = views::status(&fixture(), &views::Probe::Reachable { ms: 23 }, Some(7.0));
        let c = chunks(&r, 19_800);
        assert_eq!(c.len(), 1);
        let m = &c[0];
        assert!(m.starts_with("<b>OSSC · status</b>\n<b>Uptime</b>: 3 d 4 h\n"), "{m}");
        assert!(m.contains("<b>Load</b>:\n0.42 · 0.37 · 0.30 (4 cores)\nCPU 7%"), "{m}");
        assert!(m.contains("<b>WAN</b>: up · usb0 · 10.55.0.2/24 via 10.55.0.1"), "{m}");
        assert!(m.ends_with("<i>OSSC Router · Managed by Pavan Gowda S K, Mithun Gowda B.</i>"), "{m}");
        let alert = views::notice(&crate::notify::Notice::WanDown { iface: Some("usb0".into()), since: FIXTURE_NOW - 30 }, &fixture(), 3);
        assert!(chunks(&alert, 19_800)[0].starts_with("<b>[!] WAN down</b>\nusb0 lost its uplink 30 s ago (10:34)."));
    }

    #[test]
    fn hostile_hostname_is_escaped() {
        let r = views::clients(&fixture(), 3);
        let m = chunks(&r, 0).join("\n");
        assert!(m.contains("<b>@everyone &lt;i&gt;*b*&lt;/i&gt; `t` [l](//e.x)&amp;amp;</b>"), "{m}");
        // only our own tags survive
        let tags: Vec<&str> = m.match_indices('<').map(|(i, _)| &m[i..m[i..].find('>').map_or(m.len(), |j| i + j + 1)]).collect();
        assert!(tags.iter().all(|t| ["<b>", "</b>", "<i>", "</i>", "<code>", "</code>"].contains(t)), "{tags:?}");
    }

    #[test]
    fn long_reports_are_split_at_lines() {
        let root = fixture_copy("tg-split");
        let clients: Vec<String> = (0..120)
            .map(|i| format!(r#"{{"mac":"aa:bb:cc:dd:{:02x}:{:02x}","signal_dbm":-50,"connected_s":60}}"#, i / 256, i % 256))
            .collect();
        let leases: Vec<String> = (0..120)
            .map(|i| format!(r#"{{"lan":"lan","ip":"10.42.0.{i}","mac":"aa:bb:cc:dd:{:02x}:{:02x}","hostname":"a-long-device-name-&-more-{i:03}"}}"#, i / 256, i % 256))
            .collect();
        std::fs::write(root.join("run/apd/status.json"), format!(r#"{{"updated":1797224700,"aps":[{{"role":"lan","clients":[{}]}}]}}"#, clients.join(","))).unwrap();
        std::fs::write(root.join("run/routerd/status.json"), format!(r#"{{"updated":1797224700,"leases":[{}]}}"#, leases.join(","))).unwrap();
        let r = views::clients(&fixture_sources(&root).snapshot(FIXTURE_NOW), 3);
        let c = chunks(&r, 0);
        assert!(c.len() >= 3, "{}", c.len());
        assert!(c.iter().all(|m| m.chars().count() <= LIMIT));
        let all = c.join("\n");
        for i in [0, 59, 119] {
            assert_eq!(all.matches(&format!("a-long-device-name-&amp;-more-{i:03}<")).count(), 1, "device {i} exactly once");
        }
        // every chunk is balanced HTML (no tag split across messages)
        for m in &c {
            assert_eq!(m.matches("<b>").count(), m.matches("</b>").count());
            assert_eq!(m.matches("<code>").count(), m.matches("</code>").count());
        }
        std::fs::remove_dir_all(&root).unwrap();
        // one enormous piece is cut as escaped plain text
        let r = Report::new("t", Tone::Command, 0).line("<".repeat(9000));
        let c = chunks(&r, 0);
        assert!(c.iter().all(|m| m.chars().count() <= LIMIT));
        assert_eq!(c.join("").matches("&lt;").count(), 9000);
    }
}
