//! Names routerd answers itself, never forwarding them upstream:
//! - `<router_name>.<domain>` and `<dhcp-hostname>.<domain>` (A), and their reverse (PTR) in the LAN;
//! - `[[dns.host]]` names (`server.<domain>`: A, and PTR for their addresses);
//! - single-label A/AAAA/ANY queries (resolved like `<label>.<domain>`, else NXDOMAIN);
//! - reverse lookups of other private ranges (NXDOMAIN: they must not leak upstream);
//! - with IPv6: AAAA for the router (its addresses on that LAN), PTR for them, and NXDOMAIN for
//!   other ULA and link-local reverse names (fc00::/7, fe80::/10: RFC 6303 local zones);
//! - `localhost` (RFC 6761).

use super::wire::{LocalRr, Question, Soa, encode_name, labels, rtype};
use crate::config::{LocalHost, Net};
use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Debug, PartialEq)]
pub enum Local {
    /// not a local name: forward it
    Forward,
    Answer(Vec<LocalRr>),
    /// the name exists, but not with this type
    NoData,
    NxDomain,
}

pub struct Zone<'a> {
    pub domain: &'a str,
    pub router_name: &'a str,
    pub lan_ip: Ipv4Addr,
    /// The router's current IPv6 addresses on this LAN (empty without IPv6).
    pub lan_ip6: &'a [Ipv6Addr],
    pub net: Net,
    pub ttl: u32,
    /// `[[dns.host]]`: fixed names outside the LANs.
    pub hosts: &'a [LocalHost],
}

impl Zone<'_> {
    pub fn soa(&self) -> Soa {
        Soa {
            zone: encode_name(self.domain),
            mname: encode_name(&format!("{}.{}", self.router_name, self.domain)),
            rname: encode_name(&format!("hostmaster.{}", self.domain)),
            minimum: self.ttl,
        }
    }
}

fn is_private(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_loopback() || ip.is_link_local()
}

fn a_answer(q: &Question, ip: Ipv4Addr, ttl: u32) -> Local {
    match q.qtype {
        rtype::A | rtype::ANY => Local::Answer(vec![LocalRr { rtype: rtype::A, ttl, rdata: ip.octets().to_vec() }]),
        _ => Local::NoData,
    }
}

/// The router itself: A from IPv4, AAAA from its IPv6 addresses on the LAN.
fn router_answer(q: &Question, zone: &Zone) -> Local {
    let a = || LocalRr { rtype: rtype::A, ttl: zone.ttl, rdata: zone.lan_ip.octets().to_vec() };
    let aaaa = || zone.lan_ip6.iter().map(|ip| LocalRr { rtype: rtype::AAAA, ttl: zone.ttl, rdata: ip.octets().to_vec() });
    match q.qtype {
        rtype::A => Local::Answer(vec![a()]),
        rtype::AAAA if !zone.lan_ip6.is_empty() => Local::Answer(aaaa().collect()),
        rtype::ANY => Local::Answer(std::iter::once(a()).chain(aaaa()).collect()),
        _ => Local::NoData,
    }
}

/// x.x...x.ip6.arpa (32 nibbles) to the address it names.
fn ip6_arpa(ls: &[String]) -> Option<Ipv6Addr> {
    if ls.len() != 34 {
        return None;
    }
    let mut v: u128 = 0;
    for l in ls[..32].iter().rev() {
        let n = u8::from_str_radix(l, 16).ok().filter(|_| l.len() == 1)?;
        v = (v << 4) | u128::from(n);
    }
    Some(Ipv6Addr::from(v))
}

/// `name_ip` resolves a host label (lease or static name), `ip_name` the reverse.
pub fn resolve(
    zone: &Zone,
    q: &Question,
    name_ip: impl Fn(&str) -> Option<Ipv4Addr>,
    ip_name: impl Fn(Ipv4Addr) -> Option<String>,
) -> Local {
    let ls: Vec<String> = labels(&q.name).iter().map(|l| String::from_utf8_lossy(l).into_owned()).collect();
    if ls.is_empty() {
        return Local::Forward; // the root
    }
    let host_lookup = |host: &str| -> Option<Ipv4Addr> {
        if host == zone.router_name {
            return Some(zone.lan_ip);
        }
        zone.hosts.iter().find(|h| h.name == host).map(|h| h.ip).or_else(|| name_ip(host))
    };
    let host_answer = |host: &str| -> Local {
        if host == zone.router_name {
            return router_answer(q, zone);
        }
        match host_lookup(host) {
            Some(ip) => a_answer(q, ip, zone.ttl),
            None => Local::NxDomain,
        }
    };

    if ls.last().map(String::as_str) == Some("localhost") {
        return match q.qtype {
            rtype::A | rtype::ANY => a_answer(q, Ipv4Addr::LOCALHOST, zone.ttl),
            rtype::AAAA => Local::Answer(vec![LocalRr {
                rtype: rtype::AAAA,
                ttl: zone.ttl,
                rdata: std::net::Ipv6Addr::LOCALHOST.octets().to_vec(),
            }]),
            _ => Local::NoData,
        };
    }

    // reverse lookups: d.c.b.a.in-addr.arpa
    if ls.len() >= 2 && ls[ls.len() - 2] == "in-addr" && ls[ls.len() - 1] == "arpa" {
        if ls.len() != 6 {
            return Local::Forward;
        }
        let mut o = [0u8; 4];
        for (i, l) in ls[..4].iter().enumerate() {
            match l.parse::<u8>() {
                Ok(v) if !(l.len() > 1 && l.starts_with('0')) => o[3 - i] = v,
                _ => return Local::Forward,
            }
        }
        let ip = Ipv4Addr::from(o);
        if let Some(h) = zone.hosts.iter().find(|h| h.ip == ip) {
            return match q.qtype {
                rtype::PTR | rtype::ANY => Local::Answer(vec![LocalRr { rtype: rtype::PTR, ttl: zone.ttl, rdata: encode_name(&format!("{}.{}", h.name, zone.domain)) }]),
                _ => Local::NoData,
            };
        }
        if zone.net.contains(ip) {
            let name = if ip == zone.lan_ip { Some(zone.router_name.to_string()) } else { ip_name(ip) };
            return match name {
                Some(n) if matches!(q.qtype, rtype::PTR | rtype::ANY) => Local::Answer(vec![LocalRr {
                    rtype: rtype::PTR,
                    ttl: zone.ttl,
                    rdata: encode_name(&format!("{n}.{}", zone.domain)),
                }]),
                Some(_) => Local::NoData,
                None => Local::NxDomain,
            };
        }
        return if is_private(ip) { Local::NxDomain } else { Local::Forward };
    }

    // reverse lookups: 32 nibbles.ip6.arpa
    if ls.len() >= 2 && ls[ls.len() - 2] == "ip6" && ls[ls.len() - 1] == "arpa" {
        let ptr = |n: &str| match q.qtype {
            rtype::PTR | rtype::ANY => Local::Answer(vec![LocalRr { rtype: rtype::PTR, ttl: zone.ttl, rdata: encode_name(&format!("{n}.{}", zone.domain)) }]),
            _ => Local::NoData,
        };
        if let Some(ip) = ip6_arpa(&ls) {
            if zone.lan_ip6.contains(&ip) {
                return ptr(zone.router_name);
            }
        }
        // fc00::/7 (c.f / d.f) and fe80::/10 (8-b.e.f): never asked upstream
        let tail: Vec<&str> = ls.iter().rev().skip(2).take(3).map(String::as_str).collect();
        let local = matches!(tail.as_slice(), ["f", "c" | "d", ..] | ["f", "e", "8" | "9" | "a" | "b"]);
        return if local && !zone.lan_ip6.is_empty() { Local::NxDomain } else { Local::Forward };
    }

    let dom: Vec<&str> = zone.domain.split('.').collect();
    if ls.len() >= dom.len() && ls[ls.len() - dom.len()..].iter().map(String::as_str).eq(dom.iter().copied()) {
        let rel = &ls[..ls.len() - dom.len()];
        return match rel {
            [] => Local::NoData, // the zone apex
            [host] => host_answer(host),
            _ => Local::NxDomain,
        };
    }

    // single-label names ("router", "nas"): never sent upstream
    if ls.len() == 1 && matches!(q.qtype, rtype::A | rtype::AAAA | rtype::ANY) {
        return host_answer(&ls[0]);
    }
    Local::Forward
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::wire::CLASS_IN;

    fn zone() -> Zone<'static> {
        Zone {
            domain: "lan",
            router_name: "router",
            lan_ip: Ipv4Addr::new(10, 42, 0, 1),
            lan_ip6: &[],
            net: Net::new(Ipv4Addr::new(10, 42, 0, 1), 24),
            ttl: 60,
            hosts: &[],
        }
    }

    fn q(name: &str, qtype: u16) -> Question {
        Question { name: encode_name(name), qtype, qclass: CLASS_IN, end: 0 }
    }

    fn run(name: &str, qtype: u16) -> Local {
        resolve(
            &zone(),
            &q(name, qtype),
            |h| (h == "phone").then(|| Ipv4Addr::new(10, 42, 0, 100)),
            |ip| (ip == Ipv4Addr::new(10, 42, 0, 100)).then(|| "phone".to_string()),
        )
    }

    fn a(ip: [u8; 4]) -> Local {
        Local::Answer(vec![LocalRr { rtype: rtype::A, ttl: 60, rdata: ip.to_vec() }])
    }

    #[test]
    fn fixed_hosts_outside_the_lan() {
        let hosts = [LocalHost { name: "server".into(), ip: Ipv4Addr::new(10, 55, 0, 1) }];
        let z = Zone { hosts: &hosts, ..zone() };
        let go = |name: &str, t: u16| resolve(&z, &q(name, t), |_| None, |_| None);
        assert_eq!(go("server.lan", rtype::A), a([10, 55, 0, 1]));
        assert_eq!(go("SERVER.lan", rtype::A), a([10, 55, 0, 1]));
        assert_eq!(go("server", rtype::A), a([10, 55, 0, 1]));
        assert_eq!(go("server.lan", rtype::AAAA), Local::NoData);
        assert_eq!(
            go("1.0.55.10.in-addr.arpa", rtype::PTR),
            Local::Answer(vec![LocalRr { rtype: rtype::PTR, ttl: 60, rdata: encode_name("server.lan") }])
        );
        assert_eq!(go("2.0.55.10.in-addr.arpa", rtype::PTR), Local::NxDomain, "other private addresses stay local");
        assert_eq!(run("server.lan", rtype::A), Local::NxDomain, "no hosts: as before");
    }

    #[test]
    fn forward_names() {
        assert_eq!(run("router.lan", rtype::A), a([10, 42, 0, 1]));
        assert_eq!(run("PHONE.lan", rtype::A), a([10, 42, 0, 100]));
        assert_eq!(run("phone.lan", rtype::AAAA), Local::NoData);
        assert_eq!(run("tv.lan", rtype::A), Local::NxDomain);
        assert_eq!(run("a.b.lan", rtype::A), Local::NxDomain);
        assert_eq!(run("lan", rtype::SOA), Local::NoData);
        assert_eq!(run("router", rtype::A), a([10, 42, 0, 1]));
        assert_eq!(run("printer", rtype::A), Local::NxDomain, "single label is not forwarded");
        assert_eq!(run("com", 2 /* NS */), Local::Forward, "TLD infrastructure queries are forwarded");
        assert_eq!(run("example.com", rtype::A), Local::Forward);
        assert_eq!(run("", 2 /* NS */), Local::Forward);
        assert_eq!(run("localhost", rtype::A), a([127, 0, 0, 1]));
        assert!(matches!(run("x.localhost", rtype::AAAA), Local::Answer(_)));
    }

    #[test]
    fn reverse_names() {
        let ptr = |n: &str| Local::Answer(vec![LocalRr { rtype: rtype::PTR, ttl: 60, rdata: encode_name(n) }]);
        assert_eq!(run("1.0.42.10.in-addr.arpa", rtype::PTR), ptr("router.lan"));
        assert_eq!(run("100.0.42.10.in-addr.arpa", rtype::PTR), ptr("phone.lan"));
        assert_eq!(run("101.0.42.10.in-addr.arpa", rtype::PTR), Local::NxDomain);
        assert_eq!(run("100.0.42.10.in-addr.arpa", rtype::A), Local::NoData);
        assert_eq!(run("5.1.168.192.in-addr.arpa", rtype::PTR), Local::NxDomain, "private range kept local");
        assert_eq!(run("8.8.8.8.in-addr.arpa", rtype::PTR), Local::Forward);
        assert_eq!(run("0.42.10.in-addr.arpa", rtype::PTR), Local::Forward);
        assert_eq!(run("01.0.42.10.in-addr.arpa", rtype::PTR), Local::Forward, "leading zeros are not an address");
    }

    const V6: [Ipv6Addr; 2] = [Ipv6Addr::new(0xfd12, 0x3456, 0x789a, 0, 0, 0, 0, 1), Ipv6Addr::new(0x2001, 0xdb8, 0, 0x10, 0, 0, 0, 1)];

    fn run6(name: &str, qtype: u16) -> Local {
        let z = Zone { lan_ip6: &V6, ..zone() };
        resolve(&z, &q(name, qtype), |_| None, |_| None)
    }

    fn arpa(ip: Ipv6Addr) -> String {
        let hex = format!("{:032x}", u128::from(ip));
        let mut v: Vec<String> = hex.chars().rev().map(|c| c.to_string()).collect();
        v.push("ip6.arpa".into());
        v.join(".")
    }

    #[test]
    fn router_aaaa_and_ipv6_reverse() {
        let aaaa = |ip: Ipv6Addr| LocalRr { rtype: rtype::AAAA, ttl: 60, rdata: ip.octets().to_vec() };
        assert_eq!(run6("router.lan", rtype::AAAA), Local::Answer(vec![aaaa(V6[0]), aaaa(V6[1])]));
        assert_eq!(run6("router", rtype::AAAA), Local::Answer(vec![aaaa(V6[0]), aaaa(V6[1])]), "single label too");
        assert_eq!(run6("router.lan", rtype::A), a([10, 42, 0, 1]));
        match run6("router.lan", rtype::ANY) {
            Local::Answer(rrs) => assert_eq!(rrs.len(), 3),
            other => panic!("{other:?}"),
        }
        assert_eq!(run("router.lan", rtype::AAAA), Local::NoData, "no IPv6: no AAAA");
        let ptr = Local::Answer(vec![LocalRr { rtype: rtype::PTR, ttl: 60, rdata: encode_name("router.lan") }]);
        assert_eq!(run6(&arpa(V6[0]), rtype::PTR), ptr);
        assert_eq!(run6(&arpa(V6[1]), rtype::PTR), ptr, "the delegated address too");
        assert_eq!(run6(&arpa("fd12:3456:789a::99".parse().unwrap()), rtype::PTR), Local::NxDomain, "other ULA: local");
        assert_eq!(run6(&arpa("fe80::1".parse().unwrap()), rtype::PTR), Local::NxDomain);
        assert_eq!(run6("d.f.ip6.arpa", rtype::SOA), Local::NxDomain);
        assert_eq!(run6(&arpa("2001:db8:0:10::99".parse().unwrap()), rtype::PTR), Local::Forward, "global: the upstream's zone");
        assert_eq!(run(&arpa("fd12:3456:789a::99".parse().unwrap()), rtype::PTR), Local::Forward, "IPv6 off: unchanged");
    }
}
