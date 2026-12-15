//! The DHCPv6 client state machine (RFC 8415 section 18.2) for prefix delegation (IA_PD) and,
//! optionally, a WAN address (IA_NA). No I/O: the caller feeds it server messages and timer ticks
//! with the current monotonic time and carries out the actions it returns. Reconfigure is not
//! supported (we never send Reconfigure Accept), so servers never expect us to listen for it.
//!
//! Simplifications, all allowed by the RFC: the first acceptable Advertise wins (no collection
//! window); Rapid Commit is offered when configured; one Renew/Rebind covers both IAs.

use super::wire::{self, ClientMsg, Ia, ServerMsg, msg, status};
use std::net::Ipv6Addr;
use std::time::{Duration, Instant};

// RFC 8415 7.6 transmission parameters
const SOL_MAX_DELAY: Duration = Duration::from_secs(1);
const SOL_TIMEOUT: Duration = Duration::from_secs(1);
const SOL_MAX_RT: Duration = Duration::from_secs(3600);
const REQ_TIMEOUT: Duration = Duration::from_secs(1);
const REQ_MAX_RT: Duration = Duration::from_secs(30);
const REQ_MAX_RC: u32 = 10;
const REN_TIMEOUT: Duration = Duration::from_secs(10);
const REN_MAX_RT: Duration = Duration::from_secs(600);
const REB_TIMEOUT: Duration = Duration::from_secs(10);
const REB_MAX_RT: Duration = Duration::from_secs(600);
/// Never renew more often than this, whatever the server's T1 says (no Renew storms).
const MIN_T1: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Ask for a delegated prefix (IA_PD).
    pub pd: bool,
    /// Prefix length hint for IA_PD (0: none).
    pub hint_len: u8,
    /// Ask for an address (IA_NA).
    pub na: bool,
    pub rapid_commit: bool,
}

/// One address or prefix with its lifetimes, counted from `acquired`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lease6 {
    pub addr: Ipv6Addr,
    pub len: u8,
    /// Seconds; u32::MAX = infinite.
    pub preferred: u32,
    pub valid: u32,
    pub acquired: Instant,
}

fn at(t0: Instant, s: u32) -> Option<Instant> {
    (s != wire::INFINITY).then(|| t0 + Duration::from_secs(u64::from(s)))
}

impl Lease6 {
    pub fn valid_until(&self) -> Option<Instant> {
        at(self.acquired, self.valid)
    }
    /// (preferred, valid) seconds left at `now`; u32::MAX stays infinite.
    pub fn left(&self, now: Instant) -> (u32, u32) {
        let f = |s: u32| match at(self.acquired, s) {
            None => wire::INFINITY,
            Some(t) => t.saturating_duration_since(now).as_secs().min(u64::from(u32::MAX - 1)) as u32,
        };
        (f(self.preferred), f(self.valid))
    }
    fn expired(&self, now: Instant) -> bool {
        self.valid_until().is_some_and(|t| now >= t)
    }
}

/// What the server gave us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    /// The server's DUID.
    pub server: Vec<u8>,
    /// Delegated prefixes, newest first.
    pub prefixes: Vec<Lease6>,
    /// IA_NA addresses (length 128).
    pub addrs: Vec<Lease6>,
    pub dns: Vec<Ipv6Addr>,
    pub domains: Vec<String>,
    /// Seconds after `renewed`; u32::MAX = never.
    pub t1: u32,
    pub t2: u32,
    pub renewed: Instant,
}

impl Binding {
    pub fn renew_at(&self) -> Option<Instant> {
        at(self.renewed, self.t1)
    }
    pub fn rebind_at(&self) -> Option<Instant> {
        at(self.renewed, self.t2)
    }
    /// When the last lease expires (None: one is infinite).
    pub fn expires_at(&self) -> Option<Instant> {
        let all: Vec<Option<Instant>> = self.prefixes.iter().chain(&self.addrs).map(Lease6::valid_until).collect();
        if all.iter().any(Option::is_none) { None } else { all.into_iter().flatten().max() }
    }
    fn next_expiry(&self) -> Option<Instant> {
        self.prefixes.iter().chain(&self.addrs).filter_map(Lease6::valid_until).min()
    }
    pub fn is_empty(&self) -> bool {
        self.prefixes.is_empty() && self.addrs.is_empty()
    }
    fn drop_expired(&mut self, now: Instant) -> bool {
        let n = self.prefixes.len() + self.addrs.len();
        self.prefixes.retain(|l| !l.expired(now));
        self.addrs.retain(|l| !l.expired(now));
        n != self.prefixes.len() + self.addrs.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Waiting (the random delay before the first Solicit, or a pause after a failure).
    Init,
    Soliciting,
    Requesting,
    Bound,
    Renewing,
    Rebinding,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Init => "init",
            State::Soliciting => "soliciting",
            State::Requesting => "requesting",
            State::Bound => "bound",
            State::Renewing => "renewing",
            State::Rebinding => "rebinding",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// A message for All_DHCP_Relay_Agents_and_Servers (ff02::1:2 port 547).
    Send { packet: Vec<u8>, kind: u8 },
    /// New or updated leases (compare with the previous binding: prefixes may have changed).
    Bound { binding: Binding, took: Duration, renewed: bool },
    /// Every lease is gone (expired or refused): remove them now.
    Lost { reason: String },
}

pub struct Client {
    duid: Vec<u8>,
    iaid: u32,
    opts: Options,
    state: State,
    xid: [u8; 3],
    rt: Duration,
    count: u32,
    next: Option<Instant>,
    exchange_start: Instant,
    acquire_start: Instant,
    /// The Advertise we are requesting (or the server whose Reply said NoBinding).
    offer: Option<ServerMsg>,
    binding: Option<Binding>,
    sol_max_rt: Duration,
    /// Consecutive Solicit rounds that ended without leases (paces the restarts).
    failures: u32,
    rng: u64,
}

impl Client {
    pub fn new(duid: Vec<u8>, iaid: u32, opts: Options, seed: u64, now: Instant) -> Client {
        Client {
            duid,
            iaid,
            opts,
            state: State::Init,
            xid: [0; 3],
            rt: SOL_TIMEOUT,
            count: 0,
            next: None,
            exchange_start: now,
            acquire_start: now,
            offer: None,
            binding: None,
            sol_max_rt: SOL_MAX_RT,
            failures: 0,
            rng: seed | 1,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }
    #[cfg(test)]
    pub fn binding(&self) -> Option<&Binding> {
        self.binding.as_ref()
    }
    pub fn next_deadline(&self) -> Option<Instant> {
        let exp = self.binding.as_ref().and_then(Binding::next_expiry);
        match (self.next, exp) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn rand(&mut self) -> u64 {
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// `d` scaled by RAND in [-0.1, 0.1] (RFC 8415 15); `positive` keeps it above `d`.
    fn jitter(&mut self, d: Duration, positive: bool) -> Duration {
        let ms = d.as_millis() as i64;
        let k = if positive { (self.rand() % 1000) as i64 + 1 } else { (self.rand() % 2001) as i64 - 1000 };
        Duration::from_millis((ms + ms * k / 10_000).max(1) as u64)
    }

    fn first_rt(&mut self, irt: Duration, positive: bool) -> Duration {
        self.jitter(irt, positive)
    }

    fn next_rt(&mut self, mrt: Duration) -> Duration {
        let prev = self.rt;
        let mut rt = prev * 2 + self.jitter(prev, false) - prev;
        if rt > mrt {
            rt = self.jitter(mrt, false);
        }
        rt
    }

    fn new_exchange(&mut self, now: Instant) {
        let r = self.rand();
        self.xid = [(r >> 16) as u8, (r >> 8) as u8, r as u8];
        self.count = 0;
        self.exchange_start = now;
    }

    fn message(&self, t: u8, now: Instant, server: Option<Vec<u8>>, with_leases: bool) -> Action {
        let elapsed = now.saturating_duration_since(self.exchange_start).as_millis() / 10;
        let held = |v: &[Lease6]| v.iter().map(|l| (l.addr, l.len)).collect::<Vec<_>>();
        let (prefixes, addrs) = match (&self.binding, &self.offer, with_leases) {
            (_, Some(o), false) if t == msg::REQUEST => (
                o.ia_pd.iter().filter(|i| i.iaid == self.iaid).flat_map(|i| usable(i, true)).map(|l| (l.addr, l.len)).collect(),
                o.ia_na.iter().filter(|i| i.iaid == self.iaid).flat_map(|i| usable(i, false)).map(|l| (l.addr, l.len)).collect(),
            ),
            (Some(b), _, true) => (held(&b.prefixes), held(&b.addrs)),
            _ => (vec![], vec![]),
        };
        let in_binding = |pd: bool| self.binding.as_ref().is_some_and(|b| if pd { !b.prefixes.is_empty() } else { !b.addrs.is_empty() });
        // Solicit asks for what is configured; Request for what was offered; Renew/Rebind/Release
        // for what we hold.
        let want_pd = match t {
            msg::SOLICIT => self.opts.pd,
            msg::REQUEST => !prefixes.is_empty() || (self.opts.pd && addrs.is_empty()),
            _ => in_binding(true),
        };
        let want_na = match t {
            msg::SOLICIT => self.opts.na,
            msg::REQUEST => !addrs.is_empty(),
            _ => in_binding(false),
        };
        let packet = wire::encode(&ClientMsg {
            msg_type: t,
            xid: self.xid,
            duid: self.duid.clone(),
            server_id: server,
            elapsed_cs: elapsed.min(0xffff) as u16,
            ia_na: want_na.then_some((self.iaid, addrs.into_iter().map(|(a, _)| a).collect())),
            ia_pd: want_pd.then_some((self.iaid, prefixes, self.opts.hint_len)),
            rapid_commit: t == msg::SOLICIT && self.opts.rapid_commit,
        });
        Action::Send { packet, kind: t }
    }

    /// Begin: Rebind with a binding we still hold (a restart, or the link came back), else
    /// Solicit after the RFC's random delay.
    pub fn start(&mut self, now: Instant, hint: Option<Binding>) -> Vec<Action> {
        self.acquire_start = now;
        self.offer = None;
        self.failures = 0;
        self.binding = hint.map(|mut b| {
            b.drop_expired(now);
            b
        });
        if self.binding.as_ref().is_some_and(|b| !b.is_empty()) {
            return self.rebind(now);
        }
        self.binding = None;
        self.state = State::Init;
        let d = Duration::from_millis(self.rand() % (SOL_MAX_DELAY.as_millis() as u64 + 1));
        self.next = Some(now + d);
        vec![]
    }

    fn solicit(&mut self, now: Instant) -> Vec<Action> {
        self.state = State::Soliciting;
        self.offer = None;
        self.new_exchange(now);
        self.rt = self.first_rt(SOL_TIMEOUT, true);
        self.next = Some(now + self.rt);
        vec![self.message(msg::SOLICIT, now, None, false)]
    }

    fn request(&mut self, now: Instant, offer: ServerMsg) -> Vec<Action> {
        self.state = State::Requesting;
        let server = offer.server_id.clone();
        self.offer = Some(offer);
        self.new_exchange(now);
        self.rt = self.first_rt(REQ_TIMEOUT, false);
        self.next = Some(now + self.rt);
        vec![self.message(msg::REQUEST, now, server, false)]
    }

    fn rebind(&mut self, now: Instant) -> Vec<Action> {
        self.state = State::Rebinding;
        self.new_exchange(now);
        self.rt = self.first_rt(REB_TIMEOUT, false);
        let end = self.binding.as_ref().and_then(Binding::expires_at);
        self.next = Some(end.map_or(now + self.rt, |e| (now + self.rt).min(e)));
        vec![self.message(msg::REBIND, now, None, true)]
    }

    /// No leases after a Solicit round: pause (growing up to SOL_MAX_RT), then Solicit again.
    fn pause(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        self.state = State::Init;
        self.offer = None;
        let base = SOL_TIMEOUT * 2u32.saturating_pow(self.failures.min(12));
        let d = self.jitter(base.min(self.sol_max_rt), true);
        self.next = Some(now + d);
    }

    fn lost(&mut self, now: Instant, reason: String) -> Vec<Action> {
        self.binding = None;
        self.acquire_start = now;
        let mut v = vec![Action::Lost { reason }];
        v.extend(self.solicit(now));
        v
    }

    pub fn on_timer(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(b) = &mut self.binding {
            if b.drop_expired(now) {
                if b.is_empty() {
                    return self.lost(now, "every delegated prefix and address expired".into());
                }
                let b = b.clone();
                out.push(Action::Bound { binding: b, took: Duration::ZERO, renewed: true });
            }
        }
        if self.next.is_none_or(|n| now < n) {
            return out;
        }
        match self.state {
            State::Init => out.extend(self.solicit(now)),
            State::Soliciting => {
                self.rt = self.next_rt(self.sol_max_rt);
                self.next = Some(now + self.rt);
                out.push(self.message(msg::SOLICIT, now, None, false));
            }
            State::Requesting => {
                self.count += 1;
                if self.count >= REQ_MAX_RC {
                    out.extend(self.solicit(now));
                } else {
                    self.rt = self.next_rt(REQ_MAX_RT);
                    self.next = Some(now + self.rt);
                    let server = self.offer.as_ref().and_then(|o| o.server_id.clone());
                    out.push(self.message(msg::REQUEST, now, server, false));
                }
            }
            State::Bound | State::Renewing => {
                let Some(b) = self.binding.clone() else {
                    out.extend(self.solicit(now));
                    return out;
                };
                if b.rebind_at().is_some_and(|t2| now >= t2) {
                    out.extend(self.rebind(now));
                    return out;
                }
                if self.state == State::Bound {
                    self.state = State::Renewing;
                    self.new_exchange(now);
                    self.rt = self.first_rt(REN_TIMEOUT, false);
                } else {
                    self.rt = self.next_rt(REN_MAX_RT);
                }
                let next = now + self.rt;
                self.next = Some(b.rebind_at().map_or(next, |t2| next.min(t2)));
                out.push(self.message(msg::RENEW, now, Some(b.server.clone()), true));
            }
            State::Rebinding => {
                self.rt = self.next_rt(REB_MAX_RT);
                let next = now + self.rt;
                let end = self.binding.as_ref().and_then(Binding::expires_at);
                self.next = Some(end.map_or(next, |e| next.min(e)));
                out.push(self.message(msg::REBIND, now, None, true));
            }
        }
        out
    }

    /// A message from a server (already received on port 546 of the WAN interface).
    pub fn on_message(&mut self, now: Instant, m: &ServerMsg) -> Vec<Action> {
        if m.xid != self.xid || m.client_id.as_deref() != Some(&self.duid[..]) || m.server_id.is_none() {
            return vec![];
        }
        if let Some(s) = m.sol_max_rt.filter(|s| (60..=86_400).contains(s)) {
            self.sol_max_rt = Duration::from_secs(u64::from(s));
        }
        match (self.state, m.msg_type) {
            (State::Soliciting, msg::ADVERTISE) => {
                if m.status.as_ref().is_some_and(|(c, _)| *c != status::SUCCESS) || !self.offers_something(m) {
                    return vec![];
                }
                self.request(now, m.clone())
            }
            (State::Soliciting, msg::REPLY) if m.rapid_commit && self.opts.rapid_commit => self.fresh_reply(now, m),
            (State::Requesting, msg::REPLY) => match m.status.as_ref().map(|(c, _)| *c) {
                Some(status::NOT_ON_LINK) => self.solicit(now),
                Some(c) if c != status::SUCCESS => vec![], // UnspecFail, UseMulticast: keep retransmitting
                _ => self.fresh_reply(now, m),
            },
            (State::Renewing | State::Rebinding, msg::REPLY) => {
                if m.status.as_ref().is_some_and(|(c, _)| *c != status::SUCCESS) {
                    return vec![];
                }
                self.update_reply(now, m)
            }
            _ => vec![],
        }
    }

    fn ours<'a>(&self, ias: &'a [Ia]) -> impl Iterator<Item = &'a Ia> + 'a {
        let iaid = self.iaid;
        ias.iter().filter(move |i| i.iaid == iaid && !(i.t1 > 0 && i.t2 > 0 && i.t1 > i.t2))
    }

    fn offers_something(&self, m: &ServerMsg) -> bool {
        (self.opts.pd && self.ours(&m.ia_pd).any(|i| !usable(i, true).is_empty()))
            || (self.opts.na && self.ours(&m.ia_na).any(|i| !usable(i, false).is_empty()))
    }

    /// T1/T2 for the binding: the server's (smallest over our IAs), or 0.5 and 0.8 of the
    /// shortest preferred lifetime when the server leaves them to us (RFC 8415 21.4).
    fn timers(&self, m: &ServerMsg, b: &Binding) -> (u32, u32) {
        let ias: Vec<&Ia> = self.ours(&m.ia_pd).chain(self.ours(&m.ia_na)).filter(|i| i.status == status::SUCCESS).collect();
        let t1 = ias.iter().map(|i| i.t1).filter(|&t| t > 0).min();
        let t2 = ias.iter().map(|i| i.t2).filter(|&t| t > 0).min();
        let pl = b.prefixes.iter().chain(&b.addrs).map(|l| l.preferred).min().unwrap_or(wire::INFINITY);
        let auto = |f: u64| if pl == wire::INFINITY { wire::INFINITY } else { (u64::from(pl) * f / 10) as u32 };
        let t1 = t1.unwrap_or_else(|| auto(5));
        let t2 = t2.unwrap_or_else(|| auto(8)).max(t1);
        if t1 == wire::INFINITY { (t1, t2) } else { (t1.max(MIN_T1), t2.max(t1.max(MIN_T1))) }
    }

    /// Reply to a Request (or a Rapid Commit Solicit): the binding is what it contains.
    fn fresh_reply(&mut self, now: Instant, m: &ServerMsg) -> Vec<Action> {
        let mut b = Binding {
            server: m.server_id.clone().unwrap_or_default(),
            prefixes: if self.opts.pd { self.ours(&m.ia_pd).flat_map(|i| usable(i, true)).map(|l| lease(l, now)).collect() } else { vec![] },
            addrs: if self.opts.na { self.ours(&m.ia_na).flat_map(|i| usable(i, false)).map(|l| lease(l, now)).collect() } else { vec![] },
            dns: m.dns.clone(),
            domains: m.domains.clone(),
            t1: 0,
            t2: 0,
            renewed: now,
        };
        b.prefixes.retain(|l| l.valid > 0);
        b.addrs.retain(|l| l.valid > 0);
        if b.is_empty() {
            self.pause(now);
            return vec![];
        }
        (b.t1, b.t2) = self.timers(m, &b);
        self.bind(now, b, false)
    }

    /// Reply to Renew/Rebind: RFC 8415 18.2.10.1 - add new leases, update known ones, drop those
    /// with a valid lifetime of 0, keep the ones not mentioned. NoBinding means: Request them.
    fn update_reply(&mut self, now: Instant, m: &ServerMsg) -> Vec<Action> {
        let Some(mut b) = self.binding.clone() else { return vec![] };
        let no_binding = self.ours(&m.ia_pd).chain(self.ours(&m.ia_na)).any(|i| i.status == status::NO_BINDING);
        if no_binding {
            let mut offer = m.clone();
            // ask again for what we hold
            offer.ia_pd = vec![Ia { iaid: self.iaid, t1: 0, t2: 0, status: 0, leases: b.prefixes.iter().map(as_ia).collect() }];
            offer.ia_na = vec![Ia { iaid: self.iaid, t1: 0, t2: 0, status: 0, leases: b.addrs.iter().map(as_ia).collect() }];
            return self.request(now, offer);
        }
        let merge = |held: &mut Vec<Lease6>, ias: Vec<&Ia>, pd: bool| {
            for ia in ias.iter().filter(|i| i.status == status::SUCCESS) {
                for l in &ia.leases {
                    if l.status != status::SUCCESS || l.preferred > l.valid || (pd && !(1..=64).contains(&l.len)) {
                        continue;
                    }
                    held.retain(|h| !(h.addr == l.addr && h.len == l.len));
                    if l.valid > 0 {
                        held.insert(0, lease(l, now));
                    }
                }
            }
        };
        merge(&mut b.prefixes, self.ours(&m.ia_pd).collect(), true);
        merge(&mut b.addrs, self.ours(&m.ia_na).collect(), false);
        if b.is_empty() {
            return self.lost(now, "the server withdrew every prefix and address".into());
        }
        b.server = m.server_id.clone().unwrap_or(b.server);
        if !m.dns.is_empty() {
            b.dns = m.dns.clone();
        }
        if !m.domains.is_empty() {
            b.domains = m.domains.clone();
        }
        b.renewed = now;
        (b.t1, b.t2) = self.timers(m, &b);
        self.bind(now, b, true)
    }

    fn bind(&mut self, now: Instant, b: Binding, renewed: bool) -> Vec<Action> {
        self.state = State::Bound;
        self.offer = None;
        self.failures = 0;
        self.next = b.renew_at();
        self.binding = Some(b.clone());
        vec![Action::Bound { binding: b, took: now.saturating_duration_since(self.acquire_start), renewed }]
    }

    /// Release for what we hold (sent once: the daemon is stopping), then forget it.
    pub fn release(&mut self, now: Instant) -> Option<Action> {
        let b = self.binding.clone()?;
        self.new_exchange(now);
        let a = self.message(msg::RELEASE, now, Some(b.server.clone()), true);
        self.binding = None;
        self.state = State::Init;
        self.next = None;
        Some(a)
    }
}

/// The leases of an IA we may use: no error status, preferred <= valid, prefixes /1../64.
fn usable(ia: &Ia, pd: bool) -> Vec<&wire::IaLease> {
    if ia.status != status::SUCCESS {
        return vec![];
    }
    ia.leases
        .iter()
        .filter(|l| l.status == status::SUCCESS && l.preferred <= l.valid && l.valid > 0 && (!pd || (1..=64).contains(&l.len)))
        .collect()
}

fn lease(l: &wire::IaLease, now: Instant) -> Lease6 {
    Lease6 { addr: l.addr, len: l.len, preferred: l.preferred, valid: l.valid, acquired: now }
}

/// A lease we hold, as if offered (for a Request after NoBinding; lifetimes are sent as 0).
fn as_ia(l: &Lease6) -> wire::IaLease {
    wire::IaLease { addr: l.addr, len: l.len, preferred: l.preferred.min(l.valid.max(1)), valid: l.valid.max(1), status: 0 }
}

/// A stable IAID for a WAN: FNV-1a of its name (the WAN's position may change, its name not).
pub fn iaid(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193))
}

/// DUID-LLT (RFC 8415 11.2): type 1, hardware type 1 (Ethernet), seconds since 2000-01-01 UTC,
/// the link-layer address. Generated once and kept, so the delegated prefix survives reboots
/// even if the interface's MAC does not.
pub fn duid_llt(mac: [u8; 6], unix_secs: u64) -> Vec<u8> {
    let t = unix_secs.saturating_sub(946_684_800) as u32;
    let mut v = vec![0, 1, 0, 1];
    v.extend_from_slice(&t.to_be_bytes());
    v.extend_from_slice(&mac);
    v
}

#[cfg(test)]
mod tests {
    use super::super::wire::tests::Srv;
    use super::super::wire::{opt, parse};
    use super::*;

    const DUID: [u8; 14] = [0, 1, 0, 1, 0x2a, 0xbc, 0xde, 0xf0, 2, 0x55, 0x4e, 0x4f, 0x51, 1];
    const SRV: [u8; 10] = [0, 3, 0, 1, 2, 0, 0, 0, 0, 1];
    const IAID: u32 = 77;
    const PD: Options = Options { pd: true, hint_len: 60, na: false, rapid_commit: false };

    fn sent(a: &[Action]) -> (u8, ServerMsg, Vec<u8>) {
        match a.iter().find(|a| matches!(a, Action::Send { .. })) {
            Some(Action::Send { packet, kind }) => {
                // our own message parses with the server-side parser too (same option layout)
                let m = parse(packet).unwrap();
                (*kind, m, packet.clone())
            }
            _ => panic!("nothing sent in {a:?}"),
        }
    }

    fn has_opt(p: &[u8], code: u16) -> bool {
        let mut b = &p[4..];
        while b.len() >= 4 {
            let c = u16::from_be_bytes([b[0], b[1]]);
            let l = usize::from(u16::from_be_bytes([b[2], b[3]]));
            if c == code {
                return true;
            }
            b = &b[4 + l..];
        }
        false
    }

    fn client(opts: Options, t0: Instant) -> Client {
        Client::new(DUID.to_vec(), IAID, opts, 42, t0)
    }

    /// Solicit -> Advertise -> Request -> Reply; returns the time of the Reply.
    fn bound(c: &mut Client, t0: Instant, prefix: &str, t1: u32, t2: u32, pl: u32, vl: u32) -> Instant {
        assert!(c.start(t0, None).is_empty(), "first Solicit is delayed");
        let d = c.next_deadline().unwrap();
        assert!(d - t0 <= SOL_MAX_DELAY);
        let (k, m, p) = sent(&c.on_timer(d));
        assert_eq!(k, msg::SOLICIT);
        assert!(has_opt(&p, opt::IA_PD) && !has_opt(&p, opt::IA_NA) && !has_opt(&p, opt::SERVERID));
        assert_eq!(m.ia_pd[0].leases[0].len, 60, "prefix length hint");
        let adv = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, t1, t2, &[(prefix, 56, pl, vl)], None).msg();
        let (k, req, p) = sent(&c.on_message(d, &adv));
        assert_eq!(k, msg::REQUEST);
        assert!(has_opt(&p, opt::SERVERID));
        assert_eq!(req.server_id.as_deref(), Some(&SRV[..]));
        assert_eq!(req.ia_pd[0].leases[0].addr, prefix.parse::<Ipv6Addr>().unwrap(), "requests the offered prefix");
        assert_ne!(req.xid, m.xid, "a Request is a new transaction");
        let at = d + Duration::from_millis(20);
        let rep = Srv::new(msg::REPLY, req.xid).ids(&DUID, &SRV).pd(IAID, t1, t2, &[(prefix, 56, pl, vl)], None).dns(&["2001:db8::53"]).msg();
        match &c.on_message(at, &rep)[..] {
            [Action::Bound { binding, renewed: false, .. }] => {
                assert_eq!(binding.prefixes[0].addr, prefix.parse::<Ipv6Addr>().unwrap());
                assert_eq!(binding.dns, vec!["2001:db8::53".parse::<Ipv6Addr>().unwrap()]);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(c.state(), State::Bound);
        at
    }

    #[test]
    fn solicit_advertise_request_reply() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        let at = bound(&mut c, t0, "2001:db8:1::", 1800, 2880, 3600, 7200);
        let b = c.binding().unwrap();
        assert_eq!((b.t1, b.t2), (1800, 2880));
        assert_eq!(c.next_deadline(), Some(at + Duration::from_secs(1800)));
        assert_eq!(b.prefixes[0].left(at + Duration::from_secs(600)), (3000, 6600));
    }

    #[test]
    fn foreign_and_malformed_replies_are_ignored() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        c.start(t0, None);
        let d = c.next_deadline().unwrap();
        let (_, m, _) = sent(&c.on_timer(d));
        let ok = |xid| Srv::new(msg::ADVERTISE, xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[("2001:db8::", 56, 10, 20)], None);
        assert!(c.on_message(d, &ok([9, 9, 9]).msg()).is_empty(), "other transaction");
        assert!(c.on_message(d, &Srv::new(msg::ADVERTISE, m.xid).ids(&[1, 2, 3], &SRV).msg()).is_empty(), "other client");
        assert!(c.on_message(d, &Srv::new(msg::ADVERTISE, m.xid).opt(opt::CLIENTID, &DUID).msg()).is_empty(), "no server id");
        let other_iaid = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID + 1, 0, 0, &[("2001:db8::", 56, 10, 20)], None);
        assert!(c.on_message(d, &other_iaid.msg()).is_empty(), "not our IA");
        let none = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[], Some(status::NO_PREFIX_AVAIL));
        assert!(c.on_message(d, &none.msg()).is_empty(), "NoPrefixAvail: keep soliciting");
        let bad_timers = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, 100, 50, &[("2001:db8::", 56, 10, 20)], None);
        assert!(c.on_message(d, &bad_timers.msg()).is_empty(), "T1 > T2: IA discarded");
        let bad_life = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[("2001:db8::", 56, 30, 20)], None);
        assert!(c.on_message(d, &bad_life.msg()).is_empty(), "preferred > valid: prefix discarded");
        let too_long = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[("2001:db8::", 80, 10, 20)], None);
        assert!(c.on_message(d, &too_long.msg()).is_empty(), "a /80 is no use for LANs");
        assert!(c.on_message(d, &Srv::new(msg::REPLY, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[("2001:db8::", 56, 10, 20)], None).msg()).is_empty(), "Reply without Rapid Commit while soliciting");
        assert_eq!(c.state(), State::Soliciting);
        assert_eq!(sent(&c.on_message(d, &ok(m.xid).msg())).0, msg::REQUEST);
    }

    #[test]
    fn solicit_backoff_follows_rfc_8415() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        c.start(t0, None);
        let mut now = c.next_deadline().unwrap();
        let mut gaps = Vec::new();
        for _ in 0..16 {
            assert_eq!(sent(&c.on_timer(now)).0, msg::SOLICIT);
            let n = c.next_deadline().unwrap();
            gaps.push((n - now).as_secs_f64());
            now = n;
        }
        assert!(gaps[0] > 1.0 && gaps[0] <= 1.1, "first RT is above IRT: {}", gaps[0]);
        for w in gaps.windows(2).take(10) {
            assert!(w[1] >= w[0] * 1.8 - 0.01 && w[1] <= w[0] * 2.2 + 0.01, "doubling: {gaps:?}");
        }
        assert!(gaps.iter().all(|g| *g <= 3600.0 * 1.1), "capped at SOL_MAX_RT");
        assert!(*gaps.last().unwrap() >= 3600.0 * 0.9);
    }

    #[test]
    fn rapid_commit_reply_binds_at_once() {
        let t0 = Instant::now();
        let mut c = client(Options { rapid_commit: true, ..PD }, t0);
        c.start(t0, None);
        let d = c.next_deadline().unwrap();
        let (_, m, p) = sent(&c.on_timer(d));
        assert!(has_opt(&p, opt::RAPID_COMMIT));
        let rep = Srv::new(msg::REPLY, m.xid).ids(&DUID, &SRV).opt(opt::RAPID_COMMIT, &[]).pd(IAID, 0, 0, &[("2001:db8:5::", 48, 1000, 2000)], None);
        assert!(matches!(&c.on_message(d, &rep.msg())[..], [Action::Bound { .. }]));
        let b = c.binding().unwrap();
        assert_eq!((b.t1, b.t2), (500, 800), "T1/T2 from the shortest preferred lifetime");
    }

    #[test]
    fn renew_then_rebind_then_expiry() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        let at = bound(&mut c, t0, "2001:db8:1::", 100, 160, 200, 300);
        let t1 = at + Duration::from_secs(100);
        let (k, m, p) = sent(&c.on_timer(t1));
        assert_eq!(k, msg::RENEW);
        assert!(has_opt(&p, opt::SERVERID), "Renew names the server");
        assert_eq!(m.ia_pd[0].leases[0].addr, "2001:db8:1::".parse::<Ipv6Addr>().unwrap());
        assert_eq!(c.state(), State::Renewing);
        let n = c.next_deadline().unwrap();
        assert!(n - t1 >= Duration::from_secs(9) && n - t1 <= Duration::from_secs(11), "REN_TIMEOUT");
        let (k, _, _) = sent(&c.on_timer(n));
        assert_eq!(k, msg::RENEW);
        let t2 = at + Duration::from_secs(160);
        let (k, _, p) = sent(&c.on_timer(t2));
        assert_eq!(k, msg::REBIND);
        assert!(!has_opt(&p, opt::SERVERID), "Rebind asks any server");
        assert_eq!(c.state(), State::Rebinding);
        // retransmissions never go past the end of the leases
        assert!(c.next_deadline().unwrap() <= at + Duration::from_secs(300));
        let exp = at + Duration::from_secs(300);
        let a = c.on_timer(exp);
        assert!(matches!(&a[0], Action::Lost { .. }), "{a:?}");
        assert_eq!(sent(&a).0, msg::SOLICIT);
        assert!(c.binding().is_none());
    }

    #[test]
    fn renew_reply_updates_and_detects_a_prefix_change() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        let at = bound(&mut c, t0, "2001:db8:1::", 100, 160, 200, 300);
        let t1 = at + Duration::from_secs(100);
        let (_, m, _) = sent(&c.on_timer(t1));
        // the server moves us: old prefix withdrawn (valid 0), a new one added
        let rep = Srv::new(msg::REPLY, m.xid)
            .ids(&DUID, &SRV)
            .pd(IAID, 100, 160, &[("2001:db8:1::", 56, 0, 0), ("2001:db8:2::", 56, 200, 300)], None)
            .msg();
        match &c.on_message(t1, &rep)[..] {
            [Action::Bound { binding, renewed: true, .. }] => {
                let p: Vec<String> = binding.prefixes.iter().map(|l| format!("{}/{}", l.addr, l.len)).collect();
                assert_eq!(p, ["2001:db8:2::/56"]);
            }
            other => panic!("{other:?}"),
        }
        // a Reply that leaves a prefix out keeps it until it expires (18.2.10.1)
        let t1b = t1 + Duration::from_secs(100);
        let (_, m, _) = sent(&c.on_timer(t1b));
        let rep = Srv::new(msg::REPLY, m.xid).ids(&DUID, &SRV).pd(IAID, 100, 160, &[("2001:db8:3::", 56, 200, 300)], None).msg();
        match &c.on_message(t1b, &rep)[..] {
            [Action::Bound { binding, .. }] => {
                let p: Vec<String> = binding.prefixes.iter().map(|l| l.addr.to_string()).collect();
                assert_eq!(p, ["2001:db8:3::", "2001:db8:2::"], "newest first, old one kept");
            }
            other => panic!("{other:?}"),
        }
        // ... and it then expires on its own
        let a = c.on_timer(t1 + Duration::from_secs(300));
        match &a[..] {
            [Action::Bound { binding, .. }, ..] => assert_eq!(binding.prefixes.len(), 1),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn withdrawal_by_zero_lifetimes_is_lost() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        let at = bound(&mut c, t0, "2001:db8:1::", 4, 6, 15, 20);
        let t1 = at + Duration::from_secs(4);
        let (k, m, _) = sent(&c.on_timer(t1));
        assert_eq!(k, msg::RENEW);
        let rep = Srv::new(msg::REPLY, m.xid).ids(&DUID, &SRV).pd(IAID, 4, 6, &[("2001:db8:1::", 56, 0, 0)], None).msg();
        let a = c.on_message(t1, &rep);
        assert!(matches!(&a[0], Action::Lost { .. }), "{a:?}");
        assert_eq!(sent(&a).0, msg::SOLICIT);
    }

    #[test]
    fn no_binding_in_renew_reply_sends_request() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        let at = bound(&mut c, t0, "2001:db8:1::", 100, 160, 200, 300);
        let t1 = at + Duration::from_secs(100);
        let (_, m, _) = sent(&c.on_timer(t1));
        let rep = Srv::new(msg::REPLY, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[], Some(status::NO_BINDING)).msg();
        let (k, req, p) = sent(&c.on_message(t1, &rep));
        assert_eq!(k, msg::REQUEST);
        assert!(has_opt(&p, opt::SERVERID));
        assert_eq!(req.ia_pd[0].leases[0].addr, "2001:db8:1::".parse::<Ipv6Addr>().unwrap());
        assert_eq!(c.state(), State::Requesting);
    }

    #[test]
    fn request_gives_up_after_ten_and_empty_reply_pauses() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        c.start(t0, None);
        let d = c.next_deadline().unwrap();
        let (_, m, _) = sent(&c.on_timer(d));
        let adv = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[("2001:db8::", 56, 10, 20)], None).msg();
        let (_, req, _) = sent(&c.on_message(d, &adv));
        // an empty Reply (NoPrefixAvail): pause, then Solicit again
        let empty = Srv::new(msg::REPLY, req.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[], Some(status::NO_PREFIX_AVAIL)).msg();
        assert!(c.on_message(d, &empty).is_empty());
        assert_eq!(c.state(), State::Init);
        let n = c.next_deadline().unwrap();
        assert!(n - d >= Duration::from_secs(2));
        let (k, m, _) = sent(&c.on_timer(n));
        assert_eq!(k, msg::SOLICIT);
        // unanswered Requests: 10 transmissions, then Solicit
        let adv = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).pd(IAID, 0, 0, &[("2001:db8::", 56, 10, 20)], None).msg();
        sent(&c.on_message(n, &adv));
        let mut kinds = Vec::new();
        for _ in 0..10 {
            let t = c.next_deadline().unwrap();
            kinds.push(sent(&c.on_timer(t)).0);
        }
        assert_eq!(kinds.iter().filter(|k| **k == msg::REQUEST).count(), 9);
        assert_eq!(*kinds.last().unwrap(), msg::SOLICIT);
    }

    #[test]
    fn restart_with_a_saved_binding_rebinds() {
        let t0 = Instant::now();
        let mut c = client(PD, t0);
        bound(&mut c, t0, "2001:db8:1::", 100, 160, 200, 300);
        let saved = c.binding().cloned().unwrap();
        let later = t0 + Duration::from_secs(50);
        let mut c2 = client(PD, later);
        let (k, m, p) = sent(&c2.start(later, Some(saved.clone())));
        assert_eq!(k, msg::REBIND);
        assert!(!has_opt(&p, opt::SERVERID));
        assert_eq!(m.ia_pd[0].leases[0].addr, "2001:db8:1::".parse::<Ipv6Addr>().unwrap());
        let rep = Srv::new(msg::REPLY, m.xid).ids(&DUID, &SRV).pd(IAID, 100, 160, &[("2001:db8:1::", 56, 200, 300)], None).msg();
        assert!(matches!(&c2.on_message(later, &rep)[..], [Action::Bound { renewed: true, .. }]));
        // an expired saved binding starts from scratch
        let mut c3 = client(PD, t0);
        assert!(c3.start(t0 + Duration::from_secs(400), Some(saved)).is_empty());
        assert_eq!(c3.state(), State::Init);
    }

    #[test]
    fn ia_na_and_pd_together() {
        let t0 = Instant::now();
        let mut c = client(Options { na: true, ..PD }, t0);
        c.start(t0, None);
        let d = c.next_deadline().unwrap();
        let (_, m, p) = sent(&c.on_timer(d));
        assert!(has_opt(&p, opt::IA_NA) && has_opt(&p, opt::IA_PD));
        // only an address is available: still worth taking
        let adv = Srv::new(msg::ADVERTISE, m.xid).ids(&DUID, &SRV).na(IAID, 0, 0, &[("2001:db8::77", 300, 600)], None).pd(IAID, 0, 0, &[], Some(status::NO_PREFIX_AVAIL)).msg();
        let (_, req, p) = sent(&c.on_message(d, &adv));
        assert!(has_opt(&p, opt::IA_NA));
        assert_eq!(req.ia_na[0].leases[0].addr, "2001:db8::77".parse::<Ipv6Addr>().unwrap());
        let rep = Srv::new(msg::REPLY, req.xid).ids(&DUID, &SRV).na(IAID, 0, 0, &[("2001:db8::77", 300, 600)], None).msg();
        match &c.on_message(d, &rep)[..] {
            [Action::Bound { binding, .. }] => assert_eq!((binding.addrs.len(), binding.prefixes.len(), binding.addrs[0].len), (1, 0, 128)),
            other => panic!("{other:?}"),
        }
        let rel = c.release(d).unwrap();
        let (k, m, p) = sent(std::slice::from_ref(&rel));
        assert_eq!(k, msg::RELEASE);
        assert!(has_opt(&p, opt::SERVERID));
        assert_eq!(m.ia_na[0].leases[0].addr, "2001:db8::77".parse::<Ipv6Addr>().unwrap());
        assert!(c.binding().is_none() && c.release(d).is_none());
    }

    #[test]
    fn ids() {
        assert_eq!(iaid("server"), iaid("server"));
        assert_ne!(iaid("server"), iaid("ethernet"));
        let d = duid_llt([2, 0x55, 0x4e, 0x4f, 0x51, 1], 946_684_800 + 0x2abc_def0);
        assert_eq!(d, DUID.to_vec());
        assert_eq!(&duid_llt([0; 6], 5)[4..8], &[0, 0, 0, 0], "a clock before 2000 gives time 0");
    }
}
