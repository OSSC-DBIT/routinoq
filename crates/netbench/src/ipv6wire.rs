//! The pure half of the IPv6 test helpers (ipv6up.rs): RA building and reading, and the
//! DHCPv6 prefix-delegation server logic. std only; compiled everywhere so its tests run on any OS.

use std::collections::BTreeMap;
use std::io::Write;
use std::net::{Ipv6Addr, SocketAddrV6};

pub const ALL_NODES: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1);
pub const ALL_ROUTERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 2);
pub const ALL_DHCP: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2);

pub fn die(msg: &str) -> ! {
    eprintln!("netbench: {msg}");
    std::process::exit(2)
}

pub fn say(line: String) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{line}");
    let _ = o.flush();
}

pub fn prefix(s: &str) -> (Ipv6Addr, u8) {
    let (a, l) = s.split_once('/').unwrap_or_else(|| die(&format!("{s}: want ADDR/LEN")));
    let a: Ipv6Addr = a.parse().unwrap_or_else(|_| die(&format!("{s}: bad address")));
    let l: u8 = l.parse().ok().filter(|l| *l <= 128).unwrap_or_else(|| die(&format!("{s}: bad length")));
    let m = if l == 0 { 0 } else { u128::MAX << (128 - u32::from(l)) };
    (Ipv6Addr::from(u128::from(a) & m), l)
}

pub fn opt(v: &mut Vec<u8>, t: u8, body: &[u8]) {
    v.push(t);
    v.push(((body.len() + 2) / 8) as u8);
    v.extend_from_slice(body);
}

/// An interface of the caller's network namespace from /proc/self/net/if_inet6 (sysfs would show
/// the namespace that mounted it): its index, and its MAC when the link-local address is an
/// EUI-64 one (ff:fe in the middle, universal/local bit flipped).
pub fn if_inet6_lookup(text: &str, name: &str) -> Option<(u32, Option<[u8; 6]>)> {
    let mut found = None;
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [addr, idx, _len, _scope, _flags, ifname] = f.as_slice() else { continue };
        if *ifname != name || addr.len() != 32 {
            continue;
        }
        let idx = u32::from_str_radix(idx, 16).ok()?;
        let b: Vec<u8> = (0..16).filter_map(|i| u8::from_str_radix(&addr[2 * i..2 * i + 2], 16).ok()).collect();
        let mac = (b.len() == 16 && b[0] == 0xfe && b[1] & 0xc0 == 0x80 && b[11] == 0xff && b[12] == 0xfe)
            .then(|| [b[8] ^ 0x02, b[9], b[10], b[13], b[14], b[15]]);
        let (_, old_mac): (u32, Option<[u8; 6]>) = found.unwrap_or((idx, None));
        found = Some((idx, mac.or(old_mac)));
    }
    found
}

/// RFC 4861 4.2 router advertisement (the kernel computes the checksum). The source link-layer
/// option only when the MAC is known (a wrong one would poison the neighbour cache).
pub fn ra(router_lifetime: u16, mac: Option<[u8; 6]>, p: (Ipv6Addr, u8), dns: &[Ipv6Addr]) -> Vec<u8> {
    let mut v = vec![134, 0, 0, 0, 64, 0];
    v.extend_from_slice(&router_lifetime.to_be_bytes());
    v.extend_from_slice(&[0; 8]);
    if let Some(m) = mac {
        opt(&mut v, 1, &m);
    }
    let mut pio = vec![p.1, 0xc0];
    pio.extend_from_slice(&7200u32.to_be_bytes());
    pio.extend_from_slice(&3600u32.to_be_bytes());
    pio.extend_from_slice(&[0; 4]);
    pio.extend_from_slice(&p.0.octets());
    opt(&mut v, 3, &pio);
    if !dns.is_empty() {
        let mut r = vec![0, 0];
        r.extend_from_slice(&600u32.to_be_bytes());
        for d in dns {
            r.extend_from_slice(&d.octets());
        }
        opt(&mut v, 25, &r);
    }
    v
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Up,
    Withdraw,
    RaOnly,
}

/// DHCPv6 options of a message: (code, value) pairs; None if one overruns.
pub fn options(mut b: &[u8]) -> Option<Vec<(u16, Vec<u8>)>> {
    let mut out = Vec::new();
    while b.len() >= 4 {
        let c = u16::from_be_bytes([b[0], b[1]]);
        let l = usize::from(u16::from_be_bytes([b[2], b[3]]));
        out.push((c, b.get(4..4 + l)?.to_vec()));
        b = &b[4 + l..];
    }
    b.is_empty().then_some(out)
}

pub fn put(v: &mut Vec<u8>, c: u16, body: &[u8]) {
    v.extend_from_slice(&c.to_be_bytes());
    v.extend_from_slice(&(body.len() as u16).to_be_bytes());
    v.extend_from_slice(body);
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub struct Pd {
    pub t1: u32,
    pub t2: u32,
    pub preferred: u32,
    pub valid: u32,
}

pub struct Server {
    pub duid: Vec<u8>,
    pub pool: Option<(Ipv6Addr, u8)>,
    pub pd_len: u8,
    pub pd: Pd,
    pub dns: Vec<Ipv6Addr>,
    pub rapid_commit: bool,
    pub route: bool,
    pub iface: String,
    /// client DUID -> delegated prefix
    pub bindings: BTreeMap<Vec<u8>, Ipv6Addr>,
}

impl Server {
    fn prefix_for(&mut self, client: &[u8]) -> Option<Ipv6Addr> {
        let (pool, plen) = self.pool?;
        if let Some(p) = self.bindings.get(client) {
            return Some(*p);
        }
        if self.pd_len < plen || self.pd_len > 64 {
            return None;
        }
        let k = self.bindings.len() as u128;
        let p = Ipv6Addr::from(u128::from(pool) | (k << (128 - u32::from(self.pd_len))));
        self.bindings.insert(client.to_vec(), p);
        Some(p)
    }

    /// The reply to one client message, or None to stay silent.
    pub fn handle(&mut self, req: &[u8], mode: Mode, src: &SocketAddrV6) -> Option<Vec<u8>> {
        if req.len() < 4 || mode == Mode::RaOnly {
            return None;
        }
        let t = req[0];
        let o = options(&req[4..])?;
        let get = |c: u16| o.iter().find(|(x, _)| *x == c).map(|(_, v)| v.clone());
        let client = get(1)?;
        if let Some(s) = get(2) {
            if s != self.duid {
                return None;
            }
        }
        let ia_pd = get(25);
        let iaid = ia_pd.as_ref().filter(|v| v.len() >= 4).map(|v| v[..4].to_vec());
        let name = match t {
            1 => "Solicit",
            3 => "Request",
            5 => "Renew",
            6 => "Rebind",
            8 => "Release",
            11 => "Information-Request",
            _ => return None,
        };
        let rapid = t == 1 && self.rapid_commit && get(14).is_some();
        let reply_type = if t == 1 && !rapid { 2 } else { 7 };
        if t == 1 && mode == Mode::Withdraw {
            return None;
        }
        let mut out = vec![reply_type, req[1], req[2], req[3]];
        put(&mut out, 2, &self.duid.clone());
        put(&mut out, 1, &client);
        if rapid {
            put(&mut out, 14, &[]);
        }
        let mut granted = None;
        if t == 8 {
            if let Some(p) = self.bindings.remove(&client) {
                if self.route {
                    let _ = std::process::Command::new("ip").args(["-6", "route", "del", &format!("{p}/{}", self.pd_len)]).status();
                }
                say(format!("dhcpv6: Release from {} -> {p}/{} returned", hex(&client), self.pd_len));
            }
            put(&mut out, 13, &[0, 0]);
            return Some(out);
        }
        if let Some(iaid) = &iaid {
            let mut ia = iaid.clone();
            match self.prefix_for(&client) {
                Some(p) => {
                    let (t1, t2, pl, vl) = if mode == Mode::Withdraw { (0, 0, 0, 0) } else { (self.pd.t1, self.pd.t2, self.pd.preferred, self.pd.valid) };
                    ia.extend_from_slice(&t1.to_be_bytes());
                    ia.extend_from_slice(&t2.to_be_bytes());
                    let mut ip = Vec::new();
                    ip.extend_from_slice(&pl.to_be_bytes());
                    ip.extend_from_slice(&vl.to_be_bytes());
                    ip.push(self.pd_len);
                    ip.extend_from_slice(&p.octets());
                    put(&mut ia, 26, &ip);
                    granted = Some((p, vl));
                }
                None => {
                    ia.extend_from_slice(&[0; 8]);
                    put(&mut ia, 13, &[0, 6]); // NoPrefixAvail
                }
            }
            put(&mut out, 25, &ia);
        }
        if let Some(na) = get(3).filter(|v| v.len() >= 4) {
            let mut ia = na[..4].to_vec();
            ia.extend_from_slice(&[0; 8]);
            put(&mut ia, 13, &[0, 2]); // NoAddrsAvail: this upstream only delegates
            put(&mut out, 3, &ia);
        }
        if !self.dns.is_empty() {
            let v: Vec<u8> = self.dns.iter().flat_map(|d| d.octets()).collect();
            put(&mut out, 23, &v);
        }
        let what = match granted {
            Some((p, 0)) => format!("{p}/{} withdrawn (lifetime 0)", self.pd_len),
            Some((p, vl)) => {
                if reply_type == 7 && self.route {
                    let _ = std::process::Command::new("ip")
                        .args(["-6", "route", "replace", &format!("{p}/{}", self.pd_len), "via", &src.ip().to_string(), "dev", &self.iface])
                        .status();
                }
                format!("{p}/{} for {vl} s", self.pd_len)
            }
            None => "no prefix".into(),
        };
        say(format!("dhcpv6: {name} from {} -> {} {what}", hex(&client), if reply_type == 2 { "Advertise" } else { "Reply" }));
        Some(out)
    }
}

/// One RA as text: router lifetime, flags, MTU, prefixes, RDNSS, DNSSL.
pub fn describe_ra(b: &[u8]) -> Option<String> {
    if b.len() < 16 || b[0] != 134 {
        return None;
    }
    let mut s = format!("router_lifetime={} M={} O={}", u16::from_be_bytes([b[6], b[7]]), b[5] >> 7, (b[5] >> 6) & 1);
    let mut o = &b[16..];
    while o.len() >= 8 {
        let (t, l) = (o[0], usize::from(o[1]) * 8);
        if l == 0 || l > o.len() {
            return None;
        }
        let v = &o[..l];
        let u32_at = |i: usize| u32::from_be_bytes([v[i], v[i + 1], v[i + 2], v[i + 3]]);
        match t {
            3 if l == 32 => {
                let p = Ipv6Addr::from(<[u8; 16]>::try_from(&v[16..32]).ok()?);
                s.push_str(&format!(" prefix={p}/{},pref={},valid={}", v[2], u32_at(8), u32_at(4)));
            }
            5 if l == 8 => s.push_str(&format!(" mtu={}", u32_at(4))),
            25 if l >= 24 => {
                let a: Vec<String> = v[8..].chunks_exact(16).filter_map(|c| <[u8; 16]>::try_from(c).ok().map(|x| Ipv6Addr::from(x).to_string())).collect();
                s.push_str(&format!(" rdnss={},life={}", a.join(","), u32_at(4)));
            }
            31 if l >= 16 => {
                let mut names = Vec::new();
                let mut cur = Vec::new();
                let mut i = 8;
                while i < l {
                    let n = usize::from(v[i]);
                    i += 1;
                    if n == 0 {
                        if !cur.is_empty() {
                            names.push(cur.join("."));
                        }
                        cur.clear();
                        continue;
                    }
                    if i + n > l {
                        break;
                    }
                    cur.push(String::from_utf8_lossy(&v[i..i + n]).into_owned());
                    i += n;
                }
                s.push_str(&format!(" dnssl={}", names.join(",")));
            }
            _ => {}
        }
        o = &o[l..];
    }
    o.is_empty().then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ra_text_and_layout() {
        let p = prefix("2001:db8:ffff:1::/64");
        let b = ra(1800, Some([2, 0, 0, 0, 0, 1]), p, &["2001:db8::53".parse().unwrap()]);
        assert_eq!(b.len(), 16 + 8 + 32 + 24);
        let d = describe_ra(&b).unwrap();
        assert_eq!(d, "router_lifetime=1800 M=0 O=0 prefix=2001:db8:ffff:1::/64,pref=3600,valid=7200 rdnss=2001:db8::53,life=600");
        assert!(describe_ra(&b[..20]).is_none());
        assert_eq!(ra(0, None, p, &[]).len(), 16 + 32, "no SLLA option without a MAC");
    }

    #[test]
    fn interfaces_from_proc() {
        let t = "00000000000000000000000000000001 01 80 10 80       lo\n\
                 fe80000000000000e4e125fffe6b6fde 03 40 20 80     usb0\n\
                 fd5ca2bcfbc200000000000000000001 0a 40 00 80    wlan0\n\
                 fe800000000000002843e8fffe4204a1 0a 40 20 80    wlan0\n";
        assert_eq!(if_inet6_lookup(t, "usb0"), Some((3, Some([0xe6, 0xe1, 0x25, 0x6b, 0x6f, 0xde]))));
        assert_eq!(if_inet6_lookup(t, "wlan0"), Some((10, Some([0x2a, 0x43, 0xe8, 0x42, 0x04, 0xa1]))), "MAC from the link-local even when listed second");
        assert_eq!(if_inet6_lookup(t, "lo"), Some((1, None)));
        assert_eq!(if_inet6_lookup(t, "up1"), None);
    }

    #[test]
    fn delegates_from_the_pool_and_withdraws() {
        let mut s = Server {
            duid: vec![0, 3, 0, 1, 2, 0, 0, 0, 0, 1],
            pool: Some(prefix("2001:db8:100::/48")),
            pd_len: 60,
            pd: Pd { t1: 5, t2: 8, preferred: 30, valid: 60 },
            dns: vec![],
            rapid_commit: false,
            route: false,
            iface: "x".into(),
            bindings: BTreeMap::new(),
        };
        let mut req = vec![1, 9, 9, 9];
        put(&mut req, 1, &[0, 1, 2, 3]);
        put(&mut req, 25, &[0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0]);
        let src = SocketAddrV6::new("fe80::2".parse().unwrap(), 546, 0, 1);
        let adv = s.handle(&req, Mode::Up, &src).unwrap();
        assert_eq!(adv[0], 2);
        let o = options(&adv[4..]).unwrap();
        let ia = &o.iter().find(|(c, _)| *c == 25).unwrap().1;
        assert_eq!(&ia[..12], &[0, 0, 0, 7, 0, 0, 0, 5, 0, 0, 0, 8]);
        assert_eq!(ia[12 + 4 + 8], 60);
        assert_eq!(Ipv6Addr::from(<[u8; 16]>::try_from(&ia[25..41]).unwrap()), "2001:db8:100::".parse::<Ipv6Addr>().unwrap());
        let mut other = vec![1, 1, 1, 1];
        put(&mut other, 1, &[9, 9]);
        put(&mut other, 25, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        let o2 = options(&s.handle(&other, Mode::Up, &src).unwrap()[4..]).unwrap();
        let ia2 = &o2.iter().find(|(c, _)| *c == 25).unwrap().1;
        assert_eq!(Ipv6Addr::from(<[u8; 16]>::try_from(&ia2[25..41]).unwrap()), "2001:db8:100:10::".parse::<Ipv6Addr>().unwrap(), "next /60");
        // withdraw: Renew answered with lifetime 0; Solicit ignored; ra-only: silence
        let mut renew = vec![5, 2, 2, 2];
        put(&mut renew, 1, &[0, 1, 2, 3]);
        put(&mut renew, 2, &s.duid.clone());
        put(&mut renew, 25, &[0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0]);
        let r = s.handle(&renew, Mode::Withdraw, &src).unwrap();
        let o = options(&r[4..]).unwrap();
        let ia = &o.iter().find(|(c, _)| *c == 25).unwrap().1;
        assert_eq!(&ia[16..24], &[0; 8], "preferred and valid 0");
        assert!(s.handle(&req, Mode::Withdraw, &src).is_none());
        assert!(s.handle(&renew, Mode::RaOnly, &src).is_none());
        let mut foreign = renew.clone();
        foreign.truncate(4);
        put(&mut foreign, 1, &[0, 1, 2, 3]);
        put(&mut foreign, 2, &[0, 3, 0, 1, 9, 9, 9, 9, 9, 9]);
        assert!(s.handle(&foreign, Mode::Up, &src).is_none(), "another server's Renew");
    }
}
