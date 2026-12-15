//! The records mdnsd publishes on one interface: host address records (A/AAAA for that
//! interface's own addresses), reverse PTRs for them, and the DNS-SD records of each service
//! (RFC 6763: _services._dns-sd._udp PTR, service PTR -> instance, SRV and TXT per instance).

use crate::wire::{CLASS_IN, Name, RData, Record, rtype};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// RFC 6762 §10: records that carry or point at a host name (A, AAAA, SRV, reverse PTR): 120 s.
pub const HOST_TTL: u32 = 120;
/// Everything else (service PTRs, TXT): 75 minutes.
pub const OTHER_TTL: u32 = 4500;

/// A service instance as currently named (after any conflict renames).
#[derive(Clone, Debug, PartialEq)]
pub struct Service {
    /// instance label, e.g. "OSSC SSH"
    pub instance: String,
    /// service type, e.g. "_ssh._tcp" (two labels)
    pub stype: Name,
    pub port: u16,
    pub txt: Vec<Vec<u8>>,
}

/// Our current names: the host label (e.g. "OSSC") and the service instances.
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub host: String,
    pub services: Vec<Service>,
}

/// The addresses of one interface, with prefix lengths (for the on-link check).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IfAddrs {
    pub v4: Vec<(Ipv4Addr, u8)>,
    pub v6: Vec<(Ipv6Addr, u8)>,
}

impl IfAddrs {
    pub fn is_empty(&self) -> bool {
        self.v4.is_empty() && self.v6.is_empty()
    }

    /// RFC 6762 §11: a source is on-link if it is in one of the interface's subnets, or is a
    /// link-local address (169.254/16, fe80::/10: on-link on whatever interface it arrived on).
    pub fn on_link(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(a) => a.is_link_local() || self.v4.iter().any(|&(net, p)| same_prefix(&net.octets(), &a.octets(), p)),
            IpAddr::V6(a) => {
                if let Some(v4) = a.to_ipv4_mapped() {
                    return self.on_link(IpAddr::V4(v4));
                }
                (a.segments()[0] & 0xFFC0) == 0xFE80
                    || self.v6.iter().any(|&(net, p)| same_prefix(&net.octets(), &a.octets(), p))
            }
        }
    }

    pub fn describe(&self) -> String {
        let mut v: Vec<String> = self.v4.iter().map(|(a, _)| a.to_string()).collect();
        v.extend(self.v6.iter().map(|(a, _)| a.to_string()));
        v.join(" ")
    }
}

fn same_prefix(a: &[u8], b: &[u8], prefix: u8) -> bool {
    let bits = usize::from(prefix).min(a.len() * 8);
    let (full, rest) = (bits / 8, bits % 8);
    if a[..full] != b[..full] {
        return false;
    }
    rest == 0 || {
        let mask = 0xFFu8 << (8 - rest);
        a[full] & mask == b[full] & mask
    }
}

/// What a record is for; decides probing, announcing and conflict handling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A/AAAA of the host name: unique, probed
    Host,
    /// reverse-mapping PTR of one of our addresses: unique, announced, not probed
    Reverse,
    /// _services._dns-sd._udp and service-type PTRs: shared
    Browse,
    /// SRV/TXT of an instance: unique, probed
    Instance,
    /// NSEC of the host or an instance name: only sent in answers (negative responses)
    Negative,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rec {
    pub rr: Record,
    pub kind: Kind,
}

impl Rec {
    /// Part of the probe set (RFC 6762 §8.1): the names we claim as ours.
    pub fn probed(&self) -> bool {
        matches!(self.kind, Kind::Host | Kind::Instance)
    }
}

pub fn local() -> Name {
    Name::dotted("local").expect("constant name")
}

pub fn host_name(host: &str) -> Option<Name> {
    local().child(host.as_bytes()).ok()
}

pub fn services_name() -> Name {
    Name::dotted("_services._dns-sd._udp.local").expect("constant name")
}

/// "_ssh._tcp" -> "_ssh._tcp.local"
pub fn type_name(stype: &Name) -> Option<Name> {
    Name::new(stype.labels().iter().map(Vec::as_slice).chain(local().labels().iter().map(Vec::as_slice))).ok()
}

pub fn instance_name(s: &Service) -> Option<Name> {
    type_name(&s.stype)?.child(s.instance.as_bytes()).ok()
}

pub fn reverse_name(ip: IpAddr) -> Name {
    let labels: Vec<String> = match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            vec![o[3].to_string(), o[2].to_string(), o[1].to_string(), o[0].to_string(), "in-addr".into(), "arpa".into()]
        }
        IpAddr::V6(a) => {
            let mut v: Vec<String> = a.octets().iter().rev().flat_map(|b| [format!("{:x}", b & 0xF), format!("{:x}", b >> 4)]).collect();
            v.push("ip6".into());
            v.push("arpa".into());
            v
        }
    };
    Name::new(labels).expect("reverse names are short")
}

fn rr(name: Name, rt: u16, flush: bool, ttl: u32, rdata: RData) -> Record {
    Record { name, rtype: rt, class: CLASS_IN, flush, ttl, rdata }
}

/// Every record for one interface. Names that cannot be encoded (a label over 63 bytes, which
/// the config check prevents) are skipped rather than published wrongly.
pub fn link_records(id: &Identity, addrs: &IfAddrs) -> Vec<Rec> {
    let mut out = Vec::new();
    let Some(host) = host_name(&id.host) else { return out };
    let mut host_types = Vec::new();
    for &(a, _) in &addrs.v4 {
        out.push(Rec { rr: rr(host.clone(), rtype::A, true, HOST_TTL, RData::A(a)), kind: Kind::Host });
        host_types.push(rtype::A);
    }
    for &(a, _) in &addrs.v6 {
        out.push(Rec { rr: rr(host.clone(), rtype::AAAA, true, HOST_TTL, RData::Aaaa(a)), kind: Kind::Host });
        host_types.push(rtype::AAAA);
    }
    for ip in addrs.v4.iter().map(|(a, _)| IpAddr::V4(*a)).chain(addrs.v6.iter().map(|(a, _)| IpAddr::V6(*a))) {
        out.push(Rec { rr: rr(reverse_name(ip), rtype::PTR, true, HOST_TTL, RData::Ptr(host.clone())), kind: Kind::Reverse });
    }
    host_types.dedup();
    out.push(Rec {
        rr: rr(host.clone(), rtype::NSEC, true, HOST_TTL, RData::Nsec { next: host.clone(), types: host_types }),
        kind: Kind::Negative,
    });
    let mut types_seen: Vec<Name> = Vec::new();
    for s in &id.services {
        let (Some(tname), Some(iname)) = (type_name(&s.stype), instance_name(s)) else { continue };
        if !types_seen.contains(&tname) {
            types_seen.push(tname.clone());
            out.push(Rec { rr: rr(services_name(), rtype::PTR, false, OTHER_TTL, RData::Ptr(tname.clone())), kind: Kind::Browse });
        }
        out.push(Rec { rr: rr(tname, rtype::PTR, false, OTHER_TTL, RData::Ptr(iname.clone())), kind: Kind::Browse });
        let srv = RData::Srv { priority: 0, weight: 0, port: s.port, target: host.clone() };
        out.push(Rec { rr: rr(iname.clone(), rtype::SRV, true, HOST_TTL, srv), kind: Kind::Instance });
        out.push(Rec { rr: rr(iname.clone(), rtype::TXT, true, OTHER_TTL, RData::Txt(s.txt.clone())), kind: Kind::Instance });
        out.push(Rec {
            rr: rr(iname.clone(), rtype::NSEC, true, HOST_TTL, RData::Nsec { next: iname, types: vec![rtype::TXT, rtype::SRV] }),
            kind: Kind::Negative,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn identity() -> Identity {
        Identity {
            host: "OSSC".into(),
            services: vec![
                Service { instance: "OSSC SSH".into(), stype: Name::dotted("_ssh._tcp").unwrap(), port: 22, txt: vec![] },
                Service { instance: "OSSC Web".into(), stype: Name::dotted("_http._tcp").unwrap(), port: 80, txt: vec![b"path=/".to_vec()] },
            ],
        }
    }

    #[test]
    fn reverse_names() {
        assert_eq!(reverse_name("10.42.0.1".parse().unwrap()).to_string(), "1.0.42.10.in-addr.arpa");
        let v6 = reverse_name("fe80::1".parse().unwrap()).to_string();
        assert!(v6.starts_with("1.0.0.0.0.0.0.0."), "{v6}");
        assert!(v6.ends_with(".0.8.e.f.ip6.arpa"), "{v6}");
        assert_eq!(v6.split('.').count(), 34);
    }

    #[test]
    fn on_link() {
        let a = IfAddrs { v4: vec![("10.42.0.1".parse().unwrap(), 24)], v6: vec![("fd00:1::1".parse().unwrap(), 64)] };
        for ok in ["10.42.0.105", "10.42.0.1", "169.254.7.9", "fe80::abcd", "fd00:1::99", "::ffff:10.42.0.7"] {
            assert!(a.on_link(ok.parse().unwrap()), "{ok}");
        }
        for no in ["10.43.0.5", "192.0.2.7", "fd00:2::1", "2001:db8::1"] {
            assert!(!a.on_link(no.parse().unwrap()), "{no}");
        }
        let odd = IfAddrs { v4: vec![("10.42.0.1".parse().unwrap(), 23)], v6: vec![] };
        assert!(odd.on_link("10.42.1.9".parse().unwrap()));
        assert!(!odd.on_link("10.42.2.9".parse().unwrap()));
    }

    #[test]
    fn records_for_a_link() {
        let addrs = IfAddrs { v4: vec![("10.42.0.1".parse().unwrap(), 24)], v6: vec![] };
        let recs = link_records(&identity(), &addrs);
        let show: Vec<String> = recs.iter().map(|r| format!("{} {} {}", r.rr.name, crate::wire::type_name(r.rr.rtype), r.rr.rdata)).collect();
        assert_eq!(
            show,
            vec![
                "OSSC.local A 10.42.0.1",
                "1.0.42.10.in-addr.arpa PTR OSSC.local",
                "OSSC.local NSEC OSSC.local A",
                "_services._dns-sd._udp.local PTR _ssh._tcp.local",
                "_ssh._tcp.local PTR OSSC SSH._ssh._tcp.local",
                "OSSC SSH._ssh._tcp.local SRV 0 0 22 OSSC.local",
                "OSSC SSH._ssh._tcp.local TXT \"\"",
                "OSSC SSH._ssh._tcp.local NSEC OSSC SSH._ssh._tcp.local TXT SRV",
                "_services._dns-sd._udp.local PTR _http._tcp.local",
                "_http._tcp.local PTR OSSC Web._http._tcp.local",
                "OSSC Web._http._tcp.local SRV 0 0 80 OSSC.local",
                "OSSC Web._http._tcp.local TXT \"path=/\"",
                "OSSC Web._http._tcp.local NSEC OSSC Web._http._tcp.local TXT SRV",
            ]
        );
        // cache-flush only on unique records, never on the shared browse PTRs
        for r in &recs {
            assert_eq!(r.rr.flush, r.kind != Kind::Browse, "{:?}", r.rr);
        }
        assert_eq!(recs.iter().find(|r| r.rr.rtype == rtype::SRV).unwrap().rr.ttl, HOST_TTL);
        assert_eq!(recs.iter().find(|r| r.rr.rtype == rtype::TXT).unwrap().rr.ttl, OTHER_TTL);
    }
}
