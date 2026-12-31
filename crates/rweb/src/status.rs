//! Readers for the daemons' status files (docs/status-files.md) and a few /proc and /sys values.
//! Every field has a default and unknown fields are ignored, so a partial or newer file still
//! renders; a missing or broken file is shown as such, never as an error page.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Default)]
pub enum Loaded<T> {
    #[default]
    Missing,
    Bad(String),
    Ok(T, Option<u64>), // value, file mtime (unix s)
}

impl<T> Loaded<T> {
    pub fn ok(&self) -> Option<&T> {
        match self {
            Loaded::Ok(v, _) => Some(v),
            _ => None,
        }
    }
}

const MAX_STATUS_BYTES: u64 = 4 << 20;

pub fn load<T: DeserializeOwned>(path: &Path) -> Loaded<T> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        Err(e) => return Loaded::Bad(e.to_string()),
    };
    if meta.len() > MAX_STATUS_BYTES {
        return Loaded::Bad("file too large".into());
    }
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs());
    match std::fs::read_to_string(path) {
        Ok(t) => match serde_json::from_str(&t) {
            Ok(v) => Loaded::Ok(v, mtime),
            Err(e) => Loaded::Bad(format!("unreadable JSON: {e}")),
        },
        Err(e) => Loaded::Bad(e.to_string()),
    }
}

pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ------------------------------------------------------------------ routerd

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RouterdStatus {
    pub version: u32,
    pub updated: u64,
    pub lans: Vec<Lan>,
    pub leases: Vec<Lease>,
    pub dns: DnsStats,
    /// Only with routerd's [ipv6] (docs/status-files.md).
    pub ipv6: Option<RouterdV6>,
    /// Per-device DNS filtering ([[dns.profile]]), when configured.
    pub profiles: Vec<DnsProfileStat>,
    pub categories: Vec<CategoryStat>,
    /// Static routes ([[route]]), when configured.
    pub routes: Vec<RouteStat>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct DnsProfileStat {
    pub name: String,
    pub macs: Vec<String>,
    pub queries: u64,
    pub blocked: u64,
    pub domains: u64,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct CategoryStat {
    pub name: String,
    pub domains: u64,
    pub loaded: bool,
    pub error: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct RouteStat {
    pub dest: String,
    pub gateway: String,
    pub interface: Option<String>,
    pub metric: u32,
    pub state: String,
    pub detail: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Lan {
    pub name: String,
    pub interface: String,
    pub address: String,
    pub ipv6: Option<LanV6>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RouterdV6 {
    pub ula: Option<String>,
    pub delegated: Option<String>,
    pub wan_default_route: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LanV6 {
    /// The router's current addresses on that LAN (its DNS server for the LAN).
    pub addresses: Vec<String>,
    pub prefixes: Vec<LanPrefix>,
    /// 0: "not a default router" (no IPv6 upstream).
    pub router_lifetime: u32,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct LanPrefix {
    pub prefix: String,
    /// "ula" or "delegated"
    pub source: String,
    pub preferred_s: u64,
    pub valid_s: u64,
    pub deprecated: bool,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct Lease {
    pub lan: String,
    pub ip: String,
    pub mac: String,
    pub hostname: Option<String>,
    pub expires_in: Option<i64>,
    #[serde(rename = "static")]
    pub is_static: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DnsStats {
    pub upstreams: Vec<String>,
    pub cache_entries: u64,
    pub hits: u64,
    pub misses: u64,
    pub blocked: u64,
    pub blocklist_domains: u64,
    pub adblock: bool,
    /// Berserk mode, only while it is in force.
    pub strict: Option<StrictDns>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct StrictDns {
    pub until: i64,
    pub domains: u64,
}

// ------------------------------------------------------------------ apd

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ApdStatus {
    pub version: u32,
    pub updated: u64,
    pub country: String,
    pub aps: Vec<Ap>,
    /// Only with a Wi-Fi schedule or a guest time limit in ap.toml.
    pub schedule: Option<ApdSchedule>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct ApdSchedule {
    /// "on" / "off"
    pub main: String,
    /// "on" / "off" / "none"
    pub guest: String,
    /// null, "schedule", "time limit"
    pub reason: Option<String>,
    pub next_change: Option<i64>,
    pub guest_until: Option<i64>,
}

/// /run/ledd/status.json (LED page).
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct LeddStatus {
    pub version: u32,
    pub updated: u64,
    pub level: Option<u8>,
    pub wanted: u8,
    pub night: bool,
    pub next_change: Option<i64>,
    pub mcu: String,
    /// What the LED page's Demo card offers (ledd from 2026-12-16; empty before).
    pub demos: LedDemos,
    pub last_demo: Option<String>,
    pub last_demo_at: Option<i64>,
}

/// ledd's `demos`: (name, button label) for the matrix and for the LCD.
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct LedDemos {
    pub matrix: Vec<(String, String)>,
    pub lcd: Vec<(String, String)>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Ap {
    pub role: String,
    pub interface: String,
    pub ssid: String,
    pub channel: u32,
    pub freq: u32,
    pub width: u32,
    pub band: String,
    pub up_since: u64,
    pub clients: Vec<Station>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct Station {
    pub mac: String,
    pub signal_dbm: Option<i32>,
    pub connected_s: Option<u64>,
    pub inactive_ms: Option<u64>,
    pub rx_bitrate_mbps: Option<f64>,
    pub tx_bitrate_mbps: Option<f64>,
    /// apd writes null when the driver gives no counters; a plain u64 would fail the whole file.
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
}

// ------------------------------------------------------------------ wand (crates/wand/src/state.rs)

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct WandState {
    pub pid: u32,
    pub uptime_s: u64,
    pub active: Option<String>,
    pub pending: bool,
    pub wans: Vec<Wan>,
    pub time: TimeState,
    /// Only with wand's [ipv6].
    pub ipv6: Option<WandV6>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct WandV6 {
    /// The WAN whose delegated prefix the LANs use.
    pub uplink: Option<String>,
    pub delegated: Vec<Delegated6>,
    pub default_route: bool,
    pub dns: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct Delegated6 {
    pub prefix: String,
    pub preferred_s: u64,
    pub valid_s: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct WanV6 {
    pub dhcp6: Option<String>,
    pub addresses: Vec<String>,
    pub delegated: Vec<Delegated6>,
    pub dns: Vec<String>,
    pub router: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Wan {
    pub name: String,
    pub interface: Option<String>,
    pub method: String,
    pub state: String,
    pub address: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub lease_left_s: Option<u64>,
    pub healthy: bool,
    pub probe_failures: u32,
    pub probe_rtt_ms: Option<f64>,
    /// While not `healthy`: pings are answered, but too late (a jammed line).
    pub late_rtt_ms: Option<f64>,
    pub metric: Option<u32>,
    pub active: bool,
    pub ipv6: Option<WanV6>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct TimeState {
    pub enabled: bool,
    pub synced: bool,
    pub server: Option<String>,
    pub offset_ms: Option<f64>,
}

// ------------------------------------------------------------------ wgd

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct WgdStatus {
    pub version: u32,
    pub updated: u64,
    pub interface: String,
    pub address: String,
    pub listen_port: u16,
    pub public_key: String,
    pub peers: Vec<Peer>,
    /// The VPN client (wgd `[client]`); absent without one.
    pub client: Option<WgdClient>,
}

/// wgd's VPN client (docs/status-files.md). Every field optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct WgdClient {
    pub enabled: bool,
    pub interface: String,
    pub addresses: Vec<String>,
    pub state: String,
    pub endpoint: String,
    pub endpoint_address: Option<String>,
    pub public_key: Option<String>,
    pub peer_public_key: String,
    pub last_handshake_s: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub mode: String,
    pub kill_switch: bool,
    pub kill_switch_active: bool,
    pub allowed_ips: Vec<String>,
    pub routes: Vec<String>,
    pub dns: Vec<String>,
    pub mtu: u16,
    pub since: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Peer {
    pub name: String,
    pub public_key: String,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub last_handshake_s: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

// ------------------------------------------------------------------ ddnsd (dynamic DNS)

/// /run/ddnsd/status.json (docs/status-files.md). Every field optional.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DdnsdStatus {
    pub updated: u64,
    pub enabled: bool,
    pub state: String,
    pub provider: Option<String>,
    pub hostname: Option<String>,
    pub ipv4: Option<DdnsFamily>,
    pub ipv6: Option<DdnsFamily>,
    pub last_update: Option<DdnsUpdate>,
    pub last_success: Option<u64>,
    pub next_attempt: Option<u64>,
    pub failures: u32,
    pub fatal: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DdnsFamily {
    pub detected: Option<String>,
    pub published: Option<String>,
    pub source: Option<String>,
    pub checked: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DdnsUpdate {
    pub time: u64,
    pub ok: bool,
    pub result: String,
    pub message: String,
}

// ------------------------------------------------------------------ alertd (temperature alerts)

/// /run/alertd/status.json. Every field is optional (null included): a partial or newer file still
/// gives what it has. `state` is alertd's verdict ("ok" or "hot"); rweb never recomputes it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct AlertdStatus {
    pub version: Option<u32>,
    pub updated: Option<u64>,
    pub temperature_c: Option<f64>,
    pub zone: Option<String>,
    pub threshold_c: Option<f64>,
    pub state: Option<String>,
    pub hot_since: Option<u64>,
    pub last_alert: Option<u64>,
    /// "ok", "not configured" or "error: <text>"
    pub telegram: Option<String>,
    /// Same values; added to alertd after `telegram` (docs/status-files.md), so either may be absent.
    pub discord: Option<String>,
}

impl AlertdStatus {
    pub fn is_hot(&self) -> bool {
        self.state.as_deref().is_some_and(|s| s.trim().eq_ignore_ascii_case("hot"))
    }

    /// The alert channels this file reports on: (name, status).
    pub fn channels(&self) -> Vec<(&'static str, &str)> {
        [("Telegram", &self.telegram), ("Discord", &self.discord)].into_iter().filter_map(|(n, s)| Some((n, s.as_deref()?.trim()))).collect()
    }
}

/// alertd counts as running while its file was updated (`updated`, else the file's mtime) within this.
pub const ALERTD_FRESH_S: u64 = 60;

/// Ok if alertd's status is fresh, else Err(seconds since its last update; None: no time at all).
pub fn alertd_fresh(a: &AlertdStatus, mtime: Option<u64>, now: u64) -> Result<(), Option<u64>> {
    let Some(at) = a.updated.filter(|&u| u > 0).or(mtime) else { return Err(None) };
    let age = now.saturating_sub(at);
    if age > ALERTD_FRESH_S { Err(Some(age)) } else { Ok(()) }
}

// ------------------------------------------------------------------ botd (the Telegram bot)

/// /run/botd/status.json (docs/status-files.md): only what the Telegram access page shows.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct BotdStatus {
    pub version: u32,
    pub updated: u64,
    pub telegram: Option<BotFrontend>,
    /// Chats that sent /start or /id without being allowed (botd keeps the last 20, deduplicated).
    pub access_requests: Vec<AccessRequest>,
    /// The allowed chats botd is running with (its config when it started).
    pub telegram_allowed: Option<Vec<i64>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct BotFrontend {
    pub state: String,
    pub connected: bool,
    pub bot_user: Option<String>,
}

#[derive(Debug, Default, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct AccessRequest {
    pub chat_id: i64,
    /// "private", "group", "supergroup", "channel" or "unknown"
    #[serde(rename = "type")]
    pub kind: String,
    /// The person's or group's name as Telegram gave it (cleaned and cut by botd; a stranger
    /// chose it, so it is escaped and stripped of emoji here too).
    pub name: String,
    pub username: Option<String>,
    pub last_seen: u64,
    pub count: u64,
}

/// botd counts as running while its file was updated within this (it writes every 5 s).
pub const BOTD_FRESH_S: u64 = 30;

// ------------------------------------------------------------------ sqmd (smart queue management)

/// /run/sqmd/status.json (docs/status-files.md). Every field may be missing or null.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqmdStatus {
    pub version: u32,
    pub updated: u64,
    pub enabled: bool,
    /// "active", "waiting", "disabled", "error", "stopped"
    pub state: String,
    pub interface: Option<String>,
    /// "cake" or "fallback"
    pub mode: Option<String>,
    pub fallback_reason: Option<String>,
    pub download_kbit: u64,
    pub upload_kbit: u64,
    /// Uploads (the WAN's root qdisc).
    pub egress: Option<SqmDir>,
    /// Downloads (the ifb's root qdisc).
    pub ingress: Option<SqmDir>,
    pub ingress_note: Option<String>,
    pub error: Option<String>,
    /// The automatic rates; missing when they are off (or sqmd is older).
    pub auto: Option<SqmAuto>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqmAuto {
    /// "quiet", "adjusting", "no answers", "waiting", "error"
    pub state: String,
    pub delay_ms: Option<u32>,
    pub base_rtt_ms: Option<u32>,
    pub download: Option<SqmAutoDir>,
    pub upload: Option<SqmAutoDir>,
    pub error: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqmAutoDir {
    pub kbit: u64,
    pub min_kbit: u64,
    pub max_kbit: u64,
    pub cuts: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqmDir {
    pub device: String,
    pub qdisc: String,
    pub kbit: u64,
    pub sent_bytes: u64,
    pub sent_packets: u64,
    pub drops: u64,
    pub overlimits: u64,
    pub backlog_bytes: u64,
    pub qlen: u64,
}

// ------------------------------------------------------------------ upnpd (UPnP IGD, NAT-PMP, PCP)

/// /run/upnpd/status.json (docs/status-files.md).
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpnpdStatus {
    pub version: u32,
    pub updated: u64,
    pub enabled: bool,
    /// "running", "no wan", "disabled", "stopped"
    pub state: String,
    pub wan_interface: Option<String>,
    pub external_ip: Option<String>,
    pub interfaces: Vec<UpnpIface>,
    pub http_port: Option<u16>,
    pub igd_version: Option<u8>,
    pub upnp: Option<bool>,
    pub natpmp: Option<bool>,
    pub pcp: Option<bool>,
    pub mappings: Vec<Mapping>,
    pub limits: Option<UpnpLimits>,
    pub counters: Option<UpnpCounters>,
    /// "ok" or "error: <text>"
    pub firewall: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpnpIface {
    pub name: String,
    pub address: Option<String>,
    pub state: String,
}

#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct Mapping {
    pub protocol: String,
    pub external_port: u16,
    pub internal_ip: String,
    pub internal_port: u16,
    /// Written by a LAN client: escaped on the page.
    pub description: String,
    pub enabled: bool,
    pub expires_in: Option<u64>,
    pub source: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpnpLimits {
    pub max_mappings: u32,
    pub max_per_client: u32,
    pub min_lease_s: u32,
    pub max_lease_s: u32,
    pub external_ports: String,
    pub internal_ports: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct UpnpCounters {
    pub requests: u64,
    pub mappings_added: u64,
    pub refused: u64,
    pub rate_limited: u64,
    pub expired: u64,
}

// ------------------------------------------------------------------ system

#[derive(Debug, Default)]
pub struct System {
    pub uptime_s: Option<u64>,
    pub load: Option<(f64, f64, f64)>,
    pub mem_total_kb: Option<u64>,
    pub mem_available_kb: Option<u64>,
    /// (zone type, degrees C)
    pub temps: Vec<(String, f64)>,
}

pub fn system(proc_root: &Path, sys_root: &Path) -> System {
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let mut s = System::default();
    if let Some(t) = read(&proc_root.join("uptime")) {
        s.uptime_s = t.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()).map(|f| f as u64);
    }
    if let Some(t) = read(&proc_root.join("loadavg")) {
        let v: Vec<f64> = t.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
        if let [a, b, c] = v[..] {
            s.load = Some((a, b, c));
        }
    }
    if let Some(t) = read(&proc_root.join("meminfo")) {
        (s.mem_total_kb, s.mem_available_kb) = parse_meminfo(&t);
    }
    let tz = sys_root.join("class/thermal");
    if let Ok(dir) = std::fs::read_dir(&tz) {
        let mut zones: Vec<_> = dir.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone")).collect();
        zones.sort_by_key(|e| e.file_name());
        for z in zones.into_iter().take(16) {
            let p = z.path();
            let temp = read(&p.join("temp")).and_then(|t| t.trim().parse::<i64>().ok());
            if let Some(mc) = temp {
                let kind = read(&p.join("type")).map(|t| t.trim().to_string()).unwrap_or_default();
                s.temps.push((kind, mc as f64 / 1000.0));
            }
        }
    }
    s
}

/// The board's hostname (`/proc/sys/kernel/hostname`), if readable and plausible.
pub fn hostname(proc_root: &Path) -> Option<String> {
    let t = std::fs::read_to_string(proc_root.join("sys/kernel/hostname")).ok()?;
    let h = t.trim();
    (!h.is_empty() && h.len() <= 64).then(|| h.to_string())
}

/// (MemTotal, MemAvailable) in kB.
pub fn parse_meminfo(text: &str) -> (Option<u64>, Option<u64>) {
    let (mut total, mut avail) = (None, None);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (k, v) = (it.next(), it.next().and_then(|v| v.parse::<u64>().ok()));
        match k {
            Some("MemTotal:") => total = v,
            Some("MemAvailable:") => avail = v,
            _ => {}
        }
    }
    (total, avail)
}

/// "fresh" if updated within 15 s, otherwise how old.
pub fn freshness(updated: u64, now: u64) -> Result<(), u64> {
    let age = now.saturating_sub(updated);
    if updated == 0 || age > 15 { Err(age) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rweb-status-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn missing_partial_and_bad_files() {
        let d = tmp("files");
        assert!(matches!(load::<RouterdStatus>(&d.join("nope.json")), Loaded::Missing));
        std::fs::write(d.join("bad.json"), "{not json").unwrap();
        assert!(matches!(load::<RouterdStatus>(&d.join("bad.json")), Loaded::Bad(_)));
        // partial + unknown fields: still parses
        std::fs::write(d.join("p.json"), r#"{"version":1,"leases":[{"ip":"10.42.0.5","future":1}],"new_section":{}}"#).unwrap();
        let Loaded::Ok(s, mtime) = load::<RouterdStatus>(&d.join("p.json")) else { panic!() };
        assert_eq!(s.leases[0].ip, "10.42.0.5");
        assert_eq!(s.leases[0].mac, "");
        assert!(mtime.is_some());
        std::fs::write(d.join("a.json"), r#"{"aps":[{"role":"lan","ssid":"x","clients":[{"mac":"m","signal_dbm":-50}]}]}"#).unwrap();
        let Loaded::Ok(a, _) = load::<ApdStatus>(&d.join("a.json")) else { panic!() };
        assert_eq!(a.aps[0].clients[0].signal_dbm, Some(-50));
        // apd writes null counters when the driver has none: still a readable file
        std::fs::write(d.join("n.json"), r#"{"aps":[{"clients":[{"mac":"m","rx_bytes":null,"tx_bytes":7,"tx_bitrate_mbps":null}]}]}"#).unwrap();
        let Loaded::Ok(n, _) = load::<ApdStatus>(&d.join("n.json")) else { panic!("null rx_bytes must parse") };
        assert_eq!((n.aps[0].clients[0].rx_bytes, n.aps[0].clients[0].tx_bytes), (None, Some(7)));
        std::fs::write(d.join("w.json"), r#"{"pid":1,"active":"server","wans":[{"name":"server","state":"bound","dhcp":"x","lease_s":5}],"time":{"enabled":true}}"#).unwrap();
        let Loaded::Ok(w, _) = load::<WandState>(&d.join("w.json")) else { panic!() };
        assert_eq!(w.active.as_deref(), Some("server"));
        assert!(w.ipv6.is_none() && w.wans[0].ipv6.is_none(), "IPv4-only wand");
        // IPv6: wand's and routerd's additive fields (the shapes their own tests write)
        std::fs::write(
            d.join("w6.json"),
            r#"{"pid":1,"active":"server","wans":[{"name":"server","state":"bound","ipv6":{"dhcp6":"bound","addresses":["2001:db8::5/64"],
               "delegated":[{"prefix":"2001:db8:0:10::/60","preferred_s":3000,"valid_s":6000}],"dns":["2001:db8::53"],"domains":[],"router":"fe80::1","router_left_s":1700}}],
               "time":{"enabled":true},"ipv6":{"uplink":"server","delegated":[{"prefix":"2001:db8:0:10::/60","preferred_s":3000,"valid_s":6000}],"default_route":true,"dns":["2001:db8::53"]}}"#,
        )
        .unwrap();
        let Loaded::Ok(w6, _) = load::<WandState>(&d.join("w6.json")) else { panic!("wand IPv6 file must parse") };
        assert_eq!(w6.ipv6.as_ref().unwrap().delegated[0].prefix, "2001:db8:0:10::/60");
        assert_eq!(w6.wans[0].ipv6.as_ref().unwrap().router.as_deref(), Some("fe80::1"));
        std::fs::write(
            d.join("r6.json"),
            r#"{"version":1,"updated":5,"lans":[{"name":"lan","interface":"wlan0","address":"10.42.0.1/24","ipv6":{"addresses":["fd12:3456:789a::1"],
               "prefixes":[{"prefix":"fd12:3456:789a::/64","source":"ula","preferred_s":2700,"valid_s":5400,"deprecated":false}],"router_lifetime":0}},
               {"name":"guest","interface":"wlan0g","address":"10.43.0.1/24"}],"leases":[],"dns":{"upstreams":[]},
               "ipv6":{"ula":"fd12:3456:789a::/48","delegated":null,"wan_default_route":false}}"#,
        )
        .unwrap();
        let Loaded::Ok(r6, _) = load::<RouterdStatus>(&d.join("r6.json")) else { panic!("routerd IPv6 file must parse") };
        assert_eq!(r6.lans[0].ipv6.as_ref().unwrap().prefixes[0].source, "ula");
        assert!(r6.lans[1].ipv6.is_none() && r6.ipv6.as_ref().unwrap().delegated.is_none());
        // alertd: nulls, missing and unknown fields are all fine
        std::fs::write(d.join("al.json"), r#"{"version":1,"updated":100,"temperature_c":47.2,"zone":null,"state":"HOT","hot_since":null,"future":{"x":[1]}}"#).unwrap();
        let Loaded::Ok(al, _) = load::<AlertdStatus>(&d.join("al.json")) else { panic!("alertd file must parse") };
        assert!(al.is_hot() && al.zone.is_none() && al.threshold_c.is_none() && al.telegram.is_none() && al.channels().is_empty());
        assert_eq!((al.updated, al.temperature_c), (Some(100), Some(47.2)));
        assert!(!AlertdStatus { state: Some("ok".into()), ..Default::default() }.is_hot());
        assert!(!AlertdStatus::default().is_hot());
        // alertd's own output (crates/alertd status.rs): both channels
        std::fs::write(
            d.join("al2.json"),
            "{\n  \"version\": 1,\n  \"updated\": 1765700000,\n  \"temperature_c\": 43.4,\n  \"zone\": \"cpuss1-thermal\",\n  \"threshold_c\": 45.0,\n  \"state\": \"ok\",\n  \"hot_since\": null,\n  \"last_alert\": null,\n  \"telegram\": \"not configured\",\n  \"discord\": \" ok\"\n}\n",
        )
        .unwrap();
        let Loaded::Ok(al2, _) = load::<AlertdStatus>(&d.join("al2.json")) else { panic!("alertd's pretty JSON must parse") };
        assert!(!al2.is_hot() && al2.threshold_c == Some(45.0));
        assert_eq!(al2.channels(), vec![("Telegram", "not configured"), ("Discord", "ok")]);
        // sqmd and upnpd: the shapes in docs/status-files.md, nulls included
        std::fs::write(
            d.join("sq.json"),
            r#"{"version":1,"updated":5,"enabled":true,"state":"active","interface":"usb0","mode":"cake","fallback_reason":null,"download_kbit":76500,"upload_kbit":225000,
               "egress":{"device":"usb0","qdisc":"cake","kbit":225000,"sent_bytes":10,"sent_packets":2,"drops":1,"overlimits":0,"backlog_bytes":0,"qlen":0},"ingress":null,
               "ingress_note":"no ifb","error":null,"options":{"diffserv":"diffserv4","overhead":null}}"#,
        )
        .unwrap();
        let Loaded::Ok(sq, _) = load::<SqmdStatus>(&d.join("sq.json")) else { panic!("sqmd file must parse") };
        assert_eq!((sq.state.as_str(), sq.egress.as_ref().map(|e| e.drops), sq.ingress.is_none()), ("active", Some(1), true));
        assert!(sq.auto.is_none(), "fixed rates, or an older sqmd");
        std::fs::write(d.join("sq.json"), r#"{"state":"active","auto":{"state":"adjusting","delay_ms":12,"base_rtt_ms":null,"download":{"kbit":183000,"min_kbit":20000,"max_kbit":250000,"cuts":3},"upload":null,"error":null}}"#).unwrap();
        let Loaded::Ok(sq, _) = load::<SqmdStatus>(&d.join("sq.json")) else { panic!("sqmd file must parse") };
        let a = sq.auto.unwrap();
        assert_eq!((a.state.as_str(), a.delay_ms, a.download.map(|x| (x.kbit, x.cuts)), a.upload.is_none()), ("adjusting", Some(12), Some((183_000, 3)), true));
        std::fs::write(
            d.join("up.json"),
            r#"{"version":1,"updated":5,"enabled":true,"state":"running","wan_interface":"usb0","external_ip":null,
               "interfaces":[{"name":"wlan0","address":"10.42.0.1/24","state":"ok"}],"http_port":5000,"igd_version":1,"upnp":true,"natpmp":true,"pcp":true,
               "mappings":[{"protocol":"TCP","external_port":8080,"internal_ip":"10.42.0.105","internal_port":8080,"description":"<b>x</b>","enabled":true,"expires_in":3511,"expires":9,"source":"upnp"}],
               "limits":{"max_mappings":64,"max_per_client":16,"min_lease_s":120,"max_lease_s":3600,"external_ports":"1024-65535","internal_ports":"1024-65535"},
               "counters":{"requests":3,"mappings_added":1,"refused":0,"rate_limited":0,"expired":0},"firewall":"ok"}"#,
        )
        .unwrap();
        let Loaded::Ok(up, _) = load::<UpnpdStatus>(&d.join("up.json")) else { panic!("upnpd file must parse") };
        assert_eq!((up.mappings[0].external_port, up.mappings[0].description.as_str(), up.limits.as_ref().map(|l| l.max_mappings)), (8080, "<b>x</b>", Some(64)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn system_from_fake_tree() {
        let d = tmp("sys");
        let (p, s) = (d.join("proc"), d.join("sys"));
        std::fs::create_dir_all(s.join("class/thermal/thermal_zone0")).unwrap();
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("uptime"), "1234.56 100.0\n").unwrap();
        std::fs::write(p.join("loadavg"), "0.10 0.20 0.30 1/100 42\n").unwrap();
        std::fs::write(p.join("meminfo"), "MemTotal:       3755752 kB\nMemFree: 1 kB\nMemAvailable:   3300000 kB\n").unwrap();
        std::fs::write(s.join("class/thermal/thermal_zone0/temp"), "46200\n").unwrap();
        std::fs::write(s.join("class/thermal/thermal_zone0/type"), "cpu-thermal\n").unwrap();
        let sys = system(&p, &s);
        assert_eq!(sys.uptime_s, Some(1234));
        assert_eq!(sys.load, Some((0.1, 0.2, 0.3)));
        assert_eq!(sys.mem_available_kb, Some(3_300_000));
        assert_eq!(sys.temps, vec![("cpu-thermal".to_string(), 46.2)]);
        let empty = system(&d.join("none"), &d.join("none"));
        assert!(empty.uptime_s.is_none() && empty.temps.is_empty());
        std::fs::create_dir_all(p.join("sys/kernel")).unwrap();
        std::fs::write(p.join("sys/kernel/hostname"), "ossc\n").unwrap();
        assert_eq!(hostname(&p).as_deref(), Some("ossc"));
        std::fs::write(p.join("sys/kernel/hostname"), "\n").unwrap();
        assert_eq!(hostname(&p), None);
        assert_eq!(hostname(&d.join("none")), None);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn freshness_window() {
        assert!(freshness(100, 110).is_ok());
        assert_eq!(freshness(100, 200), Err(100));
        assert!(freshness(0, 10).is_err());
        // alertd: 60 s; `updated` wins over the file's mtime (a fresh file can carry a stale state)
        let a = |updated| AlertdStatus { updated, ..Default::default() };
        assert_eq!(alertd_fresh(&a(Some(1000)), None, 1060), Ok(()));
        assert_eq!(alertd_fresh(&a(Some(1000)), Some(1100), 1061), Err(Some(61)));
        assert_eq!(alertd_fresh(&a(None), Some(1100), 1150), Ok(()));
        assert_eq!(alertd_fresh(&a(Some(0)), Some(1000), 1200), Err(Some(200)));
        assert_eq!(alertd_fresh(&a(None), None, 1200), Err(None));
        // the clock went back (no RTC): not stale
        assert_eq!(alertd_fresh(&a(Some(2000)), None, 1000), Ok(()));
    }
}
