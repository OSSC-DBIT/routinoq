//! /etc/rustino/wan.toml: the WAN links in priority order, failover probes, time and DNS.
//! Everything is validated up front; every problem is reported, not just the first.

use serde::Deserialize;
use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_PATH: &str = "/etc/rustino/wan.toml";
pub const DEFAULT_RESOLV: &str = "/run/wand/resolv.conf";
pub const DEFAULT_CLOCK_FILE: &str = "/var/lib/wand/clock";
/// systemd (PID 1) sets the clock to this file's mtime at boot if it is later (systemd >= 257).
pub const DEFAULT_EPOCH_FILE: &str = "/var/lib/systemd/timesync/clock";
pub const STATE_DIR: &str = "/var/lib/wand";
pub const STATE_FILE: &str = "/run/wand/state.json";

fn systemd_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .and_then(|d| d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()).map(PathBuf::from))
}

/// $RUNTIME_DIRECTORY/state.json when systemd (or a test) sets it, else STATE_FILE.
pub fn state_file() -> PathBuf {
    systemd_dir("RUNTIME_DIRECTORY").map_or_else(|| PathBuf::from(STATE_FILE), |d| d.join("state.json"))
}

/// $STATE_DIRECTORY when set, else STATE_DIR.
pub fn state_dir() -> PathBuf {
    systemd_dir("STATE_DIRECTORY").unwrap_or_else(|| PathBuf::from(STATE_DIR))
}

/// Interface names a WAN may never take: the Wi-Fi LAN (apd's) and loopback.
const NEVER: [&str; 2] = ["wlan0", "lo"];

/// Which interface a WAN uses: an exact name, or a prefix followed by `*` (e.g. `enx*`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IfMatch {
    Exact(String),
    Prefix(String),
}

impl IfMatch {
    pub fn parse(s: &str) -> Result<IfMatch, String> {
        let (body, prefix) = match s.strip_suffix('*') {
            Some(p) => (p, true),
            None => (s, false),
        };
        let ok_chars = body
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
        if body.is_empty() || body.len() > 15 || !ok_chars || body.contains('*') {
            return Err(format!(
                "interface {s:?}: use a name (e.g. \"usb0\") or a prefix and * (e.g. \"enx*\")"
            ));
        }
        let m = if prefix {
            IfMatch::Prefix(body.into())
        } else {
            IfMatch::Exact(body.into())
        };
        if let Some(n) = NEVER.iter().find(|n| m.matches(n)) {
            return Err(format!(
                "interface {s:?} would match {n:?}, which a WAN must never manage"
            ));
        }
        if body.starts_with("wlan") {
            return Err(format!(
                "interface {s:?}: Wi-Fi interfaces belong to apd, not to wand"
            ));
        }
        Ok(m)
    }
    pub fn matches(&self, name: &str) -> bool {
        match self {
            IfMatch::Exact(n) => n == name,
            IfMatch::Prefix(p) => name.starts_with(p.as_str()),
        }
    }
}

impl fmt::Display for IfMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IfMatch::Exact(n) => write!(f, "{n}"),
            IfMatch::Prefix(p) => write!(f, "{p}*"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    Dhcp,
    Static {
        address: Ipv4Addr,
        prefix: u8,
        gateway: Option<Ipv4Addr>,
        dns: Vec<Ipv4Addr>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wan {
    pub name: String,
    pub iface: IfMatch,
    pub method: Method,
    /// Route metric while this WAN is a backup; the active WAN gets `failover.active_metric`.
    pub metric: u32,
    pub enabled: bool,
    /// Apply a DHCP-supplied MTU (option 26) when it is lower than the link's.
    pub apply_mtu: bool,
    /// Send DHCPRELEASE when wand stops (default off: a restart keeps the address).
    pub release_on_stop: bool,
    /// IPv6 on this WAN (follows `[ipv6] enabled` unless the WAN sets `ipv6`).
    pub ipv6: bool,
}

/// `[ipv6]`: IPv6 on the WAN links. Absent = IPv4 only, as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ipv6 {
    pub enabled: bool,
    /// DHCPv6 client: prefix delegation (IA_PD), DNS servers and domains.
    pub dhcpv6: bool,
    /// The delegated prefix length to ask for (0: no hint); anything down to /64 is used.
    pub prefix_hint: u8,
    /// Also ask for a WAN address (IA_NA); most networks give one by SLAAC.
    pub ia_na: bool,
    /// Kernel SLAAC on the WAN (net.ipv6.conf.<wan>.autoconf). RAs are accepted either way.
    pub slaac: bool,
    pub rapid_commit: bool,
}

impl Default for Ipv6 {
    fn default() -> Self {
        Ipv6 { enabled: false, dhcpv6: true, prefix_hint: 60, ia_na: false, slaac: true, rapid_commit: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failover {
    pub probes: Vec<Ipv4Addr>,
    pub interval: Duration,
    pub timeout: Duration,
    pub failures_down: u32,
    pub successes_up: u32,
    pub active_metric: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Time {
    pub enabled: bool,
    /// Host names (resolved through the active WAN's DNS) or IPv4 addresses.
    pub servers: Vec<String>,
    /// Tried when no name resolves (e.g. the WAN's DNS is broken).
    pub fallback: Vec<Ipv4Addr>,
    /// Try NTP servers from the DHCP lease (option 42) first.
    pub use_dhcp_servers: bool,
    pub interval: Duration,
    /// Step the clock when it is off by more than this.
    pub step_threshold: Duration,
    pub clock_file: PathBuf,
    /// systemd's boot epoch file: its mtime is where PID 1 starts the clock at boot. None = off.
    pub epoch_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dns {
    pub write: bool,
    /// Written atomically; /etc/resolv.conf should be a symlink to it (see README).
    pub resolv_conf: PathBuf,
    pub extra: Vec<Ipv4Addr>,
    /// Search domains; empty means "the DHCP domain, if any".
    pub search: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub wans: Vec<Wan>,
    pub failover: Failover,
    pub time: Time,
    pub dns: Dns,
    /// DHCP hostname option; default: /etc/hostname.
    pub hostname: Option<String>,
    pub ipv6: Ipv6,
}

// ---- raw TOML shape ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    wan: Vec<RawWan>,
    #[serde(default)]
    failover: RawFailover,
    #[serde(default)]
    time: RawTime,
    #[serde(default)]
    dns: RawDns,
    hostname: Option<String>,
    ipv6: Option<RawIpv6>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIpv6 {
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "yes")]
    dhcpv6: bool,
    #[serde(default = "d_hint")]
    prefix_hint: u8,
    #[serde(default)]
    ia_na: bool,
    #[serde(default = "yes")]
    slaac: bool,
    #[serde(default = "yes")]
    rapid_commit: bool,
}

fn d_hint() -> u8 {
    60
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWan {
    name: String,
    interface: String,
    #[serde(default = "dhcp")]
    method: String,
    metric: Option<u32>,
    #[serde(default = "yes")]
    enabled: bool,
    address: Option<String>,
    gateway: Option<String>,
    #[serde(default)]
    dns: Vec<String>,
    #[serde(default = "yes")]
    apply_mtu: bool,
    #[serde(default)]
    release_on_stop: bool,
    /// Per-WAN override of `[ipv6] enabled`.
    ipv6: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFailover {
    #[serde(default)]
    probes: Vec<String>,
    #[serde(default = "d_interval")]
    interval_s: u64,
    #[serde(default = "d_timeout")]
    timeout_ms: u64,
    #[serde(default = "d_down")]
    failures_down: u32,
    #[serde(default = "d_up")]
    successes_up: u32,
    #[serde(default = "d_active_metric")]
    active_metric: u32,
}

impl Default for RawFailover {
    fn default() -> Self {
        RawFailover {
            probes: vec![],
            interval_s: d_interval(),
            timeout_ms: d_timeout(),
            failures_down: d_down(),
            successes_up: d_up(),
            active_metric: d_active_metric(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTime {
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "d_servers")]
    servers: Vec<String>,
    #[serde(default)]
    fallback: Vec<String>,
    #[serde(default = "yes")]
    use_dhcp_servers: bool,
    #[serde(default = "d_time_interval")]
    interval_s: u64,
    #[serde(default = "d_step")]
    step_threshold_ms: u64,
    clock_file: Option<String>,
    /// "" switches it off.
    epoch_file: Option<String>,
}

impl Default for RawTime {
    fn default() -> Self {
        RawTime {
            enabled: true,
            servers: d_servers(),
            fallback: vec![],
            use_dhcp_servers: true,
            interval_s: d_time_interval(),
            step_threshold_ms: d_step(),
            clock_file: None,
            epoch_file: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDns {
    #[serde(default = "yes")]
    write: bool,
    resolv_conf: Option<String>,
    #[serde(default)]
    extra: Vec<String>,
    #[serde(default)]
    search: Vec<String>,
}

impl Default for RawDns {
    fn default() -> Self {
        RawDns {
            write: true,
            resolv_conf: None,
            extra: vec![],
            search: vec![],
        }
    }
}

fn dhcp() -> String {
    "dhcp".into()
}
fn yes() -> bool {
    true
}
fn d_interval() -> u64 {
    10
}
fn d_timeout() -> u64 {
    1500
}
fn d_down() -> u32 {
    3
}
fn d_up() -> u32 {
    2
}
fn d_active_metric() -> u32 {
    10
}
fn d_servers() -> Vec<String> {
    vec!["pool.ntp.org".into()]
}
fn d_time_interval() -> u64 {
    3600
}
fn d_step() -> u64 {
    500
}

/// A host name or domain is safe to write into resolv.conf / send as a DHCP hostname.
pub fn valid_dns_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 253
        && s.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

fn parse_v4(what: &str, s: &str, errs: &mut Vec<String>) -> Option<Ipv4Addr> {
    match s.parse::<Ipv4Addr>() {
        Ok(a) if a.is_unspecified() || a.is_broadcast() || a.is_multicast() => {
            errs.push(format!("{what} {s:?}: not a usable address"));
            None
        }
        Ok(a) => Some(a),
        Err(_) => {
            errs.push(format!("{what} {s:?}: not an IPv4 address"));
            None
        }
    }
}

fn parse_cidr(what: &str, s: &str, errs: &mut Vec<String>) -> Option<(Ipv4Addr, u8)> {
    let Some((a, p)) = s.split_once('/') else {
        errs.push(format!(
            "{what} {s:?}: use address/prefix, e.g. 10.55.0.2/24"
        ));
        return None;
    };
    let ip = parse_v4(what, a, errs)?;
    match p.parse::<u8>() {
        Ok(p) if (1..=32).contains(&p) => Some((ip, p)),
        _ => {
            errs.push(format!("{what} {s:?}: prefix must be 1..32"));
            None
        }
    }
}

pub fn in_subnet(a: Ipv4Addr, net: Ipv4Addr, prefix: u8) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    u32::from(a) & mask == u32::from(net) & mask
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        let mut errs = Vec::new();

        let ipv6 = match &raw.ipv6 {
            None => Ipv6::default(),
            Some(r) => {
                if r.prefix_hint != 0 && !(32..=64).contains(&r.prefix_hint) {
                    errs.push(format!("ipv6.prefix_hint {}: must be 32..=64, or 0 for no hint", r.prefix_hint));
                }
                Ipv6 { enabled: r.enabled, dhcpv6: r.dhcpv6, prefix_hint: r.prefix_hint, ia_na: r.ia_na, slaac: r.slaac, rapid_commit: r.rapid_commit }
            }
        };
        let mut wans = Vec::new();
        if raw.wan.is_empty() {
            errs.push("no [[wan]] entries".into());
        }
        for (i, w) in raw.wan.iter().enumerate() {
            let what = format!("wan {:?}", w.name);
            if w.name.is_empty()
                || w.name.len() > 32
                || !w
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                errs.push(format!(
                    "wan #{}: name {:?} must be 1-32 letters, digits, - or _",
                    i + 1,
                    w.name
                ));
            }
            if raw.wan[..i].iter().any(|o| o.name == w.name) {
                errs.push(format!("{what}: duplicate name"));
            }
            let iface = match IfMatch::parse(&w.interface) {
                Ok(m) => Some(m),
                Err(e) => {
                    errs.push(format!("{what}: {e}"));
                    None
                }
            };
            if raw.wan[..i].iter().any(|o| o.interface == w.interface) {
                errs.push(format!(
                    "{what}: interface {:?} is already used by another WAN",
                    w.interface
                ));
            }
            let method = match w.method.as_str() {
                "dhcp" => {
                    if w.address.is_some() || w.gateway.is_some() || !w.dns.is_empty() {
                        errs.push(format!(
                            "{what}: address/gateway/dns are only for method = \"static\""
                        ));
                    }
                    Some(Method::Dhcp)
                }
                "static" => {
                    let addr = match &w.address {
                        Some(a) => parse_cidr(&format!("{what} address"), a, &mut errs),
                        None => {
                            errs.push(format!(
                                "{what}: method \"static\" needs address = \"a.b.c.d/p\""
                            ));
                            None
                        }
                    };
                    let gw = w
                        .gateway
                        .as_ref()
                        .and_then(|g| parse_v4(&format!("{what} gateway"), g, &mut errs));
                    if let (Some((a, p)), Some(g)) = (addr, gw) {
                        if !in_subnet(g, a, p) {
                            errs.push(format!("{what}: gateway {g} is outside {a}/{p}"));
                        }
                        if g == a {
                            errs.push(format!("{what}: gateway equals the address"));
                        }
                    }
                    let dns: Vec<Ipv4Addr> = w
                        .dns
                        .iter()
                        .filter_map(|d| parse_v4(&format!("{what} dns"), d, &mut errs))
                        .collect();
                    addr.map(|(address, prefix)| Method::Static {
                        address,
                        prefix,
                        gateway: gw,
                        dns,
                    })
                }
                m => {
                    errs.push(format!(
                        "{what}: method {m:?} must be \"dhcp\" or \"static\""
                    ));
                    None
                }
            };
            let metric = w.metric.unwrap_or(100 * (i as u32 + 1));
            if let (Some(iface), Some(method)) = (iface, method) {
                wans.push(Wan {
                    name: w.name.clone(),
                    iface,
                    method,
                    metric,
                    enabled: w.enabled,
                    apply_mtu: w.apply_mtu,
                    release_on_stop: w.release_on_stop,
                    ipv6: w.ipv6.unwrap_or(ipv6.enabled),
                });
            }
        }

        let f = &raw.failover;
        let mut probes: Vec<Ipv4Addr> = Vec::new();
        for p in &f.probes {
            match parse_v4("failover probe", p, &mut errs) {
                Some(a) if a.is_loopback() => errs.push(format!(
                    "failover probe {a}: loopback says nothing about a WAN"
                )),
                Some(a) => probes.push(a),
                None => {}
            }
        }
        if !(1..=3600).contains(&f.interval_s) {
            errs.push(format!(
                "failover.interval_s {}: must be 1..3600",
                f.interval_s
            ));
        }
        if f.timeout_ms < 100 || f.timeout_ms >= f.interval_s.saturating_mul(1000) {
            errs.push(format!(
                "failover.timeout_ms {}: must be >= 100 and shorter than interval_s",
                f.timeout_ms
            ));
        }
        if f.failures_down == 0
            || f.successes_up == 0
            || f.failures_down > 100
            || f.successes_up > 100
        {
            errs.push("failover.failures_down and successes_up must be 1..100".into());
        }
        if f.active_metric == 0 {
            errs.push("failover.active_metric must be at least 1".into());
        }
        for w in &wans {
            if w.metric <= f.active_metric {
                errs.push(format!(
                    "wan {:?}: metric {} must be higher than failover.active_metric {} (the active WAN's metric)",
                    w.name, w.metric, f.active_metric
                ));
            }
        }

        let t = &raw.time;
        let mut servers = Vec::new();
        for s in &t.servers {
            if s.parse::<Ipv4Addr>().is_ok() || valid_dns_name(s) {
                servers.push(s.clone());
            } else {
                errs.push(format!(
                    "time server {s:?}: not a host name or IPv4 address"
                ));
            }
        }
        let fallback: Vec<Ipv4Addr> = t
            .fallback
            .iter()
            .filter_map(|s| parse_v4("time fallback", s, &mut errs))
            .collect();
        if t.enabled && servers.is_empty() && fallback.is_empty() && !t.use_dhcp_servers {
            errs.push("time: enabled but no servers, fallback or use_dhcp_servers".into());
        }
        if !(60..=86_400).contains(&t.interval_s) {
            errs.push(format!(
                "time.interval_s {}: must be 60..86400",
                t.interval_s
            ));
        }
        if !(10..=3_600_000).contains(&t.step_threshold_ms) {
            errs.push(format!(
                "time.step_threshold_ms {}: must be 10..3600000",
                t.step_threshold_ms
            ));
        }
        let clock_file = PathBuf::from(
            t.clock_file
                .clone()
                .unwrap_or_else(|| {
                    systemd_dir("STATE_DIRECTORY").map_or_else(|| DEFAULT_CLOCK_FILE.into(), |d| d.join("clock").to_string_lossy().into_owned())
                }),
        );
        if !clock_file.is_absolute() {
            errs.push("time.clock_file must be an absolute path".into());
        }
        let epoch_file = match t.epoch_file.as_deref() {
            None => Some(PathBuf::from(DEFAULT_EPOCH_FILE)),
            Some("") => None,
            Some(p) if Path::new(p).is_absolute() => Some(PathBuf::from(p)),
            Some(_) => {
                errs.push("time.epoch_file must be an absolute path (or \"\" for off)".into());
                None
            }
        };

        let d = &raw.dns;
        let resolv_conf = PathBuf::from(
            d.resolv_conf
                .clone()
                .unwrap_or_else(|| DEFAULT_RESOLV.into()),
        );
        if !resolv_conf.is_absolute() {
            errs.push("dns.resolv_conf must be an absolute path".into());
        }
        let mut extra: Vec<Ipv4Addr> = Vec::new();
        for s in &d.extra {
            match parse_v4("dns extra", s, &mut errs) {
                Some(a) if a.is_loopback() => errs.push(format!(
                    "dns extra {a}: loopback (e.g. the 127.0.0.53 stub) is not allowed"
                )),
                Some(a) => extra.push(a),
                None => {}
            }
        }
        for s in &d.search {
            if !valid_dns_name(s) {
                errs.push(format!("dns search {s:?}: not a domain name"));
            }
        }
        if let Some(h) = &raw.hostname {
            if !valid_dns_name(h) || h.contains('.') {
                errs.push(format!(
                    "hostname {h:?}: use a single label of letters, digits and -"
                ));
            }
        }

        if !errs.is_empty() {
            return Err(errs.join("\n"));
        }
        Ok(Config {
            wans,
            failover: Failover {
                probes,
                interval: Duration::from_secs(f.interval_s),
                timeout: Duration::from_millis(f.timeout_ms),
                failures_down: f.failures_down,
                successes_up: f.successes_up,
                active_metric: f.active_metric,
            },
            time: Time {
                enabled: t.enabled,
                servers,
                fallback,
                use_dhcp_servers: t.use_dhcp_servers,
                interval: Duration::from_secs(t.interval_s),
                step_threshold: Duration::from_millis(t.step_threshold_ms),
                clock_file,
                epoch_file,
            },
            dns: Dns {
                write: d.write,
                resolv_conf,
                extra,
                search: d.search.clone(),
            },
            hostname: raw.hostname.clone(),
            ipv6,
        })
    }

    pub fn summary(&self) -> String {
        let wans: Vec<String> = self
            .wans
            .iter()
            .map(|w| {
                let m = match &w.method {
                    Method::Dhcp => "dhcp".to_string(),
                    Method::Static {
                        address, prefix, ..
                    } => format!("static {address}/{prefix}"),
                };
                format!(
                    "{} ({}, {m}, metric {}{})",
                    w.name,
                    w.iface,
                    w.metric,
                    if w.enabled { "" } else { ", disabled" }
                )
            })
            .collect();
        let v6: Vec<&str> = self.wans.iter().filter(|w| w.ipv6).map(|w| w.name.as_str()).collect();
        let ipv6 = if v6.is_empty() {
            "ipv6 off".to_string()
        } else {
            let i = &self.ipv6;
            format!(
                "ipv6 on {} ({}{}{})",
                v6.join("+"),
                if i.dhcpv6 { format!("dhcpv6 pd /{}", i.prefix_hint) } else { "no dhcpv6".into() },
                if i.ia_na { " + address" } else { "" },
                if i.slaac { ", slaac" } else { "" }
            )
        };
        format!(
            "wans [{}]; probes {:?} every {}s; time {}; resolv {}; {ipv6}",
            wans.join(", "),
            self.failover.probes,
            self.failover.interval.as_secs(),
            if self.time.enabled { "on" } else { "off" },
            if self.dns.write {
                self.dns.resolv_conf.display().to_string()
            } else {
                "not written".into()
            }
        )
    }
}

/// The DHCP hostname: config, else /etc/hostname (first label, if valid).
pub fn hostname(cfg: &Config) -> Option<String> {
    if let Some(h) = &cfg.hostname {
        return Some(h.clone());
    }
    let h = std::fs::read_to_string("/etc/hostname").ok()?;
    let h = h.trim().split('.').next()?.to_string();
    (valid_dns_name(&h)).then_some(h)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[[wan]]
name = "server"
interface = "usb0"
metric = 100

[[wan]]
name = "ethernet"
interface = "enx*"
metric = 200

[failover]
probes = ["1.1.1.1", "9.9.9.9"]
"#;

    #[test]
    fn good_config() {
        let c = Config::parse(GOOD).unwrap();
        assert_eq!(c.wans.len(), 2);
        assert_eq!(c.wans[0].iface, IfMatch::Exact("usb0".into()));
        assert_eq!(c.wans[1].iface, IfMatch::Prefix("enx".into()));
        assert!(c.wans[1].iface.matches("enx207bd51a908d"));
        assert!(!c.wans[1].iface.matches("usb0"));
        assert_eq!(c.failover.probes.len(), 2);
        assert_eq!(c.failover.active_metric, 10);
        assert_eq!(c.dns.resolv_conf, PathBuf::from(DEFAULT_RESOLV));
        assert!(c.time.enabled);
        assert!(c.summary().contains("server (usb0, dhcp, metric 100)"));
    }

    #[test]
    fn epoch_file_default_off_and_checked() {
        let w = "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n";
        let c = Config::parse(w).unwrap();
        assert_eq!(c.time.epoch_file, Some(PathBuf::from(DEFAULT_EPOCH_FILE)));
        let c = Config::parse(&format!("{w}[time]\nepoch_file = \"\"\n")).unwrap();
        assert_eq!(c.time.epoch_file, None);
        let c = Config::parse(&format!("{w}[time]\nepoch_file = \"/tmp/e\"\n")).unwrap();
        assert_eq!(c.time.epoch_file, Some(PathBuf::from("/tmp/e")));
        assert!(Config::parse(&format!("{w}[time]\nepoch_file = \"rel\"\n")).unwrap_err().contains("epoch_file"));
    }

    #[test]
    fn default_metrics_follow_order() {
        let c = Config::parse(
            "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[[wan]]\nname=\"b\"\ninterface=\"eth*\"\n",
        )
        .unwrap();
        assert_eq!((c.wans[0].metric, c.wans[1].metric), (100, 200));
    }

    #[test]
    fn static_wan() {
        let c = Config::parse(
            "[[wan]]\nname=\"s\"\ninterface=\"usb0\"\nmethod=\"static\"\naddress=\"10.55.0.2/24\"\ngateway=\"10.55.0.1\"\ndns=[\"10.55.0.1\"]\n",
        )
        .unwrap();
        assert_eq!(
            c.wans[0].method,
            Method::Static {
                address: Ipv4Addr::new(10, 55, 0, 2),
                prefix: 24,
                gateway: Some(Ipv4Addr::new(10, 55, 0, 1)),
                dns: vec![Ipv4Addr::new(10, 55, 0, 1)]
            }
        );
    }

    #[test]
    fn rejects_bad_configs() {
        let cases = [
            ("", "no [[wan]]"),
            ("[[wan]]\nname=\"a\"\ninterface=\"wlan0\"\n", "never manage"),
            ("[[wan]]\nname=\"a\"\ninterface=\"wl*\"\n", "never manage"),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"wlan1\"\n",
                "belong to apd",
            ),
            ("[[wan]]\nname=\"a\"\ninterface=\"*\"\n", "use a name"),
            ("[[wan]]\nname=\"a\"\ninterface=\"l*\"\n", "never manage"),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[[wan]]\nname=\"a\"\ninterface=\"eth0\"\n",
                "duplicate name",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[[wan]]\nname=\"b\"\ninterface=\"usb0\"\n",
                "already used",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\nmethod=\"static\"\n",
                "needs address",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\nmethod=\"static\"\naddress=\"10.0.0.2/24\"\ngateway=\"10.1.0.1\"\n",
                "outside",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\naddress=\"10.0.0.2/24\"\n",
                "only for method",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\nmethod=\"pppoe\"\n",
                "must be \"dhcp\"",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\nmetric=5\n",
                "higher than failover.active_metric",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[failover]\nprobes=[\"127.0.0.1\"]\n",
                "loopback",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[failover]\nprobes=[\"x\"]\n",
                "not an IPv4",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[failover]\ninterval_s=2\ntimeout_ms=2000\n",
                "shorter than",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[dns]\nextra=[\"127.0.0.53\"]\n",
                "127.0.0.53",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[dns]\nsearch=[\"bad name\"]\n",
                "not a domain",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n[time]\nservers=[\"bad name!\"]\n",
                "not a host name",
            ),
            (
                "[[wan]]\nname=\"a\"\ninterface=\"usb0\"\nbogus=1\n",
                "unknown field",
            ),
            (
                "[[wan]]\nname=\"a b\"\ninterface=\"usb0\"\n",
                "must be 1-32",
            ),
            (
                "hostname=\"a.b\"\n[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n",
                "single label",
            ),
        ];
        for (text, want) in cases {
            let e = Config::parse(text).unwrap_err();
            assert!(
                e.contains(want),
                "config {text:?}: expected {want:?} in {e:?}"
            );
        }
    }

    #[test]
    fn dns_names() {
        assert!(valid_dns_name("lan"));
        assert!(valid_dns_name("pool.ntp.org"));
        for bad in [
            "",
            "a..b",
            "-a",
            "a-",
            "a b",
            "a\nnameserver 1.2.3.4",
            "a;b",
        ] {
            assert!(!valid_dns_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn ipv6_section() {
        let c = Config::parse(GOOD).unwrap();
        assert!(!c.ipv6.enabled && c.wans.iter().all(|w| !w.ipv6), "absent: IPv4 only");
        assert!(c.summary().ends_with("ipv6 off"));
        let c = Config::parse(&format!("{GOOD}\n[ipv6]\nprefix_hint = 56\nia_na = true\n")).unwrap();
        assert!(c.ipv6.enabled && c.wans.iter().all(|w| w.ipv6));
        assert_eq!((c.ipv6.prefix_hint, c.ipv6.ia_na, c.ipv6.slaac, c.ipv6.dhcpv6), (56, true, true, true));
        assert!(c.summary().contains("ipv6 on server+ethernet (dhcpv6 pd /56 + address, slaac)"), "{}", c.summary());
        let c = Config::parse(&GOOD.replace("metric = 200", "metric = 200\nipv6 = false").replace("[failover]", "[ipv6]\n[failover]")).unwrap();
        assert_eq!(c.wans.iter().map(|w| w.ipv6).collect::<Vec<_>>(), [true, false]);
        for (t, want) in [("[ipv6]\nprefix_hint = 70\n", "32..=64"), ("[ipv6]\nbogus = 1\n", "unknown field")] {
            let e = Config::parse(&format!("[[wan]]\nname=\"a\"\ninterface=\"usb0\"\n{t}")).unwrap_err();
            assert!(e.contains(want), "{e}");
        }
    }

    #[test]
    fn subnet_math() {
        let n = Ipv4Addr::new(10, 55, 0, 9);
        assert!(in_subnet(Ipv4Addr::new(10, 55, 0, 1), n, 24));
        assert!(!in_subnet(Ipv4Addr::new(10, 55, 1, 1), n, 24));
        assert!(in_subnet(Ipv4Addr::new(10, 1, 2, 3), n, 8));
    }
}
