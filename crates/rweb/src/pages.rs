//! Page bodies. Pure functions of the data they are given, so the escaping tests can feed them
//! hostile values; every dynamic value goes through html::esc (directly or via the ui helpers).

use crate::chart::{self, Line, Unit};
use crate::config::Keys;
use crate::edit;
use crate::html::{self, bytes, dur, esc};
use crate::pending::ResultRec;
use crate::sample;
use crate::stats::{Range, Stats, TrafficRow, WanNow};
use crate::status::{self, AlertdStatus, ApdStatus, Loaded, RouterdStatus, System, WandState, WgdStatus};
use crate::ui::{self, Btn, Tile, Tone, badge, card, empty, error_box, field, form, group, icon, kv, note, row, row_html, table, tiles, warn};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use toml_edit::DocumentMut;

/// The last 10 minutes for the overview's sparklines.
#[derive(Default)]
pub struct Sparks {
    /// The uplink's download and upload, bit/s.
    pub down: Vec<(u64, f32)>,
    pub up: Vec<(u64, f32)>,
}

#[derive(Default)]
pub struct Snapshot {
    pub now: u64,
    /// The board's hostname.
    pub host: String,
    pub sys: System,
    pub routerd: Loaded<RouterdStatus>,
    pub apd: Loaded<ApdStatus>,
    pub wand: Loaded<WandState>,
    pub wgd: Loaded<WgdStatus>,
    /// Uplink traffic now, from the statistics sampler (None: off or no rate yet).
    pub wan_now: Option<WanNow>,
    pub alertd: Loaded<AlertdStatus>,
    /// CPU busy now (statistics sampler).
    pub cpu_pct: Option<f64>,
    /// The first uplink interface present (usb0, enx*): the overview's state without wand.
    pub uplink_if: Option<String>,
    pub spark: Sparks,
}

/// Until wand is deployed (on purpose), NetworkManager runs the uplink: not an error.
const WAN_BY_NM: &str = "The WAN is managed by NetworkManager until wand is deployed (checklist step 7).";

fn missing<T>(l: &Loaded<T>, who: &str) -> Option<String> {
    match l {
        Loaded::Missing => Some(format!("{who}: no status file (not running, or not installed yet)")),
        Loaded::Bad(e) => Some(format!("{who}: status file unreadable: {e}")),
        Loaded::Ok(..) => None,
    }
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map(|x| x.to_string()).unwrap_or_else(|| "-".into())
}

fn fmax(m: Option<f64>, c: f64) -> Option<f64> {
    Some(m.map_or(c, |m| m.max(c)))
}

/// The CPU's sensor (a thermal zone whose type says "cpu"), else the hottest one.
pub fn cpu_temp(temps: &[(String, f64)]) -> Option<f64> {
    let cpu = temps.iter().filter(|(k, _)| k.to_ascii_lowercase().contains("cpu")).map(|t| t.1).fold(None, fmax);
    cpu.or_else(|| temps.iter().map(|t| t.1).fold(None, fmax))
}

fn role_label(role: &str) -> &str {
    match role {
        "lan" => "Main",
        "guest" => "Guest",
        r => r,
    }
}

// ------------------------------------------------------------------ alertd (temperature alerts)

/// alertd's status while it is running (fresh within 60 s), else what the System page says. A
/// missing, unreadable or stale file never shows a banner or an error box anywhere else.
pub fn alertd(l: &Loaded<AlertdStatus>, now: u64) -> Result<&AlertdStatus, String> {
    match l {
        Loaded::Missing => Err("not running (no status file)".into()),
        Loaded::Bad(e) => Err(format!("status file unreadable: {e}")),
        Loaded::Ok(a, mtime) => match status::alertd_fresh(a, *mtime, now) {
            Ok(()) => Ok(a),
            Err(Some(age)) => Err(format!("not running (last update {} ago)", dur(age))),
            Err(None) => Err("not running (no update time in its status file)".into()),
        },
    }
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

/// Each alert channel's status as alertd wrote it ("ok", "not configured", "error: …"), shortened:
/// "Telegram ok · Discord not configured". Only for logged-in pages: an error text can say more
/// than the login page should.
fn channels_detail(a: &AlertdStatus) -> Vec<String> {
    a.channels().into_iter().map(|(n, st)| format!("{n} {}", clip(st, 100))).collect()
}

/// The banner's part about the alert channels, from alertd's fixed words only (the banner shows on
/// the login page): "Telegram alert sent 2 min ago; Discord alert failed".
fn channels_banner(a: &AlertdStatus, now: u64) -> Option<String> {
    let ch = a.channels();
    let names = |f: fn(&str) -> bool| ch.iter().filter(|c| f(c.1)).map(|c| c.0).collect::<Vec<_>>().join(" and ");
    let (ok, failed, off) = (names(|s| s == "ok"), names(|s| s.starts_with("error")), names(|s| s == "not configured"));
    let mut parts = Vec::new();
    if !ok.is_empty() {
        let plural = if ok.contains(" and ") { "s" } else { "" };
        parts.push(match a.last_alert {
            // alertd stamps last_alert when it sends; one older than this hot spell is not this one's
            Some(at) if a.hot_since.is_none_or(|h| at >= h) => format!("{ok} alert{plural} sent {} ago", dur(now.saturating_sub(at))),
            _ => format!("no {ok} alert sent yet"),
        });
    }
    if !failed.is_empty() {
        parts.push(format!("{failed} alert failed"));
    }
    if parts.is_empty() && !off.is_empty() {
        parts.push(format!("{off} alerts not configured"));
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

fn celsius(c: f64) -> String {
    format!("{c:.1} °C")
}

/// The text of the banner on every page while alertd (running) says "hot"; None otherwise.
/// "Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago"
pub fn alert_banner(l: &Loaded<AlertdStatus>, now: u64) -> Option<String> {
    let a = alertd(l, now).ok().filter(|a| a.is_hot())?;
    let mut s = a.temperature_c.map(|c| format!("Temperature {}", celsius(c))).unwrap_or_else(|| "Temperature high".into());
    if let Some(t) = a.threshold_c {
        let _ = write!(s, ", above {} °C", chart::num(t));
    }
    if let Some(h) = a.hot_since {
        let _ = write!(s, " for {}", dur(now.saturating_sub(h)));
    }
    if let Some(t) = channels_banner(a, now) {
        let _ = write!(s, "; {t}");
    }
    Some(s)
}

/// "hot for 3 min", "ok", or what alertd wrote.
fn alert_state(a: &AlertdStatus, now: u64) -> String {
    match (a.is_hot(), a.hot_since) {
        (true, Some(h)) => format!("hot for {}", dur(now.saturating_sub(h))),
        _ => a.state.as_deref().map(|s| clip(s.trim(), 40)).unwrap_or_else(|| "-".into()),
    }
}

// ------------------------------------------------------------------ overview

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Net {
    Online,
    /// The internet answers, but too late for wand's probes: a jammed line.
    Slow,
    /// An uplink exists but the internet does not answer (wand's probes), or none is up.
    Offline,
    /// No wand and no uplink interface.
    NoUplink,
}

impl Net {
    pub fn label(self) -> &'static str {
        match self {
            Net::Online => "Online",
            Net::Slow => "Internet is slow",
            Net::Offline => "No internet",
            Net::NoUplink => "No uplink",
        }
    }
}

/// The router's internet state and how it gets there ("via server (usb0)").
pub fn uplink(s: &Snapshot) -> (Net, String) {
    match &s.wand {
        Loaded::Ok(w, _) => match w.wans.iter().find(|x| x.active || w.active.as_deref() == Some(x.name.as_str())) {
            Some(x) if x.state == "bound" && x.healthy => (Net::Online, format!("via {}{}", x.name, x.interface.as_deref().map(|i| format!(" ({i})")).unwrap_or_default())),
            Some(x) if x.state == "bound" && x.late_rtt_ms.is_some() => {
                (Net::Slow, format!("answers take {:.1} s: the line is probably busy with a big upload or download", x.late_rtt_ms.unwrap_or(0.0) / 1000.0))
            }
            Some(x) if x.state == "bound" => (Net::Offline, format!("{} is up, but the internet does not answer", x.name)),
            Some(x) => (Net::Offline, format!("{} is {}", x.name, x.state)),
            None => (Net::Offline, "no uplink is up".into()),
        },
        _ => match s.wan_now.as_ref().map(|w| w.iface.clone()).or_else(|| s.uplink_if.clone()) {
            Some(i) => (Net::Online, format!("via {i} (NetworkManager)")),
            None => (Net::NoUplink, "no uplink interface (usb0, enx*) is up".into()),
        },
    }
}

fn wifi_clients(s: &Snapshot) -> Option<usize> {
    s.apd.ok().map(|a| a.aps.iter().map(|x| x.clients.len()).sum())
}

/// The temperature now (alertd's reading while it runs, else the CPU sensor), the tile's detail,
/// hot, and the alert threshold.
fn temperature(s: &Snapshot) -> (Option<f64>, String, bool, Option<f64>) {
    match alertd(&s.alertd, s.now) {
        Ok(a) => {
            let mut d = Vec::new();
            if a.is_hot() {
                d.push(alert_state(a, s.now));
            }
            if let Some(t) = a.threshold_c {
                d.push(format!("alert above {} °C", chart::num(t)));
            }
            d.extend(channels_detail(a));
            (a.temperature_c.or_else(|| cpu_temp(&s.sys.temps)), d.join(" · "), a.is_hot(), a.threshold_c)
        }
        Err(_) => (cpu_temp(&s.sys.temps), "CPU sensor".into(), false, None),
    }
}

fn mem_text(sys: &System) -> (String, Option<f64>) {
    match (sys.mem_total_kb, sys.mem_available_kb) {
        (Some(t), Some(a)) if t > 0 => {
            let used = t.saturating_sub(a);
            (format!("{} of {} MB", used / 1024, t / 1024), Some(used as f64 * 100.0 / t as f64))
        }
        _ => ("-".into(), None),
    }
}

fn pct(v: Option<f64>) -> String {
    v.map(|p| format!("{} %", chart::num(p.round()))).unwrap_or_else(|| "-".into())
}

/// The overview's key numbers: download, upload, Wi-Fi devices, temperature.
fn key_tiles(s: &Snapshot) -> [Tile; 4] {
    let dash = || "-".to_string();
    let span = Range::Recent.span();
    let (down, up, iface) = match &s.wan_now {
        Some(w) => (chart::bits(w.down_bps), chart::bits(w.up_bps), w.iface.clone()),
        None => (dash(), dash(), "measuring".into()),
    };
    let wifi = match s.apd.ok() {
        Some(a) => (a.aps.iter().map(|x| x.clients.len()).sum::<usize>().to_string(), a.aps.iter().map(|x| x.ssid.as_str()).collect::<Vec<_>>().join(" · ")),
        None => (dash(), "Wi-Fi status not available".into()),
    };
    let (t, detail, hot, threshold) = temperature(s);
    let tmax = threshold.unwrap_or(85.0).max(1.0);
    [
        Tile { label: "Download", icon: "arrow-down-to-line", value: down, detail: iface.clone(), hot: false, live: Some(("down", "down_d")), extra: chart::spark(&s.spark.down, s.now, span, true) },
        Tile { label: "Upload", icon: "arrow-up-from-line", value: up, detail: iface, hot: false, live: Some(("up", "down_d")), extra: chart::spark(&s.spark.up, s.now, span, true) },
        Tile { label: "Wi-Fi clients", icon: "smartphone", value: wifi.0, detail: wifi.1, hot: false, live: Some(("devices", "devices_d")), extra: String::new() },
        Tile {
            label: "Temperature",
            icon: "thermometer",
            value: t.map(celsius).unwrap_or_else(dash),
            detail,
            hot,
            live: Some(("temp", "temp_d")),
            extra: ui::progress(t.unwrap_or(0.0), tmax, "Temperature", Some("temp_p")),
        },
    ]
}

fn load_text(sys: &System) -> String {
    sys.load.map(|(a, b, c)| format!("load {a:.2} {b:.2} {c:.2}")).unwrap_or_else(|| "load -".into())
}

/// The hero's line under the headline: "via server (usb0) · 3 Wi-Fi devices · up 3 h 12 min".
fn lead_text(s: &Snapshot) -> String {
    let mut lead = vec![uplink(s).1];
    if let Some(n) = wifi_clients(s) {
        lead.push(format!("{n} Wi-Fi device{}", if n == 1 { "" } else { "s" }));
    }
    if let Some(u) = s.sys.uptime_s.map(dur) {
        lead.push(format!("up {u}"));
    }
    lead.join(" · ")
}

/// GET /api/live: the overview's numbers as display strings (and percentages for the meters), so
/// the script only sets text.
pub fn live_json(s: &Snapshot) -> String {
    let tiles = key_tiles(s);
    let (mem, mem_p) = mem_text(&s.sys);
    let (net, _) = uplink(s);
    let (t, ..) = temperature(s);
    serde_json::json!({
        "down": tiles[0].value, "up": tiles[1].value, "down_d": tiles[0].detail,
        "devices": tiles[2].value, "devices_d": tiles[2].detail,
        "temp": tiles[3].value, "temp_d": tiles[3].detail, "temp_p": t,
        "cpu": pct(s.cpu_pct), "cpu_p": s.cpu_pct,
        "mem": mem, "mem_p": mem_p,
        "uptime": s.sys.uptime_s.map(dur).unwrap_or_else(|| "-".into()),
        "load": load_text(&s.sys),
        "state": net.label(), "how": lead_text(s),
    })
    .to_string()
}

fn live_row(icon_name: &str, label: &str, detail: Option<(&str, &str)>, right: &str) -> String {
    format!(
        "<div class=\"row\"><span class=\"ic\">{}</span><span class=\"rl\"><b>{}</b>{}</span><span class=\"rv\">{right}</span></div>",
        icon(icon_name),
        esc(label),
        detail.map(|(k, d)| format!("<small data-live-k=\"{k}\">{}</small>", esc(d))).unwrap_or_default()
    )
}

pub fn overview(s: &Snapshot) -> String {
    let mut out = String::new();
    let sys = &s.sys;
    let (net, _) = uplink(s);
    let uptime = sys.uptime_s.map(dur);
    // ---- hero: the state in one glance, the key numbers, quick actions
    let headline = match net {
        Net::Online => format!("{} is online", s.host),
        Net::Slow => "The internet is slow right now".into(),
        Net::Offline => "No internet right now".into(),
        Net::NoUplink => "Waiting for an uplink".into(),
    };
    let _ = write!(
        out,
        "<section class=\"hero\" aria-label=\"Router status\"><div class=\"hero-top\">{2}{3}<span class=\"orb{0}\">{1}</span></div>\
<h2>{4}</h2><p class=\"lead\" data-live-k=\"how\">{5}</p>{6}<div class=\"quick\">{7}{8}{9}{10}</div></section>",
        if matches!(net, Net::Online | Net::Slow) { "" } else { " off" },
        icon(if matches!(net, Net::Online | Net::Slow) { "router" } else { "cloud-off" }),
        badge(net.label(), if net == Net::Online { Tone::Solid } else { Tone::Line }, true),
        if matches!(s.wand, Loaded::Ok(..)) { String::new() } else { badge("NetworkManager", Tone::Plain, false) },
        esc(&headline),
        esc(&lead_text(s)),
        tiles(&key_tiles(s)),
        ui::link_button("/clients", "Devices", Btn::Primary, Some("monitor-smartphone"), true),
        ui::link_button("/wifi", "Wi-Fi", Btn::Secondary, Some("wifi"), true),
        ui::link_button("/stats", "Statistics", Btn::Secondary, Some("chart-line"), true),
        ui::link_button("/telegram", "Telegram access", Btn::Secondary, Some("send"), true),
    );

    // ---- router: CPU, memory, load, uptime, sensors
    let (mem, mem_p) = mem_text(sys);
    let hottest = sys.temps.iter().map(|(_, c)| *c).fold(None, fmax);
    let mut router = String::from("<div class=\"card\">");
    router.push_str(&live_row(
        "cpu",
        "CPU",
        Some(("load", &load_text(sys))),
        &ui::ring(s.cpu_pct, "CPU", &pct(s.cpu_pct), Some(("cpu_p", "cpu"))),
    ));
    router.push_str(&live_row(
        "memory-stick",
        "Memory",
        Some(("mem", &mem)),
        &format!("<span class=\"meter\">{}</span>", ui::progress(mem_p.unwrap_or(0.0), 100.0, "Memory used", Some("mem_p"))),
    ));
    router.push_str(&live_row("timer", "Uptime", None, &format!("<span data-live-k=\"uptime\">{}</span>", esc(uptime.as_deref().unwrap_or("-")))));
    router.push_str(&row(Some("thermometer"), "Hottest sensor", None, Some(&hottest.map(celsius).unwrap_or_else(|| "-".into()))));
    router.push_str("</div>");
    let router = group("Router", &router, None);

    // ---- internet (wand)
    let wan = match &s.wand {
        Loaded::Ok(w, _) => {
            let mut c = String::from("<div class=\"card\">");
            for x in &w.wans {
                let health = if x.state != "bound" {
                    x.state.clone()
                } else if x.healthy {
                    format!("up, probes ok{}", x.probe_rtt_ms.map(|r| format!(" ({r:.0} ms)")).unwrap_or_default())
                } else if let Some(ms) = x.late_rtt_ms {
                    format!("up, but slow (answers take {:.1} s)", ms / 1000.0)
                } else {
                    format!("up, probes failing ({})", x.probe_failures)
                };
                let mut detail = format!("{} · {} · {}", x.interface.clone().unwrap_or_else(|| "-".into()), health, x.address.clone().unwrap_or_else(|| "no address".into()));
                if let Some(a) = x.ipv6.as_ref().and_then(|v| v.addresses.first()) {
                    let _ = write!(detail, " · {a}");
                }
                let tag = if x.active { badge("Active", Tone::Solid, true) } else if x.state == "bound" { badge("Standby", Tone::Plain, false) } else { badge("Down", Tone::Line, false) };
                c.push_str(&row_html(Some(if x.active { "globe" } else { "cloud-off" }), &x.name, Some(&detail), &tag));
            }
            if w.wans.is_empty() {
                c.push_str(&row(Some("cloud-off"), "Active uplink", None, Some(&w.active.clone().unwrap_or_else(|| "none".into()))));
            }
            c.push_str(&wan6_rows(w, false));
            let t = &w.time;
            let clock = if !t.enabled { "sync off".into() } else if t.synced { format!("synced with {}", opt(t.server.clone())) } else { "not synced yet".into() };
            c.push_str(&row(Some("clock"), "Clock", Some(&clock), None));
            c.push_str("</div>");
            c
        }
        Loaded::Missing => note(&format!("No status file from wand. {WAN_BY_NM}")),
        other => error_box(&missing(other, "wand").unwrap_or_default()),
    };
    let _ = write!(out, "<div class=\"grid2\">{router}{}</div>", group("Internet (WAN)", &wan, None));

    // ---- Wi-Fi and DHCP/DNS
    let wifi = match &s.apd {
        Loaded::Ok(a, _) => {
            let mut c = String::from("<div class=\"card\">");
            for ap in &a.aps {
                let n = ap.clients.len();
                c.push_str(&row_html(
                    Some("wifi"),
                    &ap.ssid,
                    Some(&format!("{} · channel {} ({} GHz, {} MHz)", role_label(&ap.role), ap.channel, ap.band, ap.width)),
                    &badge(&format!("{n} device{}", if n == 1 { "" } else { "s" }), Tone::Plain, false),
                ));
            }
            c.push_str(&row(Some("globe"), "Country", None, Some(&a.country)));
            c.push_str("</div>");
            c
        }
        other => error_box(&missing(other, "apd").unwrap_or_default()),
    };
    let dns = match &s.routerd {
        Loaded::Ok(r, _) => {
            let d = &r.dns;
            let total = d.hits + d.misses;
            let mut items = vec![
                ("Address leases", r.leases.len().to_string()),
                ("DNS upstreams", if d.upstreams.is_empty() { "-".into() } else { d.upstreams.join(", ") }),
                ("Cache", format!("{} entries, {} % hits", d.cache_entries, (d.hits * 100).checked_div(total).unwrap_or(0))),
                ("Blocking", if d.adblock { format!("on: {} queries blocked, {} domains listed", d.blocked, d.blocklist_domains) } else { "off".into() }),
            ];
            if let Some(v6) = lan6_summary(r) {
                items.push(("IPv6 (SLAAC)", v6));
            }
            kv(&items)
        }
        other => error_box(&missing(other, "routerd").unwrap_or_default()),
    };
    let _ = write!(out, "<div class=\"grid2\">{}{}</div>", group("Wi-Fi", &wifi, None), group("Addresses and names (DHCP/DNS)", &dns, None));
    out
}

// ------------------------------------------------------------------ IPv6 (wand and routerd)

/// "1h40m left" or "deprecated, 20m left".
fn left_text(valid_s: u64, deprecated: bool) -> String {
    format!("{}{} left", if deprecated { "deprecated, " } else { "" }, dur(valid_s))
}

/// The LANs' IPv6 in one line: "lan fd12::/64, guest fd12:0:0:1::/64".
fn lan6_summary(r: &RouterdStatus) -> Option<String> {
    r.ipv6.as_ref()?;
    let lans: Vec<String> = r
        .lans
        .iter()
        .filter_map(|l| {
            let v6 = l.ipv6.as_ref()?;
            let cur: Vec<&str> = v6.prefixes.iter().filter(|p| !p.deprecated).map(|p| p.prefix.as_str()).collect();
            Some(format!("{} {}", l.name, if cur.is_empty() { "-".to_string() } else { cur.join(" + ") }))
        })
        .collect();
    Some(if lans.is_empty() { "on, no LAN prefix yet".into() } else { lans.join(", ") })
}

/// WAN IPv6 rows (wand) for the overview's and the Network page's cards.
fn wan6_rows(w: &WandState, detailed: bool) -> String {
    let Some(v6) = &w.ipv6 else { return String::new() };
    let mut o = String::new();
    let pd = v6.delegated.first();
    let value = pd.map_or_else(|| "no delegated prefix".to_string(), |d| d.prefix.clone());
    let detail = format!(
        "{}{}",
        v6.uplink.as_deref().map_or_else(|| "no WAN has IPv6".to_string(), |u| format!("via {u}")),
        if v6.default_route { " · default route" } else { " · no IPv6 default route" }
    );
    o.push_str(&row(Some("globe"), "IPv6", Some(&detail), Some(&value)));
    if !detailed {
        return o;
    }
    for x in &w.wans {
        let Some(x6) = &x.ipv6 else { continue };
        let mut parts = Vec::new();
        parts.push(if x6.addresses.is_empty() { "no address".to_string() } else { x6.addresses.join(", ") });
        if let Some(r) = &x6.router {
            parts.push(format!("router {r}"));
        }
        parts.push(format!("DHCPv6 {}", x6.dhcp6.as_deref().unwrap_or("off")));
        let pds: Vec<String> = x6.delegated.iter().map(|d| format!("{} ({})", d.prefix, left_text(d.valid_s, d.preferred_s == 0))).collect();
        o.push_str(&row(Some("ethernet-port"), &x.name, Some(&parts.join(" · ")), Some(&if pds.is_empty() { "-".into() } else { pds.join(", ") })));
    }
    if !v6.dns.is_empty() {
        o.push_str(&row(Some("server"), "IPv6 DNS from the uplink", None, Some(&v6.dns.join(", "))));
    }
    o
}

/// One row per LAN with IPv6 (routerd): its prefixes, the router's address, default router or not.
fn lan6_rows(r: &RouterdStatus) -> String {
    let mut o = String::new();
    for l in &r.lans {
        let Some(v6) = &l.ipv6 else { continue };
        let prefixes: Vec<String> = v6
            .prefixes
            .iter()
            .map(|p| if p.deprecated { format!("{} ({})", p.prefix, left_text(p.valid_s, true)) } else { format!("{} ({})", p.prefix, if p.source == "ula" { "ULA" } else { "delegated" }) })
            .collect();
        let detail = format!(
            "{} · {}",
            if v6.addresses.is_empty() { "-".to_string() } else { format!("router {}", v6.addresses.join(", ")) },
            if v6.router_lifetime > 0 { "default router" } else { "not a default router (no IPv6 upstream)" }
        );
        o.push_str(&row(Some("network"), &l.name, Some(&detail), Some(&if prefixes.is_empty() { "-".into() } else { prefixes.join(", ") })));
    }
    o
}

// ------------------------------------------------------------------ clients (devices)

/// A device as seen by routerd (lease) and apd (Wi-Fi station, with the AP's role).
type Device = (Option<status::Lease>, Option<(String, status::Station)>);

fn filter_box(target: &str, what: &str) -> String {
    format!(
        "<div class=\"grp\" hidden><label class=\"fld card\"><span>Filter</span><input type=\"search\" data-filter=\"{}\" placeholder=\"Name, IP or MAC\" aria-label=\"Filter {}\" autocomplete=\"off\"></label></div>",
        esc(target),
        esc(what)
    )
}

/// What the Devices page needs for its Block / Unblock buttons and "no network" badges.
pub struct DevicePolicy<'a> {
    pub csrf: &'a str,
    /// None: rfw is not installed (no buttons).
    pub access: Option<crate::policy::AccessConf>,
    /// Who may reach the upstream server.
    pub server: crate::policy::ServerConf,
    pub profiles: Vec<crate::policy::ProfileConf>,
    pub tz: &'a rtime::Tz,
    pub now: i64,
    /// The admin's own device: never offered a Block button.
    pub me: Option<String>,
}

pub fn clients(s: &Snapshot, pol: &DevicePolicy) -> String {
    let mut by_mac: BTreeMap<String, Device> = BTreeMap::new();
    if let Loaded::Ok(r, _) = &s.routerd {
        for l in &r.leases {
            by_mac.entry(l.mac.to_ascii_lowercase()).or_default().0 = Some(l.clone());
        }
    }
    if let Loaded::Ok(a, _) = &s.apd {
        for ap in &a.aps {
            for st in &ap.clients {
                by_mac.entry(st.mac.to_ascii_lowercase()).or_default().1 = Some((ap.role.clone(), st.clone()));
            }
        }
    }
    let online = by_mac.values().filter(|d| d.1.is_some()).count();
    let mut sheets = String::new();
    // allowing somebody else first would close the server to the admin's own device
    let me_out = !pol.server.on() && pol.me.as_ref().is_some_and(|m| !pol.server.allow.contains(m));
    // on the Wi-Fi first, then by name
    let mut order: Vec<(&String, &Device)> = by_mac.iter().collect();
    order.sort_by_key(|(mac, (l, st))| {
        let name = l.as_ref().and_then(|l| l.hostname.as_ref()).map(|n| n.to_ascii_lowercase());
        (st.is_none(), name.is_none(), name, (*mac).clone())
    });
    let rows: Vec<(String, Vec<String>)> = order
        .into_iter()
        .map(|(mac, (lease, sta))| {
            let net = lease.as_ref().map(|l| l.lan.clone()).or_else(|| sta.as_ref().map(|(r, _)| r.clone())).unwrap_or_default();
            let name = lease.as_ref().and_then(|l| l.hostname.clone()).unwrap_or_else(|| "-".into());
            let connected = match sta.as_ref() {
                Some((_, st)) => format!("<span class=\"cv\">{}{}</span>", badge("online", Tone::Solid, true), esc(&st.connected_s.map(dur).unwrap_or_default())),
                None => badge("offline", Tone::Line, false),
            };
            let why = pol.access.as_ref().and_then(|a| crate::policypages::blocked_why(a, &pol.profiles, pol.tz, pol.now, mac));
            let blocked = pol.access.as_ref().is_some_and(|a| a.enforced().is_some_and(|(l, macs)| l == crate::pending::AccessList::Block && macs.iter().any(|m| m == mac)));
            let me = pol.me.as_deref() == Some(mac.as_str());
            let listed = pol.server.allow.iter().any(|m| m == mac);
            // the three dots: everything that can be done to this device, in one sheet
            let ip = lease.as_ref().map(|l| l.ip.clone()).unwrap_or_else(|| "-".into());
            let signal = sta.as_ref().and_then(|(_, s)| s.signal_dbm).map(|d| format!("{d} dBm")).unwrap_or_else(|| "-".into());
            let link = sta.as_ref().and_then(|(_, s)| s.rx_bitrate_mbps).map(|r| format!("{r:.0} Mbit/s")).unwrap_or_else(|| "-".into());
            let data = sta.as_ref().map(|(_, s)| format!("{} / {}", opt(s.rx_bytes.map(bytes)), opt(s.tx_bytes.map(bytes)))).unwrap_or_else(|| "-".into());
            let left = lease.as_ref().and_then(|l| if l.is_static { Some("fixed".into()) } else { l.expires_in.map(|e| dur(e.max(0) as u64)) }).unwrap_or_else(|| "-".into());
            // what a phone's short list leaves out
            let facts: String = [("Address", &ip), ("MAC", mac), ("Signal", &signal), ("Link", &link), ("Data in / out", &data), ("Lease left", &left)]
                .iter()
                .filter(|(_, v)| v.as_str() != "-")
                .map(|(k, v)| format!("<div><dt>{k}</dt><dd>{}</dd></div>", esc(v)))
                .collect();
            let facts = format!("<dl class=\"facts\">{facts}</dl>");
            let id = format!("dev-{}", mac.replace(':', ""));
            let shown = if name == "-" { "Unnamed device" } else { &name };
            let action = if pol.access.is_none() {
                sheets.push_str(&ui::sheet(&id, shown, "", &facts));
                ui::menu_link(&id, &format!("Details of {}", if name == "-" { mac } else { &name }))
            } else {
                let act = |to: &str, label: &str, kind: Btn, ic: &str| form(to, pol.csrf, "", &format!("{}{}", ui::hidden("mac", mac), ui::button(label, kind, Some(ic), false)));
                let mut acts = String::new();
                if listed {
                    acts.push_str(&act("/clients/server-remove", "Take off the server list", Btn::Secondary, "shield-off"));
                } else if net != "guest" {
                    acts.push_str(&act("/clients/server-allow", "Allow to reach the server", Btn::Primary, "server"));
                }
                if blocked {
                    acts.push_str(&act("/clients/unblock", "Unblock", Btn::Secondary, "check"));
                } else if !me {
                    acts.push_str(&act("/clients/block", "Block from the network", Btn::Destructive, "ban"));
                }
                let reach = match (listed, pol.server.on()) {
                    (true, true) => "It may reach the server.",
                    (true, false) => "It is on the server list, but the list is off: every device reaches the server.",
                    (false, _) if net == "guest" => "It is on the guest network. Guests can never be put on the server list.",
                    (false, true) => "It cannot reach the server.",
                    (false, false) if me_out && !me => "Every device reaches the server now. Allowing this one closes the server to all others, the device you are using too: allow your own first.",
                    (false, false) => "Every device reaches the server now. Allowing this one closes the server to all others.",
                };
                sheets.push_str(&ui::sheet(&id, shown, reach, &format!("{facts}{acts}")));
                ui::menu_link(&id, &format!("Options for {}", if name == "-" { mac } else { &name }))
            };
            let cells = vec![
                format!(
                    "<div class=\"dev-m\"><span><span class=\"dev\">{}<span>{}</span></span>{}</span>{action}</div>",
                    icon(if sta.is_some() { "smartphone" } else { "laptop" }),
                    esc(shown),
                    format!("{}{}{}", if me && pol.access.is_some() { format!(" {}", badge("this device", Tone::Plain, false)) } else { String::new() }, if listed && pol.server.on() { format!(" {}", badge("server access", Tone::Solid, false)) } else { String::new() }, why.map(|w| format!(" {}", badge(&w, Tone::Line, false))).unwrap_or_default())
                ),
                format!("<span class=\"two\">{}<small>{}</small></span>", esc(&ip), esc(mac)),
                if net.is_empty() { "-".into() } else { badge(role_label(&net), if net == "guest" { Tone::Line } else { Tone::Plain }, false) },
                connected,
                if signal == "-" { signal } else { format!("<span class=\"two\">{}<small>{}</small></span>", esc(&signal), esc(&link)) },
                match data.split_once(" / ") {
                    Some((rx, tx)) => format!("<span class=\"two\">{}<small>{}</small></span>", esc(rx), esc(tx)),
                    None => esc(&data),
                },
                esc(&left),
            ];
            (" data-row".to_string(), cells)
        })
        .collect();
    let mut out = String::new();
    for m in [missing(&s.routerd, "routerd"), missing(&s.apd, "apd")].into_iter().flatten() {
        out.push_str(&error_box(&m));
    }
    let n = rows.len();
    let _ = write!(
        out,
        "<div class=\"tiles t2\">{}</div>",
        [
            ("Devices", "monitor-smartphone", n.to_string(), "known to the router"),
            ("On Wi-Fi now", "wifi", online.to_string(), "connected right now"),
        ]
        .iter()
        .map(|(l, i, v, d)| format!("<div class=\"tile\"><span class=\"tl\">{}<span>{l}</span></span><b class=\"tv\">{}</b><small class=\"td\">{d}</small></div>", icon(i), esc(v)))
        .collect::<String>()
    );
    if pol.access.is_some() && !pol.server.on() {
        out.push_str(&ui::warn("Every device on the Wi-Fi can reach the server. Open the three dots of your own device and allow it: from then on only the devices you allow get through."));
    }
    out.push_str(&filter_box("devices", "devices"));
    let body = if rows.is_empty() {
        card(&empty("monitor-smartphone", "No devices yet", Some("Devices appear here when they get an address or join the Wi-Fi.")))
    } else {
        ui::table_html("devices", &["Name", "Address", "Network", "Connected", "Signal", "Data in / out", "Lease left"], &rows, false)
    };
    let foot = pol.access.as_ref().map(|_| "The three dots: let a device reach the server, or block it from the network. Every change rolls back by itself unless you confirm it. The whole server list: Server access. Internet times and content filters: Parental controls.");
    out.push_str(&group(&ui::count(n, "device"), &body, foot));
    out.push_str(&sheets);
    out
}

// ------------------------------------------------------------------ Wi-Fi

pub fn wifi(ap: Option<&DocumentMut>, keys: &Keys, s: &Snapshot, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let Some(doc) = ap else {
        out.push_str(&error_box("apd's config (ap.toml) is not readable; is apd installed?"));
        return out;
    };
    let ssid = edit::get_str(doc, &keys.ap_ssid).unwrap_or_default();
    let country = edit::get_str(doc, "country").unwrap_or_else(|| "-".into());
    let running = s.apd.ok().map(|a| a.aps.iter().map(|x| format!("{} on ch {} ({} MHz)", x.ssid, x.channel, x.width)).collect::<Vec<_>>().join("; "));
    out.push_str(&group("Now", &kv(&[("Country", country), ("Running", running.unwrap_or_else(|| "Wi-Fi status not available".into()))]), None));
    out.push_str(&band_section(doc, keys, s, csrf));
    out.push_str(&group("Schedule", &card(&ui::link_row("/wifi-schedule", "calendar-clock", "Wi-Fi schedule", Some("Turn the Wi-Fi off at night, the guest network for a few hours"))), None));
    let name_form = form(
        "/wifi/ssid",
        csrf,
        "card",
        &format!(
            "{}{}",
            field("Network name", &ui::input("text", "ssid", &ssid, " maxlength=\"32\" required autocomplete=\"off\""), Some("1 to 32 bytes; the Wi-Fi restarts with it, so join it again under the new name.")),
            ui::actions(&ui::button("Save name", Btn::Primary, Some("save"), false))
        ),
    );
    let pw_form = form(
        "/wifi/password",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            field("New password (8-63 characters)", &ui::password("psk", " minlength=\"8\" maxlength=\"64\" autocomplete=\"new-password\" required"), None),
            field("Repeat it", &ui::password("psk2", " autocomplete=\"new-password\" required"), None),
            ui::actions(&ui::button("Change password", Btn::Primary, Some("key-round"), false))
        ),
    );
    let _ = write!(out, "<div class=\"grid2\">{}{}</div>", group("Main network", &name_form, None), group("Main network password", &pw_form, Some("Every device has to join again with the new password.")));
    let g_on = edit::get_bool(doc, &keys.guest_enabled).unwrap_or(false);
    if let Some(u) = doc.get("guest").and_then(|g| g.get("until")).and_then(|v| v.as_integer()) {
        if g_on && u <= s.now as i64 {
            out.push_str(&warn("The guest network's time limit is over, so it stays off. Save the guest settings with \"Guest network on\" to turn it on again (without a limit), or start a new limit on the Wi-Fi schedule page."));
        } else if g_on {
            out.push_str(&note(&format!("The guest network turns off by itself in {} (Wi-Fi schedule page).", dur((u - s.now as i64).max(0) as u64))));
        }
    }
    let g_ssid = edit::get_str(doc, &keys.guest_ssid).unwrap_or_default();
    let guest_form = form(
        "/wifi/guest",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            ui::switch_row("enabled", "1", "Guest network on", Some("Internet only, kept away from your devices"), g_on),
            field("Guest network name", &ui::input("text", "ssid", &g_ssid, " maxlength=\"32\" autocomplete=\"off\""), None),
            ui::actions(&ui::button("Save guest settings", Btn::Primary, Some("save"), false))
        ),
    );
    let guest_pw = form(
        "/wifi/guest-password",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            field("New guest password", &ui::password("psk", " minlength=\"8\" maxlength=\"64\" autocomplete=\"new-password\" required"), None),
            field("Repeat it", &ui::password("psk2", " autocomplete=\"new-password\" required"), None),
            ui::actions(&ui::button("Change guest password", Btn::Primary, Some("key-round"), false))
        ),
    );
    let _ = write!(
        out,
        "<div class=\"grid2\">{}{}</div>",
        group("Guest network", &guest_form, Some("Guests get internet only: the firewall keeps them away from your devices and the router.")),
        group("Guest password", &guest_pw, None)
    );
    out
}

/// apd's preferred band from ap.toml (`bands`, absent = ["5", "2.4"]): "5" or "2.4".
pub fn preferred_band(doc: &DocumentMut, keys: &Keys) -> String {
    edit::get_str_array(doc, &keys.ap_bands).and_then(|b| b.first().cloned()).filter(|b| b == "2.4").unwrap_or_else(|| "5".into())
}

/// The band choice: 5 GHz (faster) or 2.4 GHz (range, older devices), as apd's preference order.
fn band_section(doc: &DocumentMut, keys: &Keys, s: &Snapshot, csrf: &str) -> String {
    let pref = preferred_band(doc, keys);
    let now = s.apd.ok().and_then(|a| a.aps.first()).map(|a| (a.band.clone(), a.channel, a.width));
    let detail = match &now {
        Some((b, ch, w)) => format!("Running on {} GHz, channel {ch}, {w} MHz", if b == "2.4" { "2.4" } else { b }),
        None => "Wi-Fi status not available".into(),
    };
    let inner = format!(
        "{}{}{}{}",
        row(Some("radio-tower"), "Band", Some(&detail), None),
        ui::radio_row("band", "5", "5 GHz (default)", Some("Faster; shorter range through walls"), pref == "5"),
        ui::radio_row("band", "2.4", "2.4 GHz", Some("Longer range and older devices; slower and more crowded"), pref == "2.4"),
        ui::actions(&ui::button("Save band", Btn::Primary, Some("save"), false))
    );
    group(
        "Band",
        &form("/wifi/band", csrf, "card", &inner),
        Some("The radio uses one band at a time: the main and the guest network share one channel. Saving restarts the access point, so every device reconnects after a few seconds. If the chosen band cannot start, the other one is used."),
    )
}

// ------------------------------------------------------------------ network

/// `wan`: wand's config, or Err(None) when wan.toml does not exist (wand not deployed yet: a calm
/// note), Err(Some(why)) when it exists but cannot be read.
pub fn network(wan: Result<&DocumentMut, Option<&str>>, routerd: Option<&DocumentMut>, keys: &Keys, s: &Snapshot, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    match wan {
        Ok(doc) => {
            let live: BTreeMap<String, (String, bool)> = s.wand.ok().map(|w| w.wans.iter().map(|x| (x.name.clone(), (x.state.clone(), x.active))).collect()).unwrap_or_default();
            let wans = edit::array_of_tables(doc, "wan");
            let mut c = String::from("<div class=\"card\">");
            for (i, t) in wans.iter().enumerate() {
                let name = edit::table_name(t).unwrap_or("?").to_string();
                let iface = t.get("interface").and_then(|v| v.as_str()).unwrap_or("-");
                let on = t.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                let f = |action: &str, fld: &str, val: &str, inner: &str| {
                    form(&format!("/network/{action}"), csrf, "inline", &format!("{}{}{inner}", ui::hidden("name", &name), ui::hidden(fld, val)))
                };
                let (state, active) = live.get(&name).cloned().unwrap_or_else(|| ("-".into(), false));
                let detail = format!("#{} · {iface} · {state}{}", i + 1, if active { " (active)" } else { "" });
                let right = format!(
                    "{}{}{}{}",
                    if on { badge("on", Tone::Solid, false) } else { badge("off", Tone::Line, false) },
                    f("wan-move", "dir", "up", &ui::icon_button(&format!("Move {name} up"), "chevron-up", Btn::Secondary, "")),
                    f("wan-move", "dir", "down", &ui::icon_button(&format!("Move {name} down"), "chevron-down", Btn::Secondary, "")),
                    if on {
                        f("wan-enable", "enabled", "0", &ui::button("Disable", Btn::Ghost, None, true))
                    } else {
                        f("wan-enable", "enabled", "1", &ui::button("Enable", Btn::Secondary, None, true))
                    }
                );
                c.push_str(&row_html(Some(if active { "globe" } else { "ethernet-port" }), &name, Some(&detail), &right));
            }
            if wans.is_empty() {
                c.push_str(&empty("ethernet-port", "No uplinks in wan.toml", None));
            }
            c.push_str("</div>");
            out.push_str(&group("Uplinks, in priority order (failover goes down the list)", &c, None));
        }
        Err(None) => out.push_str(&group(
            "Uplinks",
            &card(&empty("router", "NetworkManager runs the WAN", Some(&format!("{WAN_BY_NM} Uplink order and failover can be set here after that.")))),
            None,
        )),
        Err(Some(e)) => out.push_str(&error_box(&format!("wand's config (wan.toml) is not readable: {e}"))),
    }
    let wan6 = s.wand.ok().map(|w| wan6_rows(w, true)).unwrap_or_default();
    let lan6 = s.routerd.ok().map(lan6_rows).unwrap_or_default();
    if !wan6.is_empty() || !lan6.is_empty() {
        out.push_str(&group(
            "IPv6",
            &card(&format!("{wan6}{lan6}")),
            Some("Each LAN gets a /64 of the delegated prefix, or of its ULA when there is none. Hosts configure themselves (SLAAC)."),
        ));
    }
    match routerd {
        Some(doc) => {
            let cur = edit::get_str(doc, &keys.dns_upstreams)
                .or_else(|| edit::get_str_array(doc, &keys.dns_upstreams).map(|a| a.join(" ")))
                .unwrap_or_else(|| "resolv.conf".into());
            let in_use = s.routerd.ok().map(|r| r.dns.upstreams.join(", ")).unwrap_or_else(|| "-".into());
            let inner = format!(
                "{}{}{}",
                row(Some("server"), "Now in use", None, Some(if in_use.is_empty() { "-" } else { &in_use })),
                field("DNS servers", &ui::input("text", "upstreams", &cur, " autocomplete=\"off\" spellcheck=\"false\""), Some("\"resolv.conf\" follows the active uplink; or up to 4 IPv4 addresses")),
                ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
            );
            out.push_str(&group("DNS servers used by the router", &form("/network/dns", csrf, "card", &inner), None));
        }
        None => out.push_str(&error_box("routerd's config is not readable")),
    }
    out
}

// ------------------------------------------------------------------ firewall

pub fn firewall_pending(results: &[ResultRec], now: u64) -> Option<&ResultRec> {
    // results are newest first: a pending apply is only pending if no confirm came after it
    for r in results {
        if r.summary.starts_with("Confirm firewall") && r.ok {
            return None;
        }
        if let Some(d) = r.rollback_deadline {
            return (d > now && r.ok).then_some(r);
        }
    }
    None
}

/// The newest firewall change whose Confirm never came: rfw restored the firewall from before it,
/// while firewall.toml still has it (the pages show it as saved; it returns with the next firewall
/// change or boot).
pub fn firewall_lapsed(results: &[ResultRec], now: u64) -> Option<&ResultRec> {
    for r in results {
        if r.summary.starts_with("Confirm firewall") && r.ok {
            return None;
        }
        if let Some(d) = r.rollback_deadline {
            return (d <= now && r.ok).then_some(r);
        }
    }
    None
}

/// The warning for `firewall_lapsed`, with "Apply again" (rfw's rollback once more).
pub fn lapsed_card(csrf: &str, r: &ResultRec) -> String {
    let mut out = warn(&format!(
        "\"{}\" was not confirmed in time, so the firewall from before it is back. The change is still saved, and comes into force with the next firewall change or reboot. Apply it again and confirm it, or change it back.",
        r.summary
    ));
    out.push_str(&form("/firewall/reapply", csrf, "card lapsed", &format!("{}{}", ui::row(Some("refresh-cw"), "Apply the saved firewall again", Some("It rolls back again unless you confirm it."), None), ui::actions(&ui::button("Apply again", Btn::Primary, Some("refresh-cw"), false)))));
    out
}

/// Sheet ids are built from entry names ([A-Za-z0-9_-]); anything else becomes '-'.
fn sheet_id(prefix: &str, name: &str) -> String {
    format!("{prefix}-{}", name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '-' }).collect::<String>())
}

/// The firewall change waiting for Confirm: a bar at the bottom of every page, with the time left
/// (the script counts it down). `back`: the page to return to.
pub fn confirm_bar(csrf: &str, p: &ResultRec, now: u64, back: &str) -> String {
    let left = p.rollback_deadline.unwrap_or(now).saturating_sub(now);
    form(
        "/firewall/confirm",
        csrf,
        "hold",
        &format!(
            "{}<span class=\"ic solid\">{}</span><span class=\"rl\"><b>{}</b><small>Undone in <span data-left=\"{left}\">{}</span> unless you confirm</small></span>{}",
            ui::hidden("back", back),
            icon("shield-check"),
            esc(&p.summary),
            clock_left(left),
            ui::button("Confirm", Btn::Primary, None, false)
        ),
    )
}

/// "1:52", as the script writes it too.
fn clock_left(s: u64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}

/// The answer of /api/change: is it done, did it work, and the line to show. `stay`: the line stays
/// until it is read (an error, what to do after a shut down).
pub fn change_json(r: Option<&ResultRec>, now: u64) -> String {
    let Some(r) = r else { return "{\"done\":false}".into() };
    let sentence = |m: &str| {
        let mut c = m.chars();
        c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
    };
    let power = matches!(r.summary.as_str(), "Reboot" | "Shut down");
    let text = if !r.ok {
        format!("Not done: {}", r.message)
    } else if r.rollback_deadline.is_some_and(|d| d > now) {
        // the bar that comes with it says what it is
        "Applied. Confirm it to keep it.".into()
    } else if power || r.summary.starts_with("Confirm firewall") {
        sentence(&r.message)
    } else {
        format!("Done. {}", r.summary)
    };
    serde_json::json!({ "done": true, "ok": r.ok, "text": text, "stay": !r.ok || power }).to_string()
}

pub fn firewall(fw: Option<&DocumentMut>, csrf: &str, err: Option<&str>, lapsed: Option<&ResultRec>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    if let Some(l) = lapsed {
        out.push_str(&lapsed_card(csrf, l));
    }
    let Some(doc) = fw else {
        out.push_str(&error_box("rfw's config (firewall.toml) is not readable; is rfw installed?"));
        return out;
    };
    let ssh_on = edit::array_of_tables(doc, "rule").iter().any(|t| edit::table_name(t) == Some(crate::guard::SSH_RULE));
    let ssh = form(
        "/firewall/ssh",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            ui::hidden("enabled", if ssh_on { "0" } else { "1" }),
            row_html(
                Some("terminal"),
                "SSH from WAN",
                Some(if ssh_on {
                    "Allowed: the board can be managed over the uplink (needed while it is managed over the USB link or Ethernet)."
                } else {
                    "Blocked: SSH works from the Wi-Fi LAN only."
                }),
                &if ssh_on { badge("Allowed", Tone::Solid, false) } else { badge("Blocked", Tone::Line, false) }
            ),
            ui::actions(&if ssh_on { ui::button("Block SSH from WAN", Btn::Destructive, Some("lock"), false) } else { ui::button("Allow SSH from WAN", Btn::Primary, Some("terminal"), false) })
        ),
    );
    out.push_str(&group("SSH from the internet side (WAN)", &ssh, None));
    let fwds = edit::array_of_tables(doc, "redirect");
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = fwds
        .iter()
        .map(|t| {
            let g = |k: &str| t.get(k).and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_integer().map(|i| i.to_string()))).unwrap_or_else(|| "-".into());
            let name = g("name");
            let id = sheet_id("fwd", &name);
            sheets.push_str(&ui::sheet(
                &id,
                &format!("Remove the port forward {name}?"),
                &format!("Outside port {} stops reaching {}:{}.", g("src_dport"), g("dest_ip"), g("dest_port")),
                &form("/firewall/forward-del", csrf, "", &format!("{}{}", ui::hidden("name", &name), ui::button("Remove", Btn::Destructive, Some("trash-2"), false))),
            ));
            let cells = vec![
                esc(&name),
                esc(&match g("proto").as_str() {
                    "tcpudp" => "TCP and UDP".to_string(),
                    p => p.to_ascii_uppercase(),
                }),
                esc(&g("src_dport")),
                esc(&format!("{}:{}", g("dest_ip"), g("dest_port"))),
                ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true),
            ];
            (String::new(), cells)
        })
        .collect();
    let list = if rows.is_empty() {
        card(&empty("shield", "No port forwards", Some("Nothing on the WAN side reaches your devices.")))
    } else {
        ui::table_html("", &["Name", "Protocol", "Outside port", "To", ""], &rows, true)
    };
    out.push_str(&group("Port forwards (WAN to LAN)", &list, None));
    out.push_str(&sheets);
    let add = form(
        "/firewall/forward-add",
        csrf,
        "card",
        &format!(
            "{}{}{}{}{}{}",
            field("Name", &ui::input("text", "name", "", " maxlength=\"32\" required autocomplete=\"off\" placeholder=\"web\""), Some("Letters, digits, - and _")),
            field("Protocol", &ui::select("proto", &[("tcp".into(), "TCP".into(), true), ("udp".into(), "UDP".into(), false), ("tcpudp".into(), "TCP and UDP".into(), false)]), None),
            field("Outside port", &ui::input("number", "src_dport", "", " min=\"1\" max=\"65535\" required inputmode=\"numeric\""), None),
            field("To device (LAN IP)", &ui::input("text", "dest_ip", "", " required inputmode=\"decimal\" autocomplete=\"off\" placeholder=\"10.42.0.50\""), None),
            field("Device port", &ui::input("number", "dest_port", "", " min=\"1\" max=\"65535\" required inputmode=\"numeric\""), None),
            ui::actions(&ui::button("Add port forward", Btn::Primary, Some("plus"), false))
        ),
    );
    out.push_str(&group("Add a port forward", &add, Some("Every firewall change rolls back by itself unless you press Confirm after it, so a mistake cannot lock you out.")));
    out
}

// ------------------------------------------------------------------ DNS blocking

pub fn dns(routerd: Option<&DocumentMut>, keys: &Keys, s: &Snapshot, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let Some(doc) = routerd else {
        out.push_str(&error_box("routerd's config is not readable"));
        return out;
    };
    // routerd: [dns.blocking] enabled + optional lans list (absent = every LAN)
    let enabled = edit::get_bool(doc, &keys.adblock_enabled).unwrap_or(false);
    let lans = edit::get_str_array(doc, &keys.adblock_lans);
    let on_for = |name: &str| enabled && lans.as_ref().is_none_or(|l| l.iter().any(|x| x == name));
    let (lan, guest) = (on_for("lan"), on_for("guest"));
    let stats = s
        .routerd
        .ok()
        .map(|r| format!("{} queries blocked so far; {} domains on the block lists", r.dns.blocked, r.dns.blocklist_domains))
        .unwrap_or_else(|| "routerd status not available".into());
    let toggles = form(
        "/dns/adblock",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            ui::switch_row("lan", "1", "Block on the main network", None, lan),
            ui::switch_row("guest", "1", "Block on the guest network", None, guest),
            ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
        ),
    );
    out.push_str(&group("Blocking ads and malware by name", &toggles, Some(&stats)));
    let allow = edit::get_str_array(doc, &keys.adblock_allow).unwrap_or_default().join("\n");
    let deny = edit::get_str_array(doc, &keys.adblock_deny).unwrap_or_default().join("\n");
    let lists = form(
        "/dns/lists",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            field("Never block", &format!("<textarea name=\"allow\" spellcheck=\"false\" autocapitalize=\"off\">{}</textarea>", esc(&allow)), None),
            field("Always block", &format!("<textarea name=\"deny\" spellcheck=\"false\" autocapitalize=\"off\">{}</textarea>", esc(&deny)), None),
            ui::actions(&ui::button("Save lists", Btn::Primary, Some("save"), false))
        ),
    );
    out.push_str(&group("Your own lists (one domain per line)", &lists, Some("Blank lines and # comments are ignored; at most 1000 domains per list.")));
    out
}

// ------------------------------------------------------------------ VPN

pub fn vpn(s: &Snapshot) -> String {
    let mut out = String::new();
    match &s.wgd {
        Loaded::Ok(w, _) => {
            out.push_str(&group(
                "WireGuard server",
                &kv(&[("Interface", w.interface.clone()), ("Address", w.address.clone()), ("Listen port", w.listen_port.to_string()), ("Public key", w.public_key.clone())]),
                None,
            ));
            let rows: Vec<Vec<String>> = w
                .peers
                .iter()
                .map(|p| {
                    vec![
                        p.name.clone(),
                        p.allowed_ips.join(", "),
                        p.endpoint.clone().unwrap_or_else(|| "-".into()),
                        p.last_handshake_s.map(|h| format!("{} ago", dur(h))).unwrap_or_else(|| "never".into()),
                        format!("{} / {}", bytes(p.rx_bytes), bytes(p.tx_bytes)),
                    ]
                })
                .collect();
            let peers = if rows.is_empty() { card(&empty("globe-lock", "No peers yet", Some("Add one on the board, see below."))) } else { table(&["Name", "Addresses", "Last seen from", "Handshake", "Data in / out"], &rows) };
            out.push_str(&group("Peers", &peers, None));
        }
        other => out.push_str(&error_box(&missing(other, "wgd").unwrap_or_default())),
    }
    out.push_str(&group(
        "Adding a device",
        &card(&format!(
            "<div class=\"row\"><span class=\"ic\">{}</span><span class=\"rl\"><b>On the board: <code>sudo wgd peer add NAME</code></b><small>It prints the device's WireGuard config (and a QR code) to import into the WireGuard app.</small></span></div>",
            icon("square-terminal")
        )),
        None,
    ));
    out
}

// ------------------------------------------------------------------ system

pub fn system(s: &Snapshot, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    fn fresh<T>(l: &Loaded<T>, updated: Option<u64>, now: u64) -> String {
        match l {
            Loaded::Missing => "not running (no status file)".into(),
            Loaded::Bad(e) => format!("status unreadable: {e}"),
            Loaded::Ok(_, mtime) => match status::freshness(updated.or(*mtime).unwrap_or(0), now) {
                Ok(()) => "running".into(),
                Err(age) => format!("stale: last update {} ago", dur(age)),
            },
        }
    }
    let now = s.now;
    let services = [
        ("wifi", "Wi-Fi (apd)", fresh(&s.apd, s.apd.ok().map(|a| a.updated), now)),
        ("server", "DHCP and DNS (routerd)", fresh(&s.routerd, s.routerd.ok().map(|r| r.updated), now)),
        ("network", "Uplinks and clock (wand)", fresh(&s.wand, None, now)),
        ("globe-lock", "VPN (wgd)", fresh(&s.wgd, s.wgd.ok().map(|w| w.updated), now)),
        ("thermometer", "Temperature alerts (alertd)", alertd(&s.alertd, now).map(|_| "running".to_string()).unwrap_or_else(|e| e)),
    ];
    let mut c = String::from("<div class=\"card\">");
    for (ic, name, state) in &services {
        let tag = if state == "running" { badge("running", Tone::Solid, true) } else { badge("stopped", Tone::Line, false) };
        c.push_str(&row_html(Some(ic), name, Some(state), &tag));
    }
    c.push_str("</div>");
    out.push_str(&group("Services", &c, None));
    if let Ok(a) = alertd(&s.alertd, now) {
        let zone = a.zone.as_deref().map(|z| format!(" ({})", clip(z, 40))).unwrap_or_default();
        let mut items = vec![
            ("Now", a.temperature_c.map(|c| format!("{}{zone}", celsius(c))).unwrap_or_else(|| "-".into())),
            ("Alert above", a.threshold_c.map(|t| format!("{} °C", chart::num(t))).unwrap_or_else(|| "-".into())),
            ("State", alert_state(a, now)),
        ];
        items.extend(a.channels().into_iter().map(|(n, st)| (n, clip(st, 100))));
        items.push(("Last alert", a.last_alert.map(|t| format!("{} ago", dur(now.saturating_sub(t)))).unwrap_or_else(|| "none yet".into())));
        out.push_str(&group("Temperature alerts", &kv(&items), None));
    }
    let temps = if s.sys.temps.is_empty() {
        card(&empty("thermometer", "No thermal sensors", None))
    } else {
        let mut c = String::from("<div class=\"card\">");
        for (k, t) in &s.sys.temps {
            c.push_str(&row_html(
                Some("thermometer"),
                k,
                None,
                &format!("<span class=\"meter\">{}<small>{}</small></span>", ui::progress(*t, 100.0, k, None), esc(&format!("{t:.1} °C"))),
            ));
        }
        c.push_str("</div>");
        c
    };
    out.push_str(&group("Temperatures", &temps, None));
    let reboot = form("/system/reboot", csrf, "", &format!("{}{}", ui::hidden("confirm", "yes"), ui::button("Reboot now", Btn::Destructive, Some("power"), false)));
    out.push_str(&group(
        "Reboot",
        &card(&format!(
            "{}{}",
            row(Some("rotate-ccw"), "Reboot the router", Some("Wi-Fi and the internet are gone for about a minute."), None),
            ui::actions(&ui::sheet_link("reboot", "Reboot", Btn::Destructive, Some("power"), false))
        )),
        None,
    ));
    out.push_str(&ui::sheet("reboot", "Reboot the router now?", "Every device loses Wi-Fi and the internet until the router is back, in about a minute.", &reboot));
    let off = form(
        "/system/poweroff",
        csrf,
        "",
        &format!(
            "{}{}",
            field("Type \"shut down\" to confirm", &ui::input("text", "confirm", "", " required autocomplete=\"off\" spellcheck=\"false\" pattern=\"shut down\""), None),
            ui::actions(&ui::button("Shut down", Btn::Destructive, Some("power"), false))
        ),
    );
    out.push_str(&group(
        "Shut down",
        &card(&format!(
            "{}{}",
            row(Some("power"), "Shut the router down", Some("Stops it safely, so that you can unplug it. Be at the router: pull its USB-C cable while the infinity symbol plays on its lights, otherwise it starts again by itself."), None),
            ui::actions(&ui::sheet_link("poweroff", "Shut down", Btn::Destructive, Some("power"), false))
        )),
        None,
    ));
    out.push_str(&ui::sheet("poweroff", "Shut the router down?", "Wi-Fi, the internet and this page stop. Pull the router's USB-C cable while the infinity symbol plays on its lights, otherwise it starts again by itself. Plug it in again to start it.", &off));
    out
}

// ------------------------------------------------------------------ statistics

fn zone_order(z: Option<&str>) -> u8 {
    match z {
        Some("wan") => 0,
        Some("lan") => 1,
        Some("guest") => 2,
        Some("vpn") => 3,
        _ => 4,
    }
}

fn rate_bits(bytes_per_s: Option<f64>) -> String {
    bytes_per_s.map(|b| chart::bits(b * 8.0)).unwrap_or_else(|| "-".into())
}

/// Down = what the router sent to the device, up = what it received from it.
fn device_rows(rows: &[TrafficRow], wifi: bool) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| {
            let mut v = vec![r.name.clone().unwrap_or_else(|| "-".into())];
            if wifi {
                v.push(r.ip.clone().unwrap_or_else(|| "-".into()));
                v.push(r.key.clone());
                v.push(r.net.clone());
                v.push(if r.online { r.signal.map(|d| format!("{d} dBm")).unwrap_or_else(|| "-".into()) } else { "offline".into() });
            } else {
                let short: String = r.key.chars().take(10).collect();
                v.push(format!("{short}…"));
            }
            v.push(rate_bits(r.rate.map(|x| x.1)));
            v.push(rate_bits(r.rate.map(|x| x.0)));
            v.push(bytes(r.total.1));
            v.push(bytes(r.total.0));
            v
        })
        .collect()
}

pub fn stats(st: &Stats, enabled: bool, range: Range, now: u64) -> String {
    let mut out = String::new();
    if !enabled {
        out.push_str(&card(&empty("chart-line", "Statistics are off", Some("[stats] enabled = false in /etc/rustino/rweb.toml."))));
        return out;
    }
    let items: Vec<(String, &str, bool)> = Range::ALL.iter().map(|r| (format!("/stats?range={}", r.key()), r.label(), *r == range)).collect();
    let _ = write!(out, "<div class=\"grp\">{}</div>", ui::segmented("Time range", &items));
    let live = st.live();
    let (span, gap) = (range.span(), st.step(range) * 5 / 2);
    let chart = |title: &str, unit: Unit, lines: &[Line]| {
        format!("<div class=\"chart-c\"><h3>{}</h3>{}</div>", esc(title), chart::svg(title, unit, now, span, gap, lines))
    };
    let val = |v: Option<f64>, unit: Unit| v.map(|v| chart::value(v, unit)).unwrap_or_else(|| "-".into());

    // now
    let mem_now = match (live.mem_used_mb, live.mem_total_mb) {
        (Some(_), Some(t)) => format!("of {t:.0} MB"),
        _ => "-".into(),
    };
    let mem_p = match (live.mem_used_mb, live.mem_total_mb) {
        (Some(u), Some(t)) if t > 0.0 => Some(u * 100.0 / t),
        _ => None,
    };
    let now_tiles = [
        Tile { label: "CPU", icon: "cpu", value: val(live.cpu_pct, Unit::Percent), detail: format!("load {}", live.load1.map(|l| format!("{l:.2}")).unwrap_or_else(|| "-".into())), hot: false, live: None, extra: ui::progress(live.cpu_pct.unwrap_or(0.0), 100.0, "CPU", None) },
        Tile { label: "Memory", icon: "memory-stick", value: val(live.mem_used_mb, Unit::MegaBytes), detail: mem_now, hot: false, live: None, extra: ui::progress(mem_p.unwrap_or(0.0), 100.0, "Memory", None) },
        Tile { label: "Temperature", icon: "thermometer", value: val(live.temp_max, Unit::Celsius), detail: "hottest sensor".into(), hot: false, live: None, extra: String::new() },
        Tile {
            label: "DNS queries",
            icon: "globe",
            value: live.dns.map(|d| chart::value(d.qps, Unit::PerSecond)).unwrap_or_else(|| "-".into()),
            detail: live.dns.map(|d| format!("{} blocked", chart::value(d.blocked_ps, Unit::PerSecond))).unwrap_or_else(|| "no counters yet".into()),
            hot: false,
            live: None,
            extra: String::new(),
        },
    ];
    out.push_str(&tiles(&now_tiles));

    // interfaces: a table of now, then a chart each
    let mut t = String::from(
        "<div class=\"card tw stack\"><table><thead><tr><th scope=\"col\">Interface</th><th scope=\"col\">Network</th><th scope=\"col\">Received now</th><th scope=\"col\">Sent now</th>\
<th scope=\"col\">Packets in / out</th><th scope=\"col\">Errors</th><th scope=\"col\">Dropped</th><th scope=\"col\">Since it came up (in / out)</th></tr></thead><tbody>",
    );
    for i in &live.ifaces {
        let active = live.wan.as_deref() == Some(i.name.as_str());
        let attr = |k: &str, v: Option<f64>| v.map(|v| format!(" data-{k}-bps=\"{}\"", v.round() as u64)).unwrap_or_default();
        let pps = match (i.rx_pps, i.tx_pps) {
            (Some(a), Some(b)) => format!("{} / {} per s", chart::num(a), chart::num(b)),
            _ => "-".into(),
        };
        let _ = write!(
            t,
            "<tr id=\"if-{n}\"{}{}><td data-label=\"Interface\">{n}</td><td data-label=\"Network\">{}</td><td data-label=\"Received now\">{}</td><td data-label=\"Sent now\">{}</td>\
<td data-label=\"Packets in / out\">{}</td><td data-label=\"Errors\">{}</td><td data-label=\"Dropped\">{}</td><td data-label=\"Since it came up\">{}</td></tr>",
            attr("rx", i.rx_bps),
            attr("tx", i.tx_bps),
            if active { badge("wan (active)", Tone::Solid, true) } else { badge(i.zone, Tone::Plain, false) },
            esc(&val(i.rx_bps, Unit::Bits)),
            esc(&val(i.tx_bps, Unit::Bits)),
            esc(&pps),
            i.errors,
            i.dropped,
            esc(&format!("{} / {}", bytes(i.rx_bytes), bytes(i.tx_bytes))),
            n = esc(&i.name),
        );
    }
    t.push_str("</tbody></table>");
    if live.ifaces.is_empty() {
        t.push_str(&empty("ethernet-port", "No interface yet", Some("none of wlan0, wlan0g, usb0, enx*, wg0 is up (yet)")));
    }
    t.push_str("</div>");
    let mut names = st.chart_ifaces(range);
    names.sort_by_key(|n| (zone_order(sample::zone(n)), n.clone()));
    let mut charts = String::new();
    for n in &names {
        let active = if live.wan.as_deref() == Some(n.as_str()) { " (active uplink)" } else { "" };
        let title = format!("{} · {n}{active}", sample::zone(n).unwrap_or("?"));
        let lines = [
            Line { label: "received", color: chart::SERIES1, points: st.series(range, &format!("{n}.rx")) },
            Line { label: "sent", color: chart::SERIES2, points: st.series(range, &format!("{n}.tx")) },
        ];
        charts.push_str(&chart(&title, Unit::Bits, &lines));
    }
    if !charts.is_empty() {
        let _ = write!(t, "<div class=\"card charts\">{charts}</div>");
    }
    out.push_str(&group_with_gap(
        &format!("Traffic, last {}", range.label()),
        &t,
        Some("From the router's side: on wlan0 and wlan0g \"sent\" is what your devices download; on the uplink \"received\" is the download."),
    ));

    // system
    let mut sys = String::new();
    sys.push_str(&chart("CPU busy", Unit::Percent, &[Line { label: "CPU", color: chart::SERIES1, points: st.series(range, "cpu") }]));
    sys.push_str(&chart(
        "Memory",
        Unit::MegaBytes,
        &[
            Line { label: "used", color: chart::SERIES1, points: st.series(range, "mem_used") },
            Line { label: "available", color: chart::SERIES2, points: st.series(range, "mem_avail") },
        ],
    ));
    sys.push_str(&chart("Temperature (hottest sensor)", Unit::Celsius, &[Line { label: "temperature", color: chart::SERIES1, points: st.series(range, "temp") }]));
    let mem_line = match (live.mem_used_mb, live.mem_total_mb, live.mem_avail_mb) {
        (Some(u), Some(t), Some(a)) => format!("{u:.0} MB used of {t:.0} MB ({a:.0} MB available)"),
        _ => "-".into(),
    };
    let sys_kv = kv(&[
        ("CPU now", val(live.cpu_pct, Unit::Percent)),
        ("Load (1 min)", live.load1.map(|l| format!("{l:.2}")).unwrap_or_else(|| "-".into())),
        ("Memory", mem_line),
        ("Hottest sensor", val(live.temp_max, Unit::Celsius)),
    ]);
    out.push_str(&group_with_gap("System", &format!("{sys_kv}<div class=\"card charts\">{sys}</div>"), None));

    // DNS (routerd's counters)
    let dns_kv = match live.dns {
        Some(d) => kv(&[
            ("Queries now", val(Some(d.qps), Unit::PerSecond)),
            ("Answered from the cache", val(d.hit_pct, Unit::Percent)),
            ("Blocked now", val(Some(d.blocked_ps), Unit::PerSecond)),
            ("Cache entries", live.dns_cache_entries.map(|c| c.to_string()).unwrap_or_else(|| "-".into())),
        ]),
        None => note("routerd's DNS counters are not available right now (no fresh status file yet)."),
    };
    let mut dns = chart(
        "DNS queries",
        Unit::PerSecond,
        &[
            Line { label: "queries", color: chart::SERIES1, points: st.series(range, "dns_q") },
            Line { label: "blocked", color: chart::SERIES2, points: st.series(range, "dns_blocked") },
        ],
    );
    dns.push_str(&chart("DNS cache hits", Unit::Percent, &[Line { label: "hits", color: chart::SERIES1, points: st.series(range, "dns_hit") }]));
    out.push_str(&group_with_gap("DNS", &format!("{dns_kv}<div class=\"card charts\">{dns}</div>"), None));

    // devices
    let clients = st.clients(now);
    let online = clients.iter().filter(|c| c.online).count();
    out.push_str(&group(
        &format!("Wi-Fi devices: {online} connected, by traffic in the last 24 h"),
        &table(&["Name", "IP", "MAC", "Network", "Signal", "Down now", "Up now", "Down 24 h", "Up 24 h"], &device_rows(&clients, true)),
        Some(&format!("A device stays listed for 24 h after it leaves; at most {} are kept.", crate::stats::MAX_CLIENTS)),
    ));
    let peers = st.peers(now);
    if !peers.is_empty() {
        out.push_str(&group("VPN peers, by traffic in the last 24 h", &table(&["Name", "Key", "Down now", "Up now", "Down 24 h", "Up 24 h"], &device_rows(&peers, false)), None));
    }
    out.push_str(&note(&format!(
        "Sampled every {} s. Kept: 10 min of samples, 24 h of 1-minute means, 30 days of hourly means; saved every 15 min and when rweb stops.",
        st.interval_s()
    )));
    out
}

/// A group whose body is several cards (a gap between them).
fn group_with_gap(title: &str, inner: &str, foot: Option<&str>) -> String {
    group(title, &format!("<div class=\"stackc\">{inner}</div>"), foot)
}

// ------------------------------------------------------------------ changes

pub fn changes(queued: &[String], results: &[ResultRec], now: u64) -> String {
    let mut out = String::new();
    if !queued.is_empty() {
        out.push_str(&note(&format!("{} waiting to be applied.", ui::count(queued.len(), "change"))));
    }
    let body = if results.is_empty() {
        card(&empty("history", "No changes yet", Some("Changes made on these pages are listed here with their result.")))
    } else {
        let mut c = String::from("<div class=\"card\">");
        for r in results {
            let when = format!("{} ago", dur(now.saturating_sub(r.finished)));
            let tag = if r.ok { badge("done", Tone::Plain, false) } else { badge("FAILED", Tone::Solid, false) };
            c.push_str(&format!(
                "<div class=\"row\"><span class=\"ic{}\">{}</span><span class=\"rl\"><b>{}</b>{}</span><span class=\"rv\">{tag}<small>{}</small></span></div>",
                if r.ok { "" } else { " solid" },
                icon(if r.ok { "check" } else { "x" }),
                esc(&r.summary),
                // what went wrong is always shown; what was written where, only when asked for
                if r.ok { format!("<details class=\"more\"><summary>Details</summary><small>{}</small></details>", esc(&r.message)) } else { format!("<small>{}</small>", esc(&r.message)) },
                esc(&when)
            ));
        }
        c.push_str("</div>");
        c
    };
    out.push_str(&group("Recent changes", &body, None));
    out
}

// ------------------------------------------------------------------ more (phones), login, first run

pub fn more(csrf: &str, theme: html::Theme) -> String {
    let mut out = String::new();
    let mut groups: Vec<&str> = Vec::new();
    for n in html::NAV.iter().filter(|n| !n.tab) {
        if !groups.contains(&n.group) {
            groups.push(n.group);
        }
    }
    for g in groups {
        let mut c = String::from("<div class=\"card\">");
        for n in html::NAV.iter().filter(|n| !n.tab && n.group == g) {
            c.push_str(&ui::link_row(n.href, n.icon, n.label, Some(html::nav_detail(n.href))));
        }
        c.push_str("</div>");
        out.push_str(&group(g, &c, None));
    }
    out.push_str(&group(
        "Appearance",
        &card(&format!("<div class=\"row\"><span class=\"ic\">{}</span><span class=\"rl\"><b>Theme</b><small>Automatic follows the system</small></span><span class=\"rv\">{}</span></div>", icon("palette"), html::theme_form(csrf, theme, "/more"))),
        None,
    ));
    out.push_str(&group(
        "Session",
        &form("/logout", csrf, "card", &format!("{}{}", row(Some("lock"), "Logged in", Some("Sessions end after 30 min without a request."), None), ui::actions(&ui::button("Log out", Btn::Secondary, Some("log-out"), false)))),
        None,
    ));
    out
}

pub fn login(err: Option<&str>) -> String {
    format!(
        "{}<form method=\"post\" action=\"/login\" class=\"card login\"><label class=\"fld\" for=\"pw\"><span>Password</span>\
<span class=\"pw\"><input id=\"pw\" type=\"password\" name=\"password\" autocomplete=\"current-password\" autofocus required>\
<button type=\"button\" class=\"reveal\" hidden aria-label=\"Show password\">{}</button></span></label>{}</form>\
<p class=\"grp-f\">{} Local network only. Five wrong passwords lock this device out for a while.</p>",
        err.map(error_box).unwrap_or_default(),
        icon("eye"),
        ui::actions(&ui::button("Log in", Btn::Primary, Some("log-in"), false)),
        icon("lock")
    )
}

pub fn setup() -> String {
    card(&format!(
        "{}{}{}",
        row(Some("info"), "No admin password is set yet", Some("On the board, run:"), None),
        format_args!("<div class=\"row\"><span class=\"ic\">{}</span><span class=\"rl\"><b><code>sudo rweb passwd</code></b><small>at least 10 characters</small></span></div>", icon("square-terminal")),
        format_args!("<div class=\"row\"><span class=\"ic\">{}</span><span class=\"rl\"><b>then <code>sudo systemctl restart rweb</code> and reload this page.</b></span></div>", icon("refresh-cw"))
    ))
}

// ------------------------------------------------------------------ components (a visual test page)

pub fn components(csrf: &str) -> String {
    let mut o = String::new();
    o.push_str(&ui::note("Every component of these pages, with made-up values. Buttons here go nowhere (their forms post to /ui/demo, which only redirects back)."));
    let demo = |inner: &str| form("/ui/demo", csrf, "inline", inner);
    o.push_str(&group(
        "Buttons",
        &card(&format!(
            "<div class=\"acts start\">{}{}{}{}{}{}</div><div class=\"acts start\">{}{}{}<button class=\"btn btn-p\" disabled><span>Disabled</span></button><button class=\"btn busy\" aria-busy=\"true\"><span>Loading</span></button></div>",
            demo(&ui::button("Primary", Btn::Primary, Some("check"), false)),
            demo(&ui::button("Secondary", Btn::Secondary, Some("settings-2"), false)),
            demo(&ui::button("Destructive", Btn::Destructive, Some("trash-2"), false)),
            demo(&ui::button("Ghost", Btn::Ghost, Some("eye"), false)),
            demo(&ui::icon_button("Refresh", "refresh-cw", Btn::Secondary, "")),
            demo(&ui::icon_button("Add", "plus", Btn::Primary, "")),
            demo(&ui::button("Small", Btn::Primary, None, true)),
            demo(&ui::button("Small", Btn::Secondary, None, true)),
            demo(&ui::button("Small", Btn::Ghost, Some("x"), true)),
        )),
        Some("Pressed: scale; busy: a spinner after submit (with the script)."),
    ));
    o.push_str(&group(
        "Fields, switch, select, stepper",
        &form(
            "/ui/demo",
            csrf,
            "card",
            &format!(
                "{}{}{}{}{}{}{}",
                field("Text field", &ui::input("text", "t", "OSSC", " autocomplete=\"off\""), Some("Help text under a field.")),
                field("Password", &ui::password("p", " autocomplete=\"off\""), None),
                field("Select", &ui::select("s", &[("a".into(), "First".into(), true), ("b".into(), "Second".into(), false)]), None),
                field("Stepper", &ui::stepper("n", 5, 0, 10), Some("The buttons need the script; the field works without it.")),
                ui::switch_row("on", "1", "A switch, on", Some("With a detail line"), true),
                ui::switch_row("off", "1", "A switch, off", None, false),
                ui::actions(&format!("{}{}", ui::link_button("/ui", "Cancel", Btn::Ghost, None, false), ui::button("Save", Btn::Primary, Some("save"), false)))
            ),
        ),
        None,
    ));
    o.push_str(&group(
        "Radio rows, file field",
        &form(
            "/ui/demo",
            csrf,
            "card",
            &format!(
                "{}{}{}{}",
                ui::radio_row("r", "a", "A choice, chosen", Some("With a detail line"), true),
                ui::radio_row("r", "b", "Another choice", None, false),
                field("File", &ui::file_input("f", ".json", ""), Some("The restore upload uses it (in a multipart form).")),
                ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
            ),
        ),
        None,
    ));
    o.push_str(&group(
        "Program output, running",
        &card(&format!(
            "{}{}{}",
            row_html(Some("activity"), "Ping example.com", Some("running for 2 s"), &badge("Running", Tone::Solid, true)),
            ui::busy_bar("Ping is running"),
            ui::output("PING 93.184.215.14 (93.184.215.14) 56(84) bytes of data.\n64 bytes from 93.184.215.14: icmp_seq=1 ttl=57 time=12.3 ms")
        )),
        Some("The Diagnostics page; the bar moves while something runs (still with reduced motion: then it stands)."),
    ));
    let seg: Vec<(String, &str, bool)> = vec![("/ui".into(), "10 min", true), ("/ui?b".into(), "24 h", false), ("/ui?c".into(), "30 days", false)];
    o.push_str(&group(
        "Segmented control, badges",
        &card(&format!(
            "<div class=\"acts start\">{}</div><div class=\"acts start\">{}{}{}{}{}</div>",
            ui::segmented("Demo range", &seg),
            badge("Online", Tone::Solid, true),
            badge("Offline", Tone::Line, false),
            badge("Guest", Tone::Line, false),
            badge("Hot", Tone::Solid, false),
            badge("3 devices", Tone::Plain, false)
        )),
        None,
    ));
    o.push_str(&tiles(&[
        Tile { label: "Download", icon: "arrow-down-to-line", value: "12.3 Mbit/s".into(), detail: "usb0".into(), hot: false, live: None, extra: chart::spark(&(0..30u64).map(|i| (1000 + i * 20, ((i * 7) % 11) as f32)).collect::<Vec<_>>(), 1600, 600, true) },
        Tile { label: "Devices", icon: "smartphone", value: "7".into(), detail: "ardn5 · guests".into(), hot: false, live: None, extra: String::new() },
        Tile { label: "Temperature", icon: "thermometer", value: "47.2 °C".into(), detail: "hot for 3 min".into(), hot: true, live: None, extra: ui::progress(47.2, 45.0, "Temperature", None) },
        Tile { label: "Memory", icon: "memory-stick", value: "1210 MB".into(), detail: "of 3668 MB".into(), hot: false, live: None, extra: ui::progress(33.0, 100.0, "Memory", None) },
    ]));
    o.push_str(&group(
        "Rows, rings, progress",
        &card(&format!(
            "{}{}{}{}",
            row_html(Some("cpu"), "Ring", Some("CPU busy"), &ui::ring(Some(42.0), "CPU", "42 %", None)),
            row_html(Some("memory-stick"), "Progress", None, &format!("<span class=\"meter\">{}<small>66 %</small></span>", ui::progress(66.0, 100.0, "demo", None))),
            ui::link_row("/ui", "settings-2", "A link row", Some("With a detail and a chevron")),
            row(Some("hash"), "A value row", None, Some("value"))
        )),
        None,
    ));
    o.push_str(&group("Key and value", &kv(&[("Interface", "wg0".into()), ("Listen port", "51820".into())]), None));
    o.push_str(&group("Table (a list on phones)", &table(&["Name", "IP", "MAC"], &[vec!["phone".into(), "10.42.0.105".into(), "aa:bb:cc:dd:ee:01".into()], vec!["laptop".into(), "10.42.0.106".into(), "aa:bb:cc:dd:ee:02".into()]]), None));
    o.push_str(&group("Empty state", &card(&empty("inbox", "Nothing here yet", Some("An empty list says what would appear and how."))), None));
    o.push_str(&group(
        "Skeleton",
        &card(&format!("<div class=\"row\"><span class=\"rl\">{}{}{}</span></div>", ui::skeleton("w80"), ui::skeleton("w60"), ui::skeleton("tall"))),
        None,
    ));
    o.push_str(&ui::note("An information banner."));
    o.push_str(&warn("A warning banner."));
    o.push_str(&error_box("An error banner."));
    o.push_str(&ui::toast("A toast (the status line after a redirect).", Some(("/changes", "Changes"))));
    let chart_demo: Vec<(u64, f32)> = (0..120u64).map(|i| (10_000 + i * 5, (20.0 + 15.0 * ((i as f32) / 9.0).sin()).max(0.0))).collect();
    let chart_demo2: Vec<(u64, f32)> = chart_demo.iter().map(|(t, v)| (*t, v * 0.4)).collect();
    o.push_str(&group(
        "Chart",
        &card(&format!(
            "<div class=\"chart-c\"><h3>Traffic</h3>{}</div>",
            chart::svg(
                "Demo traffic",
                Unit::Bits,
                10_600,
                600,
                12,
                &[Line { label: "received", color: chart::SERIES1, points: chart_demo.iter().map(|(t, v)| (*t, v * 1e5)).collect() }, Line { label: "sent", color: chart::SERIES2, points: chart_demo2.iter().map(|(t, v)| (*t, v * 1e5)).collect() }]
            )
        )),
        None,
    ));
    o.push_str(&group(
        "Confirmation sheet",
        &card(&ui::actions(&ui::sheet_link("demo", "Open the sheet", Btn::Destructive, Some("trash-2"), false))),
        Some("Opens without the script (:target); Escape closes it with the script."),
    ));
    o.push_str(&ui::sheet("demo", "Remove the demo?", "A confirmation sheet: the destructive action is inside it.", &demo(&ui::button("Remove", Btn::Destructive, Some("trash-2"), false))));
    o
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::status::{Ap, Lease, Station, Wan};

    pub const HOSTILE: [&str; 6] = [
        "<script>alert(1)</script>",
        "\"><img src=x onerror=alert(1)>",
        "'><svg/onload=alert(1)>",
        "</textarea><script>x</script>",
        "a&b<c>d\"e'f",
        "javascript:alert(1)//<b>",
    ];

    pub fn hostile_snapshot(h: &str) -> Snapshot {
        let st = Station { mac: h.into(), signal_dbm: Some(-50), connected_s: Some(5), ..Default::default() };
        Snapshot {
            now: 1000,
            host: h.into(),
            sys: System { temps: vec![(h.into(), 40.0)], ..Default::default() },
            routerd: Loaded::Ok(
                RouterdStatus {
                    lans: vec![crate::status::Lan {
                        name: h.into(),
                        interface: h.into(),
                        address: h.into(),
                        ipv6: Some(crate::status::LanV6 {
                            addresses: vec![h.into()],
                            prefixes: vec![
                                crate::status::LanPrefix { prefix: h.into(), source: h.into(), preferred_s: 1, valid_s: 2, deprecated: false },
                                crate::status::LanPrefix { prefix: h.into(), source: h.into(), preferred_s: 0, valid_s: 2, deprecated: true },
                            ],
                            router_lifetime: 1800,
                        }),
                    }],
                    leases: vec![Lease { lan: h.into(), ip: h.into(), mac: h.into(), hostname: Some(h.into()), ..Default::default() }],
                    dns: crate::status::DnsStats { upstreams: vec![h.into()], adblock: true, ..Default::default() },
                    ipv6: Some(crate::status::RouterdV6 { ula: Some(h.into()), delegated: Some(h.into()), wan_default_route: true }),
                    ..Default::default()
                },
                Some(1000),
            ),
            apd: Loaded::Ok(ApdStatus { country: h.into(), aps: vec![Ap { role: h.into(), ssid: h.into(), band: h.into(), clients: vec![st], ..Default::default() }], ..Default::default() }, Some(1000)),
            wand: Loaded::Ok(
                WandState {
                    active: Some(h.into()),
                    wans: vec![Wan {
                        name: h.into(),
                        state: "bound".into(),
                        healthy: true,
                        interface: Some(h.into()),
                        address: Some(h.into()),
                        ipv6: Some(crate::status::WanV6 {
                            dhcp6: Some(h.into()),
                            addresses: vec![h.into()],
                            delegated: vec![crate::status::Delegated6 { prefix: h.into(), preferred_s: 1, valid_s: 2 }],
                            dns: vec![h.into()],
                            router: Some(h.into()),
                        }),
                        ..Default::default()
                    }],
                    ipv6: Some(crate::status::WandV6 {
                        uplink: Some(h.into()),
                        delegated: vec![crate::status::Delegated6 { prefix: h.into(), preferred_s: 1, valid_s: 2 }],
                        default_route: true,
                        dns: vec![h.into()],
                    }),
                    ..Default::default()
                },
                Some(1000),
            ),
            wgd: Loaded::Ok(
                WgdStatus { interface: h.into(), public_key: h.into(), peers: vec![crate::status::Peer { name: h.into(), endpoint: Some(h.into()), allowed_ips: vec![h.into()], ..Default::default() }], ..Default::default() },
                Some(1000),
            ),
            wan_now: Some(WanNow { iface: h.into(), down_bps: 1e6, up_bps: 2e5 }),
            alertd: Loaded::Ok(
                AlertdStatus {
                    updated: Some(1000),
                    temperature_c: Some(47.2),
                    zone: Some(h.into()),
                    threshold_c: Some(45.0),
                    state: Some("hot".into()),
                    hot_since: Some(820),
                    last_alert: Some(880),
                    telegram: Some(format!("error: {h}")),
                    discord: Some(format!("error: {h}")),
                    ..Default::default()
                },
                Some(1000),
            ),
            cpu_pct: Some(12.5),
            uplink_if: Some(h.into()),
            spark: Sparks { down: vec![(900, 1.0), (950, 2.0)], up: vec![] },
        }
    }

    /// The hostile value must never appear raw (only escaped), and no tag or attribute breakout
    /// it carries may survive. Escaped text that merely contains "onerror=" is harmless. The
    /// page's own <svg> elements (icons, charts) are checked by tag shape, not by count.
    pub fn assert_clean(html: &str, h: &str) {
        let lower = html.to_ascii_lowercase();
        for bad in ["<script", "<img", "<svg/", "<svg onload", "onerror=alert", "onload=alert"] {
            let n = lower.matches(bad).count();
            // escaped hostile text reads "onerror=alert" too, but only after "&lt;" or inside text
            if bad.starts_with('<') {
                assert_eq!(n, 0, "unescaped {bad:?} from {h:?} in:\n{html}");
            }
        }
        if h.contains(['<', '>', '"', '\'']) {
            assert!(!html.contains(h), "raw hostile value {h:?} in:\n{html}");
        }
    }

    /// As assert_clean, for a whole page: its <img> elements are the logo, its script the app's.
    pub fn assert_clean_page(html: &str, h: &str) {
        let v = crate::html::ASSET_V;
        let logo = format!("<img src=\"/logo.png?v={v}\"");
        let script = format!("<script src=\"/app.js?v={v}\" defer blocking=\"render\"></script>");
        assert_eq!(html.matches("<script").count(), 1, "{html}");
        assert_clean(&html.replace(&logo, "<logo").replace(&script, ""), h);
    }

    #[test]
    fn no_xss_from_any_status_or_config_value() {
        let keys = Keys::default();
        for h in HOSTILE {
            let s = hostile_snapshot(h);
            let q = h.replace('\\', "\\\\").replace('"', "\\\"");
            let ap_doc: DocumentMut = format!("ssid = \"{q}\"\ncountry = \"{q}\"\n[guest]\nenabled = true\nssid = \"{q}\"\n").parse().unwrap();
            let wan_doc: DocumentMut = format!("[[wan]]\nname = \"{q}\"\ninterface = \"{q}\"\n").parse().unwrap();
            let rd_doc: DocumentMut = format!("[dns]\nupstreams = \"{q}\"\n[dns.blocking]\nenabled = true\nallow = [\"{q}\"]\ndeny = [\"{q}\"]\n").parse().unwrap();
            let fw_doc: DocumentMut = format!("[[redirect]]\nname = \"{q}\"\nproto = \"{q}\"\ndest_ip = \"{q}\"\nsrc_dport = 1\ndest_port = 2\n").parse().unwrap();
            let res = vec![ResultRec { id: "000000000001-00000000".into(), summary: h.into(), message: h.into(), ok: true, finished: 900, rollback_deadline: Some(2000), version: 1 }];
            let csrf = h; // even a hostile token must not break out of its attribute
            for page in [
                overview(&s),
                clients(&s, &no_policy(&rtime::Tz::utc())),
                clients(&s, &DevicePolicy { csrf, access: Some(crate::policy::AccessConf { present: true, enabled: true, block: vec![h.into()], ..Default::default() }), server: crate::policy::ServerConf { present: true, enabled: true, hosts: vec![], allow: vec![h.into()] }, profiles: vec![], tz: &rtime::Tz::utc(), now: 1, me: Some(h.into()) }),
                wifi(Some(&ap_doc), &keys, &s, csrf, Some(h)),
                network(Ok(&wan_doc), Some(&rd_doc), &keys, &s, csrf, Some(h)),
                network(Err(Some(h)), Some(&rd_doc), &keys, &s, csrf, None),
                firewall(Some(&fw_doc), csrf, Some(h), res.first()),
                confirm_bar(csrf, &res[0], 1000, h),
                dns(Some(&rd_doc), &keys, &s, csrf, Some(h)),
                vpn(&s),
                system(&s, csrf, Some(h)),
                changes(&[h.into()], &res, 1000),
                login(Some(h)),
                more(csrf, crate::html::Theme::Auto),
                components(csrf),
            ] {
                assert_clean(&page, h);
            }
            // /api/live is JSON for the script's textContent (served as application/json, nosniff):
            // it must parse and carry the text as it is, never as markup
            let j: serde_json::Value = serde_json::from_str(&live_json(&s)).unwrap();
            assert_eq!(j["devices_d"].as_str(), Some(h));
            // the chrome: hostname, title, banner (from the hostile snapshot, and raw)
            let banner = alert_banner(&s.alertd, 1000).unwrap();
            assert!(!banner.contains(h), "no Telegram error text in the banner: {banner}");
            for alert in [Some(banner.as_str()), Some(h), None] {
                for c in [Some(csrf), None] {
                    let chrome = crate::html::Chrome { host: h, alert, toast: Some(h), path: h, ..Default::default() };
                    assert_clean_page(&crate::html::layout(&chrome, h, "/", c, "x"), h);
                }
            }
        }
    }

    #[test]
    fn missing_status_files_render() {
        let s = Snapshot { now: 1, apd: Loaded::Bad("x".into()), ..Default::default() };
        let ov = overview(&s);
        assert!(ov.contains("no status file") || ov.contains("unreadable"));
        // wand not deployed yet: a note, not an error
        assert!(ov.contains("<p>No status file from wand. The WAN is managed by NetworkManager"), "{ov}");
        assert!(!ov.contains("wand: no status file"));
        assert!(ov.contains("data-live-k=\"temp\">-</b><small class=\"td\" data-live-k=\"temp_d\">CPU sensor</small>"), "{ov}");
        assert!(ov.contains("Waiting for an uplink") && ov.contains("No uplink"), "{ov}");
        let tz = rtime::Tz::utc();
        assert!(clients(&s, &no_policy(&tz)).contains("0 devices") && clients(&s, &no_policy(&tz)).contains("No devices yet"));
        assert!(vpn(&s).contains("wgd"));
        let sys = system(&s, "t", None);
        assert!(sys.contains("<b>Temperature alerts (alertd)</b><small>not running (no status file)</small>"), "{sys}");
        assert!(!sys.contains("<h2 class=\"grp-h\">Temperature alerts"));
        assert!(wifi(None, &Keys::default(), &s, "t", None).contains("not readable"));
        // Network: wan.toml absent = NetworkManager runs the WAN (calm); present but broken = error
        let rd: DocumentMut = "[dns]\nupstreams = \"resolv.conf\"\n".parse().unwrap();
        let calm = network(Err(None), Some(&rd), &Keys::default(), &s, "t", None);
        assert!(calm.contains("The WAN is managed by NetworkManager until wand is deployed (checklist step 7)."), "{calm}");
        assert!(!calm.contains("n-err") && !calm.contains("is wand installed"));
        let bad = network(Err(Some("not valid TOML: x")), Some(&rd), &Keys::default(), &s, "t", None);
        assert!(bad.contains("<p>wand&#39;s config (wan.toml) is not readable: not valid TOML: x</p>"), "{bad}");
    }

    #[test]
    fn ipv6_on_overview_and_network() {
        use crate::status::{Delegated6, LanPrefix, LanV6, RouterdV6, WanV6, WandV6};
        let pd = Delegated6 { prefix: "2001:db8:0:10::/60".into(), preferred_s: 3000, valid_s: 6000 };
        let wand = WandState {
            active: Some("server".into()),
            wans: vec![Wan {
                name: "server".into(),
                state: "bound".into(),
                healthy: true,
                interface: Some("usb0".into()),
                address: Some("10.55.0.23/24".into()),
                active: true,
                ipv6: Some(WanV6 { dhcp6: Some("bound".into()), addresses: vec!["2001:db8::5/64".into()], delegated: vec![pd.clone()], dns: vec!["2001:db8::53".into()], router: Some("fe80::1".into()) }),
                ..Default::default()
            }],
            ipv6: Some(WandV6 { uplink: Some("server".into()), delegated: vec![pd], default_route: true, dns: vec!["2001:db8::53".into()] }),
            ..Default::default()
        };
        let lan = |name: &str, p: &str, old: Option<&str>| crate::status::Lan {
            name: name.into(),
            interface: "x".into(),
            address: "x".into(),
            ipv6: Some(LanV6 {
                addresses: vec![p.replace("/64", "1")],
                prefixes: std::iter::once(LanPrefix { prefix: p.into(), source: "delegated".into(), preferred_s: 2700, valid_s: 5400, deprecated: false })
                    .chain(old.map(|o| LanPrefix { prefix: o.into(), source: "ula".into(), preferred_s: 0, valid_s: 1200, deprecated: true }))
                    .collect(),
                router_lifetime: 1800,
            }),
        };
        let routerd = RouterdStatus {
            lans: vec![lan("lan", "2001:db8:0:10::/64", Some("fd12:3456:789a::/64")), lan("guest", "2001:db8:0:11::/64", None)],
            ipv6: Some(RouterdV6 { ula: Some("fd12:3456:789a::/48".into()), delegated: Some("2001:db8:0:10::/60".into()), wan_default_route: true }),
            ..Default::default()
        };
        let s = Snapshot { now: 1, wand: Loaded::Ok(wand, None), routerd: Loaded::Ok(routerd, None), ..Default::default() };
        let ov = overview(&s);
        assert!(ov.contains("usb0 · up, probes ok · 10.55.0.23/24 · 2001:db8::5/64"), "{ov}");
        assert!(ov.contains("<b>IPv6</b><small>via server · default route</small></span><span class=\"rv\">2001:db8:0:10::/60</span>"), "{ov}");
        assert!(ov.contains("<dt>IPv6 (SLAAC)</dt><dd>lan 2001:db8:0:10::/64, guest 2001:db8:0:11::/64</dd>"), "{ov}");
        let rd: DocumentMut = "[dns]\nupstreams = \"resolv.conf\"\n".parse().unwrap();
        let net = network(Err(None), Some(&rd), &Keys::default(), &s, "t", None);
        assert!(net.contains("<h2 class=\"grp-h\">IPv6</h2>"), "{net}");
        assert!(net.contains("<b>server</b><small>2001:db8::5/64 · router fe80::1 · DHCPv6 bound</small></span><span class=\"rv\">2001:db8:0:10::/60 (100 min left)</span>"), "{net}");
        assert!(net.contains("<b>lan</b><small>router 2001:db8:0:10::1 · default router</small></span><span class=\"rv\">2001:db8:0:10::/64 (delegated), fd12:3456:789a::/64 (deprecated, 20 min left)</span>"), "{net}");
        assert!(net.contains("IPv6 DNS from the uplink"), "{net}");
        // without IPv6 in either file: nothing about it
        let plain = Snapshot { now: 1, ..Default::default() };
        assert!(!overview(&plain).contains("IPv6") && !network(Err(None), Some(&rd), &Keys::default(), &plain, "t", None).contains("IPv6"));
    }

    /// A Devices page without rfw (no buttons), or with a block list.
    pub fn no_policy(tz: &rtime::Tz) -> DevicePolicy<'_> {
        DevicePolicy { csrf: "tok", access: None, server: Default::default(), profiles: vec![], tz, now: 1, me: None }
    }

    #[test]
    fn clients_block_buttons_and_reasons() {
        let tz = rtime::Tz::utc();
        let s = Snapshot {
            now: 1,
            routerd: Loaded::Ok(RouterdStatus { leases: vec![
                Lease { lan: "lan".into(), ip: "10.42.0.5".into(), mac: "aa:bb:cc:00:00:01".into(), hostname: Some("phone".into()), expires_in: Some(100), is_static: false },
                Lease { lan: "lan".into(), ip: "10.42.0.6".into(), mac: "aa:bb:cc:00:00:02".into(), hostname: Some("me".into()), expires_in: Some(100), is_static: false },
                Lease { lan: "lan".into(), ip: "10.42.0.7".into(), mac: "aa:bb:cc:00:00:03".into(), hostname: Some("tv".into()), expires_in: Some(100), is_static: false },
            ], ..Default::default() }, None),
            ..Default::default()
        };
        let a = crate::policy::AccessConf { present: true, enabled: true, mode: crate::pending::AccessList::Block, block: vec!["aa:bb:cc:00:00:01".into()], allow: vec![] };
        let pol = DevicePolicy { csrf: "tok", access: Some(a), server: Default::default(), profiles: vec![], tz: &tz, now: 1, me: Some("aa:bb:cc:00:00:02".into()) };
        let html = clients(&s, &pol);
        assert!(html.contains("action=\"/clients/unblock\"") && html.contains("blocked (access control)"), "{html}");
        assert!(html.contains("action=\"/clients/block\"") && html.contains("this device"), "{html}");
        assert_eq!(html.matches("action=\"/clients/block\"").count(), 1, "the admin's own device has no Block button");
        assert!(!clients(&s, &no_policy(&tz)).contains("/clients/block"), "no rfw: no buttons");
        let plain = clients(&s, &no_policy(&tz));
        assert!(plain.contains("#sheet-dev-") && plain.contains("class=\"facts\"") && !plain.contains("<form"), "no rfw: the details only");
    }

    #[test]
    fn clients_menu_and_the_server_list() {
        let tz = rtime::Tz::utc();
        let lease = |lan: &str, n: u8| Lease { lan: lan.into(), ip: format!("10.42.0.{n}"), mac: format!("aa:bb:cc:00:00:0{n}"), hostname: Some(format!("dev{n}")), expires_in: Some(100), is_static: false };
        let s = Snapshot { now: 1, routerd: Loaded::Ok(RouterdStatus { leases: vec![lease("lan", 1), lease("lan", 2), lease("guest", 3)], ..Default::default() }, None), ..Default::default() };
        let page = |enabled: bool, allow: &[&str]| {
            let access = Some(crate::policy::AccessConf { present: true, ..Default::default() });
            let server = crate::policy::ServerConf { present: true, enabled, hosts: vec![], allow: allow.iter().map(|m| m.to_string()).collect() };
            clients(&s, &DevicePolicy { csrf: "tok", access, server, profiles: vec![], tz: &tz, now: 1, me: Some("aa:bb:cc:00:00:01".into()) })
        };
        let sheet = |html: &str, n: u8| html.split(&format!("id=\"sheet-dev-aabbcc00000{n}\"")).nth(1).unwrap().split("sheet-bg").nth(1).unwrap().to_string();
        let on = page(true, &["aa:bb:cc:00:00:01"]);
        assert_eq!(on.matches("href=\"#sheet-dev-").count(), 3, "every device has its three dots: {on}");
        assert!(on.split("<tbody>").nth(1).unwrap().split("</td>").next().unwrap().contains("href=\"#sheet-dev-"), "the dots sit next to the name, in view on a narrow window: {on}");
        assert!(!on.contains("Every device on the Wi-Fi can reach"), "{on}");
        assert!(sheet(&on, 1).contains("/clients/server-remove") && sheet(&on, 1).contains("It may reach the server."));
        assert!(!sheet(&on, 1).contains("/clients/block"), "never lock yourself out");
        assert!(sheet(&on, 2).contains("/clients/server-allow") && sheet(&on, 2).contains("/clients/block"));
        assert!(!sheet(&on, 3).contains("/clients/server-") && sheet(&on, 3).contains("Guests can never"), "{}", sheet(&on, 3));
        let off = page(false, &[]);
        assert!(off.contains("Every device on the Wi-Fi can reach the server"), "{off}");
        assert!(sheet(&off, 1).contains("closes the server to all others.") && !sheet(&off, 1).contains("allow your own first"));
        assert!(sheet(&off, 2).contains("allow your own first"), "{}", sheet(&off, 2));
        let mine = page(false, &["aa:bb:cc:00:00:01"]);
        assert!(!sheet(&mine, 2).contains("allow your own first") && sheet(&mine, 1).contains("but the list is off"));
        assert!(on.contains(">server access</span>") && !off.contains(">server access</span>"));
    }

    #[test]
    fn clients_merge_lease_and_station() {
        let s = Snapshot {
            now: 1,
            routerd: Loaded::Ok(RouterdStatus { leases: vec![Lease { lan: "lan".into(), ip: "10.42.0.5".into(), mac: "AA:BB:CC:00:00:01".into(), hostname: Some("phone".into()), expires_in: Some(100), is_static: false }], ..Default::default() }, None),
            apd: Loaded::Ok(ApdStatus { aps: vec![Ap { role: "lan".into(), clients: vec![Station { mac: "aa:bb:cc:00:00:01".into(), signal_dbm: Some(-60), ..Default::default() }], ..Default::default() }], ..Default::default() }, None),
            ..Default::default()
        };
        let tz = rtime::Tz::utc();
        let html = clients(&s, &no_policy(&tz));
        assert!(html.contains(">1 device</h2>") && html.contains("phone") && html.contains("-60 dBm"), "{html}");
        assert!(html.contains("<tr data-row>") && html.contains("data-filter=\"devices\""), "{html}");
    }

    /// Three samples of a store fed with `h` in every name the daemons report.
    fn stats_with(h: &str) -> Stats {
        use crate::sample::{IfCounters, Raw, Timed};
        let mut st = Stats::new(5);
        let t0 = 1_797_000_000u64;
        for k in 0..3u64 {
            let at = (t0 + k * 5) as f64;
            let sta = Station { mac: h.into(), rx_bytes: Some(k * 1000), tx_bytes: Some(k * 5000), connected_s: Some(10 + k * 5), signal_dbm: Some(-50), ..Default::default() };
            let raw = Raw {
                ifaces: vec![IfCounters { name: "wlan0".into(), ifindex: Some(3), rx_bytes: k * 10_000, tx_bytes: k * 90_000, ..Default::default() }],
                apd: Some(Timed { at, v: ApdStatus { aps: vec![Ap { role: h.into(), clients: vec![sta], ..Default::default() }], ..Default::default() } }),
                routerd: Some(Timed { at, v: RouterdStatus { leases: vec![Lease { mac: h.into(), ip: h.into(), hostname: Some(h.into()), ..Default::default() }], ..Default::default() } }),
                wgd: Some(Timed {
                    at,
                    v: WgdStatus { peers: vec![crate::status::Peer { name: h.into(), public_key: h.into(), rx_bytes: k, tx_bytes: k, ..Default::default() }], ..Default::default() },
                }),
                temps: vec![(h.into(), 45.0)],
                wan_active: Some(h.into()),
                ..Default::default()
            };
            st.tick(&raw, k as f64 * 5.0, t0 + k * 5);
        }
        st
    }

    #[test]
    fn stats_page_escapes_every_name_and_renders_charts() {
        for h in HOSTILE {
            let st = stats_with(h);
            for r in Range::ALL {
                let html = stats(&st, true, r, 1_797_000_010);
                let lower = html.to_ascii_lowercase();
                assert!(!lower.contains("<script") && !lower.contains("<img"), "{h:?} in:\n{html}");
                // the charts: wlan0, CPU, memory, temperature, DNS x2
                assert_eq!(html.matches("<svg class=\"chart\"").count(), 6, "{h:?}");
                if h.contains(['<', '>', '"', '\'']) {
                    assert!(!html.contains(h), "raw {h:?}");
                }
                assert!(!html.contains("style="), "inline style");
                assert!(html.contains(&esc(h)), "the device name is shown (escaped)");
                assert!(html.contains("<tr id=\"if-wlan0\" data-rx-bps=\"16000\" data-tx-bps=\"144000\">"), "{html}");
                assert!(html.contains(&format!("href=\"/stats?range={}\" class=\"on\"", r.key())));
            }
        }
        // nothing sampled yet, and switched off
        let empty = stats(&Stats::new(5), true, Range::Day, 1_797_000_010);
        assert!(empty.contains("no data yet") && empty.contains("none of wlan0"));
        assert!(stats(&Stats::new(5), false, Range::Day, 1).contains("Statistics are off"));
    }

    /// The script replaces each `data-live-k` element's text with /api/live's value: they must be
    /// the same strings, or the page would change wording 5 s after it loads.
    #[test]
    fn live_json_matches_every_live_element() {
        let mut snaps = vec![hostile_snapshot("x"), Snapshot { now: 5, ..Default::default() }];
        let mut s = hostile_snapshot("ossc");
        s.sys.load = Some((0.32, 0.27, 0.21));
        s.sys.uptime_s = Some(11_542);
        s.sys.mem_total_kb = Some(3_755_752);
        s.sys.mem_available_kb = Some(2_500_000);
        s.alertd = Loaded::Missing;
        s.wand = Loaded::Missing;
        snaps.push(s);
        for s in &snaps {
            let html = overview(s);
            let j: serde_json::Value = serde_json::from_str(&live_json(s)).unwrap();
            let mut n = 0;
            for part in html.split("data-live-k=\"").skip(1) {
                let key = part.split('"').next().unwrap();
                let text = part.split_once('>').unwrap().1.split('<').next().unwrap();
                let want = j[key].as_str().unwrap_or_else(|| panic!("/api/live has no {key}"));
                assert_eq!(text, esc(want), "{key}");
                n += 1;
            }
            assert!(n >= 12, "{n} live elements");
            for key in ["cpu_p", "mem_p", "temp_p"] {
                assert!(html.contains(&format!("=\"{key}\"")), "{key}");
                assert!(j[key].is_number() || j[key].is_null(), "{key}");
            }
        }
    }

    /// The statistics page with full histories (every tier filled, three interfaces): its size.
    #[test]
    fn stats_page_size_with_full_history() {
        use crate::sample::{CpuTimes, IfCounters, Raw, Timed};
        let fill = |step: u64, n: u64| {
            let mut st = Stats::new(5);
            let t0 = 1_797_000_000u64;
            for k in 0..n {
                let wall = t0 + k * step;
                let wave = |m: u64| (k * m) % 97 + 3;
                let ifaces = ["usb0", "wlan0", "wlan0g"]
                    .iter()
                    .enumerate()
                    .map(|(i, name)| IfCounters { name: (*name).into(), ifindex: Some(i as u32 + 2), rx_bytes: k * step * 1000 * wave(7 + i as u64), tx_bytes: k * step * 300 * wave(11 + i as u64), ..Default::default() })
                    .collect();
                let routerd = RouterdStatus { dns: crate::status::DnsStats { hits: k * 40 * step, misses: k * 7 * step, blocked: k * 2 * step, ..Default::default() }, ..Default::default() };
                let raw = Raw {
                    ifaces,
                    cpu: Some(CpuTimes { total: k * 100 * step, idle: k * 100 * step - k * step * wave(3).min(90) }),
                    mem_total_kb: Some(3_755_752),
                    mem_avail_kb: Some(2_000_000 + (wave(5) * 10_000)),
                    load1: Some(0.3),
                    temps: vec![("cpuss1-thermal".into(), 40.0 + (wave(13) % 9) as f64)],
                    routerd: Some(Timed { at: wall as f64, v: routerd }),
                    ..Default::default()
                };
                st.tick(&raw, (k * step) as f64, wall);
            }
            (st, t0 + (n - 1) * step)
        };
        let mut sizes = Vec::new();
        for (range, step, n) in [(Range::Recent, 5, 121), (Range::Day, 60, 1441), (Range::Month, 3600, 721)] {
            let (st, end) = fill(step, n);
            let html = stats(&st, true, range, end);
            assert!(html.matches("<svg class=\"chart\"").count() >= 8, "interfaces, CPU, memory, temperature, DNS x2");
            sizes.push((range.key(), html.len()));
            assert!(html.len() < 110_000, "{}: {} bytes", range.key(), html.len());
        }
        eprintln!("stats page with full histories (HTML body bytes): {sizes:?}");
    }

    #[test]
    fn overview_hero_and_tiles() {
        let mut s = hostile_snapshot("x");
        s.host = "ossc".into();
        s.wan_now = Some(WanNow { iface: "usb0".into(), down_bps: 12_300_000.0, up_bps: 800_000.0 });
        s.sys.temps = vec![("gpu-thermal".into(), 60.0), ("cpu1-thermal".into(), 44.5)];
        s.alertd = Loaded::Missing;
        let html = overview(&s);
        assert!(html.contains("<b class=\"tv\" data-live-k=\"down\">12.3 Mbit/s</b><small class=\"td\" data-live-k=\"down_d\">usb0</small>"), "{html}");
        assert!(html.contains("<span>Wi-Fi clients</span></span><b class=\"tv\" data-live-k=\"devices\">1</b>"), "{html}");
        assert!(html.contains("href=\"/stats\"") && html.contains("href=\"/telegram\"") && html.contains("href=\"/clients\""), "quick actions");
        // wand healthy: online via its uplink
        assert!(html.contains("<h2>ossc is online</h2>") && html.contains("via x (x)") && html.contains("<i class=\"dot\"></i>Online"), "{html}");
        // a jammed line is slow, a dead one is not there
        let mut wan = |healthy: bool, late: Option<f64>| {
            if let Loaded::Ok(w, _) = &mut s.wand {
                (w.wans[0].healthy, w.wans[0].late_rtt_ms, w.wans[0].probe_failures) = (healthy, late, 4);
            }
            let j: serde_json::Value = serde_json::from_str(&live_json(&s)).unwrap();
            (overview(&s), j["state"].as_str().unwrap().to_string())
        };
        let (h, state) = wan(false, Some(6800.0));
        assert!(state == "Internet is slow" && h.contains("<h2>The internet is slow right now</h2>") && h.contains("answers take 6.8 s: the line is probably busy"), "{h}");
        assert!(h.contains("up, but slow (answers take 6.8 s)") && !h.contains("No internet") && !h.contains("orb off"), "{h}");
        let (h, state) = wan(false, None);
        assert!(state == "No internet" && h.contains("<h2>No internet right now</h2>") && h.contains("up, probes failing (4)") && h.contains("orb off"), "{h}");
        wan(true, None);
        // no alertd: the CPU sensor (not the hotter GPU), no alert words, no error
        assert!(html.contains("data-live-k=\"temp\">44.5 °C</b><small class=\"td\" data-live-k=\"temp_d\">CPU sensor</small>"), "{html}");
        assert!(!html.contains("alertd") && !html.contains("Telegram ok"));
        // alertd running and ok: its reading, the threshold and the channel
        s.alertd = Loaded::Ok(
            AlertdStatus { updated: Some(1000), temperature_c: Some(43.4), threshold_c: Some(45.0), state: Some("ok".into()), telegram: Some("not configured".into()), ..Default::default() },
            None,
        );
        let html = overview(&s);
        assert!(html.contains("<div class=\"tile\"><span class=\"tl\">") && html.contains(">43.4 °C</b><small class=\"td\" data-live-k=\"temp_d\">alert above 45 °C · Telegram not configured</small>"), "{html}");
        // hot: the tile is marked and says for how long
        s.alertd = hostile_snapshot("x").alertd;
        let html = overview(&s);
        assert!(html.contains("<div class=\"tile hot\">") && html.contains(">hot for 3 min · alert above 45 °C · Telegram error: x · Discord error: x</small>"), "{html}");
        // without wand: NetworkManager's uplink; no uplink at all
        s.wand = Loaded::Missing;
        assert!(overview(&s).contains("via usb0 (NetworkManager)"));
        s.wan_now = None;
        s.uplink_if = None;
        s.apd = Loaded::Missing;
        let html = overview(&s);
        assert!(html.contains("data-live-k=\"down\">-</b>") && html.contains("Waiting for an uplink"), "{html}");
        assert_eq!(cpu_temp(&[("gpu".into(), 50.0)]), Some(50.0));
        assert_eq!(cpu_temp(&[]), None);
        // /api/live: the same strings
        let mut s = hostile_snapshot("x");
        s.wan_now = Some(WanNow { iface: "usb0".into(), down_bps: 12_300_000.0, up_bps: 800_000.0 });
        let j: serde_json::Value = serde_json::from_str(&live_json(&s)).unwrap();
        assert_eq!(j["down"], "12.3 Mbit/s");
        assert_eq!(j["up"], "800 kbit/s");
        assert_eq!(j["devices"], "1");
        assert_eq!(j["cpu"], "13 %");
        assert_eq!(j["state"], "Online");
        assert_eq!(j["temp_p"], 47.2);
    }

    #[test]
    fn temperature_banner_and_alertd_states() {
        let now = 10_000;
        let hot = |telegram: Option<&str>, last_alert: Option<u64>| AlertdStatus {
            version: Some(1),
            updated: Some(now - 5),
            temperature_c: Some(47.24),
            zone: Some("cpuss1-thermal".into()),
            threshold_c: Some(45.0),
            state: Some("hot".into()),
            hot_since: Some(now - 180),
            last_alert,
            telegram: telegram.map(String::from),
            discord: None,
        };
        let banner = |a: AlertdStatus| alert_banner(&Loaded::Ok(a, Some(now)), now);
        assert_eq!(banner(hot(Some("ok"), Some(now - 120))).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago"));
        assert_eq!(banner(hot(Some("ok"), None)).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; no Telegram alert sent yet"));
        // an alert from an earlier hot spell does not count for this one
        assert_eq!(banner(hot(Some("ok"), Some(now - 4000))).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; no Telegram alert sent yet"));
        assert_eq!(banner(hot(Some("not configured"), None)).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram alerts not configured"));
        assert_eq!(banner(hot(Some("error: 401 Unauthorized <bot token>"), Some(now - 60))).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert failed"));
        assert_eq!(banner(hot(Some("something new"), None)).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min"));
        // with Discord (alertd reports both): what was sent, what failed; "not configured" only if nothing else
        let both = |t: &str, d: &str| AlertdStatus { discord: Some(d.into()), ..hot(Some(t), Some(now - 120)) };
        assert_eq!(banner(both("ok", "not configured")).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago"));
        assert_eq!(banner(both("ok", "ok")).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram and Discord alerts sent 2 min ago"));
        assert_eq!(banner(both("not configured", "ok")).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Discord alert sent 2 min ago"));
        assert_eq!(banner(both("ok", "error: 404 <hook>")).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago; Discord alert failed"));
        assert_eq!(banner(both("not configured", "not configured")).as_deref(), Some("Temperature 47.2 °C, above 45 °C for 3 min; Telegram and Discord alerts not configured"));
        // only "state" decides; missing fields just shorten the sentence
        assert_eq!(banner(AlertdStatus { updated: Some(now), state: Some("hot".into()), ..Default::default() }).as_deref(), Some("Temperature high"));
        assert_eq!(banner(AlertdStatus { state: Some("ok".into()), temperature_c: Some(99.0), threshold_c: Some(45.0), ..hot(Some("ok"), None) }), None);
        // stale (by `updated`, even with a fresh mtime), missing, unreadable: no banner
        assert_eq!(banner(AlertdStatus { updated: Some(now - 61), ..hot(Some("ok"), None) }), None);
        assert_eq!(alert_banner(&Loaded::Missing, now), None);
        assert_eq!(alert_banner(&Loaded::Bad("x".into()), now), None);
        // no `updated`: the file's mtime
        let no_upd = AlertdStatus { updated: None, ..hot(Some("ok"), None) };
        assert!(alert_banner(&Loaded::Ok(no_upd, Some(now - 30)), now).is_some());
        // what the System page says
        let stale = Loaded::Ok(AlertdStatus { updated: Some(now - 300), ..hot(Some("ok"), None) }, Some(now));
        assert_eq!(alertd(&stale, now).err().as_deref(), Some("not running (last update 5 min ago)"));
        assert_eq!(alertd(&Loaded::Missing, now).err().as_deref(), Some("not running (no status file)"));
        let mut snap = hostile_snapshot("x");
        snap.now = now;
        snap.alertd = Loaded::Ok(AlertdStatus { discord: Some("not configured".into()), ..hot(Some("error: bad token"), Some(now - 120)) }, None);
        let sys = system(&snap, "t", None);
        assert!(sys.contains("<b>Temperature alerts (alertd)</b><small>running</small>"), "{sys}");
        let ov = overview(&snap);
        assert!(ov.contains(">hot for 3 min · alert above 45 °C · Telegram error: bad token · Discord not configured</small>"), "{ov}");
        for item in ["<dd>47.2 °C (cpuss1-thermal)</dd>", "<dd>45 °C</dd>", "<dd>hot for 3 min</dd>", "<dt>Telegram</dt><dd>error: bad token</dd>", "<dt>Discord</dt><dd>not configured</dd>", "<dd>2 min ago</dd>"] {
            assert!(sys.contains(item), "{item} in {sys}");
        }
        snap.alertd = stale;
        let sys = system(&snap, "t", None);
        assert!(sys.contains("<small>not running (last update 5 min ago)</small>") && !sys.contains("<h2 class=\"grp-h\">Temperature alerts"), "{sys}");
        let ov = overview(&snap);
        assert!(!ov.contains("Telegram ok") && !ov.contains("Telegram error") && !ov.contains("alert above"), "stale: the overview says nothing about alerts");
    }

    #[test]
    fn firewall_pending_logic() {
        let apply = ResultRec { id: "000000000001-00000000".into(), summary: "Firewall: block SSH".into(), ok: true, rollback_deadline: Some(200), ..Default::default() };
        let confirm = ResultRec { id: "000000000002-00000000".into(), summary: "Confirm firewall change".into(), ok: true, ..Default::default() };
        assert!(firewall_pending(std::slice::from_ref(&apply), 100).is_some());
        assert!(firewall_pending(std::slice::from_ref(&apply), 300).is_none());
        assert!(firewall_pending(&[confirm, apply], 100).is_none());
        assert_eq!(sheet_id("fwd", "web-1_x"), "fwd-web-1_x");
        assert_eq!(sheet_id("fwd", "\"><x"), "fwd----x");
    }
}
