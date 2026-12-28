//! Bounded LRU cache of upstream responses, keyed by question and the DO/CD bits.

use super::wire::{Scan, rcode};
use crate::config::DnsConfig;
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub name: Box<[u8]>,
    pub qtype: u16,
    pub qclass: u16,
    /// bit 0: DO, bit 1: CD
    pub bits: u8,
}

impl Key {
    pub fn new(name: &[u8], qtype: u16, qclass: u16, do_bit: bool, cd: bool) -> Key {
        Key { name: name.into(), qtype, qclass, bits: u8::from(do_bit) | (u8::from(cd) << 1) }
    }
}

struct Slot {
    key: Key,
    msg: Box<[u8]>,
    scan: Scan,
    expires: Instant,
    /// CLOCK "second chance" bit, set on every hit.
    referenced: bool,
}

/// Bounded cache with CLOCK (second-chance) eviction: a hit only sets a bit, so the hot path
/// does no reordering, no key copies and no allocation; eviction sweeps a hand over the slots.
pub struct Cache {
    map: HashMap<Key, usize>,
    slots: Vec<Option<Slot>>,
    free: Vec<usize>,
    hand: usize,
    cap: usize,
    pub hits: u64,
    pub misses: u64,
}

/// How long a response may be cached, or None if it must not be: SERVFAIL, REFUSED, truncated
/// and other errors are never cached; NXDOMAIN/NODATA only with an SOA (RFC 2308).
pub fn cache_ttl(scan: &Scan, cfg: &DnsConfig) -> Option<u32> {
    if scan.header.tc() {
        return None;
    }
    let ttl = match scan.header.rcode() {
        rcode::NOERROR if scan.header.an > 0 => scan.min_ttl?,
        rcode::NOERROR | rcode::NXDOMAIN => scan.soa_negative?.min(cfg.negative_ttl_max),
        _ => return None,
    };
    let ttl = ttl.clamp(cfg.min_ttl, cfg.max_ttl);
    (ttl > 0).then_some(ttl)
}

impl Cache {
    pub fn new(cap: usize) -> Cache {
        Cache { map: HashMap::new(), slots: Vec::new(), free: Vec::new(), hand: 0, cap, hits: 0, misses: 0 }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn resize(&mut self, cap: usize) {
        self.cap = cap;
        while self.map.len() > cap {
            self.evict_one();
        }
    }

    fn remove_slot(&mut self, idx: usize) {
        if let Some(slot) = self.slots[idx].take() {
            self.map.remove(&slot.key);
            self.free.push(idx);
        }
    }

    fn evict_one(&mut self) {
        let n = self.slots.len();
        for _ in 0..2 * n + 1 {
            if self.hand >= n {
                self.hand = 0;
            }
            let idx = self.hand;
            self.hand += 1;
            match &mut self.slots[idx] {
                None => {}
                Some(s) if s.referenced => s.referenced = false,
                Some(_) => {
                    self.remove_slot(idx);
                    return;
                }
            }
        }
    }

    /// On a hit, calls `f` with the stored response, its scan and the seconds it has left (the
    /// caller caps the record TTLs to that), without copying anything.
    pub fn get_with<R>(&mut self, key: &Key, now: Instant, f: impl FnOnce(&[u8], &Scan, u32) -> R) -> Option<R> {
        let Some(&idx) = self.map.get(key) else {
            self.misses += 1;
            return None;
        };
        let expired = self.slots[idx].as_ref().is_none_or(|s| s.expires <= now);
        if expired {
            self.remove_slot(idx);
            self.misses += 1;
            return None;
        }
        let slot = self.slots[idx].as_mut()?;
        slot.referenced = true;
        self.hits += 1;
        let left = (slot.expires - now).as_secs().max(1) as u32;
        Some(f(&slot.msg, &slot.scan, left))
    }

    /// Copying variant of `get_with`.
    #[cfg(test)]
    pub fn get(&mut self, key: &Key, now: Instant) -> Option<(Vec<u8>, Scan, u32)> {
        self.get_with(key, now, |m, s, left| (m.to_vec(), s.clone(), left))
    }

    pub fn insert(&mut self, key: Key, msg: &[u8], scan: Scan, ttl: u32, now: Instant) {
        if self.cap == 0 {
            return;
        }
        let expires = now + Duration::from_secs(u64::from(ttl));
        if let Some(&idx) = self.map.get(&key)
            && let Some(slot) = self.slots[idx].as_mut()
        {
            slot.msg = msg.into();
            slot.scan = scan;
            slot.expires = expires;
            return;
        }
        while self.map.len() >= self.cap {
            self.evict_one();
        }
        let slot = Slot { key: key.clone(), msg: msg.into(), scan, expires, referenced: false };
        let idx = match self.free.pop() {
            Some(i) => {
                self.slots[i] = Some(slot);
                i
            }
            None => {
                self.slots.push(Some(slot));
                self.slots.len() - 1
            }
        };
        self.map.insert(key, idx);
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.slots.clear();
        self.free.clear();
        self.hand = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::wire::scan_response;
    use crate::dns::wire::tests::response;
    use crate::config::Upstreams;

    fn cfg() -> DnsConfig {
        DnsConfig {
            upstreams: Upstreams::List(vec![]),
            cache_size: 2,
            min_ttl: 0,
            max_ttl: 86400,
            negative_ttl_max: 3600,
            timeout: Duration::from_millis(500),
            local_ttl: 60,
            blocking: crate::config::BlockingConfig {
                enabled: false,
                lists: vec![],
                allow: vec![],
                deny: vec![],
                response: crate::config::BlockResponse::NxDomain,
                lans: None,
                strict_until: None,
                strict_lists: vec![],
            },
            category_dir: crate::config::DEFAULT_CATEGORY_DIR.into(),
            profiles: vec![],
            hosts: vec![],
        }
    }

    fn key(n: &str) -> Key {
        Key::new(&crate::dns::wire::encode_name(n), 1, 1, false, false)
    }

    #[test]
    fn ttl_rules() {
        let c = cfg();
        let ok = scan_response(&response(1, "a.com", &[300, 30], rcode::NOERROR, None)).unwrap();
        assert_eq!(cache_ttl(&ok, &c), Some(30));
        let nx = scan_response(&response(1, "a.com", &[], rcode::NXDOMAIN, Some((900, 7200)))).unwrap();
        assert_eq!(cache_ttl(&nx, &c), Some(900));
        let nx_no_soa = scan_response(&response(1, "a.com", &[], rcode::NXDOMAIN, None)).unwrap();
        assert_eq!(cache_ttl(&nx_no_soa, &c), None);
        let fail = scan_response(&response(1, "a.com", &[], rcode::SERVFAIL, None)).unwrap();
        assert_eq!(cache_ttl(&fail, &c), None);
        let mut tc = response(1, "a.com", &[300], rcode::NOERROR, None);
        tc[2] |= 0x02;
        assert_eq!(cache_ttl(&scan_response(&tc).unwrap(), &c), None);
        let mut clamp = c.clone();
        clamp.min_ttl = 60;
        clamp.max_ttl = 100;
        assert_eq!(cache_ttl(&ok, &clamp), Some(60));
        let long = scan_response(&response(1, "a.com", &[5000], rcode::NOERROR, None)).unwrap();
        assert_eq!(cache_ttl(&long, &clamp), Some(100));
        let zero = scan_response(&response(1, "a.com", &[0], rcode::NOERROR, None)).unwrap();
        assert_eq!(cache_ttl(&zero, &c), None);
    }

    #[test]
    fn expiry_and_remaining_ttl() {
        let mut cache = Cache::new(10);
        let m = response(1, "a.com", &[10], rcode::NOERROR, None);
        let s = scan_response(&m).unwrap();
        let t0 = Instant::now();
        cache.insert(key("a.com"), &m, s, 10, t0);
        let (_, _, left) = cache.get(&key("a.com"), t0 + Duration::from_secs(4)).unwrap();
        assert_eq!(left, 6);
        assert!(cache.get(&key("a.com"), t0 + Duration::from_secs(11)).is_none());
        assert_eq!(cache.len(), 0);
        assert_eq!((cache.hits, cache.misses), (1, 1));
    }

    #[test]
    fn lru_eviction() {
        let mut cache = Cache::new(2);
        let t0 = Instant::now();
        for n in ["a.com", "b.com"] {
            let m = response(1, n, &[100], rcode::NOERROR, None);
            cache.insert(key(n), &m, scan_response(&m).unwrap(), 100, t0);
        }
        assert!(cache.get(&key("a.com"), t0).is_some()); // a is now most recent
        let m = response(1, "c.com", &[100], rcode::NOERROR, None);
        cache.insert(key("c.com"), &m, scan_response(&m).unwrap(), 100, t0);
        assert_eq!(cache.len(), 2);
        assert!(cache.get(&key("b.com"), t0).is_none(), "least recently used evicted");
        assert!(cache.get(&key("a.com"), t0).is_some());
        assert!(cache.get(&key("c.com"), t0).is_some());
        cache.resize(1);
        assert_eq!(cache.len(), 1);
        // DO/CD bits are part of the key
        assert_ne!(Key::new(b"\x01a\0", 1, 1, true, false), Key::new(b"\x01a\0", 1, 1, false, false));
    }

    #[test]
    fn churn_keeps_bound_and_reuses_slots() {
        let mut cache = Cache::new(100);
        let t0 = Instant::now();
        let m = response(1, "x.com", &[100], rcode::NOERROR, None);
        let s = scan_response(&m).unwrap();
        for i in 0..10_000 {
            let k = key(&format!("h{i}.com"));
            cache.insert(k.clone(), &m, s.clone(), 100, t0);
            if i % 3 == 0 {
                assert!(cache.get_with(&k, t0, |_, _, _| ()).is_some());
            }
            assert!(cache.len() <= 100);
        }
        assert_eq!(cache.len(), 100);
        assert!(cache.slots.len() <= 101, "slots are reused, not leaked: {}", cache.slots.len());
        // expired entries free their slot on access
        let k = key("h9999.com");
        assert!(cache.get(&k, t0 + Duration::from_secs(101)).is_none());
        assert_eq!(cache.len(), 99);
        cache.clear();
        assert_eq!(cache.len(), 0);
    }
}
