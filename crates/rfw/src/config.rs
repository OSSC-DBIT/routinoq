//! /etc/rustino/firewall.toml: the firewall4-style model (defaults, zones, forwardings, rules,
//! redirects), parsed strictly (unknown keys are errors) and validated as a whole. Every problem
//! found is reported, not just the first.

use crate::net::{Cidr, ICMP_TYPES, ICMPV6_TYPES, IfMatch, Mac, PortRange, Rate, check_label};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

pub const DEFAULT_PATH: &str = "/etc/rustino/firewall.toml";
/// The shipped default, also what `rfw` uses when /etc/rustino/firewall.toml does not exist.
pub const EXAMPLE: &str = include_str!("../firewall.toml.example");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Accept,
    Reject,
    Drop,
}

impl Policy {
    pub fn name(self) -> &'static str {
        match self {
            Policy::Accept => "accept",
            Policy::Reject => "reject",
            Policy::Drop => "drop",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Any,
    V4,
    V6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Proto {
    Tcp,
    Udp,
    Icmp,
    Icmpv6,
    Igmp,
}

impl Proto {
    fn parse(s: &str) -> Result<Vec<Proto>, String> {
        Ok(match s {
            "tcp" => vec![Proto::Tcp],
            "udp" => vec![Proto::Udp],
            "tcpudp" => vec![Proto::Tcp, Proto::Udp],
            "icmp" => vec![Proto::Icmp],
            "icmpv6" => vec![Proto::Icmpv6],
            "igmp" => vec![Proto::Igmp],
            "all" | "any" => vec![],
            _ => return Err(format!("proto '{s}': use tcp, udp, tcpudp, icmp, icmpv6, igmp or all")),
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
            Proto::Icmp => "icmp",
            Proto::Icmpv6 => "icmpv6",
            Proto::Igmp => "igmp",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Defaults {
    pub input: Policy,
    pub output: Policy,
    pub forward: Policy,
    pub syn_flood: bool,
    pub syn_flood_rate: Rate,
    pub drop_invalid: bool,
    pub flow_offloading: bool,
    /// Interfaces left to other firewalls (Docker's own rules for App Lab containers).
    pub passthrough: Vec<IfMatch>,
    /// IPv6 routing: `rfw sysctl` turns on IPv6 forwarding and IPv6 on the internal zones'
    /// interfaces. Off unless set (the rules are family-neutral either way).
    pub ipv6: bool,
    /// The time zone of the parental-control schedules (`Asia/Kolkata`); None = /etc/localtime.
    pub timezone: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Zone {
    pub name: String,
    pub interfaces: Vec<IfMatch>,
    pub subnets: Vec<Cidr>,
    pub input: Policy,
    pub output: Policy,
    pub forward: Policy,
    pub masq: bool,
    /// Masquerade IPv6 too (NAT66), for an upstream that gives addresses by RA only and no
    /// delegated prefix: the LANs' ULA addresses then reach the internet. Off by default.
    pub masq6: bool,
    pub mss_clamp: bool,
    pub antispoof: bool,
    pub log: bool,
    pub log_limit: Rate,
    /// May only reach zones that masquerade (the internet) and only DHCP/DNS/ICMP on the router.
    pub isolated: bool,
    /// On the VPN client's zone (vpnc, wgd's wgc0): the zones whose forwarded IPv4 connections
    /// leave through this zone's tunnel. The kernel has no policy routing, so rfw marks their
    /// packets DSCP 7 before routing (wgd routes `0.0.0.0/0 tos 0x1c` into the tunnel) and clears
    /// the mark after routing. Empty: nothing is marked (the ruleset is as before).
    pub full_tunnel: Vec<String>,
}

/// DSCP 7 (TOS byte 0x1c): the mark of `full_tunnel` traffic; wgd's full-mode route matches it.
pub const FULL_TUNNEL_DSCP: u8 = 7;

#[derive(Debug, Clone)]
pub struct Forwarding {
    pub src: String,
    pub dest: String,
}

#[derive(Debug, Clone)]
pub struct Rule {
    pub name: String,
    pub src: String,
    pub dest: Option<String>,
    pub family: Family,
    pub protos: Vec<Proto>,
    pub dest_ports: Vec<PortRange>,
    pub icmp_types: Vec<String>,
    pub src_ip: Vec<Cidr>,
    pub dest_ip: Vec<Cidr>,
    pub target: Policy,
    pub limit: Option<Rate>,
}

#[derive(Debug, Clone)]
pub struct Redirect {
    pub name: String,
    pub src: String,
    pub dest: String,
    pub protos: Vec<Proto>,
    pub src_dport: PortRange,
    pub dest_ip: Ipv4Addr,
    pub dest_port: PortRange,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub defaults: Defaults,
    pub zones: Vec<Zone>,
    pub forwardings: Vec<Forwarding>,
    pub rules: Vec<Rule>,
    pub redirects: Vec<Redirect>,
    /// `[upnp] enabled`: accept the connections upnpd DNATs (its own `table ip rustino_upnp`) from
    /// the wan zone to the lan zone, like a port forward's rule (crates/upnpd/README.md).
    pub upnp: bool,
    /// `[access]`: access control (block list or allow list of devices by MAC).
    pub access: Option<Access>,
    /// `[[profile]]`: parental controls (internet time per group of devices).
    pub profiles: Vec<Profile>,
    /// `[dmz]` with `enabled = true`: unsolicited WAN traffic goes to this LAN host.
    pub dmz: Option<Ipv4Addr>,
    /// `[[ipmac]]`: IP and MAC binding.
    pub ipmac: Vec<IpMac>,
    /// `[server]` with `enabled = true`: the upstream server's addresses only the listed devices reach.
    pub server: Option<ServerAccess>,
    /// `[berserk] until`: up to this UTC instant no device gets past the router's own DNS.
    pub berserk: Option<i64>,
}

/// Server access: forwarded IPv4 traffic to `hosts` (the upstream server behind the WAN: its link
/// address, its Docker networks, its other addresses) is rejected unless it comes from one of
/// the `allow` devices on the lan zone. Guests and VPN peers never reach it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerAccess {
    pub hosts: Vec<Cidr>,
    pub allow: Vec<Mac>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    /// The listed devices have no network (router and internet) at all.
    Block,
    /// Only the listed devices have; every other device is dropped.
    Allow,
}

#[derive(Debug, Clone)]
pub struct Access {
    pub mode: AccessMode,
    pub macs: Vec<Mac>,
    /// Zones whose interfaces it applies to (lan and guest by default).
    pub zones: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Profile {
    pub name: String,
    pub macs: Vec<Mac>,
    /// Internet only inside these windows (local time); empty = no time limit.
    pub allow: Vec<rtime::Window>,
    /// "Pause now": no internet until switched back.
    pub paused: bool,
    /// "Pause until": no internet until this UTC instant.
    pub paused_until: Option<i64>,
}

impl Profile {
    /// Whether the profile changes anything in the firewall.
    pub fn restricts(&self) -> bool {
        !self.macs.is_empty() && (self.paused || self.paused_until.is_some() || !self.allow.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpMac {
    pub ip: Ipv4Addr,
    pub mac: Mac,
    pub name: Option<String>,
}

/// Limits that keep the generated ruleset and the web page sane.
pub const MAX_ACCESS_MACS: usize = 256;
pub const MAX_PROFILES: usize = 16;
pub const MAX_PROFILE_MACS: usize = 64;
pub const MAX_WINDOWS: usize = 28;
pub const MAX_IPMAC: usize = 128;
pub const MAX_SERVER_HOSTS: usize = 16;

impl Config {
    /// The zones device policies (access control, IP-MAC binding, parental controls) apply to by
    /// default: lan and guest, those that exist. Only Ethernet-like (Wi-Fi) zones: WireGuard
    /// peers have no MAC.
    pub fn device_zones(&self) -> Vec<&Zone> {
        self.zones.iter().filter(|z| z.name == "lan" || z.name == "guest").collect()
    }
}

impl Config {
    #[cfg(test)]
    pub fn zone(&self, name: &str) -> Option<&Zone> {
        self.zones.iter().find(|z| z.name == name)
    }

    /// Load PATH; when PATH is the default location and it does not exist, use the shipped default.
    pub fn load(path: &Path, explicit: bool) -> Result<(Config, String), String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok((Config::parse(&text).map_err(|e| format!("{}:\n{e}", path.display()))?, path.display().to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !explicit => {
                Ok((Config::parse(EXAMPLE).map_err(|e| format!("built-in default config:\n{e}"))?, "built-in default".into()))
            }
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| format!("  {}", e.to_string().trim().replace('\n', "\n  ")))?;
        let mut errs = Vec::new();
        let cfg = raw.validate(&mut errs);
        if errs.is_empty() { Ok(cfg) } else { Err(errs.iter().map(|e| format!("  {e}")).collect::<Vec<_>>().join("\n")) }
    }
}

// ---------------------------------------------------------------- raw TOML shapes

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

impl<T> OneOrMany<T> {
    fn into_vec(self) -> Vec<T> {
        match self {
            OneOrMany::One(t) => vec![t],
            OneOrMany::Many(v) => v,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PortSpec {
    Num(i64),
    Str(String),
}

impl PortSpec {
    fn parse(&self) -> Result<PortRange, String> {
        match self {
            PortSpec::Num(n) => u16::try_from(*n)
                .ok()
                .filter(|p| *p > 0)
                .map(PortRange::single)
                .ok_or_else(|| format!("port {n}: ports are 1..=65535")),
            PortSpec::Str(s) => PortRange::parse(s),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    defaults: RawDefaults,
    #[serde(default)]
    zone: Vec<RawZone>,
    #[serde(default)]
    forwarding: Vec<RawForwarding>,
    #[serde(default)]
    rule: Vec<RawRule>,
    #[serde(default)]
    redirect: Vec<RawRedirect>,
    #[serde(default)]
    upnp: RawUpnp,
    access: Option<RawAccess>,
    #[serde(default)]
    profile: Vec<RawProfile>,
    dmz: Option<RawDmz>,
    #[serde(default)]
    ipmac: Vec<RawIpMac>,
    server: Option<RawServer>,
    berserk: Option<RawBerserk>,
}

/// Berserk mode: the end is part of the rules (`meta time`), so nothing has to run to end it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBerserk {
    until: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    /// false: kept in the file, not enforced (the page's "off").
    #[serde(default = "yes")]
    enabled: bool,
    hosts: Vec<String>,
    #[serde(default)]
    allow: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAccess {
    /// false: kept in the file, not enforced (the page's "off").
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "block_mode")]
    mode: String,
    /// The devices without network (mode "block").
    #[serde(default)]
    block: Vec<String>,
    /// The only devices with network (mode "allow").
    #[serde(default)]
    allow: Vec<String>,
    zones: Option<Vec<String>>,
}

fn block_mode() -> String {
    "block".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProfile {
    name: String,
    #[serde(default)]
    macs: Vec<String>,
    #[serde(default)]
    allow: Vec<RawWindow>,
    #[serde(default)]
    paused: bool,
    paused_until: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawWindow {
    days: Vec<String>,
    from: String,
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDmz {
    #[serde(default)]
    enabled: bool,
    host: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIpMac {
    ip: String,
    mac: String,
    name: Option<String>,
}

/// `[upnp]`: only `enabled` (default false).
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawUpnp {
    #[serde(default)]
    enabled: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDefaults {
    #[serde(default = "reject")]
    input: Policy,
    #[serde(default = "accept")]
    output: Policy,
    #[serde(default = "reject")]
    forward: Policy,
    #[serde(default = "yes")]
    syn_flood: bool,
    #[serde(default = "syn_rate")]
    syn_flood_rate: String,
    #[serde(default = "syn_burst")]
    syn_flood_burst: u32,
    #[serde(default = "yes")]
    drop_invalid: bool,
    #[serde(default)]
    flow_offloading: bool,
    #[serde(default = "default_passthrough")]
    passthrough: Vec<String>,
    #[serde(default)]
    ipv6: bool,
    timezone: Option<String>,
}

impl Default for RawDefaults {
    fn default() -> Self {
        RawDefaults {
            input: Policy::Reject,
            output: Policy::Accept,
            forward: Policy::Reject,
            syn_flood: true,
            syn_flood_rate: syn_rate(),
            syn_flood_burst: syn_burst(),
            drop_invalid: true,
            flow_offloading: false,
            passthrough: default_passthrough(),
            ipv6: false,
            timezone: None,
        }
    }
}

fn reject() -> Policy {
    Policy::Reject
}
fn accept() -> Policy {
    Policy::Accept
}
fn yes() -> bool {
    true
}
fn syn_rate() -> String {
    "25/second".into()
}
fn syn_burst() -> u32 {
    50
}
fn default_passthrough() -> Vec<String> {
    vec!["docker0".into(), "br-*".into()]
}
fn log_limit() -> String {
    "10/minute".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawZone {
    name: String,
    interfaces: OneOrMany<String>,
    subnets: Option<OneOrMany<String>>,
    #[serde(default = "reject")]
    input: Policy,
    #[serde(default = "accept")]
    output: Policy,
    #[serde(default = "reject")]
    forward: Policy,
    #[serde(default)]
    masq: bool,
    #[serde(default)]
    masq6: bool,
    #[serde(default)]
    mss_clamp: bool,
    antispoof: Option<bool>,
    #[serde(default)]
    log: bool,
    #[serde(default = "log_limit")]
    log_limit: String,
    #[serde(default)]
    isolated: bool,
    #[serde(default)]
    full_tunnel: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawForwarding {
    src: String,
    dest: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    name: String,
    src: String,
    dest: Option<String>,
    family: Option<String>,
    proto: Option<OneOrMany<String>>,
    dest_port: Option<OneOrMany<PortSpec>>,
    icmp_type: Option<OneOrMany<String>>,
    src_ip: Option<OneOrMany<String>>,
    dest_ip: Option<OneOrMany<String>>,
    #[serde(default = "accept")]
    target: Policy,
    limit: Option<String>,
    limit_burst: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRedirect {
    name: String,
    #[serde(default = "wan")]
    src: String,
    #[serde(default = "lan")]
    dest: String,
    #[serde(default = "tcp")]
    proto: OneOrMany<String>,
    src_dport: PortSpec,
    dest_ip: String,
    dest_port: Option<PortSpec>,
}

fn wan() -> String {
    "wan".into()
}
fn lan() -> String {
    "lan".into()
}
fn tcp() -> OneOrMany<String> {
    OneOrMany::One("tcp".into())
}

// ---------------------------------------------------------------- validation

fn ok<T>(r: Result<T, String>, ctx: &str, errs: &mut Vec<String>) -> Option<T> {
    r.map_err(|e| errs.push(format!("{ctx}: {e}"))).ok()
}

fn protos(list: Option<OneOrMany<String>>, ctx: &str, errs: &mut Vec<String>) -> Vec<Proto> {
    let mut out = BTreeSet::new();
    for p in list.map(OneOrMany::into_vec).unwrap_or_default() {
        if let Some(v) = ok(Proto::parse(&p), ctx, errs) {
            if v.is_empty() {
                return vec![]; // "all"
            }
            out.extend(v);
        }
    }
    out.into_iter().collect()
}

impl RawConfig {
    fn validate(self, errs: &mut Vec<String>) -> Config {
        let d = self.defaults;
        let defaults = Defaults {
            input: d.input,
            output: d.output,
            forward: d.forward,
            syn_flood: d.syn_flood,
            syn_flood_rate: ok(Rate::parse(&d.syn_flood_rate, Some(d.syn_flood_burst)), "defaults.syn_flood_rate", errs)
                .unwrap_or(Rate { count: 25, unit: "second", burst: Some(50) }),
            drop_invalid: d.drop_invalid,
            flow_offloading: d.flow_offloading,
            passthrough: d.passthrough.iter().filter_map(|p| ok(IfMatch::parse(p), "defaults.passthrough", errs)).collect(),
            ipv6: d.ipv6,
            timezone: d.timezone.clone(),
        };
        if let Some(tz) = &d.timezone {
            if !rtime::valid_name(tz) {
                errs.push(format!("defaults.timezone '{tz}': not a time zone name (like Asia/Kolkata)"));
            }
        }

        // zones
        let mut zones: Vec<Zone> = Vec::new();
        for z in self.zone {
            let ctx = format!("zone '{}'", z.name);
            let name_ok = z.name.len() <= 11
                && z.name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
                && z.name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
            if !name_ok {
                errs.push(format!("{ctx}: names are 1-11 characters, a-z first, then a-z 0-9 _"));
            }
            if zones.iter().any(|o| o.name == z.name) {
                errs.push(format!("{ctx}: defined twice"));
            }
            let interfaces: Vec<IfMatch> =
                z.interfaces.into_vec().iter().filter_map(|i| ok(IfMatch::parse(i), &ctx, errs)).collect();
            if interfaces.is_empty() {
                errs.push(format!("{ctx}: needs at least one interface"));
            }
            let subnets: Vec<Cidr> =
                z.subnets.map(OneOrMany::into_vec).unwrap_or_default().iter().filter_map(|s| ok(Cidr::parse(s), &ctx, errs)).collect();
            let antispoof = z.antispoof.unwrap_or(!subnets.is_empty());
            if antispoof && subnets.is_empty() {
                errs.push(format!("{ctx}: antispoof needs subnets"));
            }
            if z.isolated && z.input == Policy::Accept {
                errs.push(format!("{ctx}: an isolated zone cannot have input = \"accept\" (it may only reach DHCP/DNS on the router)"));
            }
            if z.isolated && (z.masq || z.masq6) {
                errs.push(format!("{ctx}: an isolated zone cannot also be an upstream (masq) zone"));
            }
            let log_limit = ok(Rate::parse(&z.log_limit, Some(5)), &ctx, errs).unwrap_or(Rate { count: 10, unit: "minute", burst: Some(5) });
            zones.push(Zone {
                name: z.name,
                interfaces,
                subnets,
                input: z.input,
                output: z.output,
                forward: z.forward,
                masq: z.masq,
                masq6: z.masq6,
                mss_clamp: z.mss_clamp,
                antispoof,
                log: z.log,
                log_limit,
                isolated: z.isolated,
                full_tunnel: z.full_tunnel,
            });
        }
        if zones.is_empty() {
            errs.push("at least one [[zone]] is required".into());
        }
        // no interface may belong to two zones, or to a zone and the passthrough list
        for (i, a) in zones.iter().enumerate() {
            for b in &zones[i + 1..] {
                for x in &a.interfaces {
                    for y in &b.interfaces {
                        if x.overlaps(y) {
                            errs.push(format!("interfaces '{x}' (zone {}) and '{y}' (zone {}) overlap", a.name, b.name));
                        }
                    }
                }
            }
            for x in &a.interfaces {
                for p in &defaults.passthrough {
                    if x.overlaps(p) {
                        errs.push(format!("interface '{x}' of zone {} overlaps passthrough '{p}'", a.name));
                    }
                }
            }
        }
        if defaults.flow_offloading && zones.iter().flat_map(|z| &z.interfaces).any(|i| !i.is_exact()) {
            errs.push("defaults.flow_offloading needs exact interface names in every zone (a flowtable cannot use 'enx*')".into());
        }

        let zone_of = |name: &str| zones.iter().find(|z| z.name == name);
        let check_zone = |name: &str, ctx: &str, errs: &mut Vec<String>| {
            if zone_of(name).is_none() {
                errs.push(format!("{ctx}: unknown zone '{name}'"));
            }
        };
        // full_tunnel: on one upstream (masq) zone, naming inside zones that forward to it
        let tunnels: Vec<&Zone> = zones.iter().filter(|z| !z.full_tunnel.is_empty()).collect();
        if tunnels.len() > 1 {
            errs.push("full_tunnel: only one zone may carry the LAN's internet (the DSCP mark is shared)".into());
        }
        for z in &tunnels {
            let ctx = format!("zone '{}' full_tunnel", z.name);
            if !z.masq {
                errs.push(format!("{ctx}: the tunnel zone must masquerade (masq = true)"));
            }
            for (i, src) in z.full_tunnel.iter().enumerate() {
                match zone_of(src) {
                    None => errs.push(format!("{ctx}: unknown zone '{src}'")),
                    Some(s) if s.masq || s.masq6 || s.name == z.name => errs.push(format!("{ctx}: '{src}' is an upstream zone; list inside zones (lan, guest)")),
                    Some(_) => {}
                }
                if z.full_tunnel[..i].contains(src) {
                    errs.push(format!("{ctx}: '{src}' listed twice"));
                }
                if !self.forwarding.iter().any(|f| f.src == *src && f.dest == z.name) {
                    errs.push(format!("{ctx}: '{src}' needs a forwarding {src} -> {}", z.name));
                }
            }
        }
        let reaches_internal = |src: &str, dest: &str| -> bool {
            zone_of(src).is_some_and(|s| s.isolated) && zone_of(dest).is_some_and(|d| !d.masq && !d.masq6)
        };

        // forwardings
        let mut forwardings = Vec::new();
        for f in self.forwarding {
            let ctx = format!("forwarding {} -> {}", f.src, f.dest);
            check_zone(&f.src, &ctx, errs);
            check_zone(&f.dest, &ctx, errs);
            if f.src == f.dest {
                errs.push(format!("{ctx}: src and dest are the same zone (use the zone's forward policy)"));
            }
            if reaches_internal(&f.src, &f.dest) {
                errs.push(format!("{ctx}: zone '{}' is isolated and may only forward to upstream (masq) zones", f.src));
            }
            forwardings.push(Forwarding { src: f.src, dest: f.dest });
        }

        // rules
        let mut rules = Vec::new();
        let mut names = BTreeSet::new();
        for r in self.rule {
            let ctx = format!("rule '{}'", r.name);
            ok(check_label("rule name", &r.name, 64), &ctx, errs);
            if !names.insert(r.name.clone()) {
                errs.push(format!("{ctx}: name used twice"));
            }
            check_zone(&r.src, &ctx, errs);
            if let Some(d) = &r.dest {
                check_zone(d, &ctx, errs);
                if reaches_internal(&r.src, d) {
                    errs.push(format!("{ctx}: zone '{}' is isolated and must not reach zone '{d}'", r.src));
                }
            }
            let protos = protos(r.proto, &ctx, errs);
            let dest_ports: Vec<PortRange> = r
                .dest_port
                .map(OneOrMany::into_vec)
                .unwrap_or_default()
                .iter()
                .filter_map(|p| ok(p.parse(), &ctx, errs))
                .collect();
            if !dest_ports.is_empty() && (protos.is_empty() || protos.iter().any(|p| !matches!(p, Proto::Tcp | Proto::Udp))) {
                errs.push(format!("{ctx}: dest_port needs proto tcp, udp or tcpudp"));
            }
            let icmp_types: Vec<String> = r.icmp_type.map(OneOrMany::into_vec).unwrap_or_default();
            if !icmp_types.is_empty() {
                let known = match protos.as_slice() {
                    [Proto::Icmp] => Some(ICMP_TYPES),
                    [Proto::Icmpv6] => Some(ICMPV6_TYPES),
                    _ => None,
                };
                match known {
                    None => errs.push(format!("{ctx}: icmp_type needs proto icmp or icmpv6 (exactly one)")),
                    Some(list) => {
                        for t in &icmp_types {
                            if !list.contains(&t.as_str()) {
                                errs.push(format!("{ctx}: unknown {} type '{t}'", protos[0].name()));
                            }
                        }
                    }
                }
            }
            let src_ip: Vec<Cidr> =
                r.src_ip.map(OneOrMany::into_vec).unwrap_or_default().iter().filter_map(|s| ok(Cidr::parse(s), &ctx, errs)).collect();
            let dest_ip: Vec<Cidr> =
                r.dest_ip.map(OneOrMany::into_vec).unwrap_or_default().iter().filter_map(|s| ok(Cidr::parse(s), &ctx, errs)).collect();
            let family = match r.family.as_deref() {
                None | Some("any") => None,
                Some("ipv4") => Some(Family::V4),
                Some("ipv6") => Some(Family::V6),
                Some(f) => {
                    errs.push(format!("{ctx}: family '{f}': use ipv4, ipv6 or any"));
                    None
                }
            };
            let family = rule_family(family, &protos, &src_ip, &dest_ip).unwrap_or_else(|e| {
                errs.push(format!("{ctx}: {e}"));
                Family::Any
            });
            let limit = match (&r.limit, r.limit_burst) {
                (Some(l), b) => ok(Rate::parse(l, b), &ctx, errs),
                (None, Some(_)) => {
                    errs.push(format!("{ctx}: limit_burst without limit"));
                    None
                }
                (None, None) => None,
            };
            // isolated zones: router services other than DHCP/DNS/ICMP stay closed
            if r.dest.is_none() && r.target == Policy::Accept && zone_of(&r.src).is_some_and(|z| z.isolated) {
                let only_icmp = !protos.is_empty() && protos.iter().all(|p| matches!(p, Proto::Icmp | Proto::Icmpv6));
                let only_dhcp_dns = !dest_ports.is_empty()
                    && dest_ports.iter().all(|p| (p.lo..=p.hi).all(|n| matches!(n, 53 | 67 | 547)));
                if !(only_icmp || only_dhcp_dns) {
                    errs.push(format!(
                        "{ctx}: zone '{}' is isolated; only DHCP (67, 547), DNS (53) and ICMP may be accepted on the router",
                        r.src
                    ));
                }
            }
            rules.push(Rule {
                name: r.name,
                src: r.src,
                dest: r.dest,
                family,
                protos,
                dest_ports,
                icmp_types,
                src_ip,
                dest_ip,
                target: r.target,
                limit,
            });
        }

        // redirects (port forwards)
        let mut redirects = Vec::new();
        for r in self.redirect {
            let ctx = format!("redirect '{}'", r.name);
            ok(check_label("redirect name", &r.name, 64), &ctx, errs);
            if !names.insert(r.name.clone()) {
                errs.push(format!("{ctx}: name used twice (rules and redirects share names)"));
            }
            check_zone(&r.src, &ctx, errs);
            check_zone(&r.dest, &ctx, errs);
            if r.src == r.dest {
                errs.push(format!("{ctx}: src and dest are the same zone"));
            }
            if reaches_internal(&r.src, &r.dest) {
                errs.push(format!("{ctx}: zone '{}' is isolated and must not reach zone '{}'", r.src, r.dest));
            }
            let protos = protos(Some(r.proto), &ctx, errs);
            if protos.is_empty() || protos.iter().any(|p| !matches!(p, Proto::Tcp | Proto::Udp)) {
                errs.push(format!("{ctx}: proto must be tcp, udp or tcpudp"));
            }
            let src_dport = ok(r.src_dport.parse(), &ctx, errs).unwrap_or(PortRange::single(1));
            let dest_port = match &r.dest_port {
                Some(p) => ok(p.parse(), &ctx, errs).unwrap_or(src_dport),
                None => src_dport,
            };
            if src_dport.width() > 0 && dest_port != src_dport {
                errs.push(format!("{ctx}: a port range ({src_dport}) can only be forwarded to the same ports (dest_port {dest_port})"));
            }
            let dest_ip = match r.dest_ip.parse::<Ipv4Addr>() {
                Ok(ip) => ip,
                Err(_) => {
                    errs.push(format!("{ctx}: dest_ip '{}' is not an IPv4 address", r.dest_ip));
                    Ipv4Addr::UNSPECIFIED
                }
            };
            if let Some(z) = zone_of(&r.dest) {
                let v4: Vec<&Cidr> = z.subnets.iter().filter(|c| c.is_v4()).collect();
                if !v4.is_empty() && !v4.iter().any(|c| c.contains(IpAddr::V4(dest_ip))) {
                    errs.push(format!("{ctx}: dest_ip {dest_ip} is not inside zone '{}' subnets", r.dest));
                }
            }
            redirects.push(Redirect { name: r.name, src: r.src, dest: r.dest, protos, src_dport, dest_ip, dest_port });
        }

        // [upnp]: upnpd's mappings land in the lan zone from the wan zone; both must exist
        let upnp = self.upnp.enabled;
        if upnp {
            for z in ["wan", "lan"] {
                if zone_of(z).is_none() {
                    errs.push(format!("upnp: enabled needs a zone named '{z}' (upnpd maps from wan to lan)"));
                }
            }
            if reaches_internal("wan", "lan") {
                errs.push("upnp: zone 'wan' is isolated and must not reach zone 'lan'".into());
            }
        }

        let (access, profiles, dmz, ipmac) = devices(self.access, self.profile, self.dmz, self.ipmac, &zones, &names, errs);
        if defaults.flow_offloading && (access.is_some() || profiles.iter().any(Profile::restricts) || !ipmac.is_empty()) {
            errs.push("defaults.flow_offloading: offloaded connections skip the forward chain, so access control, parental controls and IP-MAC binding would not apply to them; turn one off".into());
        }

        let server = self.server.and_then(|s| server(s, &zones, errs));
        if defaults.flow_offloading && server.is_some() {
            errs.push("defaults.flow_offloading: offloaded connections skip the forward chain, so server access would not apply to them; turn one off".into());
        }

        let berserk = self.berserk.map(|b| b.until);
        if let Some(t) = berserk {
            if !(1..4_102_444_800).contains(&t) {
                errs.push(format!("berserk.until {t}: a unix time (seconds) before 2100"));
            }
            if defaults.flow_offloading {
                errs.push("defaults.flow_offloading: offloaded connections skip the forward chain, so Berserk mode would not apply to them; turn one off".into());
            }
        }
        Config { defaults, zones, forwardings, rules, redirects, upnp, access, profiles, dmz, ipmac, server, berserk }
    }
}

/// `[server]`: IPv4 prefixes behind the WAN (never inside a zone of the router's own), devices of
/// the lan zone.
fn server(s: RawServer, zones: &[Zone], errs: &mut Vec<String>) -> Option<ServerAccess> {
    let mut hosts: Vec<Cidr> = Vec::new();
    if s.hosts.is_empty() {
        errs.push("server.hosts: list the server's addresses (e.g. \"10.55.0.0/24\")".into());
    }
    if s.hosts.len() > MAX_SERVER_HOSTS {
        errs.push(format!("server.hosts: at most {MAX_SERVER_HOSTS} prefixes"));
    }
    for h in &s.hosts {
        let c = match Cidr::parse(h) {
            Ok(c) => c,
            Err(e) => {
                errs.push(format!("server.hosts: {e}"));
                continue;
            }
        };
        if !c.is_v4() {
            errs.push(format!("server.hosts: {c}: IPv4 only (the server link has no IPv6)"));
            continue;
        }
        if c.prefix < 8 {
            errs.push(format!("server.hosts: {c}: too wide (at least a /8)"));
            continue;
        }
        let inside = zones.iter().filter(|z| !z.masq && !z.masq6).flat_map(|z| z.subnets.iter().map(move |n| (z, n))).find(|(_, n)| n.is_v4() && (c.contains(n.addr) || n.contains(c.addr)));
        if let Some((z, n)) = inside {
            errs.push(format!("server.hosts: {c} overlaps zone '{}' ({n}): only addresses behind the WAN", z.name));
            continue;
        }
        if let Some(o) = hosts.iter().find(|o| o.contains(c.addr) || c.contains(o.addr)) {
            errs.push(format!("server.hosts: {c} overlaps {o} (listed already)"));
            continue;
        }
        hosts.push(c);
    }
    let allow = macs(&s.allow, "server.allow", errs);
    if allow.len() > MAX_ACCESS_MACS {
        errs.push(format!("server.allow: at most {MAX_ACCESS_MACS} devices"));
    }
    if !zones.iter().any(|z| z.name == "lan") {
        errs.push("server: needs a zone named 'lan' (the allowed devices are LAN devices)".into());
    }
    if !zones.iter().any(|z| z.masq) {
        errs.push("server: needs an upstream (masq) zone; the server is behind it".into());
    }
    s.enabled.then_some(ServerAccess { hosts, allow })
}

fn macs(list: &[String], ctx: &str, errs: &mut Vec<String>) -> Vec<Mac> {
    let mut out: Vec<Mac> = Vec::new();
    for m in list {
        match Mac::parse(m) {
            Ok(m) if out.contains(&m) => errs.push(format!("{ctx}: {m} listed twice")),
            Ok(m) => out.push(m),
            Err(e) => errs.push(format!("{ctx}: {e}")),
        }
    }
    out
}

/// `[access]`, `[[profile]]`, `[dmz]` and `[[ipmac]]`.
#[allow(clippy::type_complexity)]
fn devices(
    access: Option<RawAccess>,
    profile: Vec<RawProfile>,
    dmz: Option<RawDmz>,
    ipmac: Vec<RawIpMac>,
    zones: &[Zone],
    names: &BTreeSet<String>,
    errs: &mut Vec<String>,
) -> (Option<Access>, Vec<Profile>, Option<Ipv4Addr>, Vec<IpMac>) {
    let zone_of = |n: &str| zones.iter().find(|z| z.name == n);
    let device_zones: Vec<String> = zones.iter().filter(|z| z.name == "lan" || z.name == "guest").map(|z| z.name.clone()).collect();
    let access = access.and_then(|a| {
        let mode = match a.mode.as_str() {
            "block" => AccessMode::Block,
            "allow" => AccessMode::Allow,
            m => {
                errs.push(format!("access.mode '{m}': use \"block\" or \"allow\""));
                AccessMode::Block
            }
        };
        let block = macs(&a.block, "access.block", errs);
        let allow = macs(&a.allow, "access.allow", errs);
        for (n, l) in [("block", &block), ("allow", &allow)] {
            if l.len() > MAX_ACCESS_MACS {
                errs.push(format!("access.{n}: at most {MAX_ACCESS_MACS} devices"));
            }
        }
        if a.enabled && mode == AccessMode::Allow && allow.is_empty() {
            errs.push("access: allow mode with an empty allow list would cut every device off (the admin's too); list at least one MAC".into());
        }
        let list = if mode == AccessMode::Allow { allow } else { block };
        let zs = a.zones.unwrap_or_else(|| device_zones.clone());
        if zs.is_empty() {
            errs.push("access.zones: no zone to apply it to (there is no lan or guest zone)".into());
        }
        for z in &zs {
            match zone_of(z) {
                None => errs.push(format!("access.zones: unknown zone '{z}'")),
                Some(zz) if zz.masq || zz.masq6 => errs.push(format!("access.zones: '{z}' is an upstream (masq) zone; access control is for the device zones")),
                Some(_) => {}
            }
        }
        a.enabled.then_some(Access { mode, macs: list, zones: zs })
    });
    if profile.len() > MAX_PROFILES {
        errs.push(format!("profile: at most {MAX_PROFILES} profiles"));
    }
    let mut profiles: Vec<Profile> = Vec::new();
    let mut seen_mac: Vec<(Mac, String)> = Vec::new();
    for p in profile {
        let ctx = format!("profile '{}'", p.name);
        ok(check_label("profile name", &p.name, 32), &ctx, errs);
        if profiles.iter().any(|o| o.name == p.name) {
            errs.push(format!("{ctx}: name used twice"));
        }
        let list = macs(&p.macs, &format!("{ctx}: macs"), errs);
        if list.len() > MAX_PROFILE_MACS {
            errs.push(format!("{ctx}: at most {MAX_PROFILE_MACS} devices"));
        }
        for m in &list {
            if let Some((_, other)) = seen_mac.iter().find(|(x, _)| x == m) {
                errs.push(format!("{ctx}: {m} is already in profile '{other}' (a device belongs to one profile)"));
            } else {
                seen_mac.push((*m, p.name.clone()));
            }
        }
        if p.allow.len() > MAX_WINDOWS {
            errs.push(format!("{ctx}: at most {MAX_WINDOWS} allowed-time windows"));
        }
        let allow: Vec<rtime::Window> = p.allow.iter().filter_map(|w| ok(rtime::Window::parse(&w.days, &w.from, &w.to), &format!("{ctx}: allow"), errs)).collect();
        let paused_until = match p.paused_until {
            None | Some(0) => None,
            Some(t) if !(0..=4_102_444_800).contains(&t) => {
                errs.push(format!("{ctx}: paused_until {t}: a unix time (seconds) before 2100"));
                None
            }
            Some(t) => Some(t),
        };
        if device_zones.is_empty() && !list.is_empty() {
            errs.push(format!("{ctx}: profiles need a lan or guest zone"));
        }
        profiles.push(Profile { name: p.name, macs: list, allow, paused: p.paused, paused_until });
    }
    let dmz = dmz.and_then(|d| {
        let host = match d.host.parse::<Ipv4Addr>() {
            Ok(h) => h,
            Err(_) => {
                errs.push(format!("dmz.host '{}': not an IPv4 address", d.host));
                return None;
            }
        };
        match zone_of("lan") {
            None => errs.push("dmz: needs a zone named 'lan' (the DMZ host is a LAN device)".into()),
            Some(z) => {
                let v4: Vec<&Cidr> = z.subnets.iter().filter(|c| c.is_v4()).collect();
                if v4.is_empty() || !v4.iter().any(|c| c.contains(IpAddr::V4(host)) && c.addr != IpAddr::V4(host)) {
                    errs.push(format!("dmz.host {host}: not a host inside the lan zone's IPv4 subnets"));
                }
            }
        }
        if zone_of("wan").is_none() {
            errs.push("dmz: needs a zone named 'wan'".into());
        }
        if names.contains("DMZ") {
            errs.push("dmz: a rule or port forward is already called 'DMZ'".into());
        }
        d.enabled.then_some(host)
    });
    if ipmac.len() > MAX_IPMAC {
        errs.push(format!("ipmac: at most {MAX_IPMAC} bindings"));
    }
    let mut binds: Vec<IpMac> = Vec::new();
    for b in ipmac {
        let ctx = format!("ipmac {}", b.ip);
        let ip = match b.ip.parse::<Ipv4Addr>() {
            Ok(ip) => ip,
            Err(_) => {
                errs.push(format!("ipmac: '{}' is not an IPv4 address", b.ip));
                continue;
            }
        };
        let mac = match Mac::parse(&b.mac) {
            Ok(m) => m,
            Err(e) => {
                errs.push(format!("{ctx}: {e}"));
                continue;
            }
        };
        if let Some(n) = &b.name {
            ok(check_label("ipmac name", n, 32), &ctx, errs);
        }
        let inside = device_zones.iter().filter_map(|z| zone_of(z)).any(|z| z.subnets.iter().any(|c| c.is_v4() && c.contains(IpAddr::V4(ip)) && c.addr != IpAddr::V4(ip)));
        if !inside {
            errs.push(format!("{ctx}: not a host address of the lan or guest zone"));
        }
        if binds.iter().any(|o| o.ip == ip) {
            errs.push(format!("{ctx}: bound twice"));
        }
        if binds.iter().any(|o| o.mac == mac) {
            errs.push(format!("{ctx}: {mac} is already bound to another address"));
        }
        binds.push(IpMac { ip, mac, name: b.name });
    }
    (access, profiles, dmz, binds)
}

/// The address family a rule is limited to, from its explicit family, protocol and addresses.
fn rule_family(explicit: Option<Family>, protos: &[Proto], src: &[Cidr], dest: &[Cidr]) -> Result<Family, String> {
    let mut fam = explicit;
    let mut want = |f: Family, why: &str| -> Result<(), String> {
        match fam {
            Some(g) if g != f => Err(format!("{why} conflicts with family {}", if g == Family::V4 { "ipv4" } else { "ipv6" })),
            _ => {
                fam = Some(f);
                Ok(())
            }
        }
    };
    for p in protos {
        match p {
            Proto::Icmp => want(Family::V4, "proto icmp")?,
            Proto::Icmpv6 => want(Family::V6, "proto icmpv6")?,
            Proto::Igmp => want(Family::V4, "proto igmp")?,
            _ => {}
        }
    }
    for c in src.iter().chain(dest) {
        want(if c.is_v4() { Family::V4 } else { Family::V6 }, &format!("address {c}"))?;
    }
    Ok(fam.unwrap_or(Family::Any))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn err(text: &str) -> String {
        Config::parse(text).expect_err("config should be rejected")
    }

    const MINI: &str = r#"
[[zone]]
name = "lan"
interfaces = "wlan0"
subnets = ["10.42.0.0/24"]
input = "accept"
forward = "accept"

[[zone]]
name = "wan"
interfaces = ["usb0", "enx*"]
masq = true
"#;

    #[test]
    fn example_is_valid_and_matches_the_design() {
        let c = Config::parse(EXAMPLE).expect("shipped example must validate");
        let names: Vec<&str> = c.zones.iter().map(|z| z.name.as_str()).collect();
        assert_eq!(names, ["lan", "guest", "wan"]);
        let wan = c.zone("wan").unwrap();
        assert!(wan.masq && wan.mss_clamp && wan.log && wan.input == Policy::Reject && wan.forward == Policy::Reject);
        let guest = c.zone("guest").unwrap();
        assert!(guest.isolated && guest.input == Policy::Reject);
        assert!(c.rules.iter().any(|r| r.name == "Allow-SSH-WAN" && r.src == "wan" && r.dest_ports == [PortRange::single(22)]));
        assert!(c.forwardings.iter().all(|f| f.dest == "wan"));
    }

    #[test]
    fn minimal_config_gets_firewall4_defaults() {
        let c = Config::parse(MINI).unwrap();
        assert_eq!((c.defaults.input, c.defaults.output, c.defaults.forward), (Policy::Reject, Policy::Accept, Policy::Reject));
        assert!(c.defaults.syn_flood && c.defaults.drop_invalid && !c.defaults.flow_offloading);
        assert!(c.zone("lan").unwrap().antispoof, "antispoof defaults to on when subnets are given");
        assert!(!c.zone("wan").unwrap().antispoof);
    }

    #[test]
    fn rejects_bad_zones() {
        let e = err(&format!("{MINI}\n[[zone]]\nname = \"lan\"\ninterfaces = \"eth9\"\n"));
        assert!(e.contains("defined twice"), "{e}");
        let e = err(&format!("{MINI}\n[[zone]]\nname = \"other\"\ninterfaces = \"enx1234\"\n"));
        assert!(e.contains("overlap"), "{e}");
        let e = err("[[zone]]\nname = \"Bad-Name\"\ninterfaces = \"x\"\n");
        assert!(e.contains("a-z first"), "{e}");
        let e = err("[[zone]]\nname = \"lan\"\ninterfaces = \"wlan0\"\nantispoof = true\n");
        assert!(e.contains("antispoof needs subnets"), "{e}");
        let e = err("[[zone]]\nname = \"lan\"\ninterfaces = \"docker0\"\n");
        assert!(e.contains("passthrough"), "{e}");
        assert!(err("").contains("at least one [[zone]]"));
    }

    #[test]
    fn upnp_key() {
        assert!(!Config::parse(EXAMPLE).unwrap().upnp, "off by default");
        assert!(Config::parse(&format!("{EXAMPLE}\n[upnp]\nenabled = true\n")).unwrap().upnp);
        assert!(!Config::parse(&format!("{EXAMPLE}\n[upnp]\n")).unwrap().upnp);
        // only `enabled`, a bool; needs the wan and lan zones
        assert!(err(&format!("{EXAMPLE}\n[upnp]\nenabled = true\nports = 5\n")).contains("ports"));
        assert!(err(&format!("{EXAMPLE}\n[upnp]\nenabled = \"yes\"\n")).contains("upnp") || err(&format!("{EXAMPLE}\n[upnp]\nenabled = \"yes\"\n")).contains("bool"));
        let no_wan = "[[zone]]\nname = \"lan\"\ninterfaces = \"wlan0\"\n[upnp]\nenabled = true\n";
        assert!(err(no_wan).contains("upnp: enabled needs a zone named 'wan'"), "{}", err(no_wan));
        let isolated = "[[zone]]\nname = \"lan\"\ninterfaces = \"wlan0\"\n[[zone]]\nname = \"wan\"\ninterfaces = \"usb0\"\nisolated = true\n[upnp]\nenabled = true\n";
        assert!(err(isolated).contains("isolated"), "{}", err(isolated));
    }

    #[test]
    fn rejects_unknown_keys_and_types() {
        let e = err(&format!("{MINI}\n[[rule]]\nname = \"x\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_prt = 22\n"));
        assert!(e.contains("dest_prt"), "{e}");
        let e = err("[defaults]\ninput = \"maybe\"\n");
        assert!(e.contains("maybe") || e.contains("variant"), "{e}");
    }

    #[test]
    fn rejects_bad_rules() {
        let rule = |body: &str| format!("{MINI}\n[[rule]]\nname = \"r\"\n{body}\n");
        assert!(err(&rule("src = \"nowhere\"")).contains("unknown zone 'nowhere'"));
        assert!(err(&rule("src = \"wan\"\ndest_port = 22")).contains("needs proto"));
        assert!(err(&rule("src = \"wan\"\nproto = \"tcp\"\ndest_port = 70000")).contains("1..=65535"));
        assert!(err(&rule("src = \"wan\"\nproto = \"icmp\"\nicmp_type = \"nd-router-advert\"")).contains("unknown icmp type"));
        assert!(err(&rule("src = \"wan\"\nproto = \"tcp\"\nicmp_type = \"echo-request\"")).contains("icmp_type needs"));
        assert!(err(&rule("src = \"wan\"\nproto = \"icmp\"\nfamily = \"ipv6\"")).contains("conflicts"));
        assert!(err(&rule("src = \"wan\"\nsrc_ip = [\"10.0.0.0/8\", \"fe80::/10\"]")).contains("conflicts"));
        assert!(err(&rule("src = \"wan\"\nlimit_burst = 5")).contains("limit_burst without limit"));
        assert!(err(&rule("src = \"wan\"\nlimit = \"5/fortnight\"")).contains("unit"));
        let e = err(&format!("{MINI}\n[[rule]]\nname = \"bad\\\"name\"\nsrc = \"wan\"\n"));
        assert!(e.contains("only letters"), "{e}");
        let twice = format!("{MINI}\n[[rule]]\nname = \"a\"\nsrc = \"wan\"\n[[rule]]\nname = \"a\"\nsrc = \"lan\"\n");
        assert!(err(&twice).contains("used twice"));
    }

    #[test]
    fn isolated_zone_cannot_reach_internal_zones() {
        let guest = "\n[[zone]]\nname = \"guest\"\ninterfaces = \"wlan0g\"\nsubnets = \"10.43.0.0/24\"\nisolated = true\n";
        let base = format!("{MINI}{guest}");
        assert!(Config::parse(&format!("{base}\n[[forwarding]]\nsrc = \"guest\"\ndest = \"wan\"\n")).is_ok());
        let e = err(&format!("{base}\n[[forwarding]]\nsrc = \"guest\"\ndest = \"lan\"\n"));
        assert!(e.contains("isolated"), "{e}");
        let e = err(&format!("{base}\n[[rule]]\nname = \"g2l\"\nsrc = \"guest\"\ndest = \"lan\"\n"));
        assert!(e.contains("isolated"), "{e}");
        let e = err(&format!("{base}\n[[rule]]\nname = \"ssh\"\nsrc = \"guest\"\nproto = \"tcp\"\ndest_port = 22\n"));
        assert!(e.contains("only DHCP"), "{e}");
        assert!(Config::parse(&format!("{base}\n[[rule]]\nname = \"dns\"\nsrc = \"guest\"\nproto = \"tcpudp\"\ndest_port = 53\n")).is_ok());
        let e = err(&format!("{MINI}\n[[zone]]\nname = \"guest\"\ninterfaces = \"wlan0g\"\ninput = \"accept\"\nisolated = true\n"));
        assert!(e.contains("cannot have input"), "{e}");
    }

    #[test]
    fn redirects() {
        let r = |body: &str| format!("{MINI}\n[[redirect]]\nname = \"web\"\n{body}\n");
        let c = Config::parse(&r("src_dport = 8080\ndest_ip = \"10.42.0.50\"\ndest_port = 80")).unwrap();
        assert_eq!(c.redirects[0].dest_port, PortRange::single(80));
        assert_eq!(c.redirects[0].protos, [Proto::Tcp]);
        assert!(err(&r("src_dport = 8080\ndest_ip = \"192.168.9.9\"")).contains("not inside zone"));
        assert!(err(&r("src_dport = \"8000-8010\"\ndest_ip = \"10.42.0.50\"\ndest_port = 80")).contains("same ports"));
        assert!(err(&r("src_dport = 80\ndest_ip = \"10.42.0.50\"\nproto = \"icmp\"")).contains("tcp, udp"));
        assert!(err(&r("src_dport = 80\ndest_ip = \"fe80::1\"")).contains("IPv4"));
    }

    #[test]
    fn ipv6_settings() {
        let c = Config::parse(EXAMPLE).unwrap();
        assert!(c.defaults.ipv6, "the shipped config routes IPv6");
        assert!(!c.zones.iter().any(|z| z.masq6), "no NAT66 by default");
        let lan = c.zone("lan").unwrap();
        assert_eq!(lan.subnets[0].to_string(), "10.42.0.0/24", "the IPv4 subnet stays first (rweb reads it)");
        assert!(lan.subnets.iter().any(|s| s.to_string() == "2000::/3") && lan.subnets.iter().any(|s| s.to_string() == "fc00::/7"));
        let m = Config::parse(MINI).unwrap();
        assert!(!m.defaults.ipv6, "absent: as before");
        let c = Config::parse(&MINI.replace("masq = true", "masq = true\nmasq6 = true")).unwrap();
        assert!(c.zone("wan").unwrap().masq6);
        let e = err(&format!("{MINI}\n[[zone]]\nname = \"guest\"\ninterfaces = \"wlan0g\"\nmasq6 = true\nisolated = true\n"));
        assert!(e.contains("upstream"), "{e}");
    }

    #[test]
    fn device_tables_parse() {
        let c = Config::parse(&format!(
            "{EXAMPLE}\n[access]\nblock = [\"AA:BB:CC:DD:EE:01\", \"02-00-00-00-00-02\"]\n\
             [[profile]]\nname = \"Kids-1\"\nmacs = [\"02:00:00:00:00:10\"]\npaused = true\npaused_until = 1797291000\n\
             [[profile.allow]]\ndays = [\"weekdays\"]\nfrom = \"07:00\"\nto = \"21:00\"\n\
             [[profile.allow]]\ndays = [\"fri\", \"sat\"]\nfrom = \"22:00\"\nto = \"01:00\"\n\
             [dmz]\nenabled = true\nhost = \"10.42.0.60\"\n[[ipmac]]\nip = \"10.43.0.9\"\nmac = \"02:00:00:00:00:09\"\n[defaults]\n"
        ));
        // [defaults] twice is a TOML error: the tables are fine, the duplicate is not
        assert!(c.is_err());
        let c = Config::parse(&format!(
            "{EXAMPLE}\n[access]\nblock = [\"AA:BB:CC:DD:EE:01\", \"02-00-00-00-00-02\"]\n\
             [[profile]]\nname = \"Kids-1\"\nmacs = [\"02:00:00:00:00:10\"]\npaused = true\npaused_until = 1797291000\n\
             [[profile.allow]]\ndays = [\"weekdays\"]\nfrom = \"07:00\"\nto = \"21:00\"\n\
             [[profile.allow]]\ndays = [\"fri\", \"sat\"]\nfrom = \"22:00\"\nto = \"01:00\"\n\
             [dmz]\nenabled = true\nhost = \"10.42.0.60\"\n[[ipmac]]\nip = \"10.43.0.9\"\nmac = \"02:00:00:00:00:09\"\n"
        ))
        .unwrap();
        let a = c.access.as_ref().unwrap();
        assert_eq!(a.mode, AccessMode::Block);
        assert_eq!(a.macs.iter().map(|m| m.to_string()).collect::<Vec<_>>(), ["aa:bb:cc:dd:ee:01", "02:00:00:00:00:02"]);
        assert_eq!(a.zones, ["lan", "guest"], "default: the device zones");
        let p = &c.profiles[0];
        assert_eq!((p.name.as_str(), p.paused, p.paused_until, p.allow.len()), ("Kids-1", true, Some(1_797_291_000), 2));
        assert!(p.allow[1].overnight() && p.restricts());
        assert_eq!(c.dmz, Some("10.42.0.60".parse().unwrap()));
        assert_eq!(c.ipmac[0].mac.to_string(), "02:00:00:00:00:09");
        // disabled DMZ: kept in the file, not in the config
        assert_eq!(Config::parse(&format!("{EXAMPLE}\n[dmz]\nhost = \"10.42.0.60\"\n")).unwrap().dmz, None);
        let al = Config::parse(&format!("{EXAMPLE}\n[access]\nmode = \"allow\"\nallow = [\"02:00:00:00:00:01\"]\nblock = [\"02:00:00:00:00:02\"]\nzones = [\"lan\"]\n")).unwrap();
        assert_eq!(al.access.as_ref().map(|a| (a.mode, a.macs.len(), a.macs[0].to_string())), Some((AccessMode::Allow, 1, "02:00:00:00:00:01".to_string())), "the allow list is enforced, the block list kept");
        // off: kept in the file, not enforced; an empty allow list is fine then
        assert!(Config::parse(&format!("{EXAMPLE}\n[access]\nenabled = false\nmode = \"allow\"\n")).unwrap().access.is_none());
        // the shipped example and the deployed configs have none of it
        let e = Config::parse(EXAMPLE).unwrap();
        assert!(e.access.is_none() && e.profiles.is_empty() && e.dmz.is_none() && e.ipmac.is_empty() && e.defaults.timezone.is_none());
    }

    #[test]
    fn device_tables_refused() {
        let cases: &[(&str, &str)] = &[
            ("[access]\nblock = [\"01:00:5e:00:00:01\"]\n", "multicast"),
            ("[access]\nallow = [\"ff:ff:ff:ff:ff:ff\"]\n", "multicast"),
            ("[access]\nblock = [\"00:00:00:00:00:00\"]\n", "not a device"),
            ("[access]\nblock = [\"aa:bb:cc:dd:ee\"]\n", "not a MAC"),
            ("[access]\nblock = [\"aa:bb:cc:dd:ee:zz\"]\n", "not a MAC"),
            ("[access]\nblock = [\"02:00:00:00:00:01\", \"02:00:00:00:00:01\"]\n", "listed twice"),
            ("[access]\nmode = \"allow\"\nblock = [\"02:00:00:00:00:01\"]\n", "cut every device off"),
            ("[access]\nmode = \"deny\"\nblock = [\"02:00:00:00:00:01\"]\n", "access.mode"),
            ("[access]\nblock = [\"02:00:00:00:00:01\"]\nzones = [\"wan\"]\n", "upstream (masq) zone"),
            ("[access]\nblock = [\"02:00:00:00:00:01\"]\nzones = [\"nope\"]\n", "unknown zone"),
            ("[access]\nmacs = [\"02:00:00:00:00:01\"]\n", "macs"),
            ("[[profile]]\nname = \"a\"\nmacs = [\"02:00:00:00:00:01\"]\n[[profile]]\nname = \"b\"\nmacs = [\"02:00:00:00:00:01\"]\n", "already in profile 'a'"),
            ("[[profile]]\nname = \"a\"\n[[profile]]\nname = \"a\"\n", "name used twice"),
            ("[[profile]]\nname = \"bad\\\"name\"\n", "only letters"),
            ("[[profile]]\nname = \"a\"\n[[profile.allow]]\ndays = [\"funday\"]\nfrom = \"07:00\"\nto = \"08:00\"\n", "not a weekday"),
            ("[[profile]]\nname = \"a\"\n[[profile.allow]]\ndays = [\"mon\"]\nfrom = \"25:00\"\nto = \"08:00\"\n", "not a time"),
            ("[[profile]]\nname = \"a\"\n[[profile.allow]]\ndays = [\"mon\"]\nfrom = \"08:00\"\nto = \"08:00\"\n", "empty"),
            ("[[profile]]\nname = \"a\"\npaused_until = -5\n", "paused_until"),
            ("[[profile]]\nname = \"a\"\nbedtime = 1\n", "bedtime"),
            ("[dmz]\nenabled = true\nhost = \"192.168.1.5\"\n", "not a host inside the lan zone"),
            ("[dmz]\nenabled = true\nhost = \"10.42.0.0\"\n", "not a host inside the lan zone"),
            ("[dmz]\nenabled = true\nhost = \"lan-pc\"\n", "not an IPv4 address"),
            ("[[ipmac]]\nip = \"10.55.0.5\"\nmac = \"02:00:00:00:00:01\"\n", "not a host address of the lan or guest zone"),
            ("[[ipmac]]\nip = \"10.42.0.5\"\nmac = \"02:00:00:00:00:01\"\n[[ipmac]]\nip = \"10.42.0.5\"\nmac = \"02:00:00:00:00:02\"\n", "bound twice"),
            ("[[ipmac]]\nip = \"10.42.0.5\"\nmac = \"02:00:00:00:00:01\"\n[[ipmac]]\nip = \"10.42.0.6\"\nmac = \"02:00:00:00:00:01\"\n", "already bound"),
            ("[[ipmac]]\nip = \"fe80::1\"\nmac = \"02:00:00:00:00:01\"\n", "not an IPv4 address"),
        ];
        for (extra, want) in cases {
            let e = err(&format!("{EXAMPLE}\n{extra}"));
            assert!(e.contains(want), "{extra}: wanted {want:?} in {e}");
        }
        let e = err(&EXAMPLE.replace("ipv6 = true", "ipv6 = true\ntimezone = \"../../etc/passwd\""));
        assert!(e.contains("defaults.timezone"), "{e}");
        assert!(Config::parse(&EXAMPLE.replace("ipv6 = true", "ipv6 = true\ntimezone = \"Asia/Kolkata\"")).unwrap().defaults.timezone.as_deref() == Some("Asia/Kolkata"));
        // flow offloading would skip the device policies for established flows
        let fo = EXAMPLE.replace("flow_offloading = false", "flow_offloading = true").replace("interfaces = [\"usb0\", \"enx*\"]", "interfaces = [\"usb0\"]");
        assert!(Config::parse(&fo).is_ok());
        let e = err(&format!("{fo}\n[access]\nblock = [\"02:00:00:00:00:01\"]\n"));
        assert!(e.contains("offloaded"), "{e}");
    }

    #[test]
    fn flow_offloading_needs_exact_names() {
        let e = err(&format!("[defaults]\nflow_offloading = true\n{MINI}"));
        assert!(e.contains("flow_offloading"), "{e}");
    }

    #[test]
    fn berserk_checks() {
        assert_eq!(Config::parse(MINI).unwrap().berserk, None);
        assert_eq!(Config::parse(&format!("{MINI}\n[berserk]\nuntil = 1797291000\n")).unwrap().berserk, Some(1_797_291_000));
        for (bad, why) in [("until = 0", "before 2100"), ("until = 9999999999", "before 2100"), ("", "until"), ("until = 5\nx = 1", "x")] {
            let e = err(&format!("{MINI}\n[berserk]\n{bad}\n"));
            assert!(e.contains(why), "{bad:?}: {e}");
        }
    }

    #[test]
    fn server_access_checks() {
        let ok = Config::parse(&format!("{MINI}\n[server]\nhosts = [\"10.55.0.0/24\", \"192.168.0.0/16\"]\nallow = [\"02:00:00:00:00:01\"]\n")).unwrap();
        let sv = ok.server.expect("on");
        assert_eq!((sv.hosts.len(), sv.allow.len()), (2, 1));
        assert!(Config::parse(&format!("{MINI}\n[server]\nenabled = false\nhosts = [\"10.55.0.0/24\"]\n")).unwrap().server.is_none());
        for (bad, why) in [
            ("hosts = []", "list the server"),
            ("hosts = [\"10.42.0.0/16\"]", "overlaps zone 'lan'"),
            ("hosts = [\"10.42.0.7\"]", "overlaps zone 'lan'"),
            ("hosts = [\"0.0.0.0/0\"]", "too wide"),
            ("hosts = [\"fd00::/8\"]", "IPv4 only"),
            ("hosts = [\"172.16.0.0/12\", \"172.17.0.1\"]", "overlaps 172.16.0.0/12"),
            ("hosts = [\"nope\"]", "not an IP"),
            ("hosts = [\"10.55.0.0/24\"]\nallow = [\"ff:ff:ff:ff:ff:ff\"]", "server.allow"),
            ("hosts = [\"10.55.0.0/24\"]\nzones = [\"lan\"]", "unknown field"),
        ] {
            let e = err(&format!("{MINI}\n[server]\n{bad}\n"));
            assert!(e.contains(why), "{bad}: {e}");
        }
    }
}
