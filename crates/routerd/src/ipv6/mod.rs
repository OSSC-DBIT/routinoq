//! IPv6 on the LANs: router advertisements (SLAAC), a stateless DHCPv6 server, the router's LAN
//! addresses and DNS on them. Prefixes come from wand's delegated prefix, else a ULA.
//!
//! The pure parts (codecs, prefix math, the plan) are tested on any OS; `run` (Linux) holds the
//! tasks: a manager that plans every 2 s and applies the router's addresses over rtnetlink, and
//! per LAN an RA sender, a DHCPv6 server and DNS listeners on the IPv6 addresses.

pub mod dhcp6;
pub mod plan;
pub mod prefix;
pub mod ra;
#[cfg(target_os = "linux")]
pub mod run;
pub mod wand;

use plan::{DefaultRouter, LanPlan};
use prefix::Prefix6;
use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// `[ipv6]` in routerd.toml.
#[derive(Debug, Clone, PartialEq)]
pub struct Ipv6Config {
    /// None: generated once and kept in `<state_dir>/ula-prefix`.
    pub ula_prefix: Option<Prefix6>,
    /// Advertise the ULA next to a delegated prefix too (default: only without one).
    pub ula_always: bool,
    /// wand's state file (the delegated prefix).
    pub wand_state: PathBuf,
    pub default_router: DefaultRouter,
    /// Stateless DHCPv6 (Information-Request) on every IPv6 LAN.
    pub dhcpv6: bool,
    /// MaxRtrAdvInterval, seconds (MinRtrAdvInterval is a third of it).
    pub ra_interval: u32,
    /// (LAN index, subnet id) of every LAN that gets IPv6.
    pub lans: Vec<(usize, u32)>,
}

/// What one LAN is doing now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LanV6 {
    pub plan: LanPlan,
    pub ifindex: Option<u32>,
    pub mac: Option<[u8; 6]>,
    pub mtu: Option<u32>,
}

/// Shared with the RA, DHCPv6 and DNS tasks and the status file (a tokio watch channel).
#[derive(Debug, Clone, Default)]
pub struct V6Snapshot {
    /// Bumped whenever the advertised meaning changes (prefixes, deprecation, router lifetime,
    /// the interface): the RA senders advertise at once.
    pub generation: u64,
    /// By LAN index; None for LANs without IPv6 (or before the first plan).
    pub lans: Vec<Option<LanV6>>,
    pub ula: Option<Prefix6>,
    /// The current delegated prefix (whole), if any.
    pub delegated: Option<Prefix6>,
    pub wan_default: bool,
}

impl V6Snapshot {
    pub fn lan(&self, idx: usize) -> Option<&LanV6> {
        self.lans.get(idx).and_then(Option::as_ref)
    }
    /// The router's current (not deprecated) addresses on LAN `idx`: AAAA for router.<domain>.
    pub fn router_addrs(&self, idx: usize) -> Vec<Ipv6Addr> {
        self.lan(idx).map(|l| l.plan.dns()).unwrap_or_default()
    }
}

/// The RA for a LAN at `now`; `last` makes it the final one (router lifetime 0, RFC 4861 6.2.5).
pub fn build_ra(lan: &LanV6, ra_interval: u32, domain: &str, now: Instant, last: bool) -> ra::Ra {
    let dns_life = ra_interval.saturating_mul(2).max(ra_interval);
    let prefixes = lan
        .plan
        .prefixes
        .iter()
        .filter_map(|a| {
            let (preferred, valid) = a.lifetimes(now);
            (valid > 0).then_some(ra::Pio { prefix: a.prefix, on_link: true, autonomous: true, valid, preferred })
        })
        .collect();
    let dns = lan.plan.dns();
    ra::Ra {
        hop_limit: 64,
        managed: false,
        other: false,
        router_lifetime: if last { 0 } else { lan.plan.router_lifetime },
        reachable_ms: 0,
        retrans_ms: 0,
        sllao: lan.mac,
        mtu: lan.mtu.filter(|m| *m >= 1280),
        prefixes,
        rdnss: (!dns.is_empty()).then_some((dns_life, dns)),
        dnssl: (!domain.is_empty()).then(|| (dns_life, vec![domain.to_string()])),
    }
}

/// When to send the next multicast RA (RFC 4861 6.2.4-6.2.6): the first three at most 16 s
/// apart, then every MinRtrAdvInterval..MaxRtrAdvInterval at random; an RS is answered within
/// 0.5 s but never sooner than 3 s after the previous multicast RA; a change of what is
/// advertised is sent at once (same 3 s rule) and repeated like the initial ones.
#[derive(Debug, Clone)]
pub struct RaSchedule {
    next: Instant,
    last: Option<Instant>,
    initial_left: u32,
    min: Duration,
    max: Duration,
}

const MAX_INITIAL_INTERVAL: Duration = Duration::from_secs(16);
const MIN_DELAY_BETWEEN_RAS: Duration = Duration::from_secs(3);
const MAX_RA_DELAY: Duration = Duration::from_millis(500);

impl RaSchedule {
    pub fn new(now: Instant, max_interval_s: u32) -> RaSchedule {
        let max = Duration::from_secs(u64::from(max_interval_s.max(4)));
        let min = (max / 3).clamp(MIN_DELAY_BETWEEN_RAS, max.mul_f64(0.75));
        RaSchedule { next: now, last: None, initial_left: 3, min, max }
    }
    pub fn next(&self) -> Instant {
        self.next
    }
    fn not_before(&self, t: Instant) -> Instant {
        self.last.map_or(t, |l| t.max(l + MIN_DELAY_BETWEEN_RAS))
    }
    /// A multicast RA went out at `now`; `rnd` is a random number.
    pub fn sent(&mut self, now: Instant, rnd: u64) {
        self.last = Some(now);
        let span = (self.max - self.min).as_millis() as u64;
        let mut gap = self.min + Duration::from_millis(rnd % (span + 1));
        if self.initial_left > 0 {
            self.initial_left -= 1;
            gap = gap.min(MAX_INITIAL_INTERVAL);
        }
        self.next = now + gap;
    }
    /// A Router Solicitation arrived at `now`.
    pub fn solicited(&mut self, now: Instant, rnd: u64) {
        let at = self.not_before(now + Duration::from_millis(rnd % (MAX_RA_DELAY.as_millis() as u64 + 1)));
        self.next = self.next.min(at);
    }
    /// What is advertised changed.
    pub fn changed(&mut self, now: Instant) {
        self.next = self.next.min(self.not_before(now));
        self.initial_left = 3;
    }
}

#[cfg(test)]
mod tests {
    use super::plan::{Adv, Source};
    use super::*;

    #[test]
    fn ra_schedule() {
        let t0 = Instant::now();
        let mut s = RaSchedule::new(t0, 600);
        assert_eq!(s.next(), t0, "the first RA goes out at once");
        let mut now = t0;
        for i in 0..3 {
            s.sent(now, 123_456_789 * (i + 1));
            assert!(s.next() - now >= Duration::from_secs(3) && s.next() - now <= Duration::from_secs(16), "initial RAs");
            now = s.next();
        }
        s.sent(now, 7);
        let gap = s.next() - now;
        assert!(gap >= Duration::from_secs(200) && gap <= Duration::from_secs(600), "{gap:?}");
        // an RS right after an RA waits for the 3 s minimum; a later one is answered within 0.5 s
        let fresh = s.clone();
        s.solicited(now + Duration::from_millis(100), 499);
        assert_eq!(s.next(), now + Duration::from_secs(3));
        let mut s2 = fresh.clone();
        let later = now + Duration::from_secs(60);
        s2.solicited(later, 250);
        assert_eq!(s2.next(), later + Duration::from_millis(250));
        // a change is advertised at once (3 s rule) and repeated quickly
        let mut s3 = fresh.clone();
        s3.changed(later);
        assert_eq!(s3.next(), later);
        s3.sent(later, 99_999);
        assert!(s3.next() - later <= Duration::from_secs(16));
        // a short test interval keeps MinRtrAdvInterval >= 3 s
        let mut t = RaSchedule::new(t0, 4);
        t.sent(t0, 0);
        assert_eq!(t.next() - t0, Duration::from_secs(3));
    }

    #[test]
    fn ra_from_a_plan() {
        let now = Instant::now();
        let p = |s: &str| Prefix6::parse(s).unwrap();
        let lan = LanV6 {
            plan: LanPlan {
                prefixes: vec![
                    Adv { prefix: p("2001:db8:0:10::/64"), source: Source::Delegated, preferred_until: Some(now + Duration::from_secs(100)), valid_until: Some(now + Duration::from_secs(200)), deprecated: false },
                    Adv { prefix: p("fd12:3456:789a::/64"), source: Source::Ula, preferred_until: Some(now), valid_until: Some(now + Duration::from_secs(60)), deprecated: true },
                    Adv { prefix: p("fd99::/64"), source: Source::Ula, preferred_until: Some(now), valid_until: Some(now), deprecated: true },
                ],
                router_lifetime: 1800,
            },
            ifindex: Some(3),
            mac: Some([2, 0, 0, 0, 0, 1]),
            mtu: Some(1500),
        };
        let ra = build_ra(&lan, 600, "lan", now, false);
        assert_eq!((ra.router_lifetime, ra.managed, ra.other, ra.mtu), (1800, false, false, Some(1500)));
        let pio: Vec<(String, u32, u32)> = ra.prefixes.iter().map(|x| (x.prefix.to_string(), x.preferred, x.valid)).collect();
        assert_eq!(pio, [("2001:db8:0:10::/64".into(), 100, 200), ("fd12:3456:789a::/64".into(), 0, 60)], "an expired prefix is left out");
        assert_eq!(ra.rdnss, Some((1200, vec!["2001:db8:0:10::1".parse().unwrap()])));
        assert_eq!(ra.dnssl, Some((1200, vec!["lan".to_string()])));
        assert_eq!(build_ra(&lan, 600, "lan", now, true).router_lifetime, 0, "the final RA");
        let decoded = ra::decode(&ra::encode(&ra)).unwrap();
        assert_eq!(decoded, ra);
    }
}
