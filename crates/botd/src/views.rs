//! Every reply and notification as a neutral [`Report`], built only from a [`Snapshot`] (plus the
//! few measurements a command takes itself: the internet probe, CPU and counter samples). Pure
//! functions, tested against the fixture tree.

use crate::commands::{COMMANDS, Frontend};
use crate::notify::Notice;
use crate::report::{self, Report, Text, Tone, bytes, celsius, clean, rate, thousands};
use crate::sources::{Ap, Doc, Snapshot, Wan, WanSource};
use crate::status;
use crate::timefmt::dur;

/// A WireGuard peer counts as active with a handshake in the last 3 minutes (WireGuard
/// re-handshakes every 2 minutes while traffic flows).
const VPN_ACTIVE_S: u64 = 180;

/// The internet probe's result (a TCP connect, no data).
#[derive(Clone, Debug, PartialEq)]
pub enum Probe {
    Reachable { ms: u64 },
    Unreachable(String),
}

/// One interface's throughput between two counter samples.
#[derive(Clone, Debug, PartialEq)]
pub struct Rate {
    pub iface: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
}

/// Throughput from (rx, tx) byte counters `secs` apart (a counter reset gives 0).
pub fn rate_between(iface: &str, before: (u64, u64), after: (u64, u64), secs: f64) -> Rate {
    let per = |a: u64, b: u64| if secs > 0.0 { b.saturating_sub(a) as f64 * 8.0 / secs } else { 0.0 };
    Rate { iface: iface.to_string(), rx_bps: per(before.0, after.0), tx_bps: per(before.1, after.1) }
}

fn missing<T>(doc: &Doc<T>, daemon: &str) -> String {
    match doc {
        Doc::Unreadable(_) => format!("{daemon}: status file unreadable"),
        _ => format!("{daemon} not running"),
    }
}

/// Lines warning about stale status files.
fn stale_lines(s: &Snapshot) -> Vec<Text> {
    let mut out = Vec::new();
    for (age, name) in [
        (s.apd.stale_age(), "apd"),
        (s.routerd.stale_age(), "routerd"),
        (s.wgd.stale_age(), "wgd"),
        (s.alertd.stale_age(), "alertd"),
    ] {
        if let Some(a) = age {
            out.push(Text::from(format!("Note: {name}'s status is {} old ({name} may have stopped).", dur(a))));
        }
    }
    out
}

fn role_label(role: &str) -> &'static str {
    match role {
        "lan" => "main",
        "guest" => "guest",
        _ => "other",
    }
}

pub fn wan_text(w: &Wan) -> Text {
    let Some(iface) = &w.iface else {
        return Text::new().bold("no WAN").plain(" (no usb0/enx* interface, no default route)");
    };
    if w.up {
        let mut t = Text::new().plain(format!("up · {iface}"));
        if let Some(a) = &w.address {
            t = t.plain(format!(" · {a}"));
        }
        if let Some(g) = &w.gateway {
            t = t.plain(format!(" via {g}"));
        }
        t
    } else {
        let why = match &w.link {
            None => "interface missing".to_string(),
            Some(l) if l.carrier == Some(false) => "no carrier".to_string(),
            Some(l) if !l.link_up() => format!("link {}", l.operstate.as_deref().unwrap_or("?")),
            Some(_) if w.gateway.is_none() => "no default route".to_string(),
            Some(_) => "no active uplink".to_string(),
        };
        Text::new().bold("DOWN").plain(format!(" · {iface} ({why})"))
    }
}

fn ap_text(s: &Snapshot, role: &str) -> Text {
    if s.apd.get().is_none() {
        return Text::from(missing(&s.apd, "apd"));
    }
    match s.ap(role) {
        None => Text::from("off"),
        Some(ap) => Text::from(ap_summary(ap)),
    }
}

fn ap_summary(ap: &Ap) -> String {
    let mut parts = vec![clean(ap.ssid.as_deref().unwrap_or("?"), 32)];
    if let Some(c) = ap.channel {
        parts.push(format!("ch {c}"));
    }
    if let Some(w) = ap.width {
        parts.push(format!("{w} MHz"));
    }
    let n = ap.clients.len();
    parts.push(format!("{n} client{}", if n == 1 { "" } else { "s" }));
    parts.join(" · ")
}

fn temp_text(s: &Snapshot) -> Text {
    let mut t = match s.hottest() {
        Some(z) => Text::new().plain(format!("{} ({})", celsius(z.temp_c), z.name)),
        None => Text::from("no thermal zone readable"),
    };
    if let Some(a) = s.alertd.fresh() {
        match (a.hot(), a.threshold_c) {
            (Some(true), Some(th)) => t = t.plain(" · ").bold("HOT").plain(format!(" (alert at {})", celsius(th))),
            (Some(true), None) => t = t.plain(" · ").bold("HOT"),
            (_, Some(th)) => t = t.plain(format!(" · alert at {}", celsius(th))),
            _ => {}
        }
    }
    t
}

fn dns_text(s: &Snapshot) -> Text {
    match s.routerd.get().and_then(|r| r.dns.as_ref()) {
        Some(d) => {
            let q = d.hits + d.misses;
            let hit = if q > 0 { format!("{:.1}% cache hits", d.hits as f64 * 100.0 / q as f64) } else { "no queries yet".into() };
            Text::from(format!("{hit} · {} blocked", thousands(d.blocked)))
        }
        None if s.routerd.get().is_some() => Text::from("no DNS counters"),
        None => Text::from(missing(&s.routerd, "routerd")),
    }
}

fn vpn_counts(s: &Snapshot) -> Option<(usize, usize)> {
    let w = s.wgd.get()?;
    let active = w.peers.iter().filter(|p| p.last_handshake_s.is_some_and(|h| h <= VPN_ACTIVE_S)).count();
    Some((w.peers.len(), active))
}

// ------------------------------------------------------------------ commands

pub fn status(s: &Snapshot, probe: &Probe, cpu: Option<f64>) -> Report {
    let mut r = Report::new(format!("{} · status", s.hostname.as_deref().unwrap_or("Router")), Tone::Command, s.now);
    r = r.field("Uptime", s.uptime_s.map(dur).unwrap_or_else(|| "?".into()), true);
    r = r.field("Temperature", temp_text(s), true);
    let mut load = match s.load {
        Some([a, b, c]) => format!("{a:.2} · {b:.2} · {c:.2}"),
        None => "?".into(),
    };
    if s.cpus > 0 {
        load.push_str(&format!(" ({} cores)", s.cpus));
    }
    if let Some(c) = cpu {
        load.push_str(&format!("\nCPU {c:.0}%"));
    }
    r = r.field("Load", load, true);
    let mem = match &s.mem {
        Some(m) if m.total_kb > 0 => {
            let used = m.total_kb.saturating_sub(m.available_kb);
            format!("{} of {} used ({:.0}%)", bytes(used * 1024), bytes(m.total_kb * 1024), used as f64 * 100.0 / m.total_kb as f64)
        }
        _ => "?".into(),
    };
    r = r.field("Memory", mem, true);
    r = r.field("WAN", wan_text(&s.wan), true);
    let net = match probe {
        Probe::Reachable { ms } => Text::from(format!("reachable ({ms} ms)")),
        Probe::Unreachable(why) => Text::new().bold("UNREACHABLE").plain(format!(" ({})", clean(why, 60))),
    };
    r = r.field("Internet", net, true);
    r = r.field("Wi-Fi main", ap_text(s, "lan"), true);
    r = r.field("Wi-Fi guest", ap_text(s, "guest"), true);
    r = r.field("DNS", dns_text(s), true);
    if let Some((n, active)) = vpn_counts(s) {
        r = r.field("VPN", format!("{n} peer{}, {active} active", if n == 1 { "" } else { "s" }), true);
    }
    r.lines = stale_lines(s);
    r
}

pub fn temp(s: &Snapshot) -> Report {
    let hot = s.alertd.fresh().and_then(|a| a.hot()) == Some(true);
    let mut r = Report::new("Temperatures", if hot { Tone::Alert } else { Tone::Command }, s.now);
    if s.zones.is_empty() {
        r = r.line("No thermal zone is readable.");
    }
    for z in &s.zones {
        r = r.line(Text::new().bold(z.name.clone()).plain(format!(" {}", celsius(z.temp_c))));
    }
    let alert = match s.alertd.get() {
        None => Text::from(missing(&s.alertd, "alertd")),
        Some(a) => {
            let th = a.threshold_c.map(celsius).unwrap_or_else(|| "?".into());
            let mut t = Text::from(format!("threshold {th} · "));
            t = match (a.hot(), a.hot_since) {
                (Some(true), Some(since)) => t.bold("HOT").plain(" since ").ago(since),
                (Some(true), None) => t.bold("HOT"),
                (Some(false), _) => t.plain("ok"),
                (None, _) => t.plain(clean(a.state.as_deref().unwrap_or("?"), 20)),
            };
            if let Some(z) = &a.zone {
                t = t.plain(format!(" · watching {}", clean(z, 40)));
            }
            t
        }
    };
    r = r.field("Alerts (alertd)", alert, false);
    r.lines.extend(stale_lines(s).into_iter().filter(|l| l.plain_text(0).contains("alertd")));
    r
}

pub fn clients(s: &Snapshot, mac_bytes: u8) -> Report {
    let Some(apd) = s.apd.get() else {
        return Report::new("Wi-Fi clients", Tone::Command, s.now).line(format!("{}: no client list.", missing(&s.apd, "apd")));
    };
    let leases = s.routerd.get();
    let mut rows = Vec::new();
    for ap in &apd.aps {
        for c in &ap.clients {
            rows.push((ap.role.as_str(), c));
        }
    }
    // main network first, then by signal (strongest first)
    rows.sort_by_key(|(role, c)| (*role != "lan", std::cmp::Reverse(c.signal_dbm.unwrap_or(-200))));
    let mut r = Report::new(format!("Wi-Fi clients ({})", rows.len()), Tone::Command, s.now);
    if rows.is_empty() {
        r = r.line("No Wi-Fi devices connected.");
    }
    for (role, c) in rows {
        let lease = leases.and_then(|l| l.lease(&c.mac));
        let name = lease.and_then(|l| l.hostname.as_deref()).map(|h| clean(h, 40)).filter(|h| !h.is_empty());
        let ip = lease.map(|l| clean(&l.ip, 40)).unwrap_or_else(|| "no lease".into());
        let mut parts = vec![ip, role_label(role).to_string()];
        if let Some(sig) = c.signal_dbm {
            parts.push(format!("{sig} dBm"));
        }
        if let Some(t) = c.connected_s {
            parts.push(dur(t));
        }
        parts.push(format!("↓{} ↑{}", bytes(c.tx_bytes.unwrap_or(0)), bytes(c.rx_bytes.unwrap_or(0))));
        let mut t = Text::new().bold(name.unwrap_or_else(|| "unknown device".into())).plain(format!(" · {}", parts.join(" · ")));
        if mac_bytes > 0 {
            t = t.plain(" · ").code(report::mac(&c.mac, mac_bytes));
        }
        r = r.line(t);
    }
    r.lines.extend(stale_lines(s).into_iter().filter(|l| {
        let p = l.plain_text(0);
        p.contains("apd") || p.contains("routerd")
    }));
    r
}

pub fn network(s: &Snapshot, rates: &[Rate]) -> Report {
    let w = &s.wan;
    let mut r = Report::new("Network", if w.up || w.iface.is_none() { Tone::Command } else { Tone::Alert }, s.now);
    let source = match w.source {
        WanSource::Wand => " (wand)",
        WanSource::Kernel => " (kernel routes)",
        WanSource::None => "",
    };
    r = r.field("WAN", wan_text(w).plain(source), false);
    if s.wand.fresh().is_some_and(|x| x.pending) {
        r = r.line("wand: a WAN with carrier is still acquiring an address.");
    }
    if let Some(l) = &w.link {
        let mut link = format!(
            "{}{}",
            l.operstate.as_deref().unwrap_or("?"),
            match l.carrier {
                Some(true) => ", carrier",
                Some(false) => ", no carrier",
                None => "",
            }
        );
        if let Some(sp) = l.speed_mbps {
            link.push_str(&format!(", {sp} Mbit/s"));
        }
        r = r.field("Link", link, true);
    }
    r = r.field("Address", w.address.clone().unwrap_or_else(|| "none".into()), true);
    r = r.field("Gateway", w.gateway.clone().unwrap_or_else(|| "none".into()), true);
    if let Some(iface) = &w.iface {
        if let Some(rt) = rates.iter().find(|x| &x.iface == iface) {
            r = r.field("Now", format!("↓ {} · ↑ {}", rate(rt.rx_bps), rate(rt.tx_bps)), true);
        }
        if let Some(l) = &w.link {
            if let (Some(rx), Some(tx)) = (l.rx_bytes, l.tx_bytes) {
                r = r.field("Since boot", format!("↓ {} · ↑ {}", bytes(rx), bytes(tx)), true);
            }
        }
    }
    let mut lan = Vec::new();
    for (iface, label) in [("wlan0", "main Wi-Fi"), ("wlan0g", "guest Wi-Fi"), ("wg0", "VPN")] {
        if let Some(rt) = rates.iter().find(|x| x.iface == iface) {
            // tx on a LAN interface = towards the devices
            lan.push(format!("{label}: {} to devices, {} from devices", rate(rt.tx_bps), rate(rt.rx_bps)));
        }
    }
    if !lan.is_empty() {
        r = r.field("LAN now", lan.join("\n"), false);
    }
    r
}

pub fn dns(s: &Snapshot) -> Report {
    let mut r = Report::new("DNS", Tone::Command, s.now);
    let Some(d) = s.routerd.get().and_then(|x| x.dns.as_ref()) else {
        return r.line(if s.routerd.get().is_some() { "routerd reports no DNS counters.".to_string() } else { format!("{}.", missing(&s.routerd, "routerd")) });
    };
    let q = d.hits + d.misses;
    r = r.field("Queries", thousands(q), true);
    r = r.field(
        "Cache hit rate",
        if q > 0 { format!("{:.1}%", d.hits as f64 * 100.0 / q as f64) } else { "-".into() },
        true,
    );
    r = r.field("Blocked", thousands(d.blocked), true);
    r = r.field(
        "Blocklist",
        match d.adblock {
            Some(false) => format!("{} domains (blocking off)", thousands(d.blocklist_domains)),
            _ => format!("{} domains", thousands(d.blocklist_domains)),
        },
        true,
    );
    r = r.field("Cache entries", thousands(d.cache_entries), true);
    let ups: Vec<String> = d.upstreams.iter().take(4).map(|u| clean(u, 60)).collect();
    r = r.field("Upstreams", if ups.is_empty() { "none".into() } else { ups.join(", ") }, true);
    r.lines.extend(stale_lines(s).into_iter().filter(|l| l.plain_text(0).contains("routerd")));
    r
}

pub fn vpn(s: &Snapshot) -> Report {
    let mut r = Report::new("VPN", Tone::Command, s.now);
    let Some(w) = s.wgd.get() else {
        return r.line(match s.wgd {
            Doc::Unreadable(_) => "wgd's status file is unreadable.",
            _ => "Not deployed (wgd is not running).",
        });
    };
    let mut head = format!("{} · {}", clean(&w.interface, 15), clean(&w.address, 43));
    if let Some(p) = w.listen_port {
        head.push_str(&format!(" · UDP {p}"));
    }
    r = r.line(head);
    if w.peers.is_empty() {
        r = r.line("No peers configured.");
    }
    for p in &w.peers {
        let hs = match p.last_handshake_s {
            Some(a) => format!("handshake {} ago", dur(a)),
            None => "no handshake yet".into(),
        };
        let ips: Vec<String> = p.allowed_ips.iter().take(3).map(|i| clean(i, 43)).collect();
        r = r.line(Text::new().bold(clean(&p.name, 40)).plain(format!(
            " · {hs} · received {} · sent {} · {}",
            bytes(p.rx_bytes),
            bytes(p.tx_bytes),
            ips.join(", ")
        )));
    }
    r.lines.extend(stale_lines(s).into_iter().filter(|l| l.plain_text(0).contains("wgd")));
    r
}

pub fn alerts(s: &Snapshot) -> Report {
    let Some(a) = s.alertd.get() else {
        return Report::new("Alerts", Tone::Command, s.now).line(match s.alertd {
            Doc::Unreadable(_) => "alertd's status file is unreadable.",
            _ => "alertd is not running (no /run/alertd/status.json).",
        });
    };
    let hot = a.hot() == Some(true);
    let mut r = Report::new("Alerts", if hot { Tone::Alert } else { Tone::Command }, s.now);
    let state = match (a.hot(), a.hot_since) {
        (Some(true), Some(t)) => Text::new().bold("HOT").plain(" since ").ago(t),
        (Some(true), None) => Text::new().bold("HOT"),
        (Some(false), _) => Text::from("ok"),
        (None, _) => Text::from(clean(a.state.as_deref().unwrap_or("unknown"), 20)),
    };
    r = r.field("State", state, true);
    let temp = match (a.temperature_c, &a.zone) {
        (Some(t), Some(z)) => format!("{} ({})", celsius(t), clean(z, 40)),
        (Some(t), None) => celsius(t),
        _ => "no zone readable".into(),
    };
    r = r.field("Temperature", temp, true);
    r = r.field("Threshold", a.threshold_c.map(celsius).unwrap_or_else(|| "?".into()), true);
    r = r.field(
        "Last alert",
        match a.last_alert {
            Some(t) => Text::new().ago(t),
            None => Text::from("none since alertd started"),
        },
        true,
    );
    let ch = |v: &Option<String>| v.as_deref().map(|x| clean(x, 80)).unwrap_or_else(|| "not reported".into());
    r = r.field("Telegram", ch(&a.telegram), true);
    r = r.field("Discord webhook", ch(&a.discord), true);
    if let Some(age) = s.alertd.stale_age() {
        r = r.line(format!("Note: alertd's status is {} old (alertd may have stopped).", dur(age)));
    }
    r
}

pub fn help(frontend: Frontend, admin: bool, now: u64) -> Report {
    let mut r = Report::new("Commands", Tone::Command, now);
    for c in COMMANDS.iter() {
        if c.admin() && !admin {
            continue;
        }
        let mut t = Text::new().code(format!("/{}", c.name)).plain(format!(" {}", c.description));
        if c.admin() {
            t = t.plain(" (admins)");
        }
        r = r.line(t);
    }
    if frontend == Frontend::Telegram {
        r = r.line(Text::new().code("/id").plain(" show this chat's id"));
    }
    r.line("Everything is read-only: the bot cannot change the router.")
}

/// /bot (admins): botd's own health.
pub fn bot(st: &status::Status, rss_kb: Option<u64>, now: u64) -> Report {
    let mut r = Report::new(format!("botd {}", env!("CARGO_PKG_VERSION")), Tone::Command, now);
    r = r.field("Running for", dur(now.saturating_sub(st.started)), true);
    if let Some(kb) = rss_kb {
        r = r.field("Memory", bytes(kb * 1024), true);
    }
    for (name, f) in [("Discord", &st.discord), ("Telegram", &st.telegram)] {
        let Some(f) = f else {
            r = r.field(name, "not configured", true);
            continue;
        };
        let mut t = Text::from(f.state.clone());
        if let Some(l) = f.latency_ms {
            t = t.plain(format!(" · {l} ms"));
        }
        t = t.plain(format!(
            "\n{} commands, {} denied · {} notices sent, {} failed",
            f.commands_served, f.commands_denied, f.notifications_sent, f.notifications_failed
        ));
        if let Some(s) = &f.session {
            t = t.plain(format!("\n{} identify, {} resume, {} reconnect", s.identifies, s.resumes, s.reconnects));
        }
        if let Some(e) = &f.last_error {
            t = t.plain("\nlast error ").ago(e.time).plain(format!(": {}", clean(&e.message, 160)));
        }
        r = r.field(name, t, false);
    }
    r
}

// ------------------------------------------------------------------ notifications

/// "Router online": at start, once a frontend is connected.
pub fn online(s: &Snapshot) -> Report {
    let mut r = Report::new("Router online", Tone::Info, s.now);
    r = match s.uptime_s {
        Some(u) if u < 600 => r.line(format!("Booted {} ago: botd was online {} after the kernel started.", dur(u), dur(u))),
        Some(u) => r.line(format!("botd (re)started; the router has been up for {}.", dur(u))),
        None => r.line("botd started."),
    };
    r = r.field("WAN", wan_text(&s.wan), true);
    r = r.field("Wi-Fi main", ap_text(s, "lan"), true);
    r.field("Temperature", temp_text(s), true)
}

pub fn daily(s: &Snapshot) -> Report {
    let mut r = Report::new("Daily summary", Tone::Info, s.now);
    r = r.field("Uptime", s.uptime_s.map(dur).unwrap_or_else(|| "?".into()), true);
    r = r.field("Temperature", temp_text(s), true);
    r = r.field("WAN", wan_text(&s.wan), true);
    if let Some(l) = &s.wan.link {
        if let (Some(rx), Some(tx)) = (l.rx_bytes, l.tx_bytes) {
            r = r.field("WAN traffic since boot", format!("↓ {} · ↑ {}", bytes(rx), bytes(tx)), true);
        }
    }
    let n = |role: &str| s.ap(role).map(|a| a.clients.len());
    r = r.field(
        "Wi-Fi clients",
        match (n("lan"), n("guest")) {
            (None, None) => missing(&s.apd, "apd"),
            (m, g) => format!("main {} · guest {}", m.map_or("off".into(), |x| x.to_string()), g.map_or("off".into(), |x| x.to_string())),
        },
        true,
    );
    r = r.field("DNS", dns_text(s), true);
    if let Some((n, active)) = vpn_counts(s) {
        r = r.field("VPN", format!("{n} peers, {active} active"), true);
    }
    r
}

pub fn notice(n: &Notice, s: &Snapshot, mac_bytes: u8) -> Report {
    match n {
        Notice::Online => online(s),
        Notice::Daily => daily(s),
        Notice::Hot { temp_c, zone, threshold_c, since } => {
            let t = temp_c.map(celsius).unwrap_or_else(|| "?".into());
            let mut r = Report::new(format!("Temperature high: {t}"), Tone::Alert, s.now);
            let mut l = Text::from(format!(
                "{} is at or above the alert threshold ({})",
                zone.as_deref().map(|z| clean(z, 40)).unwrap_or_else(|| "The board".into()),
                threshold_c.map(celsius).unwrap_or_else(|| "?".into())
            ));
            if let Some(t) = since {
                l = l.plain(" since ").ago(*t);
            }
            r = r.line(l.plain("."));
            r.line("alertd keeps watching; botd reports when it is back to normal.")
        }
        Notice::Normal { temp_c, hot_for_s, .. } => {
            let t = temp_c.map(celsius).unwrap_or_else(|| "?".into());
            let r = Report::new(format!("Temperature back to normal: {t}"), Tone::Recovery, s.now);
            match hot_for_s {
                Some(h) => r.line(format!("It was hot for {}.", dur(*h))),
                None => r,
            }
        }
        Notice::WanDown { iface, since } => Report::new("WAN down", Tone::Alert, s.now).line(
            Text::from(format!("{} lost its uplink ", iface.as_deref().unwrap_or("The WAN"))).ago(*since).plain(". Wi-Fi and the LAN keep working; the internet does not."),
        ),
        Notice::WanUp { iface, address, gateway, down_for_s } => {
            let mut t = Text::from(format!("{} is back", iface.as_deref().unwrap_or("The WAN")));
            if let Some(a) = address {
                t = t.plain(format!(" · {a}"));
            }
            if let Some(g) = gateway {
                t = t.plain(format!(" via {g}"));
            }
            Report::new("WAN back up", Tone::Recovery, s.now).line(t.plain(format!(" · it was down for {}.", dur(*down_for_s))))
        }
        Notice::NewDevice { mac, role, signal_dbm } => {
            let lease = s.routerd.get().and_then(|r| r.lease(mac));
            let name = lease.and_then(|l| l.hostname.as_deref()).map(|h| clean(h, 40)).filter(|h| !h.is_empty());
            let mut r = Report::new(
                format!("New Wi-Fi device: {}", name.unwrap_or_else(|| "unknown device".into())),
                Tone::Info,
                s.now,
            );
            r = r.field("Network", role_label(role), true);
            r = r.field("IP", lease.map(|l| clean(&l.ip, 40)).unwrap_or_else(|| "no lease yet".into()), true);
            if mac_bytes > 0 {
                r = r.field("MAC", Text::new().code(report::mac(mac, mac_bytes)), true);
            }
            if let Some(sig) = signal_dbm {
                r = r.field("Signal", format!("{sig} dBm"), true);
            }
            r
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::tests::{FIXTURE_NOW, fixture, fixture_copy, fixture_sources};

    fn field(r: &Report, name: &str) -> String {
        r.fields.iter().find(|f| f.name == name).map(|f| f.value.plain_text(r.now)).unwrap_or_else(|| panic!("no field {name} in {r:#?}"))
    }

    #[test]
    fn status_from_fixture() {
        let s = fixture();
        let r = status(&s, &Probe::Reachable { ms: 23 }, Some(9.4));
        assert_eq!(r.title, "OSSC · status");
        assert_eq!(r.tone, Tone::Command);
        assert_eq!(field(&r, "Uptime"), "3 d 4 h");
        assert_eq!(field(&r, "Temperature"), "44.1 °C (cpuss1-thermal) · alert at 45.0 °C");
        assert_eq!(field(&r, "Load"), "0.42 · 0.37 · 0.30 (4 cores)\nCPU 9%");
        assert_eq!(field(&r, "Memory"), "453.1 MiB of 1.8 GiB used (25%)");
        assert_eq!(field(&r, "WAN"), "up · usb0 · 10.55.0.2/24 via 10.55.0.1");
        assert_eq!(field(&r, "Internet"), "reachable (23 ms)");
        assert_eq!(field(&r, "Wi-Fi main"), "ardn5 · ch 36 · 80 MHz · 3 clients");
        assert_eq!(field(&r, "Wi-Fi guest"), "ardn_gst · ch 36 · 20 MHz · 1 client");
        assert_eq!(field(&r, "DNS"), "94.3% cache hits · 1,234 blocked");
        assert_eq!(field(&r, "VPN"), "2 peers, 1 active");
        assert!(r.lines.is_empty(), "nothing stale");
        let r = status(&s, &Probe::Unreachable("timeout after 1500 ms".into()), None);
        assert_eq!(field(&r, "Internet"), "UNREACHABLE (timeout after 1500 ms)");
    }

    #[test]
    fn status_with_daemons_missing_or_stale() {
        let root = fixture_copy("views-missing");
        for f in ["run/apd/status.json", "run/wgd/status.json", "run/alertd/status.json"] {
            std::fs::remove_file(root.join(f)).unwrap();
        }
        let s = fixture_sources(&root).snapshot(FIXTURE_NOW);
        let r = status(&s, &Probe::Reachable { ms: 5 }, None);
        assert_eq!(field(&r, "Wi-Fi main"), "apd not running");
        assert_eq!(field(&r, "Temperature"), "44.1 °C (cpuss1-thermal)");
        assert!(r.fields.iter().all(|f| f.name != "VPN"), "VPN only if wgd is present");
        let s = fixture_sources(&root).snapshot(FIXTURE_NOW + 600);
        let r = status(&s, &Probe::Reachable { ms: 5 }, None);
        assert_eq!(r.lines.len(), 1);
        assert_eq!(r.lines[0].plain_text(0), "Note: routerd's status is 10 min old (routerd may have stopped).");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn temp_and_alerts() {
        let s = fixture();
        let r = temp(&s);
        let lines: Vec<String> = r.lines.iter().map(|l| l.plain_text(0)).collect();
        assert_eq!(lines, ["cpuss0-thermal 43.2 °C", "cpuss1-thermal 44.1 °C", "gpu-thermal 42.0 °C", "pm4125-tz 38.5 °C"]);
        assert_eq!(field(&r, "Alerts (alertd)"), "threshold 45.0 °C · ok · watching cpuss1-thermal");
        let r = alerts(&s);
        assert_eq!(field(&r, "State"), "ok");
        assert_eq!(field(&r, "Last alert"), "1 d 10 h ago");
        assert_eq!(field(&r, "Telegram"), "ok");
        assert_eq!(field(&r, "Discord webhook"), "not configured");

        let root = fixture_copy("views-hot");
        std::fs::write(
            root.join("run/alertd/status.json"),
            r#"{"version":1,"updated":1797224700,"temperature_c":47.5,"zone":"cpuss1-thermal","threshold_c":45.0,
               "state":"hot","hot_since":1797224400,"last_alert":1797224520,"telegram":"error: 401 <b>Unauthorized</b>"}"#,
        )
        .unwrap();
        let s = fixture_sources(&root).snapshot(FIXTURE_NOW);
        let r = alerts(&s);
        assert_eq!(r.tone, Tone::Alert);
        assert_eq!(field(&r, "State"), "HOT since 5 min ago");
        assert_eq!(field(&r, "Discord webhook"), "not reported", "older alertd without the key");
        assert_eq!(temp(&s).tone, Tone::Alert);
        assert!(field(&status(&s, &Probe::Reachable { ms: 1 }, None), "Temperature").contains("HOT (alert at 45.0 °C)"));
        std::fs::remove_dir_all(&root).unwrap();
        let mut s = fixture();
        s.alertd = Doc::Absent;
        assert_eq!(alerts(&s).lines[0].plain_text(0), "alertd is not running (no /run/alertd/status.json).");
    }

    #[test]
    fn clients_from_fixture() {
        let s = fixture();
        let r = clients(&s, 3);
        assert_eq!(r.title, "Wi-Fi clients (4)");
        let lines: Vec<String> = r.lines.iter().map(|l| l.plain_text(0)).collect();
        assert_eq!(lines[0], "@everyone <i>*b*</i> `t` [l](//e.x)&amp; · 10.42.0.107 · main · -40 dBm · 30 s · ↓0 B ↑0 B · …:00:00:03");
        assert_eq!(lines[1], "ravi-iphone · 10.42.0.105 · main · -57 dBm · 3 min · ↓12.0 MiB ↑3.1 MiB · …:00:00:01");
        assert_eq!(lines[2], "unknown device · 10.42.0.106 · main · -71 dBm · 1 h 30 min · ↓2.0 KiB ↑1000 B · …:00:00:02");
        assert_eq!(lines[3], "guest-laptop · 10.43.0.50 · guest · -65 dBm · 10 min · ↓200 B ↑100 B · …:ef:00:04");
        let hidden = clients(&s, 0);
        assert!(hidden.lines.iter().all(|l| !l.plain_text(0).contains(":00:")), "no MAC at all");
        let full = clients(&s, 6);
        assert!(full.lines[1].plain_text(0).ends_with("aa:bb:cc:00:00:01"));
    }

    #[test]
    fn network_dns_vpn() {
        let s = fixture();
        let rates = [
            rate_between("usb0", (1000, 2000), (126_000, 39_500), 1.0),
            rate_between("wlan0", (0, 0), (37_500, 125_000), 1.0),
        ];
        let r = network(&s, &rates);
        assert_eq!(field(&r, "WAN"), "up · usb0 · 10.55.0.2/24 via 10.55.0.1 (kernel routes)");
        assert_eq!(field(&r, "Link"), "up, carrier");
        assert_eq!(field(&r, "Now"), "↓ 1.0 Mbit/s · ↑ 300 kbit/s");
        assert_eq!(field(&r, "Since boot"), "↓ 1.1 GiB · ↑ 94.2 MiB");
        assert_eq!(field(&r, "LAN now"), "main Wi-Fi: 1.0 Mbit/s to devices, 300 kbit/s from devices");
        assert_eq!(rate_between("x", (10, 10), (5, 5), 1.0).rx_bps, 0.0, "counter reset");

        let r = dns(&s);
        assert_eq!(field(&r, "Queries"), "5,300");
        assert_eq!(field(&r, "Cache hit rate"), "94.3%");
        assert_eq!(field(&r, "Blocked"), "1,234");
        assert_eq!(field(&r, "Blocklist"), "90,755 domains");
        assert_eq!(field(&r, "Upstreams"), "10.55.0.1:53");

        let r = vpn(&s);
        let lines: Vec<String> = r.lines.iter().map(|l| l.plain_text(0)).collect();
        assert_eq!(lines[0], "wg0 · 10.44.0.1/24 · UDP 51820");
        assert_eq!(lines[1], "phone · handshake 12 s ago · received 2.0 KiB · sent 3.0 MiB · 10.44.0.2/32");
        assert_eq!(lines[2], "laptop · no handshake yet · received 0 B · sent 0 B · 10.44.0.3/32");
        assert!(lines.iter().all(|l| !l.contains("203.0.113.7")), "peer endpoints (home IPs) are not shown");
        let mut s2 = fixture();
        s2.wgd = Doc::Absent;
        assert_eq!(vpn(&s2).lines[0].plain_text(0), "Not deployed (wgd is not running).");
    }

    #[test]
    fn notices() {
        let s = fixture();
        let r = notice(&Notice::Hot { temp_c: Some(47.5), zone: Some("cpuss1-thermal".into()), threshold_c: Some(45.0), since: Some(FIXTURE_NOW - 120) }, &s, 3);
        assert_eq!(r.tone, Tone::Alert);
        assert_eq!(r.title, "Temperature high: 47.5 °C");
        assert_eq!(r.lines[0].plain_text(r.now), "cpuss1-thermal is at or above the alert threshold (45.0 °C) since 2 min ago.");
        let r = notice(&Notice::Normal { temp_c: Some(43.0), zone: None, hot_for_s: Some(900) }, &s, 3);
        assert_eq!((r.tone, r.lines[0].plain_text(0)), (Tone::Recovery, "It was hot for 15 min.".to_string()));
        let r = notice(&Notice::WanDown { iface: Some("usb0".into()), since: FIXTURE_NOW - 25 }, &s, 3);
        assert_eq!(r.tone, Tone::Alert);
        assert!(r.lines[0].plain_text(r.now).starts_with("usb0 lost its uplink 25 s ago."));
        let r = notice(&Notice::WanUp { iface: Some("usb0".into()), address: Some("10.55.0.2/24".into()), gateway: Some("10.55.0.1".into()), down_for_s: 300 }, &s, 3);
        assert_eq!(r.lines[0].plain_text(0), "usb0 is back · 10.55.0.2/24 via 10.55.0.1 · it was down for 5 min.");
        let r = notice(&Notice::NewDevice { mac: "aa:bb:cc:00:00:01".into(), role: "lan".into(), signal_dbm: Some(-57) }, &s, 3);
        assert_eq!(r.title, "New Wi-Fi device: ravi-iphone");
        assert_eq!(field(&r, "IP"), "10.42.0.105");
        assert_eq!(field(&r, "MAC"), "…:00:00:01");
        let r = online(&s);
        assert_eq!(r.lines[0].plain_text(0), "botd (re)started; the router has been up for 3 d 4 h.");
        let mut fresh = fixture();
        fresh.uptime_s = Some(31);
        assert_eq!(online(&fresh).lines[0].plain_text(0), "Booted 31 s ago: botd was online 31 s after the kernel started.");
        let r = daily(&s);
        assert_eq!(field(&r, "Wi-Fi clients"), "main 3 · guest 1");
        assert_eq!(field(&r, "WAN traffic since boot"), "↓ 1.1 GiB · ↑ 94.2 MiB");
    }

    #[test]
    fn help_lists_by_access() {
        let r = help(Frontend::Discord, false, 0);
        let all = r.plain_text();
        assert!(all.contains("/status") && all.contains("/alerts") && !all.contains("/bot") && !all.contains("/id"));
        let r = help(Frontend::Telegram, true, 0);
        let all = r.plain_text();
        assert!(all.contains("/bot") && all.contains("(admins)") && all.contains("/id show this chat's id"));
    }
}
