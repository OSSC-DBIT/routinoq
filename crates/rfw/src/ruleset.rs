//! nft text for one atomic transaction: create-then-delete `table inet rustino` and the old
//! `table ip rustino` (system/router/rustino-nat.nft), then the new table. Nothing else in the
//! kernel ruleset is touched, so NetworkManager's or Docker's tables survive an apply.
//!
//! The layout follows firewall4: base chains dispatch by interface to per-zone chains
//! (input_Z, forward_Z, output_Z); policies end in verdict chains (accept_from_Z, reject_to_Z, ...)
//! that match the zone's interfaces again and carry the counters.

use crate::config::{AccessMode, Config, FULL_TUNNEL_DSCP, Family, Policy, Profile, Proto, Rule, Zone};
use crate::net::{Cidr, IfMatch};
use rtime::{Civil, Tz};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

/// The time the ruleset is generated for and the zone of the parental-control schedules. nft is
/// always run with TZ=UTC (nft.rs), so every `meta hour` / `meta time` here is UTC, and the
/// kernel's `meta day` is the UTC weekday too (sys_tz is UTC unless the RTC runs in local time).
pub struct Clock {
    pub now: i64,
    pub tz: Tz,
}

/// How far ahead the zone's offset changes (daylight saving time) are spelled out with
/// `meta time` bounds; after the last one its offset stays. Every apply (boot, any change)
/// starts again from its own "now".
pub const DST_HORIZON_S: i64 = 400 * 86_400;

impl Clock {
    /// `[defaults] timezone`, else /etc/localtime; the time is the clock's, but never before
    /// `floor` (the board has no RTC: early at boot the clock can be far behind).
    pub fn system(cfg: &Config, floor: Option<i64>) -> Clock {
        let tz = match &cfg.defaults.timezone {
            Some(name) => Tz::named(std::path::Path::new(rtime::tzif::ZONEINFO), name).unwrap_or_else(|_| Tz::utc()),
            None => Tz::system(),
        };
        Clock { now: rtime::now_unix().max(floor.unwrap_or(0)), tz }
    }
}

/// "2026-12-15 14:30:00" (UTC, quoted for nft).
fn time_lit(t: i64) -> String {
    format!("\"{}\"", Civil::from_secs(t).ymd_hms())
}

/// "05:30:00" (UTC, quoted for nft).
fn hour_lit(s: u32) -> String {
    format!("\"{:02}:{:02}:{:02}\"", s / 3600, s % 3600 / 60, s % 60)
}

pub const TABLE: &str = "rustino";

/// Berserk mode: the big public resolvers' addresses, where DNS over HTTPS works without asking
/// the router for a name first (the names themselves are routerd's part: its strict lists).
/// Fixed here, not downloaded: nothing from the network ever becomes a firewall rule.
const DOH4: &[&str] = &[
    "1.0.0.0/24", "1.1.1.0/24", "8.8.4.4", "8.8.8.8", "9.9.9.0/24", "45.11.45.11", "45.90.28.0/22", "76.76.2.0/24", "76.76.10.0/24",
    "94.140.14.0/23", "104.16.248.249", "104.16.249.249", "146.112.41.0/24", "149.112.112.0/24", "162.159.61.3", "162.159.61.4",
    "172.64.41.3", "172.64.41.4", "185.222.222.222", "185.228.168.0/23", "194.242.2.0/24", "208.67.220.0/22",
];
const DOH6: &[&str] = &[
    "2001:4860:4860::/48", "2606:1a40::/32", "2606:4700:4700::/48", "2620:119:35::/48", "2620:119:53::/48", "2620:119:fc::/48",
    "2620:fe::/48", "2803:f800:53::/48", "2a06:98c1:52::/48", "2a07:a8c0::/31", "2a07:e340::/32", "2a10:50c0::/32",
];

/// Statements that remove rfw's tables if present (create first so the delete cannot fail).
pub const REMOVE_TABLES: &str = "table inet rustino\ndelete table inet rustino\ntable ip rustino\ndelete table ip rustino\n";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Dir {
    From,
    To,
}

struct Gen<'a> {
    cfg: &'a Config,
    clock: &'a Clock,
    /// verdict chains in use: (zone index, direction, policy)
    verdicts: BTreeSet<(usize, Dir, u8)>,
}

fn pol_key(p: Policy) -> u8 {
    match p {
        Policy::Accept => 0,
        Policy::Drop => 1,
        Policy::Reject => 2,
    }
}

fn pol_from_key(k: u8) -> Policy {
    match k {
        0 => Policy::Accept,
        1 => Policy::Drop,
        _ => Policy::Reject,
    }
}

/// The interfaces of several lists, each once, in order.
fn union(ls: &[&[IfMatch]]) -> Vec<IfMatch> {
    let mut all: Vec<IfMatch> = Vec::new();
    for l in ls {
        for i in l.iter() {
            if !all.contains(i) {
                all.push(i.clone());
            }
        }
    }
    all
}

/// "x" for one element, "{ a, b }" for several.
fn set<T: Display>(items: &[T]) -> String {
    match items {
        [one] => one.to_string(),
        _ => format!("{{ {} }}", items.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", ")),
    }
}

fn ct_line(drop_invalid: bool) -> String {
    if drop_invalid {
        "ct state vmap { established : accept, related : accept, invalid : drop } comment \"rfw: conntrack\"".into()
    } else {
        "ct state { established, related } accept comment \"rfw: conntrack\"".into()
    }
}

/// The terminal statement of a policy inside a base or zone chain.
fn terminal(p: Policy) -> &'static str {
    match p {
        Policy::Accept => "accept",
        Policy::Drop => "drop",
        Policy::Reject => "jump handle_reject",
    }
}

impl<'a> Gen<'a> {
    fn zone_idx(&self, name: &str) -> usize {
        self.cfg.zones.iter().position(|z| z.name == name).unwrap_or(0)
    }

    fn verdict_jump(&mut self, zone: usize, dir: Dir, p: Policy) -> String {
        self.verdicts.insert((zone, dir, pol_key(p)));
        let d = if dir == Dir::From { "from" } else { "to" };
        format!("jump {}_{d}_{}", p.name(), self.cfg.zones[zone].name)
    }

    fn base_chain(&self, name: &str, hook: &str, policy: Policy, body: Vec<String>, out: &mut Vec<String>) {
        out.push(format!("\tchain {name} {{"));
        let chain_policy = if policy == Policy::Accept { "accept" } else { "drop" };
        out.push(format!("\t\ttype filter hook {hook} priority filter; policy {chain_policy};"));
        out.extend(body.into_iter().map(|l| format!("\t\t{l}")));
        if policy != Policy::Accept {
            out.push(format!("\t\tcounter {} comment \"rfw: default {hook} {}\"", terminal(policy), policy.name()));
        }
        out.push("\t}".into());
    }

    fn chain(name: &str, body: Vec<String>, out: &mut Vec<String>) {
        out.push(format!("\tchain {name} {{"));
        out.extend(body.into_iter().map(|l| format!("\t\t{l}")));
        out.push("\t}".into());
    }

    fn antispoof(&self, z: &Zone, input: bool) -> Vec<String> {
        let mut v = Vec::new();
        if !z.antispoof {
            return v;
        }
        let v4: Vec<&Cidr> = z.subnets.iter().filter(|c| c.is_v4()).collect();
        let v6: Vec<&Cidr> = z.subnets.iter().filter(|c| !c.is_v4()).collect();
        if !v4.is_empty() {
            if input {
                v.push(format!(
                    "ip saddr 0.0.0.0 udp sport 68 udp dport 67 counter accept comment \"rfw: DHCP from unconfigured {} clients\"",
                    z.name
                ));
            }
            v.push(format!("ip saddr != {} counter drop comment \"rfw: {} anti-spoofing\"", set(&v4), z.name));
        }
        if !v6.is_empty() {
            let mut allowed: Vec<String> = vec!["fe80::/10".into()];
            if input {
                allowed.push("::".into());
            }
            allowed.extend(v6.iter().map(|c| c.to_string()));
            v.push(format!("ip6 saddr != {} counter drop comment \"rfw: {} anti-spoofing\"", set(&allowed), z.name));
        }
        v
    }

    fn rule_line(&mut self, r: &Rule) -> String {
        let mut m: Vec<String> = Vec::new();
        let has_addr = !r.src_ip.is_empty() || !r.dest_ip.is_empty();
        let has_icmp_type = !r.icmp_types.is_empty();
        if r.family != Family::Any && !has_addr && !has_icmp_type {
            m.push(format!("meta nfproto {}", if r.family == Family::V4 { "ipv4" } else { "ipv6" }));
        }
        let ipkw = |c: &[Cidr]| if c.first().is_some_and(|c| c.is_v4()) { "ip" } else { "ip6" };
        if !r.src_ip.is_empty() {
            m.push(format!("{} saddr {}", ipkw(&r.src_ip), set(&r.src_ip)));
        }
        if !r.dest_ip.is_empty() {
            m.push(format!("{} daddr {}", ipkw(&r.dest_ip), set(&r.dest_ip)));
        }
        let l4 = |p: &Proto| match p {
            Proto::Icmpv6 => "ipv6-icmp".to_string(),
            other => other.name().to_string(),
        };
        if has_icmp_type {
            let kw = if r.protos == [Proto::Icmpv6] { "icmpv6" } else { "icmp" };
            m.push(format!("{kw} type {}", set(&r.icmp_types)));
        } else if !r.dest_ports.is_empty() {
            match r.protos.as_slice() {
                [Proto::Tcp] => m.push(format!("tcp dport {}", set(&r.dest_ports))),
                [Proto::Udp] => m.push(format!("udp dport {}", set(&r.dest_ports))),
                _ => m.push(format!("meta l4proto {{ tcp, udp }} th dport {}", set(&r.dest_ports))),
            }
        } else if !r.protos.is_empty() {
            let names: Vec<String> = r.protos.iter().map(l4).collect();
            m.push(format!("meta l4proto {}", set(&names)));
        }
        if let Some(l) = r.limit {
            m.push(format!("limit rate {l}"));
        }
        m.push("counter".into());
        let verdict = match &r.dest {
            Some(d) => {
                let zi = self.zone_idx(d);
                self.verdict_jump(zi, Dir::To, r.target)
            }
            None => terminal(r.target).to_string(),
        };
        m.push(verdict);
        m.push(format!("comment \"rfw: {}\"", r.name));
        m.join(" ")
    }

    /// Interfaces of the named zones.
    fn ifaces_of(&self, zones: &[String]) -> Vec<IfMatch> {
        self.cfg.zones.iter().filter(|z| zones.contains(&z.name)).flat_map(|z| z.interfaces.clone()).collect()
    }

    fn device_zone_names(&self) -> Vec<String> {
        self.cfg.device_zones().iter().map(|z| z.name.clone()).collect()
    }

    fn restricting(&self) -> Vec<(usize, &'a Profile)> {
        self.cfg.profiles.iter().enumerate().filter(|(_, p)| p.restricts()).collect()
    }

    /// (interfaces of access control, of IP-MAC binding, of parental controls), each empty when
    /// the feature is off.
    fn policy_ifaces(&self) -> (Vec<IfMatch>, Vec<IfMatch>, Vec<IfMatch>) {
        let dz = self.device_zone_names();
        let access = self.cfg.access.as_ref().map(|a| self.ifaces_of(&a.zones)).unwrap_or_default();
        let ipmac = if self.cfg.ipmac.is_empty() { vec![] } else { self.ifaces_of(&dz) };
        let parental = if self.restricting().is_empty() { vec![] } else { self.ifaces_of(&dz) };
        (access, ipmac, parental)
    }

    /// The base chain's jumps to the device policies (before conntrack, so a block or the end of
    /// an allowed time also stops connections that are already open).
    fn dispatch(ifaces: &[&[IfMatch]], chain: &str) -> Vec<String> {
        union(ifaces).iter().map(|i| format!("iifname {} jump {chain} comment \"rfw: device policies\"", i.nft())).collect()
    }

    /// One feature's lines inside devices_in/devices_fwd: unconditional when it applies to every
    /// dispatched interface, else per interface.
    fn feature_lines(mine: &[IfMatch], all: &[IfMatch], stmt: &str) -> Vec<String> {
        if mine.is_empty() {
            return vec![];
        }
        if all.iter().all(|i| mine.contains(i)) {
            return vec![stmt.to_string()];
        }
        mine.iter().map(|i| format!("iifname {} {stmt}", i.nft())).collect()
    }

    /// The sets of the device policies (before the chains).
    fn device_sets(&self, out: &mut Vec<String>) {
        let set = |name: &str, ty: &str, elems: Vec<String>, out: &mut Vec<String>| {
            out.push(format!("\tset {name} {{"));
            out.push(format!("\t\ttype {ty}"));
            if !elems.is_empty() {
                out.push(format!("\t\telements = {{ {} }}", elems.join(", ")));
            }
            out.push("\t}".into());
            out.push(String::new());
        };
        if let Some(a) = &self.cfg.access {
            set("access_macs", "ether_addr", a.macs.iter().map(|m| m.to_string()).collect(), out);
        }
        if !self.cfg.ipmac.is_empty() {
            set("ipmac_pairs", "ipv4_addr . ether_addr", self.cfg.ipmac.iter().map(|b| format!("{} . {}", b.ip, b.mac)).collect(), out);
            set("ipmac_ips", "ipv4_addr", self.cfg.ipmac.iter().map(|b| b.ip.to_string()).collect(), out);
        }
        for (i, p) in self.restricting() {
            set(&format!("profile_{i}"), "ether_addr", p.macs.iter().map(|m| m.to_string()).collect(), out);
        }
    }

    /// The zone's offset now and its changes within DST_HORIZON_S: (from, until, utoff).
    fn periods(&self) -> Vec<(Option<i64>, Option<i64>, i32)> {
        let now = self.clock.now;
        let mut out = Vec::new();
        let (mut lo, mut off) = (None, self.clock.tz.utoff(now));
        for (t, o) in self.clock.tz.changes(now, now + DST_HORIZON_S) {
            out.push((lo, Some(t), off));
            lo = Some(t);
            off = o;
        }
        out.push((lo, None, off));
        out
    }

    /// A profile's chain: paused, paused until, then the allowed windows (as UTC weekday and
    /// hour ranges, per offset period), then reject.
    fn profile_chain(&self, p: &Profile) -> Vec<String> {
        let n = &p.name;
        let mut v = Vec::new();
        if p.paused {
            v.push(format!("counter jump handle_reject comment \"rfw: parental controls {n}: paused\""));
        }
        if let Some(until) = p.paused_until.filter(|u| *u > self.clock.now) {
            v.push(format!("meta time < {} counter jump handle_reject comment \"rfw: parental controls {n}: paused until {} UTC\"", time_lit(until), Civil::from_secs(until).ymd_hms()));
        }
        if !p.allow.is_empty() {
            for (lo, hi, utoff) in self.periods() {
                let mut bound = String::new();
                if let Some(lo) = lo {
                    bound.push_str(&format!("meta time >= {} ", time_lit(lo)));
                }
                if let Some(hi) = hi {
                    bound.push_str(&format!("meta time < {} ", time_lit(hi)));
                }
                // the same hours on several days: one rule with a day set
                let mut groups: BTreeMap<(u32, u32), Vec<u8>> = BTreeMap::new();
                for x in rtime::utc_pieces(&p.allow, utoff) {
                    groups.entry((x.start_s, x.end_s)).or_default().push(x.weekday);
                }
                for ((a, b), days) in groups {
                    let names: Vec<String> = days.iter().map(|d| format!("\"{}\"", rtime::DAY_NAMES[usize::from(*d)])).collect();
                    let hours = if a == 0 && b == 86_400 { String::new() } else { format!(" meta hour {}-{}", hour_lit(a), hour_lit(b - 1)) };
                    v.push(format!("{bound}meta day {}{hours} return comment \"rfw: parental controls {n}: allowed time ({})\"", set(&names), Tz::offset_label(utoff)));
                }
            }
            v.push(format!("counter jump handle_reject comment \"rfw: parental controls {n}: outside its allowed time\""));
        }
        v
    }

    /// access, ipmac, profile_N and the devices_in/devices_fwd chains that dispatch to them.
    fn device_chains(&self, out: &mut Vec<String>) {
        let cfg = self.cfg;
        let (acc, ipm, par) = self.policy_ifaces();
        if let Some(a) = &cfg.access {
            let body = match a.mode {
                AccessMode::Block => vec!["ether saddr @access_macs counter drop comment \"rfw: access control: blocked device\"".to_string()],
                AccessMode::Allow => vec![
                    "ether saddr @access_macs return comment \"rfw: access control: allowed device\"".to_string(),
                    "counter drop comment \"rfw: access control: device not on the allow list\"".to_string(),
                ],
            };
            Self::chain("access", body, out);
            out.push(String::new());
        }
        if !cfg.ipmac.is_empty() {
            Self::chain(
                "ipmac",
                vec![
                    "ip saddr 0.0.0.0 udp sport 68 udp dport 67 return comment \"rfw: IP-MAC binding: DHCP before an address\"".into(),
                    "ip saddr . ether saddr @ipmac_pairs return comment \"rfw: IP-MAC binding: a bound pair\"".into(),
                    "ip saddr @ipmac_ips counter drop comment \"rfw: IP-MAC binding: a bound address from another device\"".into(),
                ],
                out,
            );
            out.push(String::new());
        }
        for (i, p) in self.restricting() {
            Self::chain(&format!("profile_{i}"), self.profile_chain(p), out);
            out.push(String::new());
        }
        let in_all = union(&[&acc, &ipm]);
        if !in_all.is_empty() {
            let mut body = Self::feature_lines(&acc, &in_all, "jump access comment \"rfw: access control\"");
            body.extend(Self::feature_lines(&ipm, &in_all, "jump ipmac comment \"rfw: IP-MAC binding\""));
            Self::chain("devices_in", body, out);
            out.push(String::new());
        }
        let fwd_all = union(&[&acc, &ipm, &par]);
        if !fwd_all.is_empty() {
            let mut body = Self::feature_lines(&acc, &fwd_all, "jump access comment \"rfw: access control\"");
            body.extend(Self::feature_lines(&ipm, &fwd_all, "jump ipmac comment \"rfw: IP-MAC binding\""));
            let wan: Vec<IfMatch> = cfg.zones.iter().filter(|z| z.masq || z.masq6).flat_map(|z| z.interfaces.clone()).collect();
            for (i, p) in self.restricting() {
                let stmt = format!("ether saddr @profile_{i} jump profile_{i} comment \"rfw: parental controls {}\"", p.name);
                let lines = Self::feature_lines(&par, &fwd_all, &stmt);
                if wan.is_empty() {
                    body.extend(lines);
                } else {
                    for l in lines {
                        for w in &wan {
                            body.push(format!("oifname {} {l}", w.nft()));
                        }
                    }
                }
            }
            Self::chain("devices_fwd", body, out);
            out.push(String::new());
        }
    }

    /// DMZ: after the port forwards (dstnat) and upnpd's mappings (dstnat + 10), every other
    /// unicast TCP/UDP connection to the router's WAN address goes to the DMZ host, except the
    /// ports the router itself accepts from the WAN (SSH, DHCP, WireGuard ...).
    fn dmz_chains(&self, host: std::net::Ipv4Addr, out: &mut Vec<String>) {
        let cfg = self.cfg;
        let Some(wan) = cfg.zones.iter().find(|z| z.name == "wan") else { return };
        let mut tcp: BTreeSet<String> = BTreeSet::new();
        let mut udp: BTreeSet<String> = ["68".to_string()].into_iter().collect();
        let (mut all_tcp, mut all_udp) = (false, false);
        for r in cfg.rules.iter().filter(|r| r.src == "wan" && r.dest.is_none() && r.target == Policy::Accept && r.family != Family::V6) {
            let (t, u) = (r.protos.is_empty() || r.protos.contains(&Proto::Tcp), r.protos.is_empty() || r.protos.contains(&Proto::Udp));
            if r.dest_ports.is_empty() {
                // ICMP/IGMP rules have no ports and are not TCP or UDP: t and u are false then
                all_tcp |= t;
                all_udp |= u;
                continue;
            }
            for p in &r.dest_ports {
                if t {
                    tcp.insert(p.to_string());
                }
                if u {
                    udp.insert(p.to_string());
                }
            }
        }
        let mut body = vec!["type nat hook prerouting priority dstnat + 20; policy accept;".to_string()];
        for i in &wan.interfaces {
            body.push(format!("iifname {} meta pkttype host jump dmz_wan comment \"rfw: DMZ\"", i.nft()));
        }
        Self::chain("dstnat_dmz", body, out);
        out.push(String::new());
        let mut body = Vec::new();
        // `fib daddr type local` would say "to the router" exactly, but this kernel has no
        // nft_fib_inet; a packet routed to an inside address is not the router's to give away
        let inside: Vec<String> = cfg.zones.iter().filter(|z| !z.masq && !z.masq6).flat_map(|z| z.subnets.iter().filter(|c| c.is_v4()).map(|c| c.to_string())).collect();
        if !inside.is_empty() {
            body.push(format!("ip daddr {} return comment \"rfw: DMZ: traffic routed to the inside is not for the DMZ\"", set(&inside)));
        }
        let list = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>();
        if all_tcp {
            body.push("meta l4proto tcp return comment \"rfw: DMZ: the router accepts all TCP from the WAN\"".to_string());
        } else if !tcp.is_empty() {
            body.push(format!("tcp dport {} return comment \"rfw: DMZ: the router's own services stay\"", set(&list(&tcp))));
        }
        if all_udp {
            body.push("meta l4proto udp return comment \"rfw: DMZ: the router accepts all UDP from the WAN\"".to_string());
        } else {
            body.push(format!("udp dport {} return comment \"rfw: DMZ: the router's own services stay\"", set(&list(&udp))));
        }
        body.push(format!("meta nfproto ipv4 meta l4proto {{ tcp, udp }} counter dnat ip to {host} comment \"rfw: DMZ\""));
        Self::chain("dmz_wan", body, out);
        out.push(String::new());
    }

    fn generate(mut self) -> String {
        let cfg = self.cfg;
        let d = &cfg.defaults;
        let mut out: Vec<String> = Vec::new();
        out.push("# rfw: generated from the firewall config; edit /etc/rustino/firewall.toml, not this.".into());
        out.push("# One transaction: remove rfw's old tables (if any), then load the new one.".into());
        out.extend(REMOVE_TABLES.lines().map(String::from));
        out.push(String::new());
        out.push(format!("table inet {TABLE} {{"));

        if d.flow_offloading {
            let devs: Vec<String> = cfg.zones.iter().flat_map(|z| z.interfaces.iter().map(IfMatch::nft)).collect();
            out.push("\tflowtable ft {".into());
            out.push("\t\thook ingress priority filter;".into());
            out.push(format!("\t\tdevices = {{ {} }};", devs.join(", ")));
            out.push("\t}".into());
            out.push(String::new());
        }
        self.device_sets(&mut out);
        if let Some(sv) = &cfg.server {
            let hosts: Vec<String> = sv.hosts.iter().map(|c| c.to_string()).collect();
            out.push("\tset server_hosts {".into());
            out.push("\t\ttype ipv4_addr".into());
            out.push("\t\tflags interval".into());
            out.push(format!("\t\telements = {{ {} }}", hosts.join(", ")));
            out.push("\t}".into());
            out.push(String::new());
            out.push("\tset server_macs {".into());
            out.push("\t\ttype ether_addr".into());
            if !sv.allow.is_empty() {
                out.push(format!("\t\telements = {{ {} }}", sv.allow.iter().map(|m| m.to_string()).collect::<Vec<_>>().join(", ")));
            }
            out.push("\t}".into());
            out.push(String::new());
        }
        // over already: the ruleset has none of it. A clock that is still behind after a boot (no RTC)
        // keeps the rules in, and the kernel ends them once the time is right.
        let berserk = cfg.berserk.filter(|t| *t > self.clock.now);
        if berserk.is_some() {
            for (name, ty, list) in [("doh4", "ipv4_addr", DOH4), ("doh6", "ipv6_addr", DOH6)] {
                out.push(format!("\tset {name} {{"));
                out.push(format!("\t\ttype {ty}"));
                out.push("\t\tflags interval".into());
                out.push(format!("\t\telements = {{ {} }}", list.join(", ")));
                out.push("\t}".into());
                out.push(String::new());
            }
        }
        let (acc, ipm, par) = self.policy_ifaces();

        // ---- base chains
        let mut input = vec!["iif \"lo\" accept comment \"rfw: loopback\"".to_string()];
        for p in &d.passthrough {
            input.push(format!("iifname {} accept comment \"rfw: passthrough {p}\"", p.nft()));
        }
        input.extend(Self::dispatch(&[&acc, &ipm], "devices_in"));
        input.push(ct_line(d.drop_invalid));
        if d.syn_flood {
            input.push("tcp flags & (fin | syn | rst | ack) == syn jump syn_flood comment \"rfw: SYN flood protection\"".into());
        }
        for z in &cfg.zones {
            for i in &z.interfaces {
                input.push(format!("iifname {} jump input_{} comment \"rfw: {} input\"", i.nft(), z.name, z.name));
            }
        }
        self.base_chain("input", "input", d.input, input, &mut out);
        out.push(String::new());

        let mut forward = Vec::new();
        for p in &d.passthrough {
            forward.push(format!("iifname {} accept comment \"rfw: passthrough {p}\"", p.nft()));
            forward.push(format!("oifname {} accept comment \"rfw: passthrough {p}\"", p.nft()));
        }
        forward.extend(Self::dispatch(&[&acc, &ipm, &par], "devices_fwd"));
        if let Some(t) = berserk {
            // before conntrack, so a Private DNS connection that is open already ends as well
            for i in cfg.zones.iter().filter(|z| !z.masq && !z.masq6).flat_map(|z| z.interfaces.iter()) {
                forward.push(format!("iifname {} meta time < {} ct direction original jump berserk comment \"rfw: Berserk mode\"", i.nft(), time_lit(t)));
            }
        }
        if cfg.server.is_some() {
            // before conntrack too: taking a device off the list also ends its open connections.
            // Only what the devices open: replies to connections the server opened through a port
            // forward, the DMZ or UPnP (reply direction, to the server) pass.
            forward.push("ip daddr @server_hosts ct direction original jump server_access comment \"rfw: server access\"".into());
        }
        if d.flow_offloading {
            forward.push("meta l4proto { tcp, udp } flow offload @ft comment \"rfw: software flow offloading\"".into());
        }
        forward.push(ct_line(d.drop_invalid));
        for z in &cfg.zones {
            for i in &z.interfaces {
                forward.push(format!("iifname {} jump forward_{} comment \"rfw: {} forward\"", i.nft(), z.name, z.name));
            }
        }
        self.base_chain("forward", "forward", d.forward, forward, &mut out);
        out.push(String::new());

        let mut output = vec!["oif \"lo\" accept comment \"rfw: loopback\"".to_string()];
        for p in &d.passthrough {
            output.push(format!("oifname {} accept comment \"rfw: passthrough {p}\"", p.nft()));
        }
        output.push(ct_line(d.drop_invalid));
        for z in &cfg.zones {
            for i in &z.interfaces {
                output.push(format!("oifname {} jump output_{} comment \"rfw: {} output\"", i.nft(), z.name, z.name));
            }
        }
        self.base_chain("output", "output", d.output, output, &mut out);
        out.push(String::new());

        // ---- helpers
        Self::chain(
            "handle_reject",
            vec![
                "meta l4proto tcp reject with tcp reset comment \"rfw: reject TCP with a reset\"".into(),
                "reject comment \"rfw: reject anything else (ICMP unreachable)\"".into(),
            ],
            &mut out,
        );
        out.push(String::new());
        if d.syn_flood {
            Self::chain(
                "syn_flood",
                vec![
                    format!("limit rate {} return comment \"rfw: new TCP connections under the limit\"", d.syn_flood_rate),
                    "counter drop comment \"rfw: SYN flood dropped\"".into(),
                ],
                &mut out,
            );
            out.push(String::new());
        }
        self.device_chains(&mut out);
        if berserk.is_some() {
            Self::chain(
                "berserk",
                vec![
                    "meta l4proto { tcp, udp } th dport { 53, 853 } counter jump handle_reject comment \"rfw: Berserk mode: no other DNS server, no Private DNS\"".into(),
                    "ip daddr @doh4 meta l4proto { tcp, udp } th dport 443 counter jump handle_reject comment \"rfw: Berserk mode: no DNS over HTTPS\"".into(),
                    "ip6 daddr @doh6 meta l4proto { tcp, udp } th dport 443 counter jump handle_reject comment \"rfw: Berserk mode: no DNS over HTTPS (IPv6)\"".into(),
                ],
                &mut out,
            );
            out.push(String::new());
        }
        if cfg.server.is_some() {
            let mut body: Vec<String> = cfg
                .zones
                .iter()
                .filter(|z| z.name == "lan")
                .flat_map(|z| z.interfaces.iter())
                .map(|i| format!("iifname {} ether saddr @server_macs return comment \"rfw: server access: an allowed device\"", i.nft()))
                .collect();
            body.push("counter jump handle_reject comment \"rfw: server access: only the allowed devices reach the server\"".into());
            Self::chain("server_access", body, &mut out);
            out.push(String::new());
        }

        // ---- zone chains
        for (zi, z) in cfg.zones.iter().enumerate() {
            let mut inp = self.antispoof(z, true);
            for r in cfg.rules.iter().filter(|r| r.src == z.name && r.dest.is_none()) {
                inp.push(self.rule_line(r));
            }
            inp.push(format!("{} comment \"rfw: {} input policy {}\"", self.verdict_jump(zi, Dir::From, z.input), z.name, z.input.name()));
            Self::chain(&format!("input_{}", z.name), inp, &mut out);
            out.push(String::new());

            let mut fwd = self.antispoof(z, false);
            for r in cfg.rules.iter().filter(|r| r.src == z.name && r.dest.is_some()) {
                fwd.push(self.rule_line(r));
            }
            // port forwards from this zone: accept the DNATed flows towards their destination zone;
            // [upnp] adds upnpd's mappings (wan to lan, DNATed in its own table). One line per
            // destination zone, also when both a port forward and upnpd lead there.
            let mut dests: Vec<&str> = cfg.redirects.iter().filter(|r| r.src == z.name).map(|r| r.dest.as_str()).collect();
            let upnp_here = cfg.upnp && z.name == "wan";
            let dmz_here = cfg.dmz.is_some() && z.name == "wan";
            if upnp_here || dmz_here {
                dests.push("lan");
            }
            dests.sort_unstable();
            dests.dedup();
            for dz in dests {
                let di = self.zone_idx(dz);
                let forwards = cfg.redirects.iter().any(|r| r.src == z.name && r.dest == dz);
                let mut parts = Vec::new();
                if forwards {
                    parts.push("port forwards");
                }
                if upnp_here && dz == "lan" {
                    parts.push("upnpd mappings");
                }
                if dmz_here && dz == "lan" {
                    parts.push("the DMZ");
                }
                let what = parts.join(" and ");
                fwd.push(format!("ct status dnat {} comment \"rfw: {what} from {} to {dz}\"", self.verdict_jump(di, Dir::To, Policy::Accept), z.name));
            }
            for f in cfg.forwardings.iter().filter(|f| f.src == z.name) {
                let di = self.zone_idx(&f.dest);
                fwd.push(format!("{} comment \"rfw: {} to {} forwarding\"", self.verdict_jump(di, Dir::To, Policy::Accept), z.name, f.dest));
            }
            fwd.push(format!(
                "{} comment \"rfw: {} intra-zone forward policy {}\"",
                self.verdict_jump(zi, Dir::To, z.forward),
                z.name,
                z.forward.name()
            ));
            Self::chain(&format!("forward_{}", z.name), fwd, &mut out);
            out.push(String::new());

            let outp = vec![format!(
                "{} comment \"rfw: {} output policy {}\"",
                self.verdict_jump(zi, Dir::To, z.output),
                z.name,
                z.output.name()
            )];
            Self::chain(&format!("output_{}", z.name), outp, &mut out);
            out.push(String::new());
        }

        // ---- verdict chains (only the ones referenced)
        let verdicts: Vec<(usize, Dir, u8)> = self.verdicts.iter().copied().collect();
        for (zi, dir, pk) in verdicts {
            let z = &cfg.zones[zi];
            let p = pol_from_key(pk);
            let (dname, kw, way) = if dir == Dir::From { ("from", "iifname", "in") } else { ("to", "oifname", "out") };
            let mut body = Vec::new();
            for i in &z.interfaces {
                // the uplink host's own DHCP requests (it asks every few seconds on a USB link): the
                // router never serves DHCP on a WAN, so drop them quietly instead of filling the log
                if z.masq && dir == Dir::From && p != Policy::Accept {
                    body.push(format!(
                        "{kw} {} udp sport 68 udp dport 67 counter drop comment \"rfw: DHCP requests from the {} side (not ours to answer, not logged)\"",
                        i.nft(),
                        z.name
                    ));
                }
                if z.log && p != Policy::Accept {
                    body.push(format!(
                        "{kw} {} limit rate {} log prefix \"rfw {} {} {way}: \" comment \"rfw: log {} {} {way}\"",
                        i.nft(),
                        z.log_limit,
                        p.name(),
                        z.name,
                        p.name(),
                        z.name
                    ));
                }
                body.push(format!("{kw} {} counter {} comment \"rfw: {} {} {way}\"", i.nft(), terminal(p), p.name(), z.name));
            }
            Self::chain(&format!("{}_{dname}_{}", p.name(), z.name), body, &mut out);
            out.push(String::new());
        }

        // ---- NAT: port forwards and masquerading
        let redirect_zones: Vec<&Zone> = cfg.zones.iter().filter(|z| cfg.redirects.iter().any(|r| r.src == z.name)).collect();
        if !redirect_zones.is_empty() {
            let mut body = vec!["type nat hook prerouting priority dstnat; policy accept;".to_string()];
            for z in &redirect_zones {
                for i in &z.interfaces {
                    body.push(format!("iifname {} jump dstnat_{} comment \"rfw: {} port forwards\"", i.nft(), z.name, z.name));
                }
            }
            Self::chain("dstnat", body, &mut out);
            out.push(String::new());
            for z in &redirect_zones {
                let mut body = Vec::new();
                for r in cfg.redirects.iter().filter(|r| r.src == z.name) {
                    let ports = match r.protos.as_slice() {
                        [Proto::Tcp] => format!("tcp dport {}", r.src_dport),
                        [Proto::Udp] => format!("udp dport {}", r.src_dport),
                        _ => format!("meta l4proto {{ tcp, udp }} th dport {}", r.src_dport),
                    };
                    let to = if r.dest_port.lo == r.dest_port.hi { format!("{}:{}", r.dest_ip, r.dest_port.lo) } else { r.dest_ip.to_string() };
                    body.push(format!("meta nfproto ipv4 {ports} counter dnat ip to {to} comment \"rfw: {}\"", r.name));
                }
                Self::chain(&format!("dstnat_{}", z.name), body, &mut out);
                out.push(String::new());
            }
        }

        if let Some(host) = cfg.dmz {
            self.dmz_chains(host, &mut out);
        }

        let masq: Vec<&Zone> = cfg.zones.iter().filter(|z| z.masq || z.masq6).collect();
        if !masq.is_empty() {
            let mut body = vec!["type nat hook postrouting priority srcnat; policy accept;".to_string()];
            for z in &masq {
                for i in &z.interfaces {
                    body.push(format!("oifname {} jump srcnat_{} comment \"rfw: {} source NAT\"", i.nft(), z.name, z.name));
                }
            }
            Self::chain("srcnat", body, &mut out);
            out.push(String::new());
            for z in &masq {
                let mut body = Vec::new();
                if z.masq {
                    body.push(format!("meta nfproto ipv4 counter masquerade comment \"rfw: masquerade {}\"", z.name));
                }
                if z.masq6 {
                    body.push(format!("meta nfproto ipv6 counter masquerade comment \"rfw: masquerade IPv6 {} (NAT66)\"", z.name));
                }
                Self::chain(&format!("srcnat_{}", z.name), body, &mut out);
                out.push(String::new());
            }
        }

        // full_tunnel (wgd's VPN client in full mode): the kernel has no policy routing, so the
        // inside zones' forwarded IPv4 connections are marked DSCP 7 before routing (wgd routes
        // `0.0.0.0/0 tos 0x1c` into the tunnel); only connections they start (`ct direction
        // original`), so answers to port forwards keep the WAN. The mark is cleared after routing.
        let tunnel = cfg.zones.iter().find(|z| !z.full_tunnel.is_empty());
        let mut unmark = Vec::new();
        if let Some(t) = tunnel {
            let mut body = vec!["type filter hook prerouting priority mangle; policy accept;".to_string()];
            for src in &t.full_tunnel {
                for z in cfg.zones.iter().filter(|z| z.name == *src) {
                    for i in &z.interfaces {
                        body.push(format!(
                            "iifname {} ct direction original meta nfproto ipv4 ip dscp set {FULL_TUNNEL_DSCP} comment \"rfw: {src} -> {} full tunnel (DSCP {FULL_TUNNEL_DSCP} selects wgd's route)\"",
                            i.nft(),
                            t.name
                        ));
                        unmark.push(format!(
                            "iifname {} ip dscp {FULL_TUNNEL_DSCP} ip dscp set 0 comment \"rfw: {src} -> {} full tunnel: clear the mark\"",
                            i.nft(),
                            t.name
                        ));
                    }
                }
            }
            Self::chain("mangle_prerouting", body, &mut out);
            out.push(String::new());
        }

        let clamp: Vec<&Zone> = cfg.zones.iter().filter(|z| z.mss_clamp).collect();
        if !clamp.is_empty() || !unmark.is_empty() {
            let mut body = vec!["type filter hook forward priority mangle; policy accept;".to_string()];
            body.append(&mut unmark);
            for z in &clamp {
                for i in &z.interfaces {
                    body.push(format!(
                        "oifname {} tcp flags syn tcp option maxseg size set rt mtu comment \"rfw: {} egress MSS clamping\"",
                        i.nft(),
                        z.name
                    ));
                    body.push(format!(
                        "iifname {} tcp flags syn tcp option maxseg size set rt mtu comment \"rfw: {} ingress MSS clamping\"",
                        i.nft(),
                        z.name
                    ));
                }
            }
            Self::chain("mangle_forward", body, &mut out);
            out.push(String::new());
        }

        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out.push("}".into());
        let mut s = out.join("\n");
        s.push('\n');
        s
    }
}

/// The ruleset for now, in the configured (or the system's) time zone (main.rs passes its own
/// clock; the tests of configs without time rules use this).
#[cfg(test)]
pub fn generate(cfg: &Config) -> String {
    generate_at(cfg, &Clock::system(cfg, None))
}

pub fn generate_at(cfg: &Config, clock: &Clock) -> String {
    Gen { cfg, clock, verdicts: BTreeSet::new() }.generate()
}

/// Split a generated ruleset into chain name -> body lines (for the tests).
#[cfg(test)]
pub fn chains(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    let mut cur: Option<(String, Vec<String>)> = None;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("chain ").and_then(|r| r.strip_suffix(" {")) {
            cur = Some((rest.to_string(), Vec::new()));
        } else if t == "}" {
            if let Some(c) = cur.take() {
                out.push(c);
            }
        } else if let Some((_, body)) = cur.as_mut() {
            body.push(t.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, EXAMPLE};

    fn golden(name: &str, actual: &str) {
        let path = format!("{}/tests/golden/{name}", env!("CARGO_MANIFEST_DIR"));
        if std::env::var_os("RFW_UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, actual).unwrap();
            return;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_default();
        if expected != actual {
            let first = expected.lines().zip(actual.lines()).position(|(a, b)| a != b);
            panic!(
                "{path} differs from the generated ruleset (first differing line: {first:?}); \
                 rerun with RFW_UPDATE_GOLDEN=1 after checking the change.\n--- generated ---\n{actual}"
            );
        }
    }

    fn with_redirect() -> Config {
        let text = format!(
            "{EXAMPLE}\n[[redirect]]\nname = \"Web-Server\"\nsrc_dport = 8080\ndest_ip = \"10.42.0.50\"\ndest_port = 80\n\n\
             [[redirect]]\nname = \"Game-UDP\"\nproto = \"tcpudp\"\nsrc_dport = \"27015-27020\"\ndest_ip = \"10.42.0.60\"\n"
        );
        Config::parse(&text).unwrap()
    }

    const VPNC: &str = include_str!("../../../system/router/firewall-vpnc.toml");

    fn with_vpnc(full: &str) -> Config {
        with_vpnc_and(full, "")
    }

    fn with_vpnc_and(full: &str, extra: &str) -> Config {
        let zone = VPNC.replace("mss_clamp = true ", &format!("{full}mss_clamp = true "));
        let text = format!("{EXAMPLE}\n{zone}{extra}");
        Config::parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    /// The VPN client's zone in split mode: a zone like any other, nothing marked.
    #[test]
    fn vpnc_split_zone() {
        let s = generate(&with_vpnc(""));
        let ch = chains(&s);
        let get = |n: &str| ch.iter().find(|(c, _)| c == n).map(|(_, b)| b.clone()).unwrap_or_default();
        assert!(get("mangle_prerouting").is_empty(), "split mode marks nothing");
        assert!(!s.contains("dscp"));
        assert_eq!(get("srcnat_vpnc"), ["meta nfproto ipv4 counter masquerade comment \"rfw: masquerade vpnc\""]);
        assert!(get("forward_lan").iter().any(|l| l.starts_with("jump accept_to_vpnc")));
        assert!(get("input_vpnc").last().unwrap().starts_with("jump drop_from_vpnc"), "nothing comes in from the tunnel by itself");
        let clamp = get("mangle_forward");
        assert!(clamp.iter().any(|l| l.starts_with("oifname \"wgc0\" tcp flags syn tcp option maxseg size set rt mtu")), "{clamp:?}");
        assert!(clamp.iter().any(|l| l.starts_with("iifname \"wgc0\" tcp flags syn tcp option maxseg size set rt mtu")));
        // parental controls apply to the tunnel too (it is an upstream zone)
        assert!(s.contains("chain srcnat_vpnc"));
    }

    /// Full mode: the LAN's (and the guests') own connections get DSCP 7 before routing and lose
    /// it again after; nothing else changes.
    #[test]
    fn vpnc_full_tunnel_marks_and_unmarks() {
        let c = with_vpnc_and("full_tunnel = [\"lan\", \"guest\"]\n", "\n[[forwarding]]\nsrc = \"guest\"\ndest = \"vpnc\"\n");
        let s = generate(&c);
        let ch = chains(&s);
        let get = |n: &str| ch.iter().find(|(c, _)| c == n).map(|(_, b)| b.clone()).unwrap_or_default();
        assert_eq!(
            get("mangle_prerouting"),
            [
                "type filter hook prerouting priority mangle; policy accept;",
                "iifname \"wlan0\" ct direction original meta nfproto ipv4 ip dscp set 7 comment \"rfw: lan -> vpnc full tunnel (DSCP 7 selects wgd's route)\"",
                "iifname \"wlan0g\" ct direction original meta nfproto ipv4 ip dscp set 7 comment \"rfw: guest -> vpnc full tunnel (DSCP 7 selects wgd's route)\"",
            ]
        );
        let fwd = get("mangle_forward");
        assert_eq!(fwd[1], "iifname \"wlan0\" ip dscp 7 ip dscp set 0 comment \"rfw: lan -> vpnc full tunnel: clear the mark\"");
        assert_eq!(fwd[2], "iifname \"wlan0g\" ip dscp 7 ip dscp set 0 comment \"rfw: guest -> vpnc full tunnel: clear the mark\"");
        assert!(fwd.iter().any(|l| l.contains("maxseg")), "MSS clamping stays");
        golden("vpnc_full.nft", &s);
        // the same zones without full_tunnel: only the mark lines differ
        let split = generate(&with_vpnc_and("", "\n[[forwarding]]\nsrc = \"guest\"\ndest = \"vpnc\"\n"));
        let marked: Vec<&str> = s.lines().filter(|l| !split.lines().any(|x| x == *l)).collect();
        assert!(marked.iter().all(|l| l.contains("dscp") || l.contains("chain mangle_prerouting") || l.contains("hook prerouting priority mangle")), "{marked:?}");
    }

    #[test]
    fn vpnc_full_tunnel_validation() {
        let base = |zone_extra: &str, extra: &str| {
            Config::parse(&format!("{EXAMPLE}\n{}{extra}", VPNC.replace("mss_clamp = true ", &format!("{zone_extra}mss_clamp = true "))))
        };
        assert!(base("full_tunnel = [\"lan\"]\n", "").is_ok());
        for (zone_extra, extra, why) in [
            ("full_tunnel = [\"guest\"]\n", "", "needs a forwarding guest -> vpnc"),
            ("full_tunnel = [\"nope\"]\n", "", "unknown zone"),
            ("full_tunnel = [\"wan\"]\n", "", "upstream zone"),
            ("full_tunnel = [\"lan\", \"lan\"]\n", "", "listed twice"),
            ("full_tunnel = [\"lan\"]\nmasq = false\n", "", ""),
        ] {
            let e = base(zone_extra, extra).map(drop).unwrap_err();
            assert!(e.contains(why), "{zone_extra}: {e}");
        }
        // only one tunnel zone
        let two = format!("{EXAMPLE}\n{}\n[[zone]]\nname = \"vpnd\"\ninterfaces = [\"wgc1\"]\nmasq = true\nfull_tunnel = [\"lan\"]\n[[forwarding]]\nsrc = \"lan\"\ndest = \"vpnd\"\n", VPNC.replace("mss_clamp = true ", "full_tunnel = [\"lan\"]\nmss_clamp = true "));
        assert!(Config::parse(&two).map(drop).unwrap_err().contains("only one zone"));
        // a guest -> vpnc forwarding is fine for the isolated guest zone (vpnc masquerades)
        assert!(base("full_tunnel = [\"lan\", \"guest\"]\n", "\n[[forwarding]]\nsrc = \"guest\"\ndest = \"vpnc\"\n").is_ok());
        // the IPv6 no-leak rule of full mode
        let v6 = base("full_tunnel = [\"lan\"]\n", "\n[[rule]]\nname = \"VPN-client-no-IPv6-around\"\nsrc = \"lan\"\ndest = \"wan\"\nfamily = \"ipv6\"\ntarget = \"reject\"\n").unwrap();
        let s = generate(&v6);
        let ch = chains(&s);
        let fwd = ch.iter().find(|(c, _)| c == "forward_lan").map(|(_, b)| b.clone()).unwrap();
        let rule = fwd.iter().position(|l| l.contains("VPN-client-no-IPv6-around")).expect("rule in forward_lan");
        let accept = fwd.iter().position(|l| l.starts_with("jump accept_to_wan")).unwrap();
        assert!(rule < accept, "the reject comes before the lan -> wan forwarding: {fwd:?}");
        assert!(fwd[rule].contains("ipv6"), "{}", fwd[rule]);
    }

    #[test]
    fn golden_default() {
        golden("default.nft", &generate(&Config::parse(EXAMPLE).unwrap()));
    }

    #[test]
    fn golden_port_forwards() {
        golden("port_forwards.nft", &generate(&with_redirect()));
    }

    fn with_upnp(extra: &str) -> Config {
        Config::parse(&format!("{EXAMPLE}\n[upnp]\nenabled = true\n{extra}")).unwrap()
    }

    /// `[upnp] enabled`: upnpd's DNATed connections from wan are accepted towards lan, by one line
    /// in forward_wan (crates/upnpd/README.md), before the wan forwardings and the final reject.
    #[test]
    fn golden_upnp() {
        golden("upnp.nft", &generate(&with_upnp("")));
    }

    #[test]
    fn upnp_rule_exactly_once_and_deduplicated_with_port_forwards() {
        const RULE: &str = "ct status dnat jump accept_to_lan comment \"rfw: upnpd mappings from wan to lan\"";
        let fwd_wan = |cfg: &Config| {
            let ch = chains(&generate(cfg));
            ch.iter().find(|(c, _)| c == "forward_wan").map(|(_, b)| b.clone()).unwrap()
        };
        let only = fwd_wan(&with_upnp(""));
        assert_eq!(only.iter().filter(|l| l.starts_with("ct status dnat")).count(), 1, "{only:?}");
        assert!(only.contains(&RULE.to_string()), "{only:?}");
        let at = only.iter().position(|l| l == RULE).unwrap();
        assert!(only.last().unwrap().starts_with("jump reject_to_wan"), "{only:?}");
        assert!(at + 1 < only.len());
        // with port forwards to lan as well: still one line, saying both
        let fwd = "[[redirect]]\nname = \"Web-Server\"\nsrc_dport = 8080\ndest_ip = \"10.42.0.50\"\ndest_port = 80\n";
        let both = fwd_wan(&with_upnp(fwd));
        let dnat: Vec<&String> = both.iter().filter(|l| l.starts_with("ct status dnat")).collect();
        assert_eq!(dnat, ["ct status dnat jump accept_to_lan comment \"rfw: port forwards and upnpd mappings from wan to lan\""], "{both:?}");
        // off (absent or false): the rulesets are exactly the ones without [upnp]
        assert_eq!(generate(&Config::parse(&format!("{EXAMPLE}\n[upnp]\nenabled = false\n")).unwrap()), generate(&Config::parse(EXAMPLE).unwrap()));
        assert!(!generate(&Config::parse(EXAMPLE).unwrap()).contains("upnpd"));
        assert_eq!(generate(&with_redirect()).matches("upnpd").count(), 0);
        // never towards guest, never from another zone
        let s = generate(&with_upnp(""));
        assert_eq!(s.matches("upnpd mappings").count(), 1);
        assert!(!chains(&s).iter().any(|(c, b)| c != "forward_wan" && b.iter().any(|l| l.contains("upnpd"))));
    }

    #[test]
    fn output_is_deterministic() {
        let c = with_redirect();
        assert_eq!(generate(&c), generate(&c));
    }

    #[test]
    fn transaction_only_touches_rfw_tables() {
        let s = generate(&Config::parse(EXAMPLE).unwrap());
        for line in s.lines().filter(|l| l.starts_with("table ") || l.starts_with("delete ") || l.starts_with("flush ")) {
            assert!(
                line == "table inet rustino" || line == "table ip rustino" || line.starts_with("delete table inet rustino")
                    || line.starts_with("delete table ip rustino") || line == "table inet rustino {",
                "touches something else: {line}"
            );
        }
        assert!(!s.contains("flush ruleset"));
    }

    #[test]
    fn guest_can_never_reach_lan() {
        for cfg in [Config::parse(EXAMPLE).unwrap(), with_redirect()] {
            let s = generate(&cfg);
            let ch = chains(&s);
            let get = |n: &str| ch.iter().find(|(c, _)| c == n).map(|(_, b)| b.clone()).unwrap_or_default();
            // forwarding out of guest: only to wan, then guest's own (reject) policy
            let fwd = get("forward_guest");
            assert!(!fwd.is_empty());
            assert!(fwd.iter().all(|l| !l.contains("_to_lan")), "{fwd:?}");
            assert!(fwd.iter().any(|l| l.starts_with("jump accept_to_wan")));
            assert!(fwd.last().unwrap().starts_with("jump reject_to_guest"));
            // the guest interface only ever dispatches to guest chains
            for (name, body) in &ch {
                for l in body.iter().filter(|l| l.contains("\"wlan0g\"")) {
                    assert!(
                        l.contains("_guest") || l.contains("guest in") || l.contains("guest out") || name.ends_with("_guest"),
                        "{name}: {l}"
                    );
                }
            }
            // router services from guest: only DHCP, DNS and ping are accepted, then reject
            let inp = get("input_guest");
            for l in inp.iter().filter(|l| l.contains(" accept ")) {
                let icmpv6_nd = l.starts_with("icmpv6 type {") && l.contains("Allow-Guest-ICMPv6") && !l.contains("nd-router-advert");
                assert!(
                    l.contains("dport 67")
                        || l.contains("dport 547")
                        || l.contains("dport 53")
                        || l.contains("icmp type echo-request")
                        || icmpv6_nd
                        || l.contains("DHCP from unconfigured"),
                    "unexpected guest accept: {l}"
                );
            }
            assert!(inp.last().unwrap().starts_with("jump reject_from_guest"));
            // lan's verdict chains never match the guest interface
            for name in ["accept_to_lan", "accept_from_lan"] {
                assert!(get(name).iter().all(|l| !l.contains("wlan0g")), "{name}");
            }
        }
    }

    #[test]
    fn wan_defaults_match_firewall4() {
        let s = generate(&Config::parse(EXAMPLE).unwrap());
        let ch = chains(&s);
        let get = |n: &str| ch.iter().find(|(c, _)| c == n).map(|(_, b)| b.clone()).unwrap_or_default();
        let wan_in = get("input_wan");
        assert!(wan_in.iter().any(|l| l.starts_with("tcp dport 22 counter accept")), "SSH-WAN rule present");
        assert!(wan_in.last().unwrap().starts_with("jump reject_from_wan"));
        let rej = get("reject_from_wan");
        assert!(rej.iter().any(|l| l.contains("log prefix \"rfw reject wan in: \"")));
        assert_eq!(get("srcnat_wan"), ["meta nfproto ipv4 counter masquerade comment \"rfw: masquerade wan\""]);
        assert!(get("mangle_forward").iter().any(|l| l.contains("maxseg size set rt mtu")));
        assert!(get("forward_lan").iter().any(|l| l.starts_with("jump accept_to_wan")));
        // anti-spoofing keeps DHCP DISCOVER (source 0.0.0.0) working
        let lan_in = get("input_lan");
        assert!(lan_in[0].starts_with("ip saddr 0.0.0.0 udp sport 68 udp dport 67 counter accept"));
        assert!(lan_in[1].starts_with("ip saddr != 10.42.0.0/24 counter drop"));
    }

    #[test]
    fn rule_rendering() {
        let cfg = Config::parse(&format!(
            "{EXAMPLE}\n[[rule]]\nname = \"Mgmt-From-Server\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = [22, \"8000-8010\"]\n\
             src_ip = \"10.55.0.1\"\ntarget = \"accept\"\nlimit = \"5/minute\"\nlimit_burst = 3\n\n\
             [[rule]]\nname = \"Block-Lan-Telnet\"\nsrc = \"lan\"\ndest = \"wan\"\nproto = \"tcp\"\ndest_port = 23\ntarget = \"reject\"\n"
        ))
        .unwrap();
        let s = generate(&cfg);
        assert!(s.contains(
            "ip saddr 10.55.0.1 tcp dport { 22, 8000-8010 } limit rate 5/minute burst 3 packets counter accept comment \"rfw: Mgmt-From-Server\""
        ));
        assert!(s.contains("tcp dport 23 counter jump reject_to_wan comment \"rfw: Block-Lan-Telnet\""));
        assert!(s.contains("chain reject_to_wan {"));
        assert!(s.contains("meta nfproto ipv4 meta l4proto igmp counter accept comment \"rfw: Allow-IGMP\""));
        assert!(s.contains("meta l4proto { tcp, udp } th dport 53 counter accept comment \"rfw: Allow-Guest-DNS\""));
    }

    #[test]
    fn ipv6_rules() {
        let s = generate(&Config::parse(EXAMPLE).unwrap());
        let ch = chains(&s);
        let get = |n: &str| ch.iter().find(|(c, _)| c == n).map(|(_, b)| b.clone()).unwrap_or_default();
        // anti-spoofing: link-local, ULA and global unicast (the LAN prefixes change), :: for DAD
        assert!(get("input_lan").contains(&"ip6 saddr != { fe80::/10, ::, fc00::/7, 2000::/3 } counter drop comment \"rfw: lan anti-spoofing\"".to_string()));
        assert!(get("forward_guest").contains(&"ip6 saddr != { fe80::/10, fc00::/7, 2000::/3 } counter drop comment \"rfw: guest anti-spoofing\"".to_string()));
        // guests: DHCPv6 and neighbour discovery to the router, never router advertisements
        let g = get("input_guest");
        assert!(g.iter().any(|l| l.starts_with("meta nfproto ipv6 udp dport 547 counter accept")));
        let nd = g.iter().find(|l| l.contains("Allow-Guest-ICMPv6")).unwrap();
        for t in ["nd-router-solicit", "nd-neighbor-solicit", "nd-neighbor-advert", "echo-request"] {
            assert!(nd.contains(t), "{nd}");
        }
        assert!(!nd.contains("nd-router-advert") && !nd.contains("nd-redirect"));
        // wan: DHCPv6 client replies, RAs; forwarding wan->lan only for ICMPv6 errors/echo (ct does the rest)
        assert!(get("input_wan").iter().any(|l| l.contains("udp dport 546") && l.contains("Allow-DHCPv6")));
        assert_eq!(get("srcnat_wan"), ["meta nfproto ipv4 counter masquerade comment \"rfw: masquerade wan\""], "no NAT66 by default");
        let nat66 = EXAMPLE.replace("masq = true ", "masq = true\nmasq6 = true ");
        let s = generate(&Config::parse(&nat66).unwrap());
        assert!(s.contains("meta nfproto ipv6 counter masquerade comment \"rfw: masquerade IPv6 wan (NAT66)\""), "{s}");
        // masq6 alone still gets a srcnat chain, without IPv4 masquerading
        let only6 = MINI_V6.to_string();
        let ch = chains(&generate(&Config::parse(&only6).unwrap()));
        let n = ch.iter().find(|(c, _)| c == "srcnat_wan").map(|(_, b)| b.clone()).unwrap();
        assert_eq!(n, ["meta nfproto ipv6 counter masquerade comment \"rfw: masquerade IPv6 wan (NAT66)\""]);
    }

    const MINI_V6: &str = "[[zone]]\nname = \"lan\"\ninterfaces = \"wlan0\"\ninput = \"accept\"\n[[zone]]\nname = \"wan\"\ninterfaces = \"usb0\"\nmasq6 = true\n";

    // ------------------------------------------------------------ device policies

    /// Access control (block), one parental profile, IP-MAC binding and a DMZ on top of the example.
    const DEVICES: &str = "\n[access]\nmode = \"block\"\nblock = [\"02:00:00:00:00:66\", \"02:00:00:00:00:67\"]\n\n\
[[profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:10\", \"02:00:00:00:00:11\"]\npaused_until = 1797291000\n\
[[profile.allow]]\ndays = [\"mon\", \"tue\", \"wed\", \"thu\", \"fri\"]\nfrom = \"07:00\"\nto = \"21:00\"\n\
[[profile.allow]]\ndays = [\"sat\", \"sun\"]\nfrom = \"09:00\"\nto = \"23:30\"\n\n\
[[profile]]\nname = \"dns-only\"\nmacs = [\"02:00:00:00:00:20\"]\n\n\
[[ipmac]]\nip = \"10.42.0.50\"\nmac = \"02:00:00:00:00:50\"\nname = \"nas\"\n\n\
[dmz]\nenabled = true\nhost = \"10.42.0.60\"\n";

    /// Monday 2026-12-14 18:00 UTC (23:30 in Kolkata).
    const NOW: i64 = 1_797_271_200;

    fn kolkata() -> Tz {
        Tz::parse(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../rtime/testdata/Asia_Kolkata.tzif")).unwrap(), "Asia/Kolkata").unwrap()
    }

    fn berlin() -> Tz {
        Tz::parse(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../rtime/testdata/Europe_Berlin.tzif")).unwrap(), "Europe/Berlin").unwrap()
    }

    fn gen_at(extra: &str, now: i64, tz: Tz) -> String {
        generate_at(&Config::parse(&format!("{EXAMPLE}{extra}")).unwrap(), &Clock { now, tz })
    }

    fn chain_of(text: &str, name: &str) -> Vec<String> {
        chains(text).into_iter().find(|(c, _)| c == name).map(|(_, b)| b).unwrap_or_default()
    }

    #[test]
    fn golden_devices() {
        golden("devices.nft", &gen_at(DEVICES, NOW, kolkata()));
    }

    #[test]
    fn device_policies_run_before_conntrack_and_never_accept() {
        let s = gen_at(DEVICES, NOW, kolkata());
        for (base, jump) in [("input", "devices_in"), ("forward", "devices_fwd")] {
            let b = chain_of(&s, base);
            let j = b.iter().position(|l| l.contains(&format!("jump {jump}"))).unwrap_or_else(|| panic!("{base}: {b:?}"));
            let ct = b.iter().position(|l| l.starts_with("ct state")).unwrap();
            assert!(j < ct, "{base}: device policies after conntrack: {b:?}");
            // exactly the lan and guest interfaces dispatch
            let d: Vec<&String> = b.iter().filter(|l| l.contains(&format!("jump {jump}"))).collect();
            assert_eq!(d.len(), 2, "{d:?}");
            assert!(d[0].starts_with("iifname \"wlan0\"") && d[1].starts_with("iifname \"wlan0g\""));
        }
        for c in ["devices_in", "devices_fwd", "access", "ipmac", "profile_0"] {
            let body = chain_of(&s, c);
            assert!(!body.is_empty(), "{c}");
            assert!(body.iter().all(|l| !l.contains(" accept") && !l.contains("jump accept_")), "{c} must only drop, reject or return: {body:?}");
        }
        // the profile without limits (DNS filtering only) has no set and no chain
        assert!(!s.contains("profile_1") && s.contains("set profile_0"));
        // access before IP-MAC binding before parental controls; profiles only towards the wan
        let f = chain_of(&s, "devices_fwd");
        assert_eq!(f[0], "jump access comment \"rfw: access control\"");
        assert_eq!(f[1], "jump ipmac comment \"rfw: IP-MAC binding\"");
        assert_eq!(&f[2..], ["oifname \"usb0\" ether saddr @profile_0 jump profile_0 comment \"rfw: parental controls kids\"", "oifname \"enx*\" ether saddr @profile_0 jump profile_0 comment \"rfw: parental controls kids\""]);
        assert_eq!(chain_of(&s, "devices_in"), ["jump access comment \"rfw: access control\"", "jump ipmac comment \"rfw: IP-MAC binding\""]);
        assert_eq!(chain_of(&s, "access"), ["ether saddr @access_macs counter drop comment \"rfw: access control: blocked device\""]);
        assert!(s.contains("\tset access_macs {\n\t\ttype ether_addr\n\t\telements = { 02:00:00:00:00:66, 02:00:00:00:00:67 }\n\t}"), "{s}");
        assert!(s.contains("type ipv4_addr . ether_addr\n\t\telements = { 10.42.0.50 . 02:00:00:00:00:50 }"), "{s}");
        // the guest isolation invariant still holds: wlan0g only dispatches to drop/return chains
        for (name, body) in chains(&s) {
            for l in body.iter().filter(|l| l.contains("\"wlan0g\"")) {
                assert!(l.contains("_guest") || l.contains("guest in") || l.contains("guest out") || name.ends_with("_guest") || l.contains("jump devices_"), "{name}: {l}");
            }
        }
    }

    #[test]
    fn allow_mode_and_partial_zones() {
        let s = gen_at("\n[access]\nmode = \"allow\"\nallow = [\"02:00:00:00:00:01\"]\nzones = [\"lan\"]\n", NOW, kolkata());
        assert_eq!(chain_of(&s, "access"), ["ether saddr @access_macs return comment \"rfw: access control: allowed device\"", "counter drop comment \"rfw: access control: device not on the allow list\""]);
        // only wlan0 dispatches; guests are not affected
        assert_eq!(chain_of(&s, "input").iter().filter(|l| l.contains("devices_in")).count(), 1);
        assert!(!s.contains("\"wlan0g\" jump devices"));
        // with IP-MAC binding on both zones, access control is limited to wlan0 inside the chain
        let s = gen_at("\n[access]\nblock = [\"02:00:00:00:00:01\"]\nzones = [\"lan\"]\n[[ipmac]]\nip = \"10.43.0.9\"\nmac = \"02:00:00:00:00:09\"\n", NOW, kolkata());
        assert_eq!(chain_of(&s, "devices_in"), ["iifname \"wlan0\" jump access comment \"rfw: access control\"", "jump ipmac comment \"rfw: IP-MAC binding\""]);
    }

    #[test]
    fn schedules_in_utc_for_kolkata() {
        let s = gen_at(DEVICES, NOW, kolkata());
        let p = chain_of(&s, "profile_0");
        // paused until 2026-12-15 05:00 IST = 2026-12-14 23:30 UTC
        assert_eq!(p[0], "meta time < \"2026-12-14 23:30:00\" counter jump handle_reject comment \"rfw: parental controls kids: paused until 2026-12-14 23:30:00 UTC\"");
        // Mon-Fri 07:00-21:00 IST = 01:30-15:30 UTC, the same weekdays; Sat/Sun 09:00-23:30 = 03:30-18:00 UTC
        assert!(p.contains(&"meta day { \"Monday\", \"Tuesday\", \"Wednesday\", \"Thursday\", \"Friday\" } meta hour \"01:30:00\"-\"15:29:59\" return comment \"rfw: parental controls kids: allowed time (UTC+05:30)\"".to_string()), "{p:?}");
        assert!(p.contains(&"meta day { \"Saturday\", \"Sunday\" } meta hour \"03:30:00\"-\"17:59:59\" return comment \"rfw: parental controls kids: allowed time (UTC+05:30)\"".to_string()), "{p:?}");
        assert_eq!(p.last().unwrap(), "counter jump handle_reject comment \"rfw: parental controls kids: outside its allowed time\"");
        assert!(!s.contains("meta time >="), "no daylight saving time in Kolkata: no periods");
        // a window early on Monday in Kolkata is Sunday evening in UTC
        let s = gen_at("\n[[profile]]\nname = \"early\"\nmacs = [\"02:00:00:00:00:30\"]\n[[profile.allow]]\ndays = [\"mon\"]\nfrom = \"03:00\"\nto = \"05:00\"\n", NOW, kolkata());
        assert!(chain_of(&s, "profile_0").contains(&"meta day \"Sunday\" meta hour \"21:30:00\"-\"23:29:59\" return comment \"rfw: parental controls early: allowed time (UTC+05:30)\"".to_string()), "{s}");
        // a window across UTC midnight is split in two
        let s = gen_at("\n[[profile]]\nname = \"x\"\nmacs = [\"02:00:00:00:00:31\"]\n[[profile.allow]]\ndays = [\"mon\"]\nfrom = \"04:00\"\nto = \"07:00\"\n", NOW, kolkata());
        let p = chain_of(&s, "profile_0");
        assert!(p.iter().any(|l| l.starts_with("meta day \"Sunday\" meta hour \"22:30:00\"-\"23:59:59\" return")), "{p:?}");
        assert!(p.iter().any(|l| l.starts_with("meta day \"Monday\" meta hour \"00:00:00\"-\"01:29:59\" return")), "{p:?}");
        // a whole day needs no hour range
        let s = gen_at("\n[[profile]]\nname = \"w\"\nmacs = [\"02:00:00:00:00:32\"]\n[[profile.allow]]\ndays = [\"sat\"]\nfrom = \"00:00\"\nto = \"24:00\"\n", NOW, Tz::utc());
        assert!(chain_of(&s, "profile_0").contains(&"meta day \"Saturday\" return comment \"rfw: parental controls w: allowed time (UTC+00:00)\"".to_string()), "{s}");
    }

    #[test]
    fn daylight_saving_periods_for_berlin() {
        // 2027-03-01 12:00 UTC: CET now, CEST from 2027-03-28 01:00 UTC, CET again from 2027-10-31 01:00 UTC
        let now = 1_803_902_400;
        let s = gen_at("\n[[profile]]\nname = \"k\"\nmacs = [\"02:00:00:00:00:40\"]\n[[profile.allow]]\ndays = [\"weekdays\"]\nfrom = \"07:00\"\nto = \"21:00\"\n", now, berlin());
        let p = chain_of(&s, "profile_0");
        assert_eq!(p[0], "meta time < \"2027-03-28 01:00:00\" meta day { \"Monday\", \"Tuesday\", \"Wednesday\", \"Thursday\", \"Friday\" } meta hour \"06:00:00\"-\"19:59:59\" return comment \"rfw: parental controls k: allowed time (UTC+01:00)\"");
        assert_eq!(p[1], "meta time >= \"2027-03-28 01:00:00\" meta time < \"2027-10-31 01:00:00\" meta day { \"Monday\", \"Tuesday\", \"Wednesday\", \"Thursday\", \"Friday\" } meta hour \"05:00:00\"-\"18:59:59\" return comment \"rfw: parental controls k: allowed time (UTC+02:00)\"");
        assert!(p[2].starts_with("meta time >= \"2027-10-31 01:00:00\" meta time < \"2028-03-26 01:00:00\" meta day"), "{p:?}");
        assert!(p[3].starts_with("meta time >= \"2028-03-26 01:00:00\" meta day") && p[3].ends_with("(UTC+02:00)\""), "the last period has no end: {p:?}");
        assert_eq!(p.len(), 5);
    }

    #[test]
    fn pauses() {
        let base = "\n[[profile]]\nname = \"p\"\nmacs = [\"02:00:00:00:00:41\"]\n";
        // paused now: everything rejected first
        let s = gen_at(&format!("{base}paused = true\n"), NOW, kolkata());
        assert_eq!(chain_of(&s, "profile_0"), ["counter jump handle_reject comment \"rfw: parental controls p: paused\""]);
        // a pause that is over leaves no rule (and no limit: no chain at all)
        let s = gen_at(&format!("{base}paused_until = {}\n", NOW - 60), NOW, kolkata());
        assert_eq!(chain_of(&s, "profile_0"), Vec::<String>::new());
        assert!(s.contains("jump profile_0"), "the profile still restricts while the config says so");
        // no device: nothing at all
        let s = gen_at("\n[[profile]]\nname = \"empty\"\npaused = true\n", NOW, kolkata());
        assert!(!s.contains("profile_") && !s.contains("devices_fwd"));
    }

    #[test]
    fn dmz_after_port_forwards_and_upnp_keeps_the_routers_services() {
        let s = gen_at("\n[dmz]\nenabled = true\nhost = \"10.42.0.60\"\n", NOW, kolkata());
        let d = chain_of(&s, "dstnat_dmz");
        assert_eq!(d[0], "type nat hook prerouting priority dstnat + 20; policy accept;");
        assert_eq!(&d[1..], ["iifname \"usb0\" meta pkttype host jump dmz_wan comment \"rfw: DMZ\"", "iifname \"enx*\" meta pkttype host jump dmz_wan comment \"rfw: DMZ\""]);
        assert_eq!(
            chain_of(&s, "dmz_wan"),
            [
                "ip daddr { 10.42.0.0/24, 10.43.0.0/24 } return comment \"rfw: DMZ: traffic routed to the inside is not for the DMZ\"",
                "tcp dport 22 return comment \"rfw: DMZ: the router's own services stay\"",
                "udp dport 68 return comment \"rfw: DMZ: the router's own services stay\"",
                "meta nfproto ipv4 meta l4proto { tcp, udp } counter dnat ip to 10.42.0.60 comment \"rfw: DMZ\""
            ]
        );
        assert!(chain_of(&s, "forward_wan").contains(&"ct status dnat jump accept_to_lan comment \"rfw: the DMZ from wan to lan\"".to_string()));
        // with port forwards, upnpd and WireGuard: one forward line, WireGuard's port stays
        let wg = "\n[[rule]]\nname = \"Allow-WireGuard\"\nsrc = \"wan\"\nproto = \"udp\"\ndest_port = 51820\n[upnp]\nenabled = true\n[[redirect]]\nname = \"web\"\nsrc_dport = 8080\ndest_ip = \"10.42.0.50\"\ndest_port = 80\n[dmz]\nenabled = true\nhost = \"10.42.0.60\"\n";
        let s = gen_at(wg, NOW, kolkata());
        assert!(chain_of(&s, "dmz_wan").contains(&"udp dport { 51820, 68 } return comment \"rfw: DMZ: the router's own services stay\"".to_string()) || chain_of(&s, "dmz_wan").contains(&"udp dport { 68, 51820 } return comment \"rfw: DMZ: the router's own services stay\"".to_string()), "{s}");
        let dn: Vec<String> = chain_of(&s, "forward_wan").into_iter().filter(|l| l.starts_with("ct status dnat")).collect();
        assert_eq!(dn, ["ct status dnat jump accept_to_lan comment \"rfw: port forwards and upnpd mappings and the DMZ from wan to lan\""]);
        // a remembered but disabled DMZ host changes nothing
        assert_eq!(gen_at("\n[dmz]\nenabled = false\nhost = \"10.42.0.60\"\n", NOW, kolkata()), gen_at("", NOW, kolkata()));
        // without SSH from the WAN, nothing TCP is kept back
        let no_ssh = EXAMPLE.replace("[[rule]]\nname = \"Allow-SSH-WAN\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = 22\n", "");
        let s = generate_at(&Config::parse(&format!("{no_ssh}\n[dmz]\nenabled = true\nhost = \"10.42.0.60\"\n")).unwrap(), &Clock { now: NOW, tz: kolkata() });
        assert!(!chain_of(&s, "dmz_wan").iter().any(|l| l.starts_with("tcp dport")), "{s}");
    }

    #[test]
    fn device_tables_absent_change_nothing() {
        let plain = generate(&Config::parse(EXAMPLE).unwrap());
        assert_eq!(gen_at("", NOW, kolkata()), plain);
        assert_eq!(gen_at("\n[[profile]]\nname = \"dns\"\nmacs = [\"02:00:00:00:00:01\"]\n", NOW, kolkata()), plain, "a profile without limits is for DNS only");
        assert!(!plain.contains("devices_") && !plain.contains("\tset "));
    }

    #[test]
    fn flow_offloading_and_policies() {
        let text = EXAMPLE
            .replace("flow_offloading = false", "flow_offloading = true")
            .replace("interfaces = [\"usb0\", \"enx*\"]", "interfaces = [\"usb0\"]")
            .replacen("input = \"reject\"", "input = \"drop\"", 1);
        let s = generate(&Config::parse(&text).unwrap());
        assert!(s.contains("devices = { \"wlan0\", \"wlan0g\", \"usb0\" };"));
        assert!(s.contains("flow offload @ft"));
        assert!(s.contains("counter drop comment \"rfw: default input drop\""));
    }

    #[test]
    fn berserk_ends_by_itself() {
        let plain = gen_at("", NOW, kolkata());
        assert!(!plain.contains("berserk") && !plain.contains("doh4"), "{plain}");
        let on = gen_at(&format!("\n[berserk]\nuntil = {}\n", NOW + 3600), NOW, kolkata());
        let end = time_lit(NOW + 3600);
        let f = chain_of(&on, "forward");
        let jumps: Vec<&String> = f.iter().filter(|l| l.contains("jump berserk")).collect();
        assert!(jumps.len() >= 2 && jumps.iter().all(|l| l.contains(&format!("meta time < {end}"))), "every rule carries the end: {f:?}");
        assert!(jumps.iter().any(|l| l.contains("\"wlan0\"")) && jumps.iter().any(|l| l.contains("\"wlan0g\"")), "main and guest: {jumps:?}");
        assert!(!jumps.iter().any(|l| l.contains("usb0")), "never what comes from outside: {jumps:?}");
        let ct = f.iter().position(|l| l.starts_with("ct state")).unwrap();
        assert!(f.iter().position(|l| l.contains("jump berserk")).unwrap() < ct, "open connections end too: {f:?}");
        assert_eq!(chain_of(&on, "berserk").len(), 3);
        assert!(!chain_of(&on, "output").iter().any(|l| l.contains("berserk")), "the router's own upstream DNS keeps working");
        // over: byte-identical to never having been on; the clock behind (boot without RTC): still in
        assert_eq!(gen_at(&format!("\n[berserk]\nuntil = {NOW}\n"), NOW, kolkata()), plain);
        assert!(gen_at(&format!("\n[berserk]\nuntil = {NOW}\n"), NOW - 9000, kolkata()).contains("jump berserk"));
        for a in DOH4.iter().chain(DOH6) {
            let c = Cidr::parse(a).unwrap_or_else(|e| panic!("{a}: {e}"));
            assert_eq!(c.is_v4(), DOH4.contains(a), "{a}");
        }
    }

    #[test]
    fn server_access_only_for_the_allowed_lan_devices() {
        // absent: the ruleset has none of it (the deployed rulesets stay byte-identical)
        let plain = gen_at("", NOW, kolkata());
        assert!(!plain.contains("server_"), "{plain}");
        let s = gen_at("\n[server]\nhosts = [\"10.55.0.0/24\", \"172.16.0.0/12\", \"128.0.88.26\"]\nallow = [\"02:00:00:00:00:a1\"]\n", NOW, kolkata());
        assert!(s.contains("\tset server_hosts {\n\t\ttype ipv4_addr\n\t\tflags interval\n\t\telements = { 10.55.0.0/24, 172.16.0.0/12, 128.0.88.26 }\n\t}"), "{s}");
        assert!(s.contains("\tset server_macs {\n\t\ttype ether_addr\n\t\telements = { 02:00:00:00:00:a1 }\n\t}"), "{s}");
        assert_eq!(
            chain_of(&s, "server_access"),
            ["iifname \"wlan0\" ether saddr @server_macs return comment \"rfw: server access: an allowed device\"", "counter jump handle_reject comment \"rfw: server access: only the allowed devices reach the server\""]
        );
        // in the forward base chain before conntrack, so removing a device also cuts what it has open
        let f = chain_of(&s, "forward");
        let at = f.iter().position(|l| l == "ip daddr @server_hosts ct direction original jump server_access comment \"rfw: server access\"").expect("jump");
        let ct = f.iter().position(|l| l.starts_with("ct state")).expect("ct");
        assert!(at < ct, "{f:?}");
        // an empty allow list: nobody, the set has no elements; off: nothing at all
        let none = gen_at("\n[server]\nhosts = [\"10.55.0.0/24\"]\n", NOW, kolkata());
        assert!(none.contains("\tset server_macs {\n\t\ttype ether_addr\n\t}"), "{none}");
        let off = gen_at("\n[server]\nenabled = false\nhosts = [\"10.55.0.0/24\"]\nallow = [\"02:00:00:00:00:a1\"]\n", NOW, kolkata());
        assert_eq!(off, plain);
    }
}
