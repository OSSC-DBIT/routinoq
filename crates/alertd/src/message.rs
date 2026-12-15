//! Message text (Telegram HTML parse mode) and the system facts it carries: hostname, load,
//! uptime, Wi-Fi clients (apd), DHCP leases (routerd) and the active WAN (wand). Every fact is
//! optional: a missing or stale status file just leaves its line out.

use crate::thermal::Reading;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Where the facts come from; the tests point these at a fixture tree.
#[derive(Clone, Debug)]
pub struct Sources {
    pub proc: PathBuf,
    pub etc_hostname: PathBuf,
    pub apd_status: PathBuf,
    pub routerd_status: PathBuf,
    pub wand_state: PathBuf,
}

impl Default for Sources {
    fn default() -> Self {
        Sources {
            proc: "/proc".into(),
            etc_hostname: "/etc/hostname".into(),
            apd_status: "/run/apd/status.json".into(),
            routerd_status: "/run/routerd/status.json".into(),
            wand_state: "/run/wand/state.json".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SysInfo {
    pub hostname: String,
    pub load1: Option<f64>,
    pub uptime: Option<Duration>,
    /// (total, per AP role in apd's order)
    pub wifi: Option<(usize, Vec<(String, usize)>)>,
    pub leases: Option<usize>,
    pub wan: Option<String>,
}

/// The daemons rewrite their status files every 5 s; older than this means the writer is gone.
const STALE: Duration = Duration::from_secs(60);

fn fresh_json(path: &Path) -> Option<serde_json::Value> {
    let meta = std::fs::metadata(path).ok()?;
    let age = meta.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok());
    if age.is_some_and(|a| a > STALE) {
        return None;
    }
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn first_f64(path: &Path) -> Option<f64> {
    std::fs::read_to_string(path).ok()?.split_whitespace().next()?.parse().ok().filter(|v: &f64| v.is_finite())
}

fn clip(s: &str, n: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(n).collect()
}

pub fn hostname(src: &Sources) -> String {
    [src.proc.join("sys/kernel/hostname"), src.etc_hostname.clone()]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .map(|s| clip(s.trim(), 64))
        .find(|s| !s.is_empty())
        .unwrap_or_else(|| "router".into())
}

pub fn gather(src: &Sources) -> SysInfo {
    let wifi = fresh_json(&src.apd_status).and_then(|v| {
        let aps = v.get("aps")?.as_array()?;
        let per: Vec<(String, usize)> = aps
            .iter()
            .map(|ap| {
                let role = ap.get("role").and_then(|r| r.as_str()).unwrap_or("wifi");
                let n = ap.get("clients").and_then(|c| c.as_array()).map_or(0, Vec::len);
                (clip(role, 16), n)
            })
            .collect();
        Some((per.iter().map(|p| p.1).sum(), per))
    });
    let leases = fresh_json(&src.routerd_status).and_then(|v| v.get("leases")?.as_array().map(Vec::len));
    let wan = fresh_json(&src.wand_state)
        .and_then(|v| v.get("active")?.as_str().map(|s| clip(s, 32)))
        .filter(|s| !s.is_empty());
    SysInfo {
        hostname: hostname(src),
        load1: first_f64(&src.proc.join("loadavg")),
        uptime: first_f64(&src.proc.join("uptime")).map(|s| Duration::from_secs(s.max(0.0) as u64)),
        wifi,
        leases,
        wan,
    }
}

/// Escape for Telegram's HTML parse mode (it knows only &lt; &gt; &amp; &quot;).
pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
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

/// "45 s", "12 min", "3 h 5 min", "2 d 3 h".
pub fn human(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h {} min", s / 3600, s % 3600 / 60),
        _ => format!("{} d {} h", s / 86_400, s % 86_400 / 3600),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Hot { first: bool, hot_for: Duration },
    Normal { hot_for: Duration },
    Test,
}

pub struct Context<'a> {
    /// e.g. "OSSC Router"
    pub tag: &'a str,
    pub reading: Option<&'a Reading>,
    pub threshold_c: f64,
    pub clear_c: f64,
    pub info: &'a SysInfo,
}

/// The default tag: "<hostname> Router" ("OSSC Router" on the board).
pub fn default_tag(hostname: &str) -> String {
    format!("{hostname} Router")
}

/// One alert as plain text; each channel renders (and escapes) it its own way.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub kind: Kind,
    pub tag: String,
    /// e.g. "too hot, 47.3 °C"
    pub headline: String,
    pub lines: Vec<String>,
}

pub fn compose(kind: Kind, cx: &Context) -> Alert {
    let temp = cx.reading.map_or_else(|| "temperature unknown".to_string(), |r| format!("{:.1} °C", r.temp_c));
    let headline = match kind {
        Kind::Hot { first: true, .. } => format!("too hot, {temp}"),
        Kind::Hot { first: false, .. } => format!("still too hot, {temp}"),
        Kind::Normal { .. } => format!("back to normal, {temp}"),
        Kind::Test => "test message from alertd".to_string(),
    };
    let mut lines = Vec::new();
    if let Some(r) = cx.reading {
        lines.push(match kind {
            Kind::Test => format!("Temperature: {:.1} °C ({}), alert at {:.1} °C", r.temp_c, r.zone, cx.threshold_c),
            Kind::Normal { .. } => format!("Sensor: {} (below {:.1} °C; alert at {:.1} °C)", r.zone, cx.clear_c, cx.threshold_c),
            Kind::Hot { .. } => format!("Sensor: {} (threshold {:.1} °C)", r.zone, cx.threshold_c),
        });
    }
    match kind {
        Kind::Hot { hot_for, .. } => lines.push(format!("Hot for: {}", human(hot_for))),
        Kind::Normal { hot_for } => lines.push(format!("Was hot for: {}", human(hot_for))),
        Kind::Test => {}
    }
    let i = cx.info;
    if let Some(l) = i.load1 {
        lines.push(format!("Load (1 min): {l:.2}"));
    }
    if let Some(u) = i.uptime {
        lines.push(format!("Uptime: {}", human(u)));
    }
    match &i.wifi {
        Some((total, per)) if per.len() > 1 => {
            let parts: Vec<String> = per.iter().map(|(r, n)| format!("{r} {n}")).collect();
            lines.push(format!("Wi-Fi clients: {total} ({})", parts.join(", ")));
        }
        Some((total, _)) => lines.push(format!("Wi-Fi clients: {total}")),
        None => {
            if let Some(n) = i.leases {
                lines.push(format!("DHCP leases: {n}"));
            }
        }
    }
    if let Some(w) = &i.wan {
        lines.push(format!("WAN: {w}"));
    }
    lines.push(format!("Host: {}", i.hostname));
    Alert { kind, tag: cx.tag.to_string(), headline, lines }
}

/// Telegram, HTML parse mode: the tag in bold, everything else escaped.
pub fn telegram_html(a: &Alert) -> String {
    let mut out = format!("<b>{}</b>: {}", escape_html(&a.tag), escape_html(&a.headline));
    for l in &a.lines {
        out.push('\n');
        out.push_str(&escape_html(l));
    }
    out
}

/// Escape Discord markdown (a backslash before punctuation makes it literal).
pub fn escape_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '>' | '<' | '[' | ']' | '#' | '@') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Embed colours: orange (hot), red (still hot), green (back to normal), blue (test).
pub fn discord_colour(k: Kind) -> u32 {
    match k {
        Kind::Hot { first: true, .. } => 0xE67E22,
        Kind::Hot { first: false, .. } => 0xE74C3C,
        Kind::Normal { .. } => 0x2ECC71,
        Kind::Test => 0x3498DB,
    }
}

/// Discord's limits: content 2000 characters (we keep the embed under that too).
const DISCORD_MAX: usize = 2000;

fn cut(s: String, n: usize) -> String {
    if s.chars().count() <= n { s } else { s.chars().take(n - 1).collect::<String>() + "…" }
}

/// The webhook body: the headline as content (it shows in notifications), the details in a
/// coloured embed, and no mentions ever (allowed_mentions.parse = []).
pub fn discord_body(a: &Alert, username: &str) -> serde_json::Value {
    let content = cut(format!("**{}**: {}", escape_markdown(&a.tag), escape_markdown(&a.headline)), DISCORD_MAX);
    let description = cut(a.lines.iter().map(|l| escape_markdown(l)).collect::<Vec<_>>().join("\n"), DISCORD_MAX);
    let mut body = serde_json::json!({
        "content": content,
        "embeds": [{ "description": description, "color": discord_colour(a.kind) }],
        "allowed_mentions": { "parse": [] },
    });
    // Discord refuses usernames containing "discord"; 1-80 characters
    let name = cut(username.trim().to_string(), 80);
    if !name.is_empty() && !name.to_ascii_lowercase().contains("discord") {
        body["username"] = name.into();
    }
    body
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secret::tests::tmpdir;

    pub fn sources(name: &str) -> (PathBuf, Sources) {
        let d = tmpdir(name);
        std::fs::create_dir_all(d.join("proc/sys/kernel")).unwrap();
        std::fs::write(d.join("proc/sys/kernel/hostname"), "OSSC\n").unwrap();
        std::fs::write(d.join("proc/loadavg"), "1.23 0.80 0.55 2/180 4242\n").unwrap();
        std::fs::write(d.join("proc/uptime"), "183722.45 650000.00\n").unwrap();
        std::fs::write(
            d.join("apd.json"),
            r#"{"version":1,"updated":1,"country":"IN","aps":[
                {"role":"lan","interface":"wlan0","clients":[{"mac":"a"},{"mac":"b"}]},
                {"role":"guest","interface":"wlan0g","clients":[{"mac":"c"}]}]}"#,
        )
        .unwrap();
        std::fs::write(d.join("routerd.json"), r#"{"version":1,"leases":[{},{},{},{}]}"#).unwrap();
        let src = Sources {
            proc: d.join("proc"),
            etc_hostname: d.join("hostname"),
            apd_status: d.join("apd.json"),
            routerd_status: d.join("routerd.json"),
            wand_state: d.join("wand.json"), // absent, as on the board today
        };
        (d, src)
    }

    #[test]
    fn gathers_facts_and_tolerates_absence() {
        let (d, src) = sources("facts");
        let i = gather(&src);
        assert_eq!(i.hostname, "OSSC");
        assert_eq!(i.load1, Some(1.23));
        assert_eq!(i.uptime, Some(Duration::from_secs(183_722)));
        assert_eq!(i.wifi, Some((3, vec![("lan".into(), 2), ("guest".into(), 1)])));
        assert_eq!(i.leases, Some(4));
        assert_eq!(i.wan, None);
        std::fs::write(&src.wand_state, r#"{"pid":1,"active":"usb0","wans":[]}"#).unwrap();
        std::fs::write(&src.apd_status, "{not json").unwrap();
        let i = gather(&src);
        assert_eq!(i.wan.as_deref(), Some("usb0"));
        assert_eq!(i.wifi, None);
        // nothing at all
        let empty = Sources {
            proc: d.join("none"),
            etc_hostname: d.join("none"),
            apd_status: d.join("none"),
            routerd_status: d.join("none"),
            wand_state: d.join("none"),
        };
        assert_eq!(gather(&empty), SysInfo { hostname: "router".into(), ..SysInfo::default() });
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn info() -> SysInfo {
        SysInfo {
            hostname: "OSSC".into(),
            load1: Some(1.234),
            uptime: Some(Duration::from_secs(2 * 86_400 + 3 * 3600 + 120)),
            wifi: Some((3, vec![("lan".into(), 2), ("guest".into(), 1)])),
            leases: Some(4),
            wan: None,
        }
    }

    fn html(k: Kind, cx: &Context) -> String {
        telegram_html(&compose(k, cx))
    }

    fn reading() -> Reading {
        Reading { zone: "cpuss1-thermal".into(), temp_c: 47.26, matched: true }
    }

    #[test]
    fn hot_message() {
        let (i, r) = (info(), reading());
        let cx = Context { tag: "OSSC Router", reading: Some(&r), threshold_c: 45.0, clear_c: 42.0, info: &i };
        let m = html(Kind::Hot { first: true, hot_for: Duration::from_secs(125) }, &cx);
        assert_eq!(
            m,
            "<b>OSSC Router</b>: too hot, 47.3 °C\n\
             Sensor: cpuss1-thermal (threshold 45.0 °C)\n\
             Hot for: 2 min\n\
             Load (1 min): 1.23\n\
             Uptime: 2 d 3 h\n\
             Wi-Fi clients: 3 (lan 2, guest 1)\n\
             Host: OSSC"
        );
        let m = html(Kind::Hot { first: false, hot_for: Duration::from_secs(3700) }, &cx);
        assert!(m.starts_with("<b>OSSC Router</b>: still too hot, 47.3 °C\n"), "{m}");
        assert!(m.contains("Hot for: 1 h 1 min"));
    }

    #[test]
    fn normal_and_test_messages() {
        let mut i = info();
        i.wifi = None;
        i.wan = Some("usb0".into());
        let r = Reading { temp_c: 40.95, ..reading() };
        let cx = Context { tag: "OSSC Router", reading: Some(&r), threshold_c: 45.0, clear_c: 42.0, info: &i };
        let m = html(Kind::Normal { hot_for: Duration::from_secs(840) }, &cx);
        assert!(m.starts_with("<b>OSSC Router</b>: back to normal, 41.0 °C\n"), "{m}");
        assert!(m.contains("Sensor: cpuss1-thermal (below 42.0 °C; alert at 45.0 °C)"));
        assert!(m.contains("Was hot for: 14 min"));
        assert!(m.contains("DHCP leases: 4"), "leases when apd's file is missing: {m}");
        assert!(m.contains("WAN: usb0"));
        let m = html(Kind::Test, &cx);
        assert!(m.starts_with("<b>OSSC Router</b>: test message from alertd\nTemperature: 41.0 °C (cpuss1-thermal), alert at 45.0 °C\n"), "{m}");
        let cx = Context { reading: None, ..cx };
        let m = html(Kind::Hot { first: true, hot_for: Duration::ZERO }, &cx);
        assert!(m.contains("too hot, temperature unknown") && !m.contains("Sensor"), "{m}");
    }

    #[test]
    fn escapes_everything_dynamic() {
        assert_eq!(escape_html(r#"a<b>&"c""#), "a&lt;b&gt;&amp;&quot;c&quot;");
        let i = SysInfo {
            hostname: "h<o>st&".into(),
            wifi: Some((1, vec![("<i>".into(), 1), ("x".into(), 0)])),
            wan: Some("e&n0".into()),
            ..SysInfo::default()
        };
        let r = Reading { zone: "<script>".into(), temp_c: 50.0, matched: true };
        let cx = Context { tag: "Lab & <Test>", reading: Some(&r), threshold_c: 45.0, clear_c: 42.0, info: &i };
        let m = html(Kind::Hot { first: true, hot_for: Duration::ZERO }, &cx);
        assert!(m.starts_with("<b>Lab &amp; &lt;Test&gt;</b>: "), "{m}");
        assert!(m.contains("Sensor: &lt;script&gt; "));
        assert!(m.contains("(&lt;i&gt; 1, x 0)"));
        assert!(m.contains("WAN: e&amp;n0"));
        assert!(m.ends_with("Host: h&lt;o&gt;st&amp;"));
        // the only raw tags left are our own <b></b>
        let stripped = m.replacen("<b>", "", 1).replacen("</b>", "", 1);
        assert!(!stripped.contains('<') && !stripped.contains('>'), "{m}");
    }

    #[test]
    fn discord_body_shape_colours_and_escaping() {
        let (i, r) = (info(), reading());
        let cx = Context { tag: "OSSC Router", reading: Some(&r), threshold_c: 45.0, clear_c: 42.0, info: &i };
        let a = compose(Kind::Hot { first: true, hot_for: Duration::from_secs(125) }, &cx);
        let b = discord_body(&a, "OSSC Router");
        let mut keys: Vec<&str> = b.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["allowed_mentions", "content", "embeds", "username"]);
        assert_eq!(b["content"], "**OSSC Router**: too hot, 47.3 °C");
        assert_eq!(b["username"], "OSSC Router");
        assert_eq!(b["allowed_mentions"]["parse"], serde_json::json!([]));
        assert_eq!(b["embeds"][0]["color"], 0xE67E22);
        let d = b["embeds"][0]["description"].as_str().unwrap();
        assert!(d.starts_with("Sensor: cpuss1-thermal (threshold 45.0 °C)\nHot for: 2 min\n"), "{d}");
        assert_eq!(discord_colour(Kind::Hot { first: false, hot_for: Duration::ZERO }), 0xE74C3C);
        assert_eq!(discord_colour(Kind::Normal { hot_for: Duration::ZERO }), 0x2ECC71);
        assert_eq!(discord_colour(Kind::Test), 0x3498DB);
        // markdown and mentions in dynamic text are neutralised
        assert_eq!(escape_markdown("a*b_c~d`e|f>g<h[i]j#k@everyone\\"), "a\\*b\\_c\\~d\\`e\\|f\\>g\\<h\\[i\\]j\\#k\\@everyone\\\\");
        let a = Alert { tag: "**x** @here".into(), ..a };
        let b = discord_body(&a, "My Discord Bot");
        assert_eq!(b["content"], "**\\*\\*x\\*\\* \\@here**: too hot, 47.3 °C");
        assert!(b.get("username").is_none(), "Discord refuses names containing 'discord'");
        // limits
        let a = Alert { lines: vec!["x".repeat(5000)], headline: "y".repeat(3000), ..a };
        let b = discord_body(&a, &"n".repeat(100));
        assert_eq!(b["content"].as_str().unwrap().chars().count(), 2000);
        assert_eq!(b["embeds"][0]["description"].as_str().unwrap().chars().count(), 2000);
        assert_eq!(b["username"].as_str().unwrap().chars().count(), 80);
    }

    #[test]
    fn durations_and_tag() {
        assert_eq!(human(Duration::from_secs(0)), "0 s");
        assert_eq!(human(Duration::from_secs(59)), "59 s");
        assert_eq!(human(Duration::from_secs(60)), "1 min");
        assert_eq!(human(Duration::from_secs(3600)), "1 h 0 min");
        assert_eq!(human(Duration::from_secs(90_000)), "1 d 1 h");
        assert_eq!(default_tag("OSSC"), "OSSC Router");
    }
}
