//! The page chrome and the static assets. Every dynamic value goes through `esc` (text and
//! attribute contexts alike, since both are quoted); pages contain no inline script or style, so the
//! CSP can forbid both. Wide screens get a macOS System Settings layout (sidebar, translucent
//! toolbar); phones a compact header and an iOS tab bar with a "More" page.

use crate::ui::{self, icon};
use std::fmt::Write as _;

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            c if c.is_control() && c != '\n' => o.push('\u{FFFD}'),
            c => o.push(c),
        }
    }
    o
}

/// style.css with the font's versioned URL filled in (build.rs), and its gzip.
pub const CSS: &str = include_str!(concat!(env!("OUT_DIR"), "/style.css"));
pub const CSS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/style.css.gz"));
/// Progressive enhancement only; every page works without it.
pub const JS: &str = include_str!("../assets/app.js");
pub const JS_GZ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/app.js.gz"));
/// Geist Mono (SIL OFL 1.1, assets/fonts/OFL.txt), Latin subset, variable weight 100-900.
pub const FONT: &[u8] = include_bytes!("../assets/fonts/GeistMono-latin.woff2");
/// The font's content hash (build.rs); style.css and the preload link use `?v=` this.
pub const FONT_V: &str = env!("RWEB_FONT_V");
/// The OSSC-DBIT logo (OpenSource Students Club, Don Bosco Institute of Technology Bangalore):
/// /logo.png in the sidebar, on the login page and as the iPhone home-screen icon, /favicon.png.
pub const LOGO: &[u8] = include_bytes!("../assets/ossc-logo-256.png");
pub const FAVICON: &[u8] = include_bytes!("../assets/ossc-logo-64.png");

pub const BRAND: &str = "OSSC Router";
/// On every page, login included; one plain sentence (no markup inside), the club on its own line.
pub const FOOTER: &str = "Managed by Pavan Gowda S K, Mithun Gowda B.";
pub const CLUB: &str = "OpenSource Students Club DBIT";

const fn fnv1a(mut h: u32, b: &[u8]) -> u32 {
    let mut i = 0;
    while i < b.len() {
        h ^= b[i] as u32;
        h = h.wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

const fn hex8(v: u32) -> [u8; 8] {
    let mut o = [0u8; 8];
    let mut i = 0;
    while i < 8 {
        let n = ((v >> (28 - 4 * i)) & 0xf) as u8;
        o[i] = if n < 10 { b'0' + n } else { b'a' + n - 10 };
        i += 1;
    }
    o
}

const ASSET_HASH: [u8; 8] = hex8(fnv1a(fnv1a(fnv1a(fnv1a(0x811c_9dc5, CSS.as_bytes()), JS.as_bytes()), LOGO), FAVICON));

/// A hash of style.css (which carries the font's hash), app.js and the logos, computed at build
/// time. Pages link `/style.css?v=…`, so a phone never pairs new markup with an old cached
/// stylesheet, and the assets can be cached for a year.
pub const ASSET_V: &str = match std::str::from_utf8(&ASSET_HASH) {
    Ok(s) => s,
    Err(_) => panic!("hex digits are ASCII"),
};

// ------------------------------------------------------------------ navigation

pub struct Nav {
    pub href: &'static str,
    pub label: &'static str,
    pub icon: &'static str,
    /// Sidebar section.
    pub group: &'static str,
    /// A tab of the phone's tab bar (the rest is on /more).
    pub tab: bool,
}

const fn nav(href: &'static str, label: &'static str, icon: &'static str, group: &'static str, tab: bool) -> Nav {
    Nav { href, label, icon, group, tab }
}

pub const NAV: &[Nav] = &[
    nav("/", "Overview", "layout-dashboard", "Router", true),
    nav("/clients", "Devices", "monitor-smartphone", "Router", true),
    nav("/stats", "Statistics", "chart-line", "Router", true),
    nav("/wifi", "Wi-Fi", "wifi", "Network", true),
    nav("/wifi-schedule", "Wi-Fi schedule", "calendar-clock", "Network", false),
    nav("/network", "Network", "network", "Network", false),
    nav("/reservations", "Address reservation", "bookmark", "Network", false),
    nav("/routes", "Static routes", "route", "Network", false),
    nav("/firewall", "Firewall", "shield", "Network", false),
    nav("/dns", "DNS blocking", "shield-ban", "Network", false),
    nav("/sqm", "SQM", "gauge", "Network", false),
    nav("/upnp", "UPnP", "arrow-up-down", "Network", false),
    nav("/vpn", "VPN", "globe-lock", "Network", false),
    nav("/ddns", "Dynamic DNS", "globe", "Network", false),
    nav("/access", "Access control", "ban", "Security", false),
    nav("/parental", "Parental controls", "shield-user", "Security", false),
    nav("/ipmac", "IP & MAC binding", "link", "Security", false),
    nav("/dmz", "DMZ", "earth", "Security", false),
    nav("/server-access", "Server access", "server", "Security", false),
    nav("/berserk", "Berserk mode", "zap", "Security", false),
    nav("/telegram", "Telegram access", "send", "Access", false),
    nav("/system", "System", "cpu", "System", false),
    nav("/time", "Time", "clock", "System", false),
    nav("/logs", "System log", "scroll-text", "System", false),
    nav("/admin", "Administration", "user-cog", "System", false),
    nav("/led", "LED matrix", "lightbulb", "System", false),
    nav("/diag", "Diagnostics", "activity", "System", false),
    nav("/backup", "Backup", "archive", "System", false),
    nav("/changes", "Changes", "history", "System", false),
    nav("/ui", "Components", "component", "System", false),
];

/// One-line descriptions for the More page.
pub fn nav_detail(href: &str) -> &'static str {
    match href {
        "/" => "Status at a glance",
        "/clients" => "Everything connected",
        "/stats" => "Traffic, CPU, memory, DNS over time",
        "/wifi" => "Network names and passwords",
        "/network" => "Uplinks and DNS servers",
        "/reservations" => "Fixed addresses for devices (DHCP)",
        "/wifi-schedule" => "Wi-Fi off times, guest network time limit",
        "/time" => "Time zone and time servers",
        "/logs" => "Recent messages of the router's services",
        "/admin" => "Admin password, session timeout",
        "/led" => "Brightness and night mode of the LED matrix",
        "/routes" => "Networks behind other routers, the routing table",
        "/access" => "Block devices, or allow only some",
        "/parental" => "Internet times, pause, content filter",
        "/ipmac" => "Addresses only their own device may use",
        "/dmz" => "One device gets all unsolicited WAN traffic",
        "/server-access" => "Which devices may reach the server",
        "/berserk" => "Much stricter blocking for an hour",
        "/firewall" => "SSH from WAN, port forwards",
        "/dns" => "Block ads and malware by name",
        "/sqm" => "Low latency while the line is busy",
        "/upnp" => "Automatic port forwarding for games and apps",
        "/diag" => "Ping, traceroute, DNS lookup, check internet",
        "/backup" => "Download or restore the settings",
        "/vpn" => "WireGuard server, peers and VPN client",
        "/ddns" => "A name for the router's public address",
        "/telegram" => "Who may use the Telegram bot",
        "/system" => "Services, temperatures, reboot, scheduled reboot",
        "/changes" => "Queued changes and results",
        "/ui" => "Every component, for testing",
        _ => "",
    }
}

// ------------------------------------------------------------------ theme

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Theme {
    /// Follow the system (prefers-color-scheme).
    #[default]
    Auto,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::Auto, Theme::Light, Theme::Dark];

    pub fn parse(s: &str) -> Option<Theme> {
        match s {
            "auto" => Some(Theme::Auto),
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Theme::Auto => "auto",
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Theme::Auto => "Auto",
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Theme::Auto => "sun-moon",
            Theme::Light => "sun",
            Theme::Dark => "moon",
        }
    }

    /// The next one for the toolbar's single switch button.
    pub fn next(self) -> Theme {
        match self {
            Theme::Auto => Theme::Light,
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Auto,
        }
    }
}

pub const THEME_COOKIE: &str = "rweb_theme";

/// The appearance control: three buttons posting to /theme (the script switches without reload).
pub fn theme_form(token: &str, current: Theme, next: &str) -> String {
    let mut b = String::new();
    for t in Theme::ALL {
        let on = t == current;
        let _ = write!(
            b,
            "<button name=\"theme\" value=\"{}\" data-theme-set{} aria-pressed=\"{on}\" title=\"{}\">{}<span>{}</span></button>",
            t.key(),
            if on { " class=\"on\"" } else { "" },
            t.label(),
            icon(t.icon()),
            t.label()
        );
    }
    format!(
        "<form method=\"post\" action=\"/theme\" class=\"theme seg\" aria-label=\"Appearance\">{}{}{b}</form>",
        ui::csrf_field(token),
        ui::hidden("next", next)
    )
}

// ------------------------------------------------------------------ the page

/// What every page shows around its body.
#[derive(Default)]
pub struct Chrome<'a> {
    /// The board's hostname.
    pub host: &'a str,
    /// While alertd reports the router hot: the banner text (plain text, escaped here).
    pub alert: Option<&'a str>,
    pub theme: Theme,
    /// A status line after a redirect ("Change queued ..."; plain text); the script floats it.
    pub toast: Option<&'a str>,
    /// The page refreshes its numbers from /api/live (with the script).
    pub live: bool,
    /// This page's path and query, for the theme form to come back to.
    pub path: &'a str,
    /// Trusted markup at the right of the large title (a badge, a button).
    pub title_extra: &'a str,
    /// Trusted markup of the bar at the bottom (a firewall change waiting for Confirm).
    pub hold: &'a str,
    /// Reload the page after this many seconds (a diagnostic or a check still running): a
    /// `<noscript>` meta refresh without the script, `data-reload` for the script.
    pub refresh: Option<u32>,
}

#[cfg(test)]
impl<'a> Chrome<'a> {
    pub fn new(host: &'a str) -> Self {
        Chrome { host, path: "/", ..Default::default() }
    }
}

fn sidebar(c: &Chrome, active: &str, token: &str, host: &str) -> String {
    let v = ASSET_V;
    let mut o = format!(
        "<aside class=\"side\" aria-label=\"Sections\"><a class=\"brand\" href=\"/\"><img src=\"/logo.png?v={v}\" width=\"40\" height=\"40\" alt=\"OSSC logo\">\
<span><b>{BRAND}</b><small>{host}</small></span></a><nav class=\"nav\">"
    );
    let mut group = "";
    for n in NAV {
        if n.group != group {
            if !group.is_empty() {
                o.push_str("</div>");
            }
            group = n.group;
            let _ = write!(o, "<p class=\"nav-h\">{}</p><div>", n.group);
        }
        let on = if n.href == active { " class=\"on\" aria-current=\"page\"" } else { "" };
        let _ = write!(o, "<a href=\"{}\"{on}><span class=\"t\">{}</span>{}</a>", n.href, icon(n.icon), n.label);
    }
    let _ = write!(
        o,
        "</div></nav><div class=\"side-foot\">{}<form method=\"post\" action=\"/logout\" class=\"out\">{}<button class=\"btn btn-g btn-sm btn-w\">{}<span>Log out</span></button></form></div></aside>",
        theme_form(token, c.theme, c.path),
        ui::csrf_field(token),
        icon("log-out")
    );
    o
}

fn tabbar(active: &str) -> String {
    let in_tab = NAV.iter().any(|n| n.tab && n.href == active);
    let mut o = String::from("<nav class=\"tabs\" aria-label=\"Main\">");
    for n in NAV.iter().filter(|n| n.tab) {
        let on = if n.href == active { " class=\"on\" aria-current=\"page\"" } else { "" };
        let _ = write!(o, "<a href=\"{}\"{on}>{}<span>{}</span></a>", n.href, icon(n.icon), n.label);
    }
    let more_on = if in_tab { "" } else { " class=\"on\"" };
    let _ = write!(o, "<a href=\"/more\"{more_on}>{}<span>More</span></a></nav>", icon("ellipsis"));
    o
}

/// Where a phone's back link goes: from a page behind another one (a profile, a restore) to that
/// one, from a page of the More list to the list. None on the tabs themselves.
fn back_link(path: &str, active: &str) -> Option<(&'static str, &'static str)> {
    let n = NAV.iter().find(|n| n.href == active)?;
    if path.split('?').next() != Some(active) {
        return Some((n.href, n.label));
    }
    (!n.tab).then_some(("/more", "More"))
}

/// The page's sprite: a hidden <svg> with a <symbol> for each icon the markup references.
pub fn sprite(markup: &str) -> String {
    let mut used: Vec<&str> = Vec::new();
    for part in markup.split("href=\"#i-").skip(1) {
        if let Some(name) = part.split('"').next() {
            if !used.contains(&name) {
                used.push(name);
            }
        }
    }
    // the script swaps these in place: their partners must be on the page too
    for (have, add) in [("eye", "eye-off"), ("sun-moon", "sun"), ("sun-moon", "moon"), ("sun", "moon"), ("sun", "sun-moon"), ("moon", "sun"), ("moon", "sun-moon")] {
        if used.contains(&have) && !used.contains(&add) {
            used.push(add);
        }
    }
    let mut o = String::from("<svg class=\"sprite\" aria-hidden=\"true\" focusable=\"false\">");
    for (name, body) in crate::icons::ICONS {
        if used.contains(name) {
            let _ = write!(o, "<symbol id=\"i-{name}\" viewBox=\"0 0 24 24\">{body}</symbol>");
        }
    }
    o.push_str("</svg>");
    o
}

/// A full page. `body` must already be safe HTML (built with `esc` and the ui helpers). Logged in
/// (`csrf`): sidebar, toolbar, tab bar; otherwise (login, first run) the logo large above a narrow
/// column.
pub fn layout(c: &Chrome, title: &str, active: &str, csrf: Option<&str>, body: &str) -> String {
    let v = ASSET_V;
    let host = esc(c.host);
    let t = esc(title);
    let alert = c
        .alert
        .map(|a| format!("<p class=\"alert\" role=\"alert\">{}<b>Hot</b> {}</p>", icon("thermometer"), esc(a)))
        .unwrap_or_default();
    let toast = c.toast.map(|m| ui::toast(m, None)).unwrap_or_default();
    let foot = format!("<footer class=\"foot\"><p>{FOOTER}</p><p class=\"club\">{CLUB}</p></footer>");
    let inner = match csrf {
        Some(token) => {
            let back = back_link(c.path, active)
                .map(|(href, label)| format!("<a class=\"bk\" href=\"{href}\">{}<span>{}</span></a>", icon("chevron-left"), esc(label)))
                .unwrap_or_default();
            let bar = format!(
                "<header class=\"bar\">{back}<a class=\"bb\" href=\"/\"><img src=\"/logo.png?v={v}\" width=\"28\" height=\"28\" alt=\"\"><span>{BRAND}</span></a>\
<span class=\"bt\">{t}</span><div class=\"bar-x\"><form method=\"post\" action=\"/theme\" class=\"theme\">{}{}\
<button class=\"btn btn-g btn-ic btn-sm\" name=\"theme\" value=\"{}\" data-theme-cycle aria-label=\"Appearance: {}\" title=\"Appearance\">{}</button></form></div></header>",
                ui::csrf_field(token),
                ui::hidden("next", c.path),
                c.theme.next().key(),
                c.theme.label(),
                icon(c.theme.icon())
            );
            format!(
                "{}<div class=\"shell\">{bar}<main id=\"main\" class=\"page\">{alert}{toast}<div class=\"head\"><h1 class=\"title\">{t}</h1>{}</div>\n{body}\n</main>{foot}</div>{}{}",
                sidebar(c, active, token, &host),
                c.title_extra,
                c.hold,
                tabbar(active)
            )
        }
        None => format!(
            "<main id=\"main\" class=\"gate-main\"><header class=\"gate-hero\"><img src=\"/logo.png?v={v}\" width=\"104\" height=\"104\" alt=\"OSSC logo\">\
<h1>{BRAND}</h1><p>{}<span>{host}</span></p></header>{alert}{toast}<h2 class=\"gate-t\">{t}</h2>\n{body}\n</main>{foot}",
            icon("router")
        ),
    };
    let theme = match c.theme {
        Theme::Auto => String::new(),
        t => format!(" data-theme=\"{}\"", t.key()),
    };
    let scheme = match c.theme {
        Theme::Auto => "light dark",
        Theme::Light => "light",
        Theme::Dark => "dark",
    };
    let theme_color = match c.theme {
        Theme::Auto => "<meta name=\"theme-color\" media=\"(prefers-color-scheme: light)\" content=\"#f5f5f7\"><meta name=\"theme-color\" media=\"(prefers-color-scheme: dark)\" content=\"#000000\">".to_string(),
        Theme::Light => "<meta name=\"theme-color\" content=\"#f5f5f7\">".into(),
        Theme::Dark => "<meta name=\"theme-color\" content=\"#000000\">".into(),
    };
    // the script's own status lines need the last two on every page
    let sprite = sprite(&format!("{inner}{}{}", icon("circle-check"), icon("circle-alert")));
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"{theme}><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1, viewport-fit=cover\">\
<meta name=\"color-scheme\" content=\"{scheme}\">{theme_color}<meta name=\"apple-mobile-web-app-title\" content=\"{BRAND}\">\
<title>{t} · {BRAND}</title><link rel=\"icon\" type=\"image/png\" href=\"/favicon.png?v={v}\">\
<link rel=\"apple-touch-icon\" href=\"/logo.png?v={v}\">\
<link rel=\"preload\" href=\"/font/geist-mono.woff2?v={FONT_V}\" as=\"font\" type=\"font/woff2\" crossorigin>\
<link rel=\"stylesheet\" href=\"/style.css?v={v}\"><script src=\"/app.js?v={v}\" defer blocking=\"render\"></script>{}</head>\
<body class=\"{}\"{}{}>{sprite}<a class=\"skip\" href=\"#main\">Skip to content</a>{inner}</body></html>\n",
        c.refresh.map(|n| format!("<noscript><meta http-equiv=\"refresh\" content=\"{n}\"></noscript>")).unwrap_or_default(),
        if csrf.is_some() { "in" } else { "gate" },
        if c.live { " data-live=\"1\"" } else { "" },
        c.refresh.map(|n| format!(" data-reload=\"{n}\"")).unwrap_or_default()
    )
}

pub fn dur(s: u64) -> String {
    match s {
        0..=119 => format!("{s} s"),
        120..=7199 => format!("{} min", s / 60),
        7200..=172_799 => format!("{} h {} min", s / 3600, (s % 3600) / 60),
        _ => format!("{} d {} h", s / 86400, (s % 86400) / 3600),
    }
}

pub fn bytes(b: u64) -> String {
    match b {
        0..=999 => format!("{b} B"),
        1_000..=999_999 => format!("{:.1} kB", b as f64 / 1e3),
        1_000_000..=999_999_999 => format!("{:.1} MB", b as f64 / 1e6),
        _ => format!("{:.2} GB", b as f64 / 1e9),
    }
}

/// Drop emoji and pictographs (and their joiners and variation selectors) from text that strangers
/// wrote, such as Telegram names: the page draws icons, never emoji.
pub fn strip_emoji(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let pict = |i: usize| c.get(i).is_some_and(|x| is_emoji(*x) && *x != '\u{200D}');
    // a zero-width joiner stays where it joins letters (Kannada, Devanagari ...), not emoji
    let out: String = (0..c.len()).filter(|&i| if c[i] == '\u{200D}' { !(pict(i.wrapping_sub(1)) || pict(i + 1)) } else { !is_emoji(c[i]) }).map(|i| c[i]).collect();
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Code points that render as emoji or pictographs (the ranges the no-emoji test scans for).
pub fn is_emoji(c: char) -> bool {
    matches!(u32::from(c),
        0x1F000..=0x1FAFF // mahjong .. symbols and pictographs extended-A (faces, objects, flags)
        | 0x2600..=0x27BF // miscellaneous symbols, dingbats
        | 0x2B00..=0x2BFF // arrows and stars that render as emoji
        | 0x2300..=0x23FF // technical (watch, hourglass, play buttons)
        | 0x25A0..=0x25FF // geometric shapes (play triangles)
        | 0x2190..=0x21FF // arrows (icons replace them)
        | 0x2900..=0x297F // supplemental arrows
        | 0x3030 | 0x303D | 0x3297 | 0x3299
        | 0xFE00..=0xFE0F // variation selectors (VS16 turns text into emoji)
        | 0x200D // zero-width joiner (emoji sequences)
        | 0x20E3 // combining keycap
        | 0xE0020..=0xE007F // tag characters (flag sequences)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_everything_dangerous() {
        assert_eq!(esc("<a href='x'>\"&"), "&lt;a href=&#39;x&#39;&gt;&quot;&amp;");
        assert_eq!(esc("ok\u{0}\u{1b}x"), "ok\u{FFFD}\u{FFFD}x");
        let c = Chrome { host: "<script>h", alert: Some("<script>a"), toast: Some("<script>t"), path: "\"><script>", ..Default::default() };
        assert!(!layout(&c, "<script>", "/", Some("t\"><x"), "").contains("<script>"));
        assert!(!layout(&c, "<script>", "/", None, "").contains("<script>"));
    }

    /// A slip in the script (a name used twice) takes all of the page's behaviour away, and nothing else
    /// notices. Needs node, which the CI machines have; without it there is nothing to check with.
    #[test]
    fn the_script_parses() {
        match std::process::Command::new("node").args(["--check", concat!(env!("CARGO_MANIFEST_DIR"), "/assets/app.js")]).output() {
            Ok(o) => assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr)),
            Err(e) => eprintln!("skipped: node: {e}"),
        }
    }

    #[test]
    fn chrome_footer_and_assets() {
        let c = Chrome::new("ossc");
        for csrf in [Some("tok"), None] {
            let p = layout(&c, "Overview", "/", csrf, "<p>x</p>");
            assert!(p.contains("<p>Managed by Pavan Gowda S K, Mithun Gowda B.</p>"), "{p}");
            assert!(p.contains("OpenSource Students Club DBIT") && p.contains(">OSSC Router<") && p.contains("ossc"));
            assert!(p.contains(&format!("<img src=\"/logo.png?v={ASSET_V}\"")) && p.contains(&format!("href=\"/style.css?v={ASSET_V}\"")));
            assert!(p.contains(&format!("<script src=\"/app.js?v={ASSET_V}\" defer blocking=\"render\"></script>")));
            assert!(p.contains(&format!("href=\"/font/geist-mono.woff2?v={FONT_V}\"")));
            assert!(!p.contains("style=") && !p.contains("role=\"alert\""));
            // the only script is the external one
            assert_eq!(p.matches("<script").count(), 1);
        }
        let p = layout(&c, "Wi-Fi", "/wifi", Some("tok"), "");
        assert!(p.contains("<a href=\"/wifi\" class=\"on\" aria-current=\"page\">") && p.contains("action=\"/logout\""));
        // a page outside the tab bar lights up "More" on a phone
        let p = layout(&c, "System", "/system", Some("tok"), "");
        assert!(p.contains("<a href=\"/more\" class=\"on\">"), "{p}");
        assert!(!layout(&c, "Log in", "", None, "").contains("/logout"));
        // a page still running: reloads by itself (meta refresh only without the script)
        let r = layout(&Chrome { refresh: Some(2), ..Chrome::new("ossc") }, "Diagnostics", "/diag", Some("tok"), "");
        assert!(r.contains("<noscript><meta http-equiv=\"refresh\" content=\"2\"></noscript></head>") && r.contains("<body class=\"in\" data-reload=\"2\">"), "{r}");
        assert!(!layout(&c, "X", "/", Some("tok"), "").contains("refresh"));
        let hot = layout(&Chrome { alert: Some("Temperature 47.2 °C"), ..Chrome::new("ossc") }, "Log in", "", None, "");
        assert!(hot.contains("<p class=\"alert\" role=\"alert\"><svg class=\"i\" aria-hidden=\"true\"><use href=\"#i-thermometer\"/></svg><b>Hot</b> Temperature 47.2 °C</p>"), "{hot}");
        // the version is 8 hex digits and the assets are the PNGs given
        assert!(ASSET_V.len() == 8 && ASSET_V.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(FONT_V.len() == 8 && CSS.contains(&format!("url(/font/geist-mono.woff2?v={FONT_V})")));
        assert!(LOGO.starts_with(b"\x89PNG\r\n\x1a\n") && FAVICON.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(FONT.starts_with(b"wOF2"));
        assert_ne!(fnv1a(0x811c_9dc5, b"a"), fnv1a(0x811c_9dc5, b"b"));
        assert_eq!(&hex8(0x01ab_cdef), b"01abcdef");
    }

    #[test]
    fn theme_attribute_and_cycle() {
        let page = |t| layout(&Chrome { theme: t, ..Chrome::new("h") }, "X", "/", Some("tok"), "");
        assert!(page(Theme::Dark).starts_with("<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"dark\">"));
        assert!(page(Theme::Light).contains("<meta name=\"color-scheme\" content=\"light\">"));
        let auto = page(Theme::Auto);
        assert!(auto.contains("<html lang=\"en\"><head>") && auto.contains("content=\"light dark\""));
        assert!(auto.contains("name=\"theme\" value=\"light\" data-theme-cycle"), "auto -> light");
        assert_eq!((Theme::Dark.next(), Theme::parse("x")), (Theme::Auto, None));
    }

    #[test]
    fn sprite_has_exactly_the_icons_used() {
        let s = sprite("<use href=\"#i-wifi\"/><use href=\"#i-wifi\"/><use href=\"#i-cpu\"/><use href=\"#i-nope\"/>");
        assert_eq!(s.matches("<symbol").count(), 2);
        assert!(s.contains("id=\"i-wifi\"") && s.contains("id=\"i-cpu\""));
        // every icon a page can use exists
        let p = layout(&Chrome::new("h"), "X", "/", Some("tok"), "");
        for part in p.split("href=\"#i-").skip(1) {
            let n = part.split('"').next().unwrap();
            assert!(crate::icons::ICONS.iter().any(|(k, _)| *k == n), "{n}");
        }
    }

    #[test]
    fn emoji_are_stripped_from_strangers_names() {
        assert_eq!(strip_emoji("Pavan \u{1F680}\u{FE0F} G"), "Pavan G");
        assert_eq!(strip_emoji("\u{1F468}\u{200D}\u{1F4BB} dev"), "dev");
        assert_eq!(strip_emoji("Café"), "Café");
        // joiners inside Indic words stay
        assert_eq!(strip_emoji("\u{0915}\u{094D}\u{200D}\u{0937} \u{0C95}\u{0CA8}\u{0CCD}\u{0CA8}\u{0CA1}"), "\u{0915}\u{094D}\u{200D}\u{0937} \u{0C95}\u{0CA8}\u{0CCD}\u{0CA8}\u{0CA1}");
        assert!(!is_emoji('°') && !is_emoji('·') && !is_emoji('…') && is_emoji('\u{25B6}') && is_emoji('\u{2193}'));
    }

    #[test]
    fn formatting() {
        assert_eq!(dur(5), "5 s");
        assert_eq!(dur(600), "10 min");
        assert_eq!(dur(7300), "2 h 1 min");
        assert_eq!(bytes(1_500_000), "1.5 MB");
    }
}
