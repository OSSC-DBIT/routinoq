//! /etc/routerd.toml: parsing and validation. Every check produces a message naming the field.

use crate::ipv6::Ipv6Config;
use crate::ipv6::plan::DefaultRouter;
use crate::ipv6::prefix::Prefix6;
use serde::Deserialize;
use std::collections::HashSet;
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub type Mac = [u8; 6];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    /// The original single-LAN keys: when present they define LAN "lan" (the primary LAN).
    lan_interface: Option<String>,
    lan_address: Option<String>,
    #[serde(default = "default_domain")]
    domain: String,
    #[serde(default = "default_router_name")]
    router_name: String,
    #[serde(default = "default_state_dir")]
    state_dir: String,
    dhcp: Option<RawDhcp>,
    /// Further LANs (e.g. the guest Wi-Fi): `[[lan]]` tables.
    #[serde(default, rename = "lan")]
    lans: Vec<RawLan>,
    #[serde(default)]
    dns: RawDns,
    /// IPv6 on the LANs; absent = off (the behaviour before IPv6 existed).
    ipv6: Option<RawIpv6>,
    /// Static routes (`[[route]]`), installed and kept by routerd.
    #[serde(default, rename = "route")]
    routes: Vec<RawRoute>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRoute {
    dest: String,
    gateway: String,
    lan: Option<String>,
    metric: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    name: String,
    #[serde(default)]
    macs: Vec<String>,
    #[serde(default)]
    categories: Vec<String>,
    #[serde(default)]
    block: Vec<String>,
    #[serde(default)]
    allow: Vec<String>,
    #[serde(default)]
    safesearch: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIpv6 {
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "auto")]
    ula_prefix: String,
    #[serde(default = "fallback")]
    ula: String,
    #[serde(default = "default_wand_state")]
    wand_state: String,
    #[serde(default = "auto")]
    default_router: String,
    #[serde(default = "yes")]
    dhcpv6: bool,
    #[serde(default = "default_ra_interval")]
    ra_interval_s: u32,
    lans: Option<Vec<String>>,
    #[serde(default)]
    subnet: std::collections::BTreeMap<String, u32>,
}

fn yes() -> bool {
    true
}
fn auto() -> String {
    "auto".into()
}
fn fallback() -> String {
    "fallback".into()
}
fn default_wand_state() -> String {
    "/run/wand/state.json".into()
}
fn default_ra_interval() -> u32 {
    600
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLan {
    name: String,
    interface: Option<String>,
    address: Option<String>,
    isolated: Option<bool>,
    pool_start: Option<Ipv4Addr>,
    pool_end: Option<Ipv4Addr>,
    lease_seconds: Option<u32>,
    #[serde(default, rename = "static")]
    statics: Vec<RawStatic>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDhcp {
    pool_start: Ipv4Addr,
    pool_end: Ipv4Addr,
    #[serde(default = "default_lease")]
    lease_seconds: u32,
    #[serde(default, rename = "static")]
    statics: Vec<RawStatic>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStatic {
    mac: String,
    ip: Ipv4Addr,
    name: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum RawUpstreams {
    Mode(String),
    List(Vec<String>),
}

impl Default for RawUpstreams {
    fn default() -> Self {
        RawUpstreams::Mode("resolv.conf".into())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawDns {
    upstreams: RawUpstreams,
    cache_size: usize,
    min_ttl: u32,
    max_ttl: u32,
    negative_ttl_max: u32,
    timeout_ms: u64,
    local_ttl: u32,
    blocking: RawBlocking,
    /// Category lists for the profiles: NAME -> <category_dir>/NAME.txt.
    category_dir: String,
    /// Per-client filtering profiles (`[[dns.profile]]`).
    #[serde(rename = "profile")]
    profiles: Vec<RawProfile>,
    /// Fixed names for addresses outside the LANs (`[[dns.host]]`: the upstream server).
    #[serde(rename = "host")]
    hosts: Vec<RawHost>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHost {
    name: String,
    ip: String,
}

impl Default for RawDns {
    fn default() -> Self {
        RawDns {
            upstreams: RawUpstreams::default(),
            cache_size: 2048,
            min_ttl: 0,
            max_ttl: 86400,
            negative_ttl_max: 3600,
            timeout_ms: 1500,
            local_ttl: 60,
            blocking: RawBlocking::default(),
            category_dir: DEFAULT_CATEGORY_DIR.into(),
            profiles: Vec::new(),
            hosts: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
struct RawBlocking {
    enabled: bool,
    lists: Vec<String>,
    allow: Vec<String>,
    deny: Vec<String>,
    response: String,
    /// LAN names the blocking applies to; absent = every LAN.
    lans: Option<Vec<String>>,
    /// Berserk mode: until this unix time the strict lists apply too, on every LAN.
    strict_until: Option<u64>,
    strict_lists: Vec<String>,
}

impl Default for RawBlocking {
    fn default() -> Self {
        RawBlocking {
            enabled: false,
            lists: vec![DEFAULT_BLOCKLISTS.to_string()],
            allow: vec![],
            deny: vec![],
            response: "nxdomain".into(),
            lans: None,
            strict_until: None,
            strict_lists: vec![DEFAULT_STRICT_LISTS.to_string()],
        }
    }
}

/// Where downloaded blocklists go (a separate timer fetches them; routerd only reads).
pub const DEFAULT_BLOCKLISTS: &str = "/var/lib/routerd/blocklists/*.txt";
/// The much stricter lists Berserk mode adds (same timer; loaded only while it is on).
pub const DEFAULT_STRICT_LISTS: &str = "/var/lib/routerd/strict/*.txt";
/// Always part of the strict lists: how browsers and phones look for a way around the router's DNS
/// (Firefox's canary name, Apple's relay, discovery of encrypted resolvers: RFC 9462).
pub const STRICT_NAMES: [&str; 4] = ["use-application-dns.net", "mask.icloud.com", "mask-h2.icloud.com", "resolver.arpa"];
/// Name of the LAN defined by the original top-level keys.
pub const PRIMARY_LAN: &str = "lan";

fn default_domain() -> String {
    "lan".into()
}
fn default_router_name() -> String {
    "router".into()
}
fn default_state_dir() -> String {
    "/var/lib/routerd".into()
}
fn default_lease() -> u32 {
    43200
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticLease {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Upstreams {
    /// Read `nameserver` lines from this file (re-read when it changes).
    ResolvConf(PathBuf),
    List(Vec<SocketAddr>),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BlockResponse {
    /// NXDOMAIN: the name does not exist
    NxDomain,
    /// 0.0.0.0 for A, :: for AAAA, no data for other types
    Null,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlockingConfig {
    pub enabled: bool,
    /// File patterns; `*` and `?` are allowed in the last path component only.
    pub lists: Vec<PathBuf>,
    /// Names (and everything under them) never blocked; wins over any block entry.
    pub allow: Vec<String>,
    /// Names (and everything under them) always blocked, in addition to the lists.
    pub deny: Vec<String>,
    pub response: BlockResponse,
    /// LANs it applies to; None = all.
    pub lans: Option<Vec<String>>,
    pub strict_until: Option<u64>,
    pub strict_lists: Vec<PathBuf>,
}

impl BlockingConfig {
    pub fn applies_to(&self, lan: &str) -> bool {
        self.enabled && self.lans.as_ref().is_none_or(|l| l.iter().any(|n| n == lan))
    }

    /// Berserk mode at `now` (unix). Asked for every query, so its end needs nobody to act.
    pub fn strict_at(&self, now: u64) -> bool {
        self.strict_until.is_some_and(|t| now < t)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DnsConfig {
    pub upstreams: Upstreams,
    pub cache_size: usize,
    pub min_ttl: u32,
    pub max_ttl: u32,
    pub negative_ttl_max: u32,
    pub timeout: Duration,
    pub local_ttl: u32,
    pub blocking: BlockingConfig,
    /// Where the category lists are (`<dir>/<name>.txt`).
    pub category_dir: PathBuf,
    /// Per-client filtering profiles, by device MAC.
    pub profiles: Vec<ProfileConfig>,
    /// `[[dns.host]]`: `<name>.<domain>` (and `<name>`) answered with this IPv4 address, on every LAN.
    pub hosts: Vec<LocalHost>,
}

/// A fixed local name for an address outside the LANs (the upstream server: `server.lan`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalHost {
    pub name: String,
    pub ip: Ipv4Addr,
}

pub const MAX_HOSTS: usize = 32;

/// The fixed category names a profile may block (lists downloaded by the blocklists timer).
pub const CATEGORIES: [&str; 4] = ["adult", "gambling", "social", "fakenews"];
pub const DEFAULT_CATEGORY_DIR: &str = "/var/lib/routerd/categories";
pub const MAX_PROFILES: usize = 16;
pub const MAX_PROFILE_MACS: usize = 64;
pub const MAX_PROFILE_NAMES: usize = 1000;
pub const MAX_ROUTES: usize = 32;
pub const DEFAULT_ROUTE_METRIC: u32 = 100;

/// One `[[dns.profile]]`: what its devices may resolve.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileConfig {
    pub name: String,
    pub macs: Vec<Mac>,
    /// Names from CATEGORIES.
    pub categories: Vec<String>,
    /// Extra names blocked for this profile (normalised).
    pub block: Vec<String>,
    /// Never blocked for this profile (wins over the global list, the categories and `block`).
    pub allow: Vec<String>,
    /// Google, Bing, YouTube (and DuckDuckGo) SafeSearch through DNS answers.
    pub safesearch: bool,
}

/// One `[[route]]`.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteConfig {
    pub dest: IpAddr,
    pub prefix: u8,
    pub gateway: IpAddr,
    /// Index of the LAN whose interface the route uses (None: the kernel finds the next hop).
    pub lan: Option<usize>,
    pub metric: u32,
}

impl RouteConfig {
    pub fn dest_text(&self) -> String {
        format!("{}/{}", self.dest, self.prefix)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DhcpConfig {
    pub pool_start: Ipv4Addr,
    pub pool_end: Ipv4Addr,
    pub lease_seconds: u32,
    pub statics: Vec<StaticLease>,
}

/// One LAN routerd serves: an interface, the router's address on it, a DHCP pool and its own
/// view of local names (a client only resolves the router and clients of its own LAN).
#[derive(Debug, Clone, PartialEq)]
pub struct Lan {
    pub name: String,
    pub interface: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    /// A guest LAN: rfw keeps it away from the other LANs; for routerd it only changes defaults.
    pub isolated: bool,
    pub dhcp: DhcpConfig,
}

impl Lan {
    pub fn net(&self) -> Net {
        Net::new(self.ip, self.prefix)
    }

    pub fn address(&self) -> String {
        format!("{}/{}", self.ip, self.prefix)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The primary LAN (also `lans[0]`), kept as fields for the single-LAN code paths.
    pub lan_interface: String,
    pub lan_ip: Ipv4Addr,
    pub prefix: u8,
    pub domain: String,
    pub router_name: String,
    pub state_dir: PathBuf,
    pub dhcp: DhcpConfig,
    pub dns: DnsConfig,
    /// Every LAN, primary first.
    pub lans: Vec<Lan>,
    /// `[ipv6]`; None = IPv6 off.
    pub ipv6: Option<Ipv6Config>,
    /// Static routes (`[[route]]`), reloadable.
    pub routes: Vec<RouteConfig>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string().trim_end().to_string())?;
        let mut errs = Vec::new();

        let domain = raw.domain.to_ascii_lowercase();
        if let Err(e) = check_domain(&domain) {
            errs.push(format!("domain {:?}: {e}", raw.domain));
        }
        let router_name = raw.router_name.to_ascii_lowercase();
        if let Err(e) = check_label(&router_name) {
            errs.push(format!("router_name {:?}: {e}", raw.router_name));
        }

        // The LAN list: the original top-level keys (LAN "lan") first, then [[lan]] tables.
        let mut lans: Vec<Lan> = Vec::new();
        match (&raw.lan_interface, &raw.lan_address, &raw.dhcp) {
            (Some(iface), Some(addr), Some(d)) => {
                let spec = LanSpec {
                    what: String::new(),
                    name: PRIMARY_LAN.into(),
                    interface: iface.clone(),
                    address: addr.clone(),
                    isolated: false,
                    pool: Some((d.pool_start, d.pool_end)),
                    lease_seconds: d.lease_seconds,
                    statics: &d.statics,
                    fields: Fields::TOP_LEVEL,
                };
                match spec.validate(&router_name, &mut errs) {
                    Some(l) => lans.push(l),
                    None => return Err(join(errs)),
                }
            }
            (None, None, None) => {}
            _ => errs.push("lan_interface, lan_address and [dhcp] must be given together (or use [[lan]] tables)".into()),
        }
        for (i, r) in raw.lans.iter().enumerate() {
            let what = format!("lan[{i}].");
            let name = r.name.to_ascii_lowercase();
            if let Err(e) = check_label(&name) {
                errs.push(format!("{what}name {:?}: {e}", r.name));
                continue;
            }
            let guest = name == "guest";
            let (interface, address) = match (&r.interface, &r.address) {
                (Some(i), Some(a)) => (i.clone(), a.clone()),
                (i, a) if guest => (
                    i.clone().unwrap_or_else(|| GUEST_INTERFACE.into()),
                    a.clone().unwrap_or_else(|| GUEST_ADDRESS.into()),
                ),
                _ => {
                    errs.push(format!("{what}interface and {what}address are required (only \"guest\" has defaults)"));
                    continue;
                }
            };
            let pool = match (r.pool_start, r.pool_end) {
                (Some(a), Some(b)) => Some((a, b)),
                (None, None) => None,
                _ => {
                    errs.push(format!("{what}pool_start and {what}pool_end must be given together"));
                    continue;
                }
            };
            let spec = LanSpec {
                what,
                name,
                interface,
                address,
                isolated: r.isolated.unwrap_or(guest),
                pool,
                lease_seconds: r.lease_seconds.unwrap_or(if guest { 3600 } else { default_lease() }),
                statics: &r.statics,
                fields: Fields::TABLE,
            };
            if let Some(l) = spec.validate(&router_name, &mut errs) {
                lans.push(l);
            }
        }
        if lans.is_empty() && errs.is_empty() {
            errs.push("no LAN configured: set lan_interface, lan_address and [dhcp], or add a [[lan]] table".into());
        }
        for (i, a) in lans.iter().enumerate() {
            for b in &lans[..i] {
                if a.name == b.name {
                    errs.push(format!("lan {:?}: name used twice", a.name));
                }
                if a.interface == b.interface {
                    errs.push(format!("lan {:?}: interface {} is already used by lan {:?}", a.name, a.interface, b.name));
                }
                if a.net().contains(b.ip) || b.net().contains(a.ip) {
                    errs.push(format!("lan {:?}: {} overlaps lan {:?} {}", a.name, a.address(), b.name, b.address()));
                }
            }
        }

        let r = &raw.dns;
        let own: Vec<Ipv4Addr> = lans.iter().map(|l| l.ip).collect();
        let upstreams = match &r.upstreams {
            RawUpstreams::Mode(m) if m == "resolv.conf" => Upstreams::ResolvConf(PathBuf::from("/etc/resolv.conf")),
            RawUpstreams::Mode(m) => {
                errs.push(format!("dns.upstreams {m:?}: must be \"resolv.conf\" or a list of addresses"));
                Upstreams::List(vec![])
            }
            RawUpstreams::List(list) => {
                let mut out = Vec::new();
                if list.is_empty() {
                    errs.push("dns.upstreams: empty list".into());
                }
                for a in list {
                    match parse_upstream(a) {
                        Ok(sa) if sa.port() == 53 && matches!(sa.ip(), IpAddr::V4(ip) if own.contains(&ip)) => {
                            errs.push(format!("dns.upstreams {a:?}: is routerd itself (loop)"))
                        }
                        Ok(sa) if sa.ip().is_unspecified() => errs.push(format!("dns.upstreams {a:?}: unspecified address")),
                        Ok(sa) => out.push(sa),
                        Err(e) => errs.push(format!("dns.upstreams {a:?}: {e}")),
                    }
                }
                Upstreams::List(out)
            }
        };
        if r.cache_size > 1_000_000 {
            errs.push(format!("dns.cache_size {}: must be <= 1000000", r.cache_size));
        }
        if r.min_ttl > r.max_ttl {
            errs.push(format!("dns.min_ttl {} is greater than dns.max_ttl {}", r.min_ttl, r.max_ttl));
        }
        if r.max_ttl > 604_800 {
            errs.push(format!("dns.max_ttl {}: must be <= 604800", r.max_ttl));
        }
        if !(100..=10_000).contains(&r.timeout_ms) {
            errs.push(format!("dns.timeout_ms {}: must be 100..=10000", r.timeout_ms));
        }
        if !(1..=86_400).contains(&r.local_ttl) {
            errs.push(format!("dns.local_ttl {}: must be 1..=86400", r.local_ttl));
        }
        let blocking = parse_blocking(&r.blocking, &lans, &mut errs);
        let profiles = parse_profiles(&r.profiles, &mut errs);
        let hosts = parse_hosts(&r.hosts, &router_name, &lans, &mut errs);
        let category_dir = PathBuf::from(&r.category_dir);
        if !category_dir.is_absolute() || r.category_dir.contains(['*', '?']) {
            errs.push(format!("dns.category_dir {:?}: must be an absolute directory path", r.category_dir));
        }
        let routes = parse_routes(&raw.routes, &lans, &mut errs);
        let ipv6 = raw.ipv6.as_ref().filter(|v| v.enabled).map(|v| parse_ipv6(v, &lans, &mut errs));

        let state_dir = PathBuf::from(&raw.state_dir);
        if !state_dir.is_absolute() {
            errs.push(format!("state_dir {:?}: must be an absolute path", raw.state_dir));
        }

        if !errs.is_empty() {
            return Err(join(errs));
        }
        let p = lans[0].clone();
        Ok(Config {
            lan_interface: p.interface,
            lan_ip: p.ip,
            prefix: p.prefix,
            domain,
            router_name,
            state_dir,
            dhcp: p.dhcp,
            dns: DnsConfig {
                upstreams,
                cache_size: r.cache_size,
                min_ttl: r.min_ttl,
                max_ttl: r.max_ttl,
                negative_ttl_max: r.negative_ttl_max.min(r.max_ttl),
                timeout: Duration::from_millis(r.timeout_ms),
                local_ttl: r.local_ttl,
                blocking,
                category_dir,
                profiles,
                hosts,
            },
            lans,
            ipv6,
            routes,
        })
    }

    #[cfg(test)]
    pub fn net(&self) -> Net {
        Net::new(self.lan_ip, self.prefix)
    }

    /// Settings that need a restart (sockets, addresses, lease file) when they change.
    pub fn restart_fields_differ(&self, other: &Config) -> Option<&'static str> {
        if self.lan_interface != other.lan_interface {
            Some("lan_interface")
        } else if self.lan_ip != other.lan_ip || self.prefix != other.prefix {
            Some("lan_address")
        } else if self.dhcp.pool_start != other.dhcp.pool_start || self.dhcp.pool_end != other.dhcp.pool_end {
            Some("dhcp pool")
        } else if self.state_dir != other.state_dir {
            Some("state_dir")
        } else if self.ipv6 != other.ipv6 {
            Some("[ipv6]")
        } else if self.lans.len() != other.lans.len()
            || self.lans.iter().zip(&other.lans).any(|(a, b)| {
                a.name != b.name
                    || a.interface != b.interface
                    || a.ip != b.ip
                    || a.prefix != b.prefix
                    || a.dhcp.pool_start != b.dhcp.pool_start
                    || a.dhcp.pool_end != b.dhcp.pool_end
            })
        {
            Some("[[lan]] tables")
        } else {
            None
        }
    }


    pub fn summary(&self) -> String {
        let up = match &self.dns.upstreams {
            Upstreams::ResolvConf(p) => format!("from {}", p.display()),
            Upstreams::List(l) => l.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", "),
        };
        format!(
            "lan {} {}/{}, pool {}-{}, lease {}s, {} static, domain {}, router {}.{}, dns upstreams {}, cache {}",
            self.lan_interface,
            self.lan_ip,
            self.prefix,
            self.dhcp.pool_start,
            self.dhcp.pool_end,
            self.dhcp.lease_seconds,
            self.dhcp.statics.len(),
            self.domain,
            self.router_name,
            self.domain,
            up,
            self.dns.cache_size
        ) + &self.extra_summary()
    }

    fn extra_summary(&self) -> String {
        let mut s = String::new();
        for l in &self.lans[1..] {
            let _ = write!(
                s,
                "; lan {} {} {}, pool {}-{}, lease {}s{}",
                l.name,
                l.interface,
                l.address(),
                l.dhcp.pool_start,
                l.dhcp.pool_end,
                l.dhcp.lease_seconds,
                if l.isolated { ", isolated" } else { "" }
            );
        }
        if let Some(v6) = &self.ipv6 {
            let lans: Vec<String> = v6.lans.iter().map(|(i, s)| format!("{} (subnet {s})", self.lans[*i].name)).collect();
            let _ = write!(
                s,
                "; ipv6 on {}, ula {}{}, default router {}, dhcpv6 {}, RA every <= {}s",
                lans.join(" + "),
                v6.ula_prefix.map_or("auto".to_string(), |p| p.to_string()),
                if v6.ula_always { " (always)" } else { "" },
                match v6.default_router { DefaultRouter::Auto => "auto", DefaultRouter::Always => "always", DefaultRouter::Never => "never" },
                if v6.dhcpv6 { "on" } else { "off" },
                v6.ra_interval
            );
        }
        if !self.dns.profiles.is_empty() {
            let names: Vec<&str> = self.dns.profiles.iter().map(|p| p.name.as_str()).collect();
            let _ = write!(s, "; {} filtering profile(s): {}", names.len(), names.join(", "));
        }
        if !self.routes.is_empty() {
            let r: Vec<String> = self.routes.iter().map(|r| format!("{} via {}", r.dest_text(), r.gateway)).collect();
            let _ = write!(s, "; static routes: {}", r.join(", "));
        }
        let b = &self.dns.blocking;
        if b.enabled {
            let on = b.lans.as_ref().map_or("all LANs".to_string(), |l| l.join("+"));
            let _ = write!(s, "; blocking on {on} ({} list patterns, {} deny, {} allow)", b.lists.len(), b.deny.len(), b.allow.len());
        }
        s
    }
}

/// Guest LAN defaults (docs/status-files.md).
pub const GUEST_INTERFACE: &str = "wlan0g";
pub const GUEST_ADDRESS: &str = "10.43.0.1/24";

fn join(errs: Vec<String>) -> String {
    let mut msg = String::new();
    for e in errs {
        let _ = writeln!(msg, "{e}");
    }
    msg.trim_end().to_string()
}

/// Field names used in messages: the top-level form keeps the original messages unchanged.
struct Fields {
    interface: &'static str,
    address: &'static str,
    pool_start: &'static str,
    pool_end: &'static str,
    pool: &'static str,
    lease: &'static str,
    statics: &'static str,
}

impl Fields {
    const TOP_LEVEL: Fields = Fields {
        interface: "lan_interface",
        address: "lan_address",
        pool_start: "dhcp.pool_start",
        pool_end: "dhcp.pool_end",
        pool: "dhcp pool",
        lease: "dhcp.lease_seconds",
        statics: "dhcp.static",
    };
    const TABLE: Fields = Fields {
        interface: "interface",
        address: "address",
        pool_start: "pool_start",
        pool_end: "pool_end",
        pool: "pool",
        lease: "lease_seconds",
        statics: "static",
    };
}

struct LanSpec<'a> {
    /// message prefix ("" for the top-level keys, "lan[1]." for tables)
    what: String,
    name: String,
    interface: String,
    address: String,
    isolated: bool,
    /// None: the default pool .100-.199 of the subnet (only for [[lan]] tables)
    pool: Option<(Ipv4Addr, Ipv4Addr)>,
    lease_seconds: u32,
    statics: &'a [RawStatic],
    fields: Fields,
}

impl LanSpec<'_> {
    fn validate(&self, router_name: &str, errs: &mut Vec<String>) -> Option<Lan> {
        let (w, f) = (&self.what, &self.fields);
        let iface = &self.interface;
        if iface.is_empty() || iface.len() > 15 || !iface.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
            errs.push(format!("{w}{} {iface:?}: must be 1-15 characters of [A-Za-z0-9-_.]", f.interface));
        }
        let (ip, prefix) = match parse_cidr(&self.address) {
            Ok(v) => v,
            Err(e) => {
                errs.push(format!("{w}{} {:?}: {e}", f.address, self.address));
                return None;
            }
        };
        let net = Net::new(ip, prefix);
        if ip == net.network || ip == net.broadcast {
            errs.push(format!("{w}{} {ip}: is the network or broadcast address of /{prefix}", f.address));
        }
        let (pool_start, pool_end) = self.pool.unwrap_or_else(|| {
            let n = u32::from(net.network);
            let first = n + 100;
            let last = (n + 199).min(u32::from(net.broadcast) - 1);
            (Ipv4Addr::from(first), Ipv4Addr::from(last))
        });
        let (ps, pe) = (u32::from(pool_start), u32::from(pool_end));
        for (field, ip2) in [(f.pool_start, pool_start), (f.pool_end, pool_end)] {
            if !net.contains(ip2) {
                errs.push(format!("{w}{field} {ip2}: outside {} {ip}/{prefix}", f.address));
            } else if ip2 == net.network || ip2 == net.broadcast {
                errs.push(format!("{w}{field} {ip2}: is the network or broadcast address"));
            }
        }
        if ps > pe {
            errs.push(format!("{w}{} {pool_start} is after {w}{} {pool_end}", f.pool_start, f.pool_end));
        } else if (ps..=pe).contains(&u32::from(ip)) {
            errs.push(format!("{w}{} {pool_start}-{pool_end} contains {} {ip}", f.pool, f.address));
        }
        if !(120..=31_536_000).contains(&self.lease_seconds) {
            errs.push(format!("{w}{} {}: must be 120..=31536000", f.lease, self.lease_seconds));
        }

        let mut statics = Vec::new();
        let (mut macs, mut ips, mut names) = (HashSet::new(), HashSet::new(), HashSet::new());
        for (i, s) in self.statics.iter().enumerate() {
            let what = format!("{w}{}[{i}]", f.statics);
            let mac = match parse_mac(&s.mac) {
                Ok(m) => m,
                Err(e) => {
                    errs.push(format!("{what}.mac {:?}: {e}", s.mac));
                    continue;
                }
            };
            if !net.contains(s.ip) || s.ip == net.network || s.ip == net.broadcast || s.ip == ip {
                errs.push(format!("{what}.ip {}: must be a host address in {ip}/{prefix} other than {}", s.ip, f.address));
            }
            if !macs.insert(mac) {
                errs.push(format!("{what}.mac {}: listed twice", s.mac));
            }
            if !ips.insert(s.ip) {
                errs.push(format!("{what}.ip {}: listed twice", s.ip));
            }
            let name = match &s.name {
                Some(n) => {
                    let n = n.to_ascii_lowercase();
                    if let Err(e) = check_label(&n) {
                        errs.push(format!("{what}.name {n:?}: {e}"));
                    } else if n == router_name {
                        errs.push(format!("{what}.name {n:?}: is the router_name"));
                    } else if !names.insert(n.clone()) {
                        errs.push(format!("{what}.name {n:?}: listed twice"));
                    }
                    Some(n)
                }
                None => None,
            };
            statics.push(StaticLease { mac, ip: s.ip, name });
        }
        Some(Lan {
            name: self.name.clone(),
            interface: iface.clone(),
            ip,
            prefix,
            isolated: self.isolated,
            dhcp: DhcpConfig { pool_start, pool_end, lease_seconds: self.lease_seconds, statics },
        })
    }
}

fn parse_blocking(r: &RawBlocking, lans: &[Lan], errs: &mut Vec<String>) -> BlockingConfig {
    let response = match r.response.as_str() {
        "nxdomain" => BlockResponse::NxDomain,
        "null" => BlockResponse::Null,
        other => {
            errs.push(format!("dns.blocking.response {other:?}: must be \"nxdomain\" or \"null\""));
            BlockResponse::NxDomain
        }
    };
    let mut paths = |list: &[String], field: &str| -> Vec<PathBuf> {
        let mut out = Vec::new();
        for l in list {
            let p = PathBuf::from(l);
            let dir_has_glob = p.parent().is_some_and(|d| d.to_string_lossy().contains(['*', '?']));
            if !p.is_absolute() || dir_has_glob || p.file_name().is_none() {
                errs.push(format!("dns.blocking.{field} {l:?}: must be an absolute path; * and ? only in the file name"));
            } else {
                out.push(p);
            }
        }
        out
    };
    let lists = paths(&r.lists, "lists");
    let strict_lists = paths(&r.strict_lists, "strict_lists");
    let mut names = |list: &[String], field: &str| -> Vec<String> {
        let mut out = Vec::new();
        for n in list {
            match crate::dns::block::normalize_domain(n, 1) {
                Some(d) => out.push(d),
                None => errs.push(format!("dns.blocking.{field} {n:?}: not a domain name")),
            }
        }
        out
    };
    let allow = names(&r.allow, "allow");
    let deny = names(&r.deny, "deny");
    if let Some(l) = &r.lans {
        for n in l {
            if !lans.iter().any(|x| &x.name == n) {
                errs.push(format!("dns.blocking.lans {n:?}: no such LAN"));
            }
        }
    }
    BlockingConfig { enabled: r.enabled, lists, allow, deny, response, lans: r.lans.clone(), strict_until: r.strict_until, strict_lists }
}

fn parse_profiles(raw: &[RawProfile], errs: &mut Vec<String>) -> Vec<ProfileConfig> {
    if raw.len() > MAX_PROFILES {
        errs.push(format!("dns.profile: at most {MAX_PROFILES} profiles"));
    }
    let mut out: Vec<ProfileConfig> = Vec::new();
    let mut all_macs: Vec<(Mac, String)> = Vec::new();
    for (i, p) in raw.iter().enumerate() {
        let what = format!("dns.profile[{i}]");
        let name_ok = !p.name.is_empty() && p.name.len() <= 32 && p.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !name_ok {
            errs.push(format!("{what}.name {:?}: 1-32 characters of a-z, 0-9, - and _", p.name));
        } else if out.iter().any(|o| o.name == p.name) {
            errs.push(format!("{what}.name {:?}: used twice", p.name));
        }
        if p.macs.len() > MAX_PROFILE_MACS {
            errs.push(format!("{what}.macs: at most {MAX_PROFILE_MACS} devices"));
        }
        let mut macs = Vec::new();
        for m in &p.macs {
            match parse_mac(m) {
                Ok(mac) => {
                    if let Some((_, other)) = all_macs.iter().find(|(x, _)| *x == mac) {
                        errs.push(format!("{what}.macs {m:?}: already in profile {other:?} (a device is in at most one profile)"));
                    } else {
                        all_macs.push((mac, p.name.clone()));
                        macs.push(mac);
                    }
                }
                Err(e) => errs.push(format!("{what}.macs {m:?}: {e}")),
            }
        }
        let mut categories: Vec<String> = Vec::new();
        for c in &p.categories {
            if !CATEGORIES.contains(&c.as_str()) {
                errs.push(format!("{what}.categories {c:?}: unknown category (one of {})", CATEGORIES.join(", ")));
            } else if categories.contains(c) {
                errs.push(format!("{what}.categories {c:?}: listed twice"));
            } else {
                categories.push(c.clone());
            }
        }
        let mut names = |list: &[String], field: &str| -> Vec<String> {
            if list.len() > MAX_PROFILE_NAMES {
                errs.push(format!("{what}.{field}: at most {MAX_PROFILE_NAMES} names"));
            }
            let mut v = Vec::new();
            for n in list {
                match crate::dns::block::normalize_domain(n, 1) {
                    Some(d) if !v.contains(&d) => v.push(d),
                    Some(_) => {}
                    None => errs.push(format!("{what}.{field} {n:?}: not a domain name")),
                }
            }
            v
        };
        let block = names(&p.block, "block");
        let allow = names(&p.allow, "allow");
        out.push(ProfileConfig { name: p.name.clone(), macs, categories, block, allow, safesearch: p.safesearch });
    }
    out
}

/// `a/len` with host bits zero.
fn parse_any_cidr(s: &str) -> Result<(IpAddr, u8), String> {
    let (ip, len) = s.split_once('/').ok_or("expected ADDRESS/PREFIX, e.g. 192.168.50.0/24")?;
    let ip: IpAddr = ip.parse().map_err(|_| "not an IP address")?;
    let len: u8 = len.parse().map_err(|_| "bad prefix length")?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    if len == 0 {
        return Err("a default route is wand's job, not a static route".into());
    }
    if len > max {
        return Err(format!("prefix length must be 1..={max}"));
    }
    let host_bits_zero = match ip {
        IpAddr::V4(a) => {
            let mask = if len == 32 { u32::MAX } else { !(u32::MAX >> len) };
            u32::from(a) & !mask == 0
        }
        IpAddr::V6(a) => {
            let mask = if len == 128 { u128::MAX } else { !(u128::MAX >> len) };
            u128::from(a) & !mask == 0
        }
    };
    if !host_bits_zero {
        return Err("host bits must be zero (give the network address)".into());
    }
    Ok((ip, len))
}

fn v4_overlaps(a: Ipv4Addr, alen: u8, b: Ipv4Addr, blen: u8) -> bool {
    let len = alen.min(blen);
    Net::new(a, len).network == Net::new(b, len).network
}

fn parse_routes(raw: &[RawRoute], lans: &[Lan], errs: &mut Vec<String>) -> Vec<RouteConfig> {
    if raw.len() > MAX_ROUTES {
        errs.push(format!("route: at most {MAX_ROUTES} static routes"));
    }
    let mut out: Vec<RouteConfig> = Vec::new();
    for (i, r) in raw.iter().enumerate() {
        let what = format!("route[{i}]");
        let (dest, prefix) = match parse_any_cidr(&r.dest) {
            Ok(v) => v,
            Err(e) => {
                errs.push(format!("{what}.dest {:?}: {e}", r.dest));
                continue;
            }
        };
        let gateway: IpAddr = match r.gateway.parse() {
            Ok(g) => g,
            Err(_) => {
                errs.push(format!("{what}.gateway {:?}: not an IP address", r.gateway));
                continue;
            }
        };
        if dest.is_ipv4() != gateway.is_ipv4() {
            errs.push(format!("{what}: dest and gateway must both be IPv4 or both IPv6"));
            continue;
        }
        let metric = r.metric.unwrap_or(DEFAULT_ROUTE_METRIC);
        if metric > 65_535 {
            errs.push(format!("{what}.metric {metric}: must be 0..=65535"));
        }
        let lan_idx = match &r.lan {
            None => None,
            Some(n) => match lans.iter().position(|l| &l.name == n) {
                Some(i) => Some(i),
                None => {
                    errs.push(format!("{what}.lan {n:?}: no such LAN"));
                    continue;
                }
            },
        };
        let lan = match (dest, gateway) {
            (IpAddr::V4(d), IpAddr::V4(g)) => {
                if d.is_loopback() || d.is_multicast() || d.is_broadcast() || d.octets()[0] == 0 || d.octets()[0] >= 240 {
                    errs.push(format!("{what}.dest {}: not a unicast network", r.dest));
                }
                for l in lans {
                    if v4_overlaps(d, prefix, l.ip, l.prefix) {
                        errs.push(format!("{what}.dest {}: overlaps lan {:?} {}", r.dest, l.name, l.address()));
                    }
                }
                match lans.iter().position(|l| l.net().contains(g)) {
                    Some(i) => {
                        let l = &lans[i];
                        let n = l.net();
                        if g == l.ip || g == n.network || g == n.broadcast {
                            errs.push(format!("{what}.gateway {g}: must be a host on lan {:?} other than the router", l.name));
                        }
                        if lan_idx.is_some_and(|x| x != i) {
                            errs.push(format!("{what}.lan: the gateway {g} is on lan {:?}", l.name));
                        }
                        Some(i)
                    }
                    None => {
                        errs.push(format!("{what}.gateway {g}: not inside any LAN of routerd (a static route goes through a host on the LAN)"));
                        None
                    }
                }
            }
            (IpAddr::V6(d), IpAddr::V6(g)) => {
                let du = u128::from(d);
                if d.is_loopback() || d.is_multicast() || du >> 118 == 0x3fa || d.is_unspecified() {
                    errs.push(format!("{what}.dest {}: not a unicast network (no link-local, multicast or loopback)", r.dest));
                }
                if g.is_unspecified() || g.is_multicast() || g.is_loopback() {
                    errs.push(format!("{what}.gateway {g}: not a unicast address"));
                }
                let link_local = u128::from(g) >> 118 == 0x3fa;
                if link_local && lan_idx.is_none() {
                    errs.push(format!("{what}.lan: needed for the link-local gateway {g} (which LAN it is on)"));
                }
                lan_idx
            }
            _ => None,
        };
        if out.iter().any(|o| o.dest == dest && o.prefix == prefix && o.metric == metric) {
            errs.push(format!("{what}.dest {}: listed twice with metric {metric}", r.dest));
        }
        out.push(RouteConfig { dest, prefix, gateway, lan, metric });
    }
    out
}

fn parse_ipv6(r: &RawIpv6, lans: &[Lan], errs: &mut Vec<String>) -> Ipv6Config {
    let ula_prefix = match r.ula_prefix.as_str() {
        "auto" => None,
        s => match Prefix6::parse(s) {
            Ok(p) if p.is_ula() && p.len == 48 => Some(p),
            Ok(_) => {
                errs.push(format!("ipv6.ula_prefix {s:?}: must be a ULA /48 (fc00::/7), or \"auto\""));
                None
            }
            Err(e) => {
                errs.push(format!("ipv6.ula_prefix {e}"));
                None
            }
        },
    };
    let ula_always = match r.ula.as_str() {
        "fallback" => false,
        "always" => true,
        o => {
            errs.push(format!("ipv6.ula {o:?}: must be \"fallback\" or \"always\""));
            false
        }
    };
    let default_router = match r.default_router.as_str() {
        "auto" => DefaultRouter::Auto,
        "always" => DefaultRouter::Always,
        "never" => DefaultRouter::Never,
        o => {
            errs.push(format!("ipv6.default_router {o:?}: must be \"auto\", \"always\" or \"never\""));
            DefaultRouter::Auto
        }
    };
    let wand_state = PathBuf::from(&r.wand_state);
    if !wand_state.is_absolute() {
        errs.push(format!("ipv6.wand_state {:?}: must be an absolute path", r.wand_state));
    }
    if !(4..=1800).contains(&r.ra_interval_s) {
        errs.push(format!("ipv6.ra_interval_s {}: must be 4..=1800 (RFC 4861 MaxRtrAdvInterval)", r.ra_interval_s));
    }
    for n in r.subnet.keys().chain(r.lans.iter().flatten()) {
        if !lans.iter().any(|l| &l.name == n) {
            errs.push(format!("ipv6: no LAN named {n:?}"));
        }
    }
    let mut out: Vec<(usize, u32)> = Vec::new();
    for (i, l) in lans.iter().enumerate() {
        if r.lans.as_ref().is_some_and(|names| !names.contains(&l.name)) {
            continue;
        }
        let id = r.subnet.get(&l.name).copied().unwrap_or(i as u32);
        if id > 0xffff {
            errs.push(format!("ipv6.subnet.{} {id}: must be 0..=65535 (a /64 inside the ULA /48)", l.name));
        } else if let Some((j, _)) = out.iter().find(|(_, s)| *s == id) {
            errs.push(format!("ipv6.subnet.{} {id}: already used by lan {:?}", l.name, lans[*j].name));
        }
        out.push((i, id));
    }
    Ipv6Config { ula_prefix, ula_always, wand_state, default_router, dhcpv6: r.dhcpv6, ra_interval: r.ra_interval_s, lans: out }
}

/// An IPv4 subnet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Net {
    pub network: Ipv4Addr,
    pub broadcast: Ipv4Addr,
    pub mask: Ipv4Addr,
}

impl Net {
    pub fn new(ip: Ipv4Addr, prefix: u8) -> Net {
        let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix)) };
        let n = u32::from(ip) & mask;
        Net { network: n.into(), broadcast: (n | !mask).into(), mask: mask.into() }
    }

    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & u32::from(self.mask) == u32::from(self.network)
    }
}

fn parse_cidr(s: &str) -> Result<(Ipv4Addr, u8), String> {
    let (ip, prefix) = s.split_once('/').ok_or("expected IPv4/prefix, e.g. 10.42.0.1/24")?;
    let ip: Ipv4Addr = ip.parse().map_err(|_| "not an IPv4 address")?;
    let prefix: u8 = prefix.parse().map_err(|_| "bad prefix length")?;
    if !(8..=30).contains(&prefix) {
        return Err("prefix length must be 8..=30".into());
    }
    Ok((ip, prefix))
}

pub fn parse_mac(s: &str) -> Result<Mac, String> {
    let parts: Vec<&str> = s.split([':', '-']).collect();
    if parts.len() != 6 {
        return Err("expected six hex bytes like aa:bb:cc:dd:ee:ff".into());
    }
    let mut mac = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return Err("expected six hex bytes like aa:bb:cc:dd:ee:ff".into());
        }
        mac[i] = u8::from_str_radix(p, 16).map_err(|_| "not hex")?;
    }
    Ok(mac)
}

pub fn fmt_mac(m: &Mac) -> String {
    format!("{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
}

fn parse_upstream(s: &str) -> Result<SocketAddr, String> {
    if let Ok(sa) = s.parse::<SocketAddr>() {
        return Ok(sa);
    }
    s.parse::<IpAddr>().map(|ip| SocketAddr::new(ip, 53)).map_err(|_| "expected IP or IP:port".into())
}

/// `[[dns.host]]`: a label each (not the router's, not a reserved address's, once), an IPv4
/// address outside every LAN (LAN devices get their names from DHCP and reservations).
fn parse_hosts(raw: &[RawHost], router_name: &str, lans: &[Lan], errs: &mut Vec<String>) -> Vec<LocalHost> {
    if raw.len() > MAX_HOSTS {
        errs.push(format!("dns.host: at most {MAX_HOSTS} names"));
    }
    let statics: Vec<&str> = lans.iter().flat_map(|l| l.dhcp.statics.iter().filter_map(|s| s.name.as_deref())).collect();
    let mut out: Vec<LocalHost> = Vec::new();
    for h in raw {
        let ctx = format!("dns.host {:?}", h.name);
        if let Err(e) = check_label(&h.name) {
            errs.push(format!("{ctx}: {e}"));
            continue;
        }
        if h.name == router_name || statics.contains(&h.name.as_str()) || out.iter().any(|o| o.name == h.name) {
            errs.push(format!("{ctx}: the name is already used (router, an address reservation or another host)"));
            continue;
        }
        let Ok(ip) = h.ip.parse::<Ipv4Addr>() else {
            errs.push(format!("{ctx}: ip {:?} is not an IPv4 address", h.ip));
            continue;
        };
        if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() || lans.iter().any(|l| l.net().contains(ip)) {
            errs.push(format!("{ctx}: ip {ip} must be a host outside the LANs"));
            continue;
        }
        out.push(LocalHost { name: h.name.clone(), ip });
    }
    out
}

/// A DNS label as routerd accepts it for local names: 1-63 of [a-z0-9-], no leading/trailing '-'.
pub fn check_label(l: &str) -> Result<(), &'static str> {
    if l.is_empty() || l.len() > 63 {
        return Err("label must be 1-63 characters");
    }
    if !l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("only a-z, 0-9 and '-' are allowed");
    }
    if l.starts_with('-') || l.ends_with('-') {
        return Err("must not start or end with '-'");
    }
    Ok(())
}

fn check_domain(d: &str) -> Result<(), String> {
    if d.is_empty() || d.len() > 200 {
        return Err("must be 1-200 characters".into());
    }
    for l in d.split('.') {
        check_label(l).map_err(|e| format!("label {l:?}: {e}"))?;
    }
    Ok(())
}

/// Nameservers from resolv.conf text, skipping loopback (127.0.0.53 stubs included), scoped
/// IPv6 and routerd's own address.
pub fn parse_resolv_conf(text: &str, own: Ipv4Addr) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() != Some("nameserver") {
            continue;
        }
        let Some(addr) = it.next() else { continue };
        if addr.contains('%') {
            continue;
        }
        let Ok(ip) = addr.parse::<IpAddr>() else { continue };
        if ip.is_loopback() || ip.is_unspecified() || ip == IpAddr::V4(own) {
            continue;
        }
        let sa = SocketAddr::new(ip, 53);
        if !out.contains(&sa) {
            out.push(sa);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const GOOD: &str = r#"
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
[[dhcp.static]]
mac = "AA:bb:cc:dd:ee:01"
ip = "10.42.0.10"
name = "NAS"
[dns]
upstreams = ["1.1.1.1", "9.9.9.9:5353", "2606:4700::1111"]
"#;

    fn with(extra_replace: &[(&str, &str)]) -> Result<Config, String> {
        let mut t = GOOD.to_string();
        for (a, b) in extra_replace {
            assert!(t.contains(a), "{a}");
            t = t.replace(a, b);
        }
        Config::parse(&t)
    }

    #[test]
    fn good_config_and_defaults() {
        let c = Config::parse(GOOD).unwrap();
        assert_eq!(c.lan_ip, Ipv4Addr::new(10, 42, 0, 1));
        assert_eq!(c.prefix, 24);
        assert_eq!(c.domain, "lan");
        assert_eq!(c.router_name, "router");
        assert_eq!(c.dhcp.lease_seconds, 43200);
        assert_eq!(c.dhcp.statics[0].mac, [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01]);
        assert_eq!(c.dhcp.statics[0].name.as_deref(), Some("nas"));
        let Upstreams::List(l) = &c.dns.upstreams else { panic!() };
        assert_eq!(l.len(), 3);
        assert_eq!(l[1].port(), 5353);
        assert_eq!(l[2].port(), 53);
        assert_eq!(c.dns.cache_size, 2048);
        let n = c.net();
        assert_eq!(n.mask, Ipv4Addr::new(255, 255, 255, 0));
        assert_eq!(n.broadcast, Ipv4Addr::new(10, 42, 0, 255));
    }

    #[test]
    fn resolv_conf_mode_is_default() {
        let c = with(&[(r#"upstreams = ["1.1.1.1", "9.9.9.9:5353", "2606:4700::1111"]"#, "")]).unwrap();
        assert_eq!(c.dns.upstreams, Upstreams::ResolvConf("/etc/resolv.conf".into()));
    }

    #[test]
    fn rejects_bad_values() {
        let cases: &[(&str, &str, &str)] = &[
            ("10.42.0.199", "10.43.0.5", "outside lan_address"),
            ("10.42.0.100", "10.42.0.1", "contains lan_address"),
            ("10.42.0.100", "10.42.0.250\"\npool_end2 = \"x", "unknown field"),
            ("10.42.0.1/24", "10.42.0.1/31", "prefix length"),
            ("10.42.0.1/24", "10.42.0.0/24", "network or broadcast"),
            ("AA:bb:cc:dd:ee:01", "AA:bb:cc:dd:ee", "six hex bytes"),
            ("10.42.0.10", "10.42.1.10", "must be a host address"),
            ("\"NAS\"", "\"bad_name\"", "only a-z"),
            ("\"1.1.1.1\", ", "\"10.42.0.1\", ", "loop"),
            ("wlan0", "this-name-is-way-too-long", "lan_interface"),
        ];
        for (from, to, want) in cases {
            let err = with(&[(from, to)]).unwrap_err();
            assert!(err.contains(want), "{from} -> {to}: got {err:?}, want {want:?}");
        }
    }

    #[test]
    fn rejects_pool_reversed_and_duplicates() {
        let e = with(&[("pool_start = \"10.42.0.100\"", "pool_start = \"10.42.0.200\"")]).unwrap_err();
        assert!(e.contains("is after"), "{e}");
        let dup = GOOD.replace(
            "[dns]",
            "[[dhcp.static]]\nmac = \"aa:bb:cc:dd:ee:01\"\nip = \"10.42.0.10\"\n[dns]",
        );
        let e = Config::parse(&dup).unwrap_err();
        assert!(e.contains("mac") && e.contains("listed twice") && e.contains("ip 10.42.0.10: listed twice"), "{e}");
    }

    #[test]
    fn rejects_ttl_and_timeout() {
        let t = GOOD.replace("[dns]", "[dns]\nmin_ttl = 100\nmax_ttl = 10\ntimeout_ms = 5");
        let e = Config::parse(&t).unwrap_err();
        assert!(e.contains("min_ttl") && e.contains("timeout_ms"), "{e}");
    }

    #[test]
    fn resolv_conf_parsing() {
        let t = "# x\nnameserver 127.0.0.53\nnameserver 192.168.0.1\nnameserver ::1\nnameserver fe80::1%wlan0\n\
                 nameserver 10.42.0.1\nnameserver 2001:db8::53\nnameserver 192.168.0.1\noptions edns0\n";
        let got = parse_resolv_conf(t, Ipv4Addr::new(10, 42, 0, 1));
        assert_eq!(got, vec!["192.168.0.1:53".parse().unwrap(), "[2001:db8::53]:53".parse().unwrap()]);
    }

    #[test]
    fn guest_lan_defaults_and_only_tables() {
        let c = Config::parse(&format!("{GOOD}\n[[lan]]\nname = \"guest\"\n")).unwrap();
        assert_eq!(c.lans.len(), 2);
        let g = &c.lans[1];
        assert_eq!((g.name.as_str(), g.interface.as_str(), g.address().as_str()), ("guest", "wlan0g", "10.43.0.1/24"));
        assert!(g.isolated);
        assert_eq!((g.dhcp.pool_start, g.dhcp.pool_end), (Ipv4Addr::new(10, 43, 0, 100), Ipv4Addr::new(10, 43, 0, 199)));
        assert_eq!(g.dhcp.lease_seconds, 3600);
        assert_eq!(c.lans[0].name, PRIMARY_LAN);
        assert_eq!(c.lans[0].ip, c.lan_ip);
        assert!(c.summary().contains("; lan guest wlan0g 10.43.0.1/24"), "{}", c.summary());
        // a config made only of [[lan]] tables
        let t = "[[lan]]\nname = \"main\"\ninterface = \"eth1\"\naddress = \"192.168.50.1/24\"\npool_start = \"192.168.50.10\"\n\
                 pool_end = \"192.168.50.20\"\n[[lan.static]]\nmac = \"02:00:00:00:00:09\"\nip = \"192.168.50.9\"\nname = \"tv\"\n";
        let c = Config::parse(t).unwrap();
        assert_eq!((c.lan_interface.as_str(), c.lan_ip), ("eth1", Ipv4Addr::new(192, 168, 50, 1)));
        assert!(!c.lans[0].isolated);
        assert_eq!(c.dhcp.statics[0].name.as_deref(), Some("tv"));
    }

    #[test]
    fn lan_table_errors() {
        let cases: &[(&str, &str)] = &[
            ("[[lan]]\nname = \"lab\"\n", "only \"guest\" has defaults"),
            ("[[lan]]\nname = \"guest\"\naddress = \"10.42.0.129/25\"\n", "overlaps"),
            ("[[lan]]\nname = \"guest\"\ninterface = \"wlan0\"\n", "already used"),
            ("[[lan]]\nname = \"lan\"\ninterface = \"x0\"\naddress = \"10.9.0.1/24\"\n", "name used twice"),
            ("[[lan]]\nname = \"guest\"\npool_start = \"10.43.0.5\"\n", "given together"),
            ("[[lan]]\nname = \"guest\"\naddress = \"10.43.0.1/28\"\n", "outside address"),
            ("[[lan]]\nname = \"Bad_Name\"\n", "lan[0].name"),
            ("[dns.blocking]\nlans = [\"nope\"]\n", "no such LAN"),
            ("[dns.blocking]\nresponse = \"refused\"\n", "must be \"nxdomain\" or \"null\""),
            ("[dns.blocking]\ndeny = [\"not a name\"]\n", "dns.blocking.deny"),
            ("[dns.blocking]\nlists = [\"relative/*.txt\"]\n", "absolute path"),
            ("[dns.blocking]\nlists = [\"/var/*/x.txt\"]\n", "only in the file name"),
            ("[dns.blocking]\nstrict_lists = [\"x.txt\"]\n", "dns.blocking.strict_lists"),
            ("[dns.blocking]\nstrict_until = -5\n", "strict_until"),
        ];
        for (extra, want) in cases {
            let t = format!("{GOOD}\n{extra}");
            let e = Config::parse(&t).unwrap_err();
            assert!(e.contains(want), "{extra:?}: got {e:?}, want {want:?}");
        }
        let e = Config::parse("lan_interface = \"wlan0\"\n").unwrap_err();
        assert!(e.contains("must be given together"), "{e}");
        let e = Config::parse("domain = \"lan\"\n").unwrap_err();
        assert!(e.contains("no LAN configured"), "{e}");
    }

    #[test]
    fn blocking_config() {
        let t = format!(
            "{GOOD}\n[[lan]]\nname = \"guest\"\n[dns.blocking]\nenabled = true\nresponse = \"null\"\nlans = [\"guest\"]\n\
             deny = [\"Ads.Example.com.\"]\nallow = [\"ok.example.com\"]\n"
        );
        let c = Config::parse(&t).unwrap();
        let b = &c.dns.blocking;
        assert_eq!(b.response, BlockResponse::Null);
        assert_eq!(b.deny, vec!["ads.example.com".to_string()]);
        assert_eq!(b.lists, vec![PathBuf::from(DEFAULT_BLOCKLISTS)]);
        assert!(b.applies_to("guest") && !b.applies_to("lan"));
        assert!(!Config::parse(GOOD).unwrap().dns.blocking.applies_to("lan"), "off by default");
        assert!(!b.strict_at(0), "Berserk mode off by default");
        let z = Config::parse(&format!("{GOOD}\n[dns.blocking]\nstrict_until = 1000\n")).unwrap().dns.blocking;
        assert!(z.strict_at(999) && !z.strict_at(1000) && !z.enabled, "until its end, also with the ordinary blocking off");
    }

    #[test]
    fn ipv6_section() {
        let c = Config::parse(GOOD).unwrap();
        assert!(c.ipv6.is_none(), "absent: IPv6 off");
        let g = format!("{GOOD}\n[[lan]]\nname = \"guest\"\n");
        let c = Config::parse(&format!("{g}[ipv6]\n")).unwrap();
        let v6 = c.ipv6.as_ref().unwrap();
        assert_eq!(v6.lans, vec![(0, 0), (1, 1)], "default subnet ids: lan 0, guest 1");
        assert_eq!((v6.ula_prefix, v6.ula_always, v6.dhcpv6, v6.ra_interval), (None, false, true, 600));
        assert_eq!(v6.default_router, DefaultRouter::Auto);
        assert_eq!(v6.wand_state, PathBuf::from("/run/wand/state.json"));
        assert!(c.summary().contains("; ipv6 on lan (subnet 0) + guest (subnet 1), ula auto"), "{}", c.summary());
        let c = Config::parse(&format!(
            "{g}[ipv6]\nula_prefix = \"fd12:3456:789a::/48\"\nula = \"always\"\ndefault_router = \"never\"\nlans = [\"guest\"]\nra_interval_s = 10\n[ipv6.subnet]\nguest = 7\n"
        ))
        .unwrap();
        let v6 = c.ipv6.unwrap();
        assert_eq!(v6.lans, vec![(1, 7)]);
        assert_eq!(v6.ula_prefix.unwrap().to_string(), "fd12:3456:789a::/48");
        assert!(v6.ula_always && v6.default_router == DefaultRouter::Never && v6.ra_interval == 10);
        assert!(Config::parse(&format!("{g}[ipv6]\nenabled = false\n")).unwrap().ipv6.is_none());
        let cases: &[(&str, &str)] = &[
            ("ula_prefix = \"2001:db8::/48\"", "must be a ULA /48"),
            ("ula_prefix = \"fd00::/56\"", "must be a ULA /48"),
            ("ula = \"sometimes\"", "\"fallback\" or \"always\""),
            ("default_router = \"yes\"", "\"auto\", \"always\" or \"never\""),
            ("ra_interval_s = 3", "4..=1800"),
            ("wand_state = \"state.json\"", "absolute path"),
            ("lans = [\"nope\"]", "no LAN named"),
            ("bogus = 1", "unknown field"),
            ("[ipv6.subnet]\nguest = 70000", "0..=65535"),
            ("[ipv6.subnet]\nguest = 0", "already used"),
        ];
        for (extra, want) in cases {
            let e = Config::parse(&format!("{g}[ipv6]\n{extra}\n")).unwrap_err();
            assert!(e.contains(want), "{extra:?}: got {e:?}, want {want:?}");
        }
        let a = Config::parse(&format!("{g}[ipv6]\n")).unwrap();
        let b = Config::parse(&format!("{g}[ipv6]\nra_interval_s = 30\n")).unwrap();
        assert_eq!(a.restart_fields_differ(&b), Some("[ipv6]"));
    }

    /// /etc/routerd.toml as deployed on the board (2026-12-14): loads unchanged, no profiles, no routes.
    const DEPLOYED: &str = r#"# /etc/routerd.toml for the UNO Q router (check: routerd --check-config /etc/routerd.toml)
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
domain = "lan"
router_name = "router"

[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
lease_seconds = 3600      # same as NetworkManager's dnsmasq, for a fair comparison

[dns]
upstreams = "resolv.conf" # what NetworkManager writes for the WAN (192.168.0.1 here), as dnsmasq uses
cache_size = 2048
timeout_ms = 1500

[[lan]]
name = "guest"

[dns.blocking]
enabled = true
lists = ["/var/lib/routerd/blocklists/*.txt"]

# IPv6 (added 2026-12-14): router advertisements, ULA fallback, DNS over IPv6, stateless DHCPv6
[ipv6]
enabled = true
"#;

    #[test]
    fn deployed_config_loads_unchanged() {
        let c = Config::parse(DEPLOYED).unwrap();
        assert!(c.dns.profiles.is_empty() && c.routes.is_empty());
        assert_eq!(c.dns.category_dir, PathBuf::from(DEFAULT_CATEGORY_DIR));
        assert!(c.dns.blocking.applies_to("lan") && c.dns.blocking.applies_to("guest"));
        assert!(c.ipv6.is_some() && c.lans.len() == 2);
        assert!(!c.summary().contains("profile") && !c.summary().contains("static routes"));
    }

    #[test]
    fn local_hosts() {
        let c = Config::parse(&format!("{DEPLOYED}\n[[dns.host]]\nname = \"server\"\nip = \"10.55.0.1\"\n")).unwrap();
        assert_eq!(c.dns.hosts, vec![LocalHost { name: "server".into(), ip: Ipv4Addr::new(10, 55, 0, 1) }]);
        for (bad, why) in [
            ("name = \"Server\"\nip = \"10.55.0.1\"", "only a-z"),
            ("name = \"router\"\nip = \"10.55.0.1\"", "already used"),
            ("name = \"server\"\nip = \"10.42.0.5\"", "outside the LANs"),
            ("name = \"server\"\nip = \"10.43.0.5\"", "outside the LANs"),
            ("name = \"server\"\nip = \"fd00::1\"", "not an IPv4"),
            ("name = \"server\"\nip = \"0.0.0.0\"", "outside the LANs"),
            ("name = \"server\"", "missing field"),
        ] {
            let e = Config::parse(&format!("{DEPLOYED}\n[[dns.host]]\n{bad}\n")).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
        }
        let twice = format!("{DEPLOYED}\n[[dns.host]]\nname = \"server\"\nip = \"10.55.0.1\"\n[[dns.host]]\nname = \"server\"\nip = \"10.55.0.9\"\n");
        assert!(Config::parse(&twice).unwrap_err().contains("already used"));
    }

    const PROFILE: &str = "[[dns.profile]]\nname = \"kids\"\nmacs = [\"AA:bb:cc:dd:ee:02\", \"aa-bb-cc-dd-ee-03\"]\ncategories = [\"adult\", \"gambling\"]\nblock = [\"TikTok.com.\"]\nallow = [\"school.example.org\"]\nsafesearch = true\n";

    #[test]
    fn profiles() {
        let c = Config::parse(&format!("{GOOD}category_dir = \"/srv/cats\"\n{PROFILE}")).unwrap();
        let p = &c.dns.profiles[0];
        assert_eq!(p.name, "kids");
        assert_eq!(p.macs, vec![[0xaa, 0xbb, 0xcc, 0xdd, 0xee, 2], [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 3]]);
        assert_eq!((p.categories.clone(), p.block.clone(), p.allow.clone(), p.safesearch), (vec!["adult".to_string(), "gambling".into()], vec!["tiktok.com".to_string()], vec!["school.example.org".to_string()], true));
        assert_eq!(c.dns.category_dir, PathBuf::from("/srv/cats"));
        assert!(c.summary().contains("1 filtering profile(s): kids"), "{}", c.summary());
        // an empty profile (devices added later) is fine
        assert!(Config::parse(&format!("{GOOD}[[dns.profile]]\nname = \"teens\"\n")).is_ok());
        let cases: &[(&str, &str)] = &[
            ("categories = [\"adult\", \"gambling\"]", "categories = [\"weapons\"]"),
            ("categories = [\"adult\", \"gambling\"]", "categories = [\"/etc/shadow\"]"),
            ("categories = [\"adult\", \"gambling\"]", "categories = [\"adult\", \"adult\"]"),
            ("name = \"kids\"", "name = \"Kids!\""),
            ("\"aa-bb-cc-dd-ee-03\"", "\"aa:bb:cc:dd:ee\""),
            ("[\"TikTok.com.\"]", "[\"not a domain\"]"),
            ("[\"school.example.org\"]", "[\"<script>\"]"),
            ("safesearch = true", "safesearch = \"yes\""),
            ("safesearch = true", "lists = [\"/x\"]"),
        ];
        let want = ["unknown category", "unknown category", "listed twice", "name", "six hex bytes", "dns.profile[0].block", "dns.profile[0].allow", "invalid type", "unknown field"];
        for ((from, to), want) in cases.iter().zip(want) {
            let t = format!("{GOOD}{}", PROFILE.replace(from, to));
            let e = Config::parse(&t).unwrap_err();
            assert!(e.contains(want), "{to}: got {e:?}, want {want:?}");
        }
        let twice = format!("{GOOD}{PROFILE}[[dns.profile]]\nname = \"teens\"\nmacs = [\"aa:bb:cc:dd:ee:03\"]\n");
        assert!(Config::parse(&twice).unwrap_err().contains("already in profile \"kids\""));
        let same_name = format!("{GOOD}{PROFILE}[[dns.profile]]\nname = \"kids\"\n");
        assert!(Config::parse(&same_name).unwrap_err().contains("used twice"));
        let many: String = (0..17).map(|i| format!("[[dns.profile]]\nname = \"p{i}\"\n")).collect();
        assert!(Config::parse(&format!("{GOOD}{many}")).unwrap_err().contains("at most 16 profiles"));
        let macs: Vec<String> = (0..65).map(|i| format!("\"02:00:00:00:01:{i:02x}\"")).collect();
        assert!(Config::parse(&format!("{GOOD}[[dns.profile]]\nname = \"x\"\nmacs = [{}]\n", macs.join(","))).unwrap_err().contains("at most 64 devices"));
        assert!(Config::parse(&format!("{GOOD}category_dir = \"relative\"\n")).unwrap_err().contains("dns.category_dir"));
        // profiles are reloadable (SIGHUP), not a restart field
        let a = Config::parse(GOOD).unwrap();
        let b = Config::parse(&format!("{GOOD}{PROFILE}")).unwrap();
        assert_eq!(a.restart_fields_differ(&b), None);
    }

    /// routerd.toml.example parses, and so do its commented profile and route examples.
    #[test]
    fn example_and_its_commented_sections() {
        let ex = include_str!("../routerd.toml.example");
        Config::parse(ex).unwrap();
        let block = |start: &str| -> String {
            let mut out = String::new();
            let mut on = false;
            for l in ex.lines() {
                if l.starts_with(start) {
                    on = true;
                }
                if on {
                    match l.strip_prefix("# ") {
                        Some(x) => out.push_str(&format!("{}\n", x.split(" # ").next().unwrap_or(x))),
                        None => break,
                    }
                }
            }
            out
        };
        let extra = format!("{}{}", block("# [[dns.profile]]"), block("# [[route]]"));
        assert!(extra.contains("safesearch = true") && extra.contains("gateway = \"10.42.0.20\""), "{extra}");
        let c = Config::parse(&format!("{GOOD}{extra}")).unwrap();
        assert_eq!((c.dns.profiles.len(), c.routes.len()), (1, 1));
    }

    #[test]
    fn static_routes() {
        let g = format!("{GOOD}\n[[lan]]\nname = \"guest\"\n");
        let r = |body: &str| Config::parse(&format!("{g}[[route]]\n{body}\n"));
        let c = r("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"").unwrap();
        assert_eq!(c.routes, vec![RouteConfig { dest: "192.168.50.0".parse().unwrap(), prefix: 24, gateway: "10.42.0.20".parse().unwrap(), lan: Some(0), metric: 100 }]);
        assert!(c.summary().contains("static routes: 192.168.50.0/24 via 10.42.0.20"), "{}", c.summary());
        let c = r("dest = \"10.99.0.0/16\"\ngateway = \"10.43.0.7\"\nmetric = 5").unwrap();
        assert_eq!((c.routes[0].lan, c.routes[0].metric), (Some(1), 5), "the guest LAN's interface");
        let c = r("dest = \"fd99:1::/64\"\ngateway = \"fe80::1\"\nlan = \"lan\"").unwrap();
        assert_eq!((c.routes[0].prefix, c.routes[0].lan), (64, Some(0)));
        assert_eq!(r("dest = \"2001:db8:5::/48\"\ngateway = \"fd00::5\"").unwrap().routes[0].lan, None);
        assert_eq!(r("dest = \"192.168.50.7/32\"\ngateway = \"10.42.0.20\"").unwrap().routes[0].prefix, 32);
        let cases: &[(&str, &str)] = &[
            ("dest = \"0.0.0.0/0\"\ngateway = \"10.42.0.20\"", "default route"),
            ("dest = \"::/0\"\ngateway = \"fe80::1\"\nlan = \"lan\"", "default route"),
            ("dest = \"192.168.50.1/24\"\ngateway = \"10.42.0.20\"", "host bits must be zero"),
            ("dest = \"10.42.0.0/16\"\ngateway = \"10.42.0.20\"", "overlaps lan \"lan\""),
            ("dest = \"10.42.0.128/25\"\ngateway = \"10.42.0.20\"", "overlaps lan"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"192.168.1.1\"", "not inside any LAN"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.1\"", "other than the router"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.255\"", "other than the router"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"fe80::1\"", "both be IPv4 or both IPv6"),
            ("dest = \"fd99::/64\"\ngateway = \"fe80::1\"", "needed for the link-local gateway"),
            ("dest = \"fe80::/64\"\ngateway = \"fd00::1\"", "not a unicast network"),
            ("dest = \"224.0.0.0/4\"\ngateway = \"10.42.0.20\"", "not a unicast network"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\nmetric = 70000", "0..=65535"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\nlan = \"wan\"", "no such LAN"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\nlan = \"guest\"", "is on lan \"lan\""),
            ("dest = \"192.168.50.0\"\ngateway = \"10.42.0.20\"", "expected ADDRESS/PREFIX"),
            ("dest = \"192.168.50.0/33\"\ngateway = \"10.42.0.20\"", "1..=32"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"router\"", "not an IP address"),
            ("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\ndevice = \"eth0\"", "unknown field"),
        ];
        for (body, want) in cases {
            let e = r(body).unwrap_err();
            assert!(e.contains(want), "{body:?}: got {e:?}, want {want:?}");
        }
        let dup = format!("{g}[[route]]\ndest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\n[[route]]\ndest = \"192.168.50.0/24\"\ngateway = \"10.42.0.21\"\n");
        assert!(Config::parse(&dup).unwrap_err().contains("listed twice"));
        let many: String = (0..33).map(|i| format!("[[route]]\ndest = \"192.168.{i}.0/24\"\ngateway = \"10.42.0.20\"\n")).collect();
        assert!(Config::parse(&format!("{g}{many}")).unwrap_err().contains("at most 32"));
        let a = Config::parse(&g).unwrap();
        let b = r("dest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"").unwrap();
        assert_eq!(a.restart_fields_differ(&b), None, "routes are reloadable");
    }

    #[test]
    fn restart_fields() {
        let a = Config::parse(GOOD).unwrap();
        let mut b = a.clone();
        b.dns.cache_size = 10;
        assert_eq!(a.restart_fields_differ(&b), None);
        b.lan_interface = "wlan1".into();
        assert_eq!(a.restart_fields_differ(&b), Some("lan_interface"));
        let g = Config::parse(&format!("{GOOD}\n[[lan]]\nname = \"guest\"\n")).unwrap();
        assert_eq!(a.restart_fields_differ(&g), Some("[[lan]] tables"));
        let mut g2 = g.clone();
        g2.dns.blocking.enabled = true;
        assert_eq!(g.restart_fields_differ(&g2), None, "blocking changes are reloadable");
    }
}
