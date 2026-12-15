//! A [`Report`] as a Discord embed in the OSSC colours, with every string markdown-escaped and
//! Discord's embed limits applied (title 256, description 4096, 25 fields, name 256, value 1024,
//! footer 2048, 6000 in total). Every message body carries `allowed_mentions: {"parse": []}`,
//! so nothing in it can ping anyone.

use crate::report::{FOOTER, Report, Span, Text, Tone};
use serde_json::{Value, json};

pub const ORANGE: u32 = 0xF8_80_00;
pub const GOLD: u32 = 0xF8_C8_48;
pub const RED: u32 = 0xE5_39_35;
pub const GREEN: u32 = 0x43_A0_47;

const TITLE_MAX: usize = 256;
const DESC_MAX: usize = 4096;
const FIELDS_MAX: usize = 25;
const NAME_MAX: usize = 256;
const VALUE_MAX: usize = 1024;
const TOTAL_MAX: usize = 6000;

pub fn colour(t: Tone) -> u32 {
    match t {
        Tone::Command => ORANGE,
        Tone::Info => GOLD,
        Tone::Alert => RED,
        Tone::Recovery => GREEN,
    }
}

/// Backslash-escape everything Discord markdown could act on (formatting, quotes, headings,
/// lists, masked links, mentions, timestamps, emoji).
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '>' | '<' | '#' | '-' | '[' | ']' | '(' | ')' | '@' | ':' | '!') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub fn text(t: &Text) -> String {
    t.0.iter()
        .map(|s| match s {
            Span::Plain(p) => escape(p),
            Span::Bold(b) => format!("**{}**", escape(b)),
            // no escapes inside code; a backtick would end it
            Span::Code(c) => format!("`{}`", c.replace('`', "'")),
            Span::Ago(t) => format!("<t:{t}:R>"),
        })
        .collect()
}

fn clip(s: String, n: usize) -> String {
    if s.chars().count() <= n {
        return s;
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    // do not leave a dangling escape backslash
    if out.ends_with('\\') && !out.ends_with("\\\\") {
        out.pop();
    }
    out.push('…');
    out
}

/// Lines joined until `max`, then "… and N more".
fn join_lines(lines: &[String], max: usize) -> String {
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        let more = lines.len() - i;
        let tail = format!("\n… and {more} more");
        let need = out.chars().count() + l.chars().count() + 1;
        if need + tail.chars().count() > max && more > 1 || need > max {
            out.push_str(&format!("{}… and {more} more", if out.is_empty() { "" } else { "\n" }));
            return out;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(l);
    }
    out
}

pub fn embed(r: &Report) -> Value {
    let title = clip(escape(&r.title), TITLE_MAX);
    let lines: Vec<String> = r.lines.iter().map(text).collect();
    let mut fields: Vec<(String, String, bool)> = r
        .fields
        .iter()
        .take(FIELDS_MAX)
        .map(|f| {
            let v = clip(text(&f.value), VALUE_MAX);
            (clip(escape(&f.name), NAME_MAX), if v.is_empty() { "-".into() } else { v }, f.inline)
        })
        .collect();
    let fixed: usize = title.chars().count() + FOOTER.chars().count();
    let mut field_len: usize = fields.iter().map(|(n, v, _)| n.chars().count() + v.chars().count()).sum();
    while fixed + field_len > TOTAL_MAX - 64 {
        let Some((n, v, _)) = fields.pop() else { break };
        field_len -= n.chars().count() + v.chars().count();
    }
    let desc = join_lines(&lines, DESC_MAX.min(TOTAL_MAX - fixed - field_len));
    let mut e = json!({
        "title": title,
        "color": colour(r.tone),
        "footer": {"text": FOOTER},
        "timestamp": crate::timefmt::iso8601(r.now),
    });
    if !desc.is_empty() {
        e["description"] = json!(desc);
    }
    if !fields.is_empty() {
        e["fields"] = Value::Array(fields.into_iter().map(|(n, v, i)| json!({"name": n, "value": v, "inline": i})).collect());
    }
    e
}

/// A channel message / interaction reply body.
pub fn message(r: &Report) -> Value {
    json!({"embeds": [embed(r)], "allowed_mentions": {"parse": []}})
}

/// The total of what Discord counts against the 6000 limit.
#[cfg(test)]
pub fn embed_size(e: &Value) -> usize {
    let n = |v: &Value| v.as_str().map_or(0, |s| s.chars().count());
    n(&e["title"])
        + n(&e["description"])
        + n(&e["footer"]["text"])
        + e["fields"].as_array().map_or(0, |f| f.iter().map(|x| n(&x["name"]) + n(&x["value"])).sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::{fixture, fixture_copy, fixture_sources, FIXTURE_NOW};
    use crate::views;

    #[test]
    fn escaping_neutralises_markup() {
        assert_eq!(escape("@everyone <@1> *b* [l](//e.x)"), "\\@everyone \\<\\@1\\> \\*b\\* \\[l\\]\\(//e.x\\)");
        let t = Text::new().bold("a*b").plain(" x_y ").code("c`d").ago(5);
        assert_eq!(text(&t), "**a\\*b** x\\_y `c'd`<t:5:R>");
    }

    #[test]
    fn status_embed() {
        let r = views::status(&fixture(), &views::Probe::Reachable { ms: 23 }, None);
        let m = message(&r);
        assert_eq!(m["allowed_mentions"], json!({"parse": []}));
        let e = &m["embeds"][0];
        assert_eq!(e["color"], ORANGE);
        assert_eq!(e["footer"]["text"], "OSSC Router · Managed by Pavan Gowda S K, Mithun Gowda B.");
        assert_eq!(e["timestamp"], "2026-12-14T05:05:03Z");
        assert_eq!(e["title"], "OSSC · status");
        let wan = e["fields"].as_array().unwrap().iter().find(|f| f["name"] == "WAN").unwrap();
        assert_eq!(wan["value"], "up · usb0 · 10.55.0.2/24 via 10.55.0.1");
        assert_eq!(wan["inline"], true);
        assert!(e.get("description").is_none(), "no stale notes");
    }

    #[test]
    fn hostile_hostname_is_inert() {
        let r = views::clients(&fixture(), 3);
        let d = embed(&r)["description"].as_str().unwrap().to_string();
        let first = d.lines().next().unwrap();
        assert!(first.starts_with("**\\@everyone \\<i\\>\\*b\\*\\</i\\> \\`t\\` \\[l\\]\\(//e.x\\)&amp;**"), "{first}");
        assert!(first.ends_with("`…:00:00:03`"), "{first}");
    }

    #[test]
    fn colours_by_tone() {
        let s = fixture();
        assert_eq!(embed(&views::notice(&crate::notify::Notice::WanDown { iface: None, since: FIXTURE_NOW }, &s, 3))["color"], RED);
        assert_eq!(embed(&views::notice(&crate::notify::Notice::Normal { temp_c: None, zone: None, hot_for_s: None }, &s, 3))["color"], GREEN);
        assert_eq!(embed(&views::online(&s))["color"], GOLD);
    }

    #[test]
    fn sixty_clients_fit_the_limits() {
        let root = fixture_copy("discord-60");
        let mut clients = Vec::new();
        let mut leases = Vec::new();
        for i in 0..60 {
            clients.push(format!(r#"{{"mac":"aa:bb:cc:dd:00:{i:02x}","signal_dbm":-{},"connected_s":{},"rx_bytes":{},"tx_bytes":{}}}"#, 40 + i, i * 100, i * 1000, i * 5000));
            leases.push(format!(r#"{{"lan":"lan","ip":"10.42.0.{}","mac":"aa:bb:cc:dd:00:{i:02x}","hostname":"device-with-a-rather-long-name-{i:02}","expires_in":100}}"#, 10 + i));
        }
        std::fs::write(
            root.join("run/apd/status.json"),
            format!(r#"{{"version":1,"updated":1797224700,"aps":[{{"role":"lan","interface":"wlan0","ssid":"ardn5","clients":[{}]}}]}}"#, clients.join(",")),
        )
        .unwrap();
        std::fs::write(root.join("run/routerd/status.json"), format!(r#"{{"version":1,"updated":1797224700,"leases":[{}]}}"#, leases.join(","))).unwrap();
        let s = fixture_sources(&root).snapshot(FIXTURE_NOW);
        let r = views::clients(&s, 3);
        assert_eq!(r.lines.len(), 60);
        let e = embed(&r);
        let d = e["description"].as_str().unwrap();
        assert!(d.chars().count() <= DESC_MAX, "{}", d.chars().count());
        assert!(embed_size(&e) <= TOTAL_MAX);
        let last = d.lines().last().unwrap();
        assert!(last.starts_with("… and ") && last.ends_with(" more"), "{last}");
        let shown = d.lines().count() - 1;
        assert_eq!(last, format!("… and {} more", 60 - shown));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn field_limits() {
        let mut r = Report::new("x".repeat(300), Tone::Command, 0);
        for i in 0..30 {
            r = r.field(format!("f{i}"), "v".repeat(2000), true);
        }
        r = r.field("empty", "", false);
        let e = embed(&r);
        assert_eq!(e["title"].as_str().unwrap().chars().count(), TITLE_MAX);
        let f = e["fields"].as_array().unwrap();
        assert!(f.len() <= FIELDS_MAX);
        assert!(f.iter().all(|x| x["value"].as_str().unwrap().chars().count() <= VALUE_MAX));
        assert!(embed_size(&e) <= TOTAL_MAX, "{}", embed_size(&e));
        let e = embed(&Report::new("t", Tone::Command, 0).field("empty", "", true));
        assert_eq!(e["fields"][0]["value"], "-", "Discord rejects empty field values");
        assert_eq!(join_lines(&["a".into(), "b".into()], 100), "a\nb");
    }
}
