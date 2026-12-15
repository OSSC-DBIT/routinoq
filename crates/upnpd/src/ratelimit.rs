//! Per-client token buckets for every request (SSDP searches, HTTP connections, NAT-PMP/PCP
//! datagrams), plus one shared bucket for the whole server, so neither one chatty or hostile host
//! nor a crowd of them can keep the router busy. The table of clients is bounded.

use std::collections::HashMap;
use std::net::Ipv4Addr;

const MAX_CLIENTS: usize = 256;

#[derive(Clone, Copy, Debug)]
struct Bucket {
    tokens: f64,
    last_ms: u64,
}

pub struct Limiter {
    rate: f64,
    burst: f64,
    global: Bucket,
    global_rate: f64,
    global_burst: f64,
    clients: HashMap<Ipv4Addr, Bucket>,
}

fn take(b: &mut Bucket, now_ms: u64, rate: f64, burst: f64) -> bool {
    let dt = now_ms.saturating_sub(b.last_ms) as f64 / 1000.0;
    b.tokens = (b.tokens + dt * rate).min(burst);
    b.last_ms = now_ms;
    if b.tokens >= 1.0 {
        b.tokens -= 1.0;
        true
    } else {
        false
    }
}

impl Limiter {
    /// `rate` requests/s with bursts of `burst` per client; the server as a whole allows 10x that.
    pub fn new(rate: u32, burst: u32) -> Limiter {
        let (rate, burst) = (f64::from(rate.max(1)), f64::from(burst.max(1)));
        Limiter {
            rate,
            burst,
            global: Bucket { tokens: burst * 10.0, last_ms: 0 },
            global_rate: rate * 10.0,
            global_burst: burst * 10.0,
            clients: HashMap::new(),
        }
    }

    /// May `ip` make one more request now?
    pub fn allow(&mut self, ip: Ipv4Addr, now_ms: u64) -> bool {
        if !self.clients.contains_key(&ip) && self.clients.len() >= MAX_CLIENTS {
            // forget the client that has been quiet the longest
            if let Some(old) = self.clients.iter().min_by_key(|(_, b)| b.last_ms).map(|(k, _)| *k) {
                self.clients.remove(&old);
            }
        }
        let (rate, burst) = (self.rate, self.burst);
        let b = self.clients.entry(ip).or_insert(Bucket { tokens: burst, last_ms: now_ms });
        if !take(b, now_ms, rate, burst) {
            return false;
        }
        take(&mut self.global, now_ms, self.global_rate, self.global_burst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        let mut l = Limiter::new(5, 10);
        let a = Ipv4Addr::new(10, 42, 0, 105);
        let b = Ipv4Addr::new(10, 42, 0, 106);
        let ok = (0..30).filter(|_| l.allow(a, 1000)).count();
        assert_eq!(ok, 10, "the burst, then nothing");
        assert!(l.allow(b, 1000), "other clients are not affected");
        assert!(!l.allow(a, 1100), "0.5 tokens after 100 ms");
        assert!(l.allow(a, 1200), "one token after 200 ms at 5/s");
        assert_eq!((0..100).filter(|_| l.allow(a, 60_000)).count(), 10, "refills up to the burst only");
        // many clients: the global bucket (100 burst) runs out
        let mut g = Limiter::new(5, 10);
        let ok = (0..300u32).filter(|i| g.allow(Ipv4Addr::from(0x0a2a_0000 + i), 5000)).count();
        assert_eq!(ok, 100);
        assert!(g.clients.len() <= MAX_CLIENTS);
    }
}
