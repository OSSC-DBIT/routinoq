//! The port mapping table and its rules, shared by UPnP IGD, NAT-PMP and PCP. Pure: the clock is a
//! number of seconds passed in, the firewall and the "is the router itself listening on this
//! port" check are traits, so every limit, refresh, conflict, expiry and rollback is tested.
//!
//! Secure mode, as miniupnpd's: a client maps only to itself (callers pass the request's source
//! address; the protocol code refuses anything else before it gets here), only allowed internal and
//! external port ranges, never an external port on the deny list or one the router listens on
//! (a WAN DNAT would take that service over), limits in total and per client, leases capped.

use std::collections::{BTreeMap, BTreeSet};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Proto {
    Tcp,
    Udp,
}

impl Proto {
    pub fn name(self) -> &'static str {
        match self {
            Proto::Tcp => "TCP",
            Proto::Udp => "UDP",
        }
    }
    /// UPnP's NewProtocol ("TCP"/"UDP", case-insensitive as real clients vary).
    pub fn parse(s: &str) -> Option<Proto> {
        match s.trim().to_ascii_uppercase().as_str() {
            "TCP" => Some(Proto::Tcp),
            "UDP" => Some(Proto::Udp),
            _ => None,
        }
    }
    /// From an IANA protocol number (PCP).
    pub fn from_ipproto(n: u8) -> Option<Proto> {
        match n {
            6 => Some(Proto::Tcp),
            17 => Some(Proto::Udp),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Upnp,
    NatPmp,
    Pcp,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Upnp => "upnp",
            Source::NatPmp => "natpmp",
            Source::Pcp => "pcp",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub proto: Proto,
    pub ext_port: u16,
    pub client: Ipv4Addr,
    pub int_port: u16,
    /// cleaned: control and bidi characters removed, at most 64 characters
    pub description: String,
    pub enabled: bool,
    /// engine clock, seconds
    pub expires: u64,
    pub source: Source,
    /// PCP mapping nonce (refresh and delete must present it)
    pub nonce: Option<[u8; 12]>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_mappings: usize,
    pub max_per_client: usize,
    pub min_lease: u32,
    pub max_lease: u32,
    pub ext_ports: (u16, u16),
    pub int_ports: (u16, u16),
    pub deny_ext_ports: Vec<u16>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_mappings: 64,
            max_per_client: 16,
            min_lease: 120,
            max_lease: 3600,
            ext_ports: (1024, 65535),
            int_ports: (1024, 65535),
            deny_ext_ports: DEFAULT_DENY.to_vec(),
        }
    }
}

/// External ports never mapped by default, whatever the allowed range: the router's own services
/// (SSH, DNS, DHCP, web, NTP, DHCPv6, SSDP, NAT-PMP/PCP, mDNS, WireGuard). A DNAT on the WAN
/// would take them over for WAN clients.
pub const DEFAULT_DENY: &[u16] = &[22, 53, 67, 68, 80, 123, 443, 546, 547, 1900, 5350, 5351, 5353, 51820];

/// What the router itself listens on (from /proc/self/net/{tcp,udp}); Err when that cannot be
/// read, and then nothing is mapped (fail closed).
pub trait Listening {
    fn ports(&self) -> Result<BTreeSet<(Proto, u16)>, String>;
}

/// The nftables side: called with every active (enabled) mapping whenever that set changes.
pub trait Firewall {
    fn apply(&mut self, active: &[Mapping]) -> Result<(), String>;
}

/// A mapping request, already checked for "the client is the requester and on the LAN".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Want {
    pub client: Ipv4Addr,
    pub proto: Proto,
    pub int_port: u16,
    /// requested external port; 0 = any (NAT-PMP / PCP may suggest 0)
    pub ext_port: u16,
    /// UPnP AddPortMapping: exactly `ext_port` or a refusal. NAT-PMP, PCP and AddAnyPortMapping
    /// take another free port instead.
    pub exact: bool,
    /// requested lease in seconds (0 is mapped to the maximum by the protocol code)
    pub lease: u32,
    pub description: String,
    pub enabled: bool,
    pub source: Source,
    pub nonce: Option<[u8; 12]>,
    /// PCP PREFER_FAILURE: refuse instead of choosing another external port
    pub prefer_failure: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// a rule forbids it (port range, deny list, router port)
    NotAuthorized(String),
    /// the external port is mapped to another client or internal port (and `exact`)
    Conflict,
    /// limits reached, or no free external port
    NoResources(String),
    /// PCP: the mapping exists with another nonce
    NonceMismatch,
    /// the firewall could not be updated
    Failure(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::NotAuthorized(w) => write!(f, "not allowed: {w}"),
            Refusal::Conflict => write!(f, "external port already mapped to another client"),
            Refusal::NoResources(w) => write!(f, "no resources: {w}"),
            Refusal::NonceMismatch => write!(f, "mapping owned by another PCP nonce"),
            Refusal::Failure(w) => write!(f, "firewall: {w}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Granted {
    pub ext_port: u16,
    pub lease: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DelError {
    NotFound,
    NotAuthorized,
    Failure(String),
}

/// Remove control and bidi-override characters, cap at 64 characters.
pub fn clean_description(s: &str) -> String {
    let mut out: String = s
        .chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}'))
        .take(64)
        .collect();
    out.truncate(out.trim_end().len());
    out
}

/// What `Table::add` did: the grant, the previous entry under the key (for rollback), the key.
type Added = (Granted, Option<Mapping>, (Proto, u16));

pub struct Table {
    pub limits: Limits,
    maps: BTreeMap<(Proto, u16), Mapping>,
    /// rotating start for "any free port" searches
    cursor: u32,
}

impl Table {
    pub fn new(limits: Limits) -> Table {
        Table { limits, maps: BTreeMap::new(), cursor: 0 }
    }

    pub fn len(&self) -> usize {
        self.maps.len()
    }

    /// All mappings, sorted by protocol and external port (the order of GetGenericPortMappingEntry).
    pub fn all(&self) -> impl Iterator<Item = &Mapping> {
        self.maps.values()
    }

    pub fn active(&self) -> Vec<Mapping> {
        self.maps.values().filter(|m| m.enabled).cloned().collect()
    }

    pub fn get(&self, proto: Proto, ext_port: u16) -> Option<&Mapping> {
        self.maps.get(&(proto, ext_port))
    }

    pub fn nth(&self, i: usize) -> Option<&Mapping> {
        self.maps.values().nth(i)
    }

    pub fn by_internal(&self, client: Ipv4Addr, proto: Proto, int_port: u16) -> Option<&Mapping> {
        self.maps.values().find(|m| m.client == client && m.proto == proto && m.int_port == int_port)
    }

    pub fn of_client(&self, client: Ipv4Addr) -> usize {
        self.maps.values().filter(|m| m.client == client).count()
    }

    pub fn next_expiry(&self) -> Option<u64> {
        self.maps.values().map(|m| m.expires).min()
    }

    fn ext_allowed(&self, port: u16, listening: &BTreeSet<(Proto, u16)>, proto: Proto) -> Result<(), String> {
        let (lo, hi) = self.limits.ext_ports;
        if port < lo || port > hi {
            return Err(format!("external port {port} is outside {lo}-{hi}"));
        }
        if self.limits.deny_ext_ports.contains(&port) {
            return Err(format!("external port {port} is reserved for the router"));
        }
        if listening.contains(&(proto, port)) {
            return Err(format!("the router itself listens on {}/{port}", proto.name()));
        }
        Ok(())
    }

    pub fn lease(&self, requested: u32) -> u32 {
        requested.clamp(self.limits.min_lease, self.limits.max_lease)
    }

    /// Add or refresh a mapping (the firewall is not touched; see `Service`). Returns the previous
    /// entry under the chosen key (for rollback) and what was granted.
    fn add(&mut self, now: u64, w: &Want, listening: &BTreeSet<(Proto, u16)>) -> Result<Added, Refusal> {
        let (ilo, ihi) = self.limits.int_ports;
        if w.int_port < ilo || w.int_port > ihi {
            return Err(Refusal::NotAuthorized(format!("internal port {} is outside {ilo}-{ihi}", w.int_port)));
        }
        let lease = self.lease(w.lease);
        let make = |ext_port: u16| Mapping {
            proto: w.proto,
            ext_port,
            client: w.client,
            int_port: w.int_port,
            description: clean_description(&w.description),
            enabled: w.enabled,
            expires: now + u64::from(lease),
            source: w.source,
            nonce: w.nonce,
        };
        // 1. the external port asked for exactly (UPnP AddPortMapping)
        if w.exact {
            self.ext_allowed(w.ext_port, listening, w.proto).map_err(Refusal::NotAuthorized)?;
            let key = (w.proto, w.ext_port);
            match self.maps.get(&key) {
                // the same client may update its own mapping (miniupnpd does the same)
                Some(m) if m.client == w.client => {}
                Some(_) => return Err(Refusal::Conflict),
                None => self.room_for(w.client)?,
            }
            let prev = self.maps.insert(key, make(w.ext_port));
            return Ok((Granted { ext_port: w.ext_port, lease }, prev, key));
        }
        // 2. NAT-PMP / PCP / AddAnyPortMapping: an existing mapping for this internal port is
        //    refreshed and keeps its external port
        if let Some(m) = self.by_internal(w.client, w.proto, w.int_port).cloned() {
            if w.source == Source::Pcp && m.nonce.is_some() && m.nonce != w.nonce {
                return Err(Refusal::NonceMismatch);
            }
            let key = (m.proto, m.ext_port);
            let mut new = make(m.ext_port);
            if w.description.is_empty() {
                new.description = m.description.clone();
            }
            let prev = self.maps.insert(key, new);
            return Ok((Granted { ext_port: m.ext_port, lease }, prev, key));
        }
        self.room_for(w.client)?;
        // 3. a new mapping: the suggested port, then the internal port, then any free one
        let free = |t: &Table, p: u16| p != 0 && !t.maps.contains_key(&(w.proto, p)) && t.ext_allowed(p, listening, w.proto).is_ok();
        let mut pick = None;
        if w.ext_port != 0 && free(self, w.ext_port) {
            pick = Some(w.ext_port);
        } else if w.prefer_failure && w.ext_port != 0 {
            return Err(match self.maps.contains_key(&(w.proto, w.ext_port)) {
                true => Refusal::Conflict,
                false => Refusal::NotAuthorized(self.ext_allowed(w.ext_port, listening, w.proto).err().unwrap_or_default()),
            });
        } else if free(self, w.int_port) {
            pick = Some(w.int_port);
        } else {
            let (lo, hi) = self.limits.ext_ports;
            let span = u32::from(hi - lo) + 1;
            for i in 0..span {
                let p = (u32::from(lo) + (self.cursor + i) % span) as u16;
                if free(self, p) {
                    self.cursor = (self.cursor + i + 1) % span;
                    pick = Some(p);
                    break;
                }
            }
        }
        let Some(ext) = pick else { return Err(Refusal::NoResources("no free external port".into())) };
        let key = (w.proto, ext);
        let prev = self.maps.insert(key, make(ext));
        Ok((Granted { ext_port: ext, lease }, prev, key))
    }

    fn room_for(&self, client: Ipv4Addr) -> Result<(), Refusal> {
        if self.maps.len() >= self.limits.max_mappings {
            return Err(Refusal::NoResources(format!("{} mappings in total (max_mappings)", self.maps.len())));
        }
        if self.of_client(client) >= self.limits.max_per_client {
            return Err(Refusal::NoResources(format!("{client} has {} mappings (max_per_client)", self.limits.max_per_client)));
        }
        Ok(())
    }

    fn restore(&mut self, key: (Proto, u16), prev: Option<Mapping>) {
        match prev {
            Some(p) => {
                self.maps.insert(key, p);
            }
            None => {
                self.maps.remove(&key);
            }
        }
    }
}

/// The table plus the firewall: every change that alters what nftables must do is applied there,
/// and undone in the table if nftables refuses it.
pub struct Service {
    pub table: Table,
    pub fw: Box<dyn Firewall>,
    pub listening: Box<dyn Listening>,
    /// last firewall error (for the status file); None when the last apply worked
    pub fw_error: Option<String>,
}

fn same_rules(a: &Option<Mapping>, b: &Mapping) -> bool {
    a.as_ref().is_some_and(|a| a.enabled == b.enabled && a.client == b.client && a.int_port == b.int_port)
}

impl Service {
    pub fn new(limits: Limits, fw: Box<dyn Firewall>, listening: Box<dyn Listening>) -> Service {
        Service { table: Table::new(limits), fw, listening, fw_error: None }
    }

    /// Apply the whole active set (start, WAN change, retry after a failure).
    pub fn sync(&mut self) -> Result<(), String> {
        let r = self.fw.apply(&self.table.active());
        self.fw_error = r.as_ref().err().cloned();
        r
    }

    pub fn add(&mut self, now: u64, w: &Want) -> Result<Granted, Refusal> {
        let listening = self.listening.ports().map_err(|e| Refusal::NotAuthorized(format!("cannot check the router's own ports ({e})")))?;
        let (g, prev, key) = self.table.add(now, w, &listening)?;
        let Some(new) = self.table.maps.get(&key).cloned() else { return Ok(g) };
        if same_rules(&prev, &new) {
            return Ok(g); // a lease or description refresh: nftables already has it
        }
        if let Err(e) = self.sync() {
            self.table.restore(key, prev);
            let _ = self.sync();
            return Err(Refusal::Failure(e));
        }
        Ok(g)
    }

    /// Delete by external port; `owner` must be the mapping's client unless None.
    pub fn delete(&mut self, proto: Proto, ext_port: u16, owner: Option<Ipv4Addr>) -> Result<Mapping, DelError> {
        let key = (proto, ext_port);
        let m = self.table.maps.get(&key).ok_or(DelError::NotFound)?;
        if owner.is_some_and(|o| o != m.client) {
            return Err(DelError::NotAuthorized);
        }
        let m = self.table.maps.remove(&key).ok_or(DelError::NotFound)?;
        if m.enabled {
            if let Err(e) = self.sync() {
                self.table.maps.insert(key, m);
                let _ = self.sync();
                return Err(DelError::Failure(e));
            }
        }
        Ok(m)
    }

    /// Delete every mapping of `client` for `proto` (NAT-PMP: internal port 0, lifetime 0).
    pub fn delete_all_of(&mut self, client: Ipv4Addr, proto: Proto, source: Source) -> usize {
        let before = self.table.maps.len();
        self.table.maps.retain(|_, m| !(m.client == client && m.proto == proto && m.source == source));
        let n = before - self.table.maps.len();
        if n > 0 {
            let _ = self.sync();
        }
        n
    }

    /// Remove expired mappings; returns them.
    pub fn expire(&mut self, now: u64) -> Vec<Mapping> {
        let gone: Vec<(Proto, u16)> = self.table.maps.iter().filter(|(_, m)| m.expires <= now).map(|(k, _)| *k).collect();
        let out: Vec<Mapping> = gone.iter().filter_map(|k| self.table.maps.remove(k)).collect();
        if out.iter().any(|m| m.enabled) {
            let _ = self.sync();
        }
        out
    }

    pub fn clear(&mut self) {
        self.table.maps.clear();
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    pub type Rules = Vec<(Proto, u16, Ipv4Addr, u16)>;

    /// Records every ruleset; fails while `fail` is set.
    #[derive(Clone, Default)]
    pub struct FakeFw {
        pub applied: Rc<RefCell<Vec<Rules>>>,
        pub fail: Rc<RefCell<bool>>,
    }

    impl Firewall for FakeFw {
        fn apply(&mut self, active: &[Mapping]) -> Result<(), String> {
            if *self.fail.borrow() {
                return Err("nft: Could not process rule".into());
            }
            self.applied.borrow_mut().push(active.iter().map(|m| (m.proto, m.ext_port, m.client, m.int_port)).collect());
            Ok(())
        }
    }

    pub struct FakeListen(pub Result<BTreeSet<(Proto, u16)>, String>);
    impl Listening for FakeListen {
        fn ports(&self) -> Result<BTreeSet<(Proto, u16)>, String> {
            self.0.clone()
        }
    }

    pub fn service(limits: Limits) -> (Service, FakeFw) {
        let fw = FakeFw::default();
        let listen = FakeListen(Ok([(Proto::Tcp, 8022), (Proto::Udp, 51821)].into_iter().collect()));
        (Service::new(limits, Box::new(fw.clone()), Box::new(listen)), fw)
    }

    pub const A: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 105);
    pub const B: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 106);

    pub fn want(client: Ipv4Addr, proto: Proto, int_port: u16, ext_port: u16, exact: bool) -> Want {
        Want {
            client,
            proto,
            int_port,
            ext_port,
            exact,
            lease: 3600,
            description: "test".into(),
            enabled: true,
            source: if exact { Source::Upnp } else { Source::NatPmp },
            nonce: None,
            prefer_failure: false,
        }
    }

    #[test]
    fn upnp_exact_ports_conflicts_and_updates() {
        let (mut s, fw) = service(Limits::default());
        assert_eq!(s.add(0, &want(A, Proto::Tcp, 5000, 5000, true)), Ok(Granted { ext_port: 5000, lease: 3600 }));
        assert_eq!(fw.applied.borrow().last().unwrap(), &vec![(Proto::Tcp, 5000, A, 5000)]);
        // another client wants the same external port
        assert_eq!(s.add(0, &want(B, Proto::Tcp, 5000, 5000, true)), Err(Refusal::Conflict));
        // same port, other protocol is a different mapping
        assert!(s.add(0, &want(B, Proto::Udp, 5000, 5000, true)).is_ok());
        // the owner may change its own mapping's internal port
        assert!(s.add(10, &want(A, Proto::Tcp, 6000, 5000, true)).is_ok());
        assert_eq!(s.table.get(Proto::Tcp, 5000).unwrap().int_port, 6000);
        // a pure refresh does not rewrite the firewall
        let n = fw.applied.borrow().len();
        assert!(s.add(20, &want(A, Proto::Tcp, 6000, 5000, true)).is_ok());
        assert_eq!(fw.applied.borrow().len(), n);
        assert_eq!(s.table.get(Proto::Tcp, 5000).unwrap().expires, 3620);
    }

    #[test]
    fn port_rules() {
        let (mut s, _) = service(Limits::default());
        for (int, ext, why) in [(80, 8080, "internal < 1024"), (5000, 80, "external < 1024"), (5000, 5351, "deny list"), (5000, 8022, "router listens")] {
            assert!(matches!(s.add(0, &want(A, Proto::Tcp, int, ext, true)), Err(Refusal::NotAuthorized(_))), "{why}");
        }
        // UDP 8022 is free: the router only listens on TCP 8022
        assert!(s.add(0, &want(A, Proto::Udp, 5000, 8022, true)).is_ok());
        // NAT-PMP asking for a denied port gets another one (here: the internal port)
        let g = s.add(0, &want(A, Proto::Tcp, 7000, 22, false)).unwrap();
        assert_eq!(g.ext_port, 7000);
        // ... unless PCP said PREFER_FAILURE
        let mut w = want(A, Proto::Tcp, 7001, 22, false);
        w.prefer_failure = true;
        assert!(matches!(s.add(0, &w), Err(Refusal::NotAuthorized(_))));
        // a configured deny list and range
        let (mut s, _) = service(Limits { ext_ports: (20000, 20002), deny_ext_ports: vec![20001], ..Limits::default() });
        let mut got = Vec::new();
        for i in 0..3 {
            match s.add(0, &want(A, Proto::Udp, 30000 + i, 0, false)) {
                Ok(g) => got.push(g.ext_port),
                Err(e) => got.push(if matches!(e, Refusal::NoResources(_)) { 1 } else { 0 }),
            }
        }
        assert_eq!(got, vec![20000, 20002, 1], "20001 is denied; then the range is full");
    }

    #[test]
    fn fails_closed_without_the_listening_check() {
        let mut s = Service::new(Limits::default(), Box::new(FakeFw::default()), Box::new(FakeListen(Err("/proc/self/net/tcp: denied".into()))));
        let e = s.add(0, &want(A, Proto::Tcp, 5000, 5000, true)).unwrap_err();
        assert!(matches!(e, Refusal::NotAuthorized(ref w) if w.contains("cannot check")), "{e:?}");
        assert_eq!(s.table.len(), 0);
    }

    #[test]
    fn limits() {
        let (mut s, _) = service(Limits { max_mappings: 3, max_per_client: 2, ..Limits::default() });
        assert!(s.add(0, &want(A, Proto::Tcp, 5000, 5000, true)).is_ok());
        assert!(s.add(0, &want(A, Proto::Tcp, 5001, 5001, true)).is_ok());
        assert!(matches!(s.add(0, &want(A, Proto::Tcp, 5002, 5002, true)), Err(Refusal::NoResources(ref w)) if w.contains("max_per_client")));
        // refreshing an existing one is not a new mapping
        assert!(s.add(0, &want(A, Proto::Tcp, 5001, 5001, true)).is_ok());
        assert!(s.add(0, &want(B, Proto::Tcp, 6000, 6000, true)).is_ok());
        assert!(matches!(s.add(0, &want(B, Proto::Udp, 6000, 6000, false)), Err(Refusal::NoResources(ref w)) if w.contains("max_mappings")));
    }

    #[test]
    fn leases_are_capped_and_expire() {
        let (mut s, fw) = service(Limits { min_lease: 60, max_lease: 600, ..Limits::default() });
        let mut w = want(A, Proto::Udp, 9000, 9000, false);
        w.lease = 7200;
        assert_eq!(s.add(100, &w).unwrap().lease, 600);
        w.lease = 1;
        w.int_port = 9001;
        w.ext_port = 9001;
        assert_eq!(s.add(100, &w).unwrap().lease, 60);
        assert_eq!(s.table.next_expiry(), Some(160));
        assert!(s.expire(159).is_empty());
        let gone = s.expire(160);
        assert_eq!(gone.iter().map(|m| m.ext_port).collect::<Vec<_>>(), vec![9001]);
        assert_eq!(fw.applied.borrow().last().unwrap(), &vec![(Proto::Udp, 9000, A, 9000)]);
        assert_eq!(s.expire(700).len(), 1);
        assert!(fw.applied.borrow().last().unwrap().is_empty());
        assert_eq!(s.table.next_expiry(), None);
    }

    #[test]
    fn natpmp_refresh_keeps_the_external_port() {
        let (mut s, _) = service(Limits::default());
        assert!(s.add(0, &want(B, Proto::Tcp, 8080, 8080, true)).is_ok());
        // A wants 8080 too: gets its internal port elsewhere
        let g = s.add(0, &want(A, Proto::Tcp, 8080, 8080, false)).unwrap();
        assert_ne!(g.ext_port, 8080);
        let again = s.add(50, &want(A, Proto::Tcp, 8080, 9999, false)).unwrap();
        assert_eq!(again.ext_port, g.ext_port, "refresh returns the existing mapping");
        assert_eq!(s.table.of_client(A), 1);
    }

    #[test]
    fn pcp_nonce_protects_mappings() {
        let (mut s, _) = service(Limits::default());
        let mut w = want(A, Proto::Udp, 4500, 4500, false);
        w.source = Source::Pcp;
        w.nonce = Some([1; 12]);
        assert!(s.add(0, &w).is_ok());
        let mut other = w.clone();
        other.nonce = Some([2; 12]);
        assert_eq!(s.add(1, &other), Err(Refusal::NonceMismatch));
        assert!(s.add(2, &w).is_ok());
    }

    #[test]
    fn firewall_failure_rolls_back() {
        let (mut s, fw) = service(Limits::default());
        assert!(s.add(0, &want(A, Proto::Tcp, 5000, 5000, true)).is_ok());
        *fw.fail.borrow_mut() = true;
        assert!(matches!(s.add(0, &want(A, Proto::Tcp, 5001, 5001, true)), Err(Refusal::Failure(_))));
        assert!(s.table.get(Proto::Tcp, 5001).is_none(), "not kept when nftables refused it");
        assert!(s.fw_error.is_some());
        // changing an existing one restores the old values
        assert!(matches!(s.add(0, &want(A, Proto::Tcp, 6000, 5000, true)), Err(Refusal::Failure(_))));
        assert_eq!(s.table.get(Proto::Tcp, 5000).unwrap().int_port, 5000);
        assert!(matches!(s.delete(Proto::Tcp, 5000, Some(A)), Err(DelError::Failure(_))));
        assert!(s.table.get(Proto::Tcp, 5000).is_some());
        *fw.fail.borrow_mut() = false;
        assert!(s.sync().is_ok());
        assert!(s.fw_error.is_none());
    }

    #[test]
    fn deletes() {
        let (mut s, _) = service(Limits::default());
        assert!(s.add(0, &want(A, Proto::Tcp, 5000, 5000, true)).is_ok());
        assert_eq!(s.delete(Proto::Tcp, 5000, Some(B)), Err(DelError::NotAuthorized));
        assert_eq!(s.delete(Proto::Udp, 5000, Some(A)), Err(DelError::NotFound));
        assert_eq!(s.delete(Proto::Tcp, 5000, Some(A)).unwrap().client, A);
        assert!(s.add(0, &want(A, Proto::Udp, 7000, 0, false)).is_ok());
        assert!(s.add(0, &want(A, Proto::Udp, 7001, 0, false)).is_ok());
        assert!(s.add(0, &want(B, Proto::Udp, 7002, 0, false)).is_ok());
        assert_eq!(s.delete_all_of(A, Proto::Udp, Source::NatPmp), 2);
        assert_eq!(s.table.len(), 1);
    }

    #[test]
    fn disabled_mappings_stay_out_of_nftables() {
        let (mut s, fw) = service(Limits::default());
        let mut w = want(A, Proto::Tcp, 5000, 5000, true);
        w.enabled = false;
        assert!(s.add(0, &w).is_ok());
        assert!(fw.applied.borrow().last().unwrap().is_empty());
        w.enabled = true;
        assert!(s.add(0, &w).is_ok());
        assert_eq!(fw.applied.borrow().last().unwrap().len(), 1);
    }

    #[test]
    fn descriptions_are_cleaned() {
        assert_eq!(clean_description("Skype\u{0}\n TCP\u{202E}gpj.exe"), "Skype TCPgpj.exe");
        assert_eq!(clean_description(&"x".repeat(100)).len(), 64);
        assert_eq!(clean_description("  trailing  "), "  trailing");
        assert_eq!(Proto::parse(" tcp "), Some(Proto::Tcp));
        assert_eq!(Proto::parse("SCTP"), None);
        assert_eq!(Proto::from_ipproto(17), Some(Proto::Udp));
    }
}
