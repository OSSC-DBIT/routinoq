//! What each LAN advertises, decided from the delegated prefixes, the ULA and whether the WAN
//! has an IPv6 default route. Pure and time-injected, so renumbering is tested without waiting.
//!
//! - Current prefix: the LAN's /64 of the newest delegated prefix that is still preferred, else
//!   (or also, with `ula_always`) the LAN's /64 of the ULA.
//! - A prefix that stops being current is deprecated: advertised with preferred lifetime 0 and a
//!   valid lifetime counting down from at most two hours (RFC 7084 L-13), then dropped.
//! - Lifetimes are capped at RFC 9096's 2700 s preferred / 5400 s valid, so hosts recover from a
//!   renumbering the router missed (a reboot) within 90 minutes.
//! - Router lifetime: 0 ("not a default router") while the WAN has no IPv6 default route
//!   (RFC 7084 L-4), else 3 x the RA interval (RFC 4861's AdvDefaultLifetime, at most 9000 s).

use super::prefix::Prefix6;
use std::net::Ipv6Addr;
use std::time::{Duration, Instant};

pub const PREFERRED_LIMIT: u32 = 2700;
pub const VALID_LIMIT: u32 = 5400;
/// How long a deprecated prefix is still advertised (and kept on the router) at most.
pub const DEPRECATE_FOR: Duration = Duration::from_secs(7200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Ula,
    Delegated,
}

impl Source {
    pub fn name(self) -> &'static str {
        match self {
            Source::Ula => "ula",
            Source::Delegated => "delegated",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DefaultRouter {
    /// Only while the WAN has an IPv6 default route AND this LAN advertises a delegated (routable)
    /// prefix: a LAN with only a ULA prefix has no route to the internet without NAT66, so its
    /// clients must not get an IPv6 default route (seen on the board 2026-12-14 behind macOS
    /// Internet Sharing, which sends RAs with a ULA but has no IPv6 internet and no PD).
    Auto,
    /// While the WAN has an IPv6 default route, even for a ULA-only LAN (use with rfw `masq6`).
    Always,
    Never,
}

/// A delegated prefix (from wand), with deadlines on our monotonic clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delegated {
    pub prefix: Prefix6,
    pub preferred_until: Instant,
    pub valid_until: Instant,
}

/// One prefix a LAN advertises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Adv {
    pub prefix: Prefix6,
    pub source: Source,
    /// None: no outside limit (the ULA).
    pub preferred_until: Option<Instant>,
    pub valid_until: Option<Instant>,
    pub deprecated: bool,
}

fn left(t: Option<Instant>, now: Instant) -> u32 {
    t.map_or(u32::MAX, |t| t.saturating_duration_since(now).as_secs().min(u64::from(u32::MAX - 1)) as u32)
}

impl Adv {
    /// (preferred, valid) seconds to advertise (and to give the router's own address) at `now`.
    pub fn lifetimes(&self, now: Instant) -> (u32, u32) {
        let valid = left(self.valid_until, now);
        if self.deprecated {
            return (0, valid.min(DEPRECATE_FOR.as_secs() as u32));
        }
        let valid = valid.min(VALID_LIMIT);
        (left(self.preferred_until, now).min(PREFERRED_LIMIT).min(valid), valid)
    }
}

/// The inputs shared by every LAN.
pub struct Inputs<'a> {
    pub now: Instant,
    pub ula: Option<Prefix6>,
    pub ula_always: bool,
    /// Newest first.
    pub delegated: &'a [Delegated],
    pub wan_default: bool,
    pub default_router: DefaultRouter,
    /// MaxRtrAdvInterval in seconds.
    pub ra_interval: u32,
}

/// The prefixes (deprecated or not) and the router lifetime of a plan.
pub type Signature = (Vec<(Prefix6, bool)>, u16);

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LanPlan {
    /// Current prefixes first (delegated, then ULA), then deprecated ones.
    pub prefixes: Vec<Adv>,
    pub router_lifetime: u16,
}

impl LanPlan {
    /// The DNS servers to advertise: the router's address in each current prefix, ULA first
    /// (it does not change when the ISP renumbers).
    pub fn dns(&self) -> Vec<Ipv6Addr> {
        let mut cur: Vec<&Adv> = self.prefixes.iter().filter(|a| !a.deprecated).collect();
        cur.sort_by_key(|a| a.source != Source::Ula);
        cur.iter().map(|a| a.prefix.router_addr()).collect()
    }
    /// Every address the router keeps on the LAN (current and deprecated prefixes).
    pub fn addrs(&self) -> Vec<Ipv6Addr> {
        self.prefixes.iter().map(|a| a.prefix.router_addr()).collect()
    }
    /// What changes the advertisement's meaning (not the lifetimes counting down): a change
    /// sends an RA at once.
    pub fn signature(&self) -> Signature {
        (self.prefixes.iter().map(|a| (a.prefix, a.deprecated)).collect(), self.router_lifetime)
    }
}

pub fn router_lifetime(mode: DefaultRouter, wan_default: bool, delegated: bool, ra_interval: u32) -> u16 {
    let on = match mode {
        DefaultRouter::Auto => wan_default && delegated,
        DefaultRouter::Always => wan_default,
        DefaultRouter::Never => false,
    };
    if on { (u64::from(ra_interval) * 3).clamp(1, 9000) as u16 } else { 0 }
}

/// The plan for one LAN with IPv6 subnet id `subnet`, given what it advertised before (`prev`).
pub fn plan_lan(prev: &[Adv], subnet: u32, inp: &Inputs) -> LanPlan {
    let now = inp.now;
    let mut cur: Vec<Adv> = Vec::new();
    if let Some(d) = inp.delegated.iter().find(|d| d.preferred_until > now) {
        if let Some(p) = d.prefix.carve(subnet) {
            cur.push(Adv { prefix: p, source: Source::Delegated, preferred_until: Some(d.preferred_until), valid_until: Some(d.valid_until), deprecated: false });
        }
    }
    if cur.is_empty() || inp.ula_always {
        if let Some(p) = inp.ula.and_then(|u| u.carve(subnet)) {
            cur.push(Adv { prefix: p, source: Source::Ula, preferred_until: None, valid_until: None, deprecated: false });
        }
    }
    let mut out = cur.clone();
    for p in prev {
        if cur.iter().any(|c| c.prefix == p.prefix) || out.iter().any(|o| o.prefix == p.prefix) {
            continue;
        }
        let valid_until = if p.deprecated {
            p.valid_until
        } else {
            let cap = now + DEPRECATE_FOR;
            Some(p.valid_until.map_or(cap, |v| v.min(cap)))
        };
        if valid_until.is_some_and(|v| v > now) {
            out.push(Adv { valid_until, preferred_until: Some(now), deprecated: true, ..*p });
        }
    }
    let delegated = cur.iter().any(|a| a.source == Source::Delegated);
    LanPlan { prefixes: out, router_lifetime: router_lifetime(inp.default_router, inp.wan_default, delegated, inp.ra_interval) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Prefix6 {
        Prefix6::parse(s).unwrap()
    }

    fn inputs<'a>(now: Instant, d: &'a [Delegated], wan_default: bool) -> Inputs<'a> {
        Inputs { now, ula: Some(p("fd12:3456:789a::/48")), ula_always: false, delegated: d, wan_default, default_router: DefaultRouter::Auto, ra_interval: 600 }
    }

    fn pd(s: &str, t0: Instant, pl: u64, vl: u64) -> Delegated {
        Delegated { prefix: p(s), preferred_until: t0 + Duration::from_secs(pl), valid_until: t0 + Duration::from_secs(vl) }
    }

    fn shown(plan: &LanPlan, now: Instant) -> Vec<String> {
        plan.prefixes
            .iter()
            .map(|a| {
                let (pl, vl) = a.lifetimes(now);
                format!("{} {} {pl}/{vl}{}", a.prefix, a.source.name(), if a.deprecated { " deprecated" } else { "" })
            })
            .collect()
    }

    #[test]
    fn no_upstream_ipv6_gives_ula_and_no_default_route() {
        let t0 = Instant::now();
        let plan = plan_lan(&[], 1, &inputs(t0, &[], false));
        assert_eq!(shown(&plan, t0), ["fd12:3456:789a:1::/64 ula 2700/5400"]);
        assert_eq!(plan.router_lifetime, 0);
        assert_eq!(plan.dns(), vec!["fd12:3456:789a:1::1".parse::<Ipv6Addr>().unwrap()]);
    }

    #[test]
    fn ra_only_upstream_ula_with_default_route() {
        let t0 = Instant::now();
        let plan = plan_lan(&[], 0, &inputs(t0, &[], true));
        assert_eq!(shown(&plan, t0), ["fd12:3456:789a::/64 ula 2700/5400"]);
        // auto: a ULA-only LAN has no route to the internet (no PD, no NAT66): no default router
        assert_eq!(plan.router_lifetime, 0);
        // always (for rfw masq6 = NAT66): the router is advertised as default router
        let always = Inputs { default_router: DefaultRouter::Always, ..inputs(t0, &[], true) };
        assert_eq!(plan_lan(&[], 0, &always).router_lifetime, 1800);
    }

    #[test]
    fn delegated_prefix_replaces_the_ula_which_is_deprecated() {
        let t0 = Instant::now();
        let ula_only = plan_lan(&[], 0, &inputs(t0, &[], false));
        let d = [pd("2001:db8:0:10::/60", t0, 3600, 7200)];
        let t1 = t0 + Duration::from_secs(10);
        let plan = plan_lan(&ula_only.prefixes, 0, &inputs(t1, &d, true));
        assert_eq!(shown(&plan, t1), ["2001:db8:0:10::/64 delegated 2700/5400", "fd12:3456:789a::/64 ula 0/7200 deprecated"]);
        assert_eq!(plan.dns(), vec!["2001:db8:0:10::1".parse::<Ipv6Addr>().unwrap()]);
        assert_eq!(plan.addrs().len(), 2, "the old address stays until the deprecation ends");
        // the deprecated ULA counts down, then is dropped
        let t2 = t1 + Duration::from_secs(7000);
        let d2 = [pd("2001:db8:0:10::/60", t2, 3600, 7200)];
        let later = plan_lan(&plan.prefixes, 0, &inputs(t2, &d2, true));
        assert_eq!(shown(&later, t2)[1], "fd12:3456:789a::/64 ula 0/200 deprecated");
        let t3 = t1 + Duration::from_secs(7200);
        let gone = plan_lan(&later.prefixes, 0, &inputs(t3, &d2, true));
        assert_eq!(shown(&gone, t3), ["2001:db8:0:10::/64 delegated 2700/5400"]);
    }

    #[test]
    fn short_pd_lifetimes_cap_the_advertised_ones() {
        let t0 = Instant::now();
        let d = [pd("2001:db8:0:10::/60", t0, 15, 20)];
        let plan = plan_lan(&[], 3, &inputs(t0, &d, true));
        assert_eq!(shown(&plan, t0), ["2001:db8:0:13::/64 delegated 15/20"]);
        assert_eq!(shown(&plan, t0 + Duration::from_secs(12)), ["2001:db8:0:13::/64 delegated 3/8"]);
    }

    #[test]
    fn renumbering_deprecates_the_old_prefix() {
        let t0 = Instant::now();
        let old = [pd("2001:db8:0:10::/60", t0, 3600, 7200)];
        let p1 = plan_lan(&[], 1, &inputs(t0, &old, true));
        let t1 = t0 + Duration::from_secs(100);
        // the new prefix first; the old one still valid upstream for 30 minutes
        let new = [pd("2001:db8:0:20::/60", t1, 3600, 7200), pd("2001:db8:0:10::/60", t0, 1800, 1900)];
        let p2 = plan_lan(&p1.prefixes, 1, &inputs(t1, &new, true));
        assert_eq!(shown(&p2, t1), ["2001:db8:0:21::/64 delegated 2700/5400", "2001:db8:0:11::/64 delegated 0/7100 deprecated"]);
        assert_eq!(p1.signature().0.len(), 1);
        assert_ne!(p1.signature(), p2.signature());
        // the old prefix coming back makes it current again (not deprecated twice)
        let back = plan_lan(&p2.prefixes, 1, &inputs(t1, &old, true));
        assert_eq!(shown(&back, t1)[0], "2001:db8:0:11::/64 delegated 2700/5400");
        assert!(back.prefixes.iter().filter(|a| a.prefix == p("2001:db8:0:11::/64")).count() == 1);
    }

    #[test]
    fn pd_withdrawn_falls_back_to_ula() {
        let t0 = Instant::now();
        let d = [pd("2001:db8:0:10::/60", t0, 15, 20)];
        let p1 = plan_lan(&[], 0, &inputs(t0, &d, true));
        // the PD expired and the upstream router is gone
        let t1 = t0 + Duration::from_secs(25);
        let p2 = plan_lan(&p1.prefixes, 0, &inputs(t1, &[], false));
        assert_eq!(shown(&p2, t1), ["fd12:3456:789a::/64 ula 2700/5400"], "an expired prefix is not advertised at all");
        assert_eq!(p2.router_lifetime, 0);
        // a PD that is only deprecated upstream (preferred 0) no longer counts as current
        let t2 = t0 + Duration::from_secs(16);
        let p3 = plan_lan(&p1.prefixes, 0, &inputs(t2, &d, true));
        assert_eq!(shown(&p3, t2), ["fd12:3456:789a::/64 ula 2700/5400", "2001:db8:0:10::/64 delegated 0/4 deprecated"]);
    }

    #[test]
    fn subnet_that_does_not_fit_uses_the_ula() {
        let t0 = Instant::now();
        let d = [pd("2001:db8:0:7::/64", t0, 3600, 7200)];
        assert_eq!(shown(&plan_lan(&[], 0, &inputs(t0, &d, true)), t0), ["2001:db8:0:7::/64 delegated 2700/5400"]);
        assert_eq!(shown(&plan_lan(&[], 1, &inputs(t0, &d, true)), t0), ["fd12:3456:789a:1::/64 ula 2700/5400"], "a /64 PD only serves subnet 0");
    }

    #[test]
    fn ula_always_and_router_lifetime_modes() {
        let t0 = Instant::now();
        let d = [pd("2001:db8:0:10::/60", t0, 3600, 7200)];
        let mut inp = inputs(t0, &d, true);
        inp.ula_always = true;
        let plan = plan_lan(&[], 0, &inp);
        assert_eq!(shown(&plan, t0), ["2001:db8:0:10::/64 delegated 2700/5400", "fd12:3456:789a::/64 ula 2700/5400"]);
        assert_eq!(plan.dns()[0], "fd12:3456:789a::1".parse::<Ipv6Addr>().unwrap(), "ULA first: stable DNS address");
        assert_eq!(router_lifetime(DefaultRouter::Never, true, true, 600), 0);
        assert_eq!(router_lifetime(DefaultRouter::Auto, false, true, 600), 0);
        assert_eq!(router_lifetime(DefaultRouter::Auto, true, true, 10), 30);
        assert_eq!(router_lifetime(DefaultRouter::Auto, true, true, 1800), 5400);
        assert_eq!(router_lifetime(DefaultRouter::Auto, true, true, 4000), 9000);
        // a ULA-only LAN (no delegated prefix) is no default router under auto, but is under always
        assert_eq!(router_lifetime(DefaultRouter::Auto, true, false, 600), 0);
        assert_eq!(router_lifetime(DefaultRouter::Always, true, false, 600), 1800);
        assert_eq!(router_lifetime(DefaultRouter::Always, false, false, 600), 0);
    }
}
