//! The DHCPv4 client state machine (RFC 2131 section 4.4), without I/O: the caller feeds it
//! replies and timer ticks with the current monotonic time and carries out the actions it returns.
//! Lease timers use `Instant` (monotonic), never the wall clock: the board has no RTC and the
//! time may jump when SNTP sets it.

use super::wire::{self, Reply, Request, msg};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

/// Transmissions in REQUESTING / INIT-REBOOT before falling back to a fresh DISCOVER.
const REQUEST_TRIES: u32 = 4;
const REBOOT_TRIES: u32 = 3;
/// RFC 2131 4.4.5: retransmit a RENEW/REBIND after half the remaining time, but not sooner than this.
const MIN_RENEW_RETRY: Duration = Duration::from_secs(60);
const DEFAULT_LEASE: u32 = 3600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub gateway: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub ntp: Vec<Ipv4Addr>,
    pub domain: Option<String>,
    pub mtu: Option<u16>,
    pub server: Ipv4Addr,
    /// Lease length in seconds; `u32::MAX` means infinite.
    pub secs: u32,
    pub t1: u32,
    pub t2: u32,
    pub acquired: Instant,
}

impl Lease {
    pub fn infinite(&self) -> bool {
        self.secs == u32::MAX
    }
    fn at(&self, s: u32) -> Option<Instant> {
        (!self.infinite()).then(|| self.acquired + Duration::from_secs(u64::from(s)))
    }
    pub fn renew_at(&self) -> Option<Instant> {
        self.at(self.t1)
    }
    pub fn rebind_at(&self) -> Option<Instant> {
        self.at(self.t2)
    }
    pub fn expires_at(&self) -> Option<Instant> {
        self.at(self.secs)
    }
    /// Time left; `None` for an infinite lease.
    pub fn left(&self, now: Instant) -> Option<Duration> {
        self.expires_at().map(|e| e.saturating_duration_since(now))
    }

    fn from_reply(r: &Reply, server: Ipv4Addr, now: Instant) -> Lease {
        let secs = r.lease.unwrap_or(DEFAULT_LEASE).max(1);
        let (t1, t2) = if secs == u32::MAX {
            (u32::MAX, u32::MAX)
        } else {
            let d1 = secs / 2;
            let d2 = (u64::from(secs) * 7 / 8) as u32;
            match (r.t1, r.t2) {
                (Some(a), Some(b)) if a < b && b < secs => (a, b),
                (Some(a), None) if a < d2 => (a, d2),
                (None, Some(b)) if d1 < b && b < secs => (d1, b),
                _ => (d1, d2),
            }
        };
        Lease {
            ip: r.yiaddr,
            prefix: r.prefix.unwrap_or(24),
            gateway: r.routers.first().copied(),
            dns: r.dns.clone(),
            ntp: r.ntp.clone(),
            domain: r.domain.clone(),
            mtu: r.mtu,
            server: r.server_id.unwrap_or(server),
            secs,
            t1,
            t2,
            acquired: now,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Init,
    Selecting,
    Requesting,
    InitReboot,
    Bound,
    Renewing,
    Rebinding,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            State::Init => "init",
            State::Selecting => "selecting",
            State::Requesting => "requesting",
            State::InitReboot => "init-reboot",
            State::Bound => "bound",
            State::Renewing => "renewing",
            State::Rebinding => "rebinding",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    Broadcast,
    Unicast(Ipv4Addr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `raw`: the interface has no usable address yet, so the packet goes out on the packet
    /// socket with source 0.0.0.0; otherwise a UDP socket bound to the interface sends it.
    Send {
        packet: Vec<u8>,
        dest: Dest,
        raw: bool,
        kind: u8,
    },
    /// A lease to configure (new, or renewed/rebound: compare `ip` with the previous one).
    Bound {
        lease: Lease,
        took: Duration,
        renewed: bool,
    },
    /// The address must be removed now.
    Lost { reason: String },
}

/// ciaddr, requested address (option 50) and server identifier (option 54) of one message.
#[derive(Clone, Copy)]
struct Fields {
    ciaddr: Ipv4Addr,
    requested: Option<Ipv4Addr>,
    server: Option<Ipv4Addr>,
}

const NONE: Fields = Fields {
    ciaddr: Ipv4Addr::UNSPECIFIED,
    requested: None,
    server: None,
};

pub struct Client {
    mac: [u8; 6],
    hostname: Option<String>,
    state: State,
    xid: u32,
    attempts: u32,
    next: Option<Instant>,
    exchange_start: Instant,
    acquire_start: Instant,
    /// (offered address, server id) while REQUESTING
    offer: Option<(Ipv4Addr, Ipv4Addr)>,
    lease: Option<Lease>,
    rng: u64,
}

impl Client {
    pub fn new(mac: [u8; 6], hostname: Option<String>, seed: u64, now: Instant) -> Client {
        Client {
            mac,
            hostname,
            state: State::Init,
            xid: 0,
            attempts: 0,
            next: Some(now),
            exchange_start: now,
            acquire_start: now,
            offer: None,
            lease: None,
            rng: seed | 1,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }
    #[cfg(test)]
    pub fn lease(&self) -> Option<&Lease> {
        self.lease.as_ref()
    }
    pub fn next_deadline(&self) -> Option<Instant> {
        self.next
    }
    /// True while the interface has no address of ours (packets must go out raw).
    pub fn needs_raw(&self) -> bool {
        matches!(
            self.state,
            State::Init | State::Selecting | State::Requesting | State::InitReboot
        )
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*: xids and jitter only need to be unpredictable enough to avoid collisions
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        self.rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 1, 2, 4, ... 64 s plus up to 0.5 s of jitter (RFC 2131 4.1 asks for exponential backoff).
    fn backoff(&mut self) -> Duration {
        let base = Duration::from_secs(1u64 << self.attempts.min(6));
        base + Duration::from_millis(self.rand() % 500)
    }

    fn new_xid(&mut self, now: Instant) {
        self.xid = self.rand() as u32;
        self.attempts = 0;
        self.exchange_start = now;
    }

    fn request(
        &self,
        t: u8,
        now: Instant,
        ciaddr: Ipv4Addr,
        requested: Option<Ipv4Addr>,
        server: Option<Ipv4Addr>,
    ) -> Vec<u8> {
        let secs = now
            .saturating_duration_since(self.exchange_start)
            .as_secs()
            .min(u64::from(u16::MAX)) as u16;
        wire::encode(&Request {
            msg_type: t,
            xid: self.xid,
            secs,
            mac: self.mac,
            ciaddr,
            requested,
            server_id: server,
            hostname: self.hostname.clone(),
            broadcast_flag: false, // the packet socket receives unicast replies to our MAC too
        })
    }

    fn send(&mut self, now: Instant, t: u8, dest: Dest, raw: bool, f: Fields) -> Action {
        let packet = self.request(t, now, f.ciaddr, f.requested, f.server);
        Action::Send {
            packet,
            dest,
            raw,
            kind: t,
        }
    }

    /// Begin acquiring: INIT-REBOOT if we know an address to ask for (a previous lease, or the
    /// address already on the interface), else a fresh DISCOVER.
    pub fn start(&mut self, now: Instant, hint: Option<Ipv4Addr>) -> Vec<Action> {
        self.acquire_start = now;
        self.lease = None;
        self.offer = None;
        match hint.filter(|h| !h.is_unspecified() && !h.is_broadcast()) {
            Some(h) => {
                self.state = State::InitReboot;
                self.new_xid(now);
                self.offer = Some((h, Ipv4Addr::UNSPECIFIED));
                let a = self.send(
                    now,
                    msg::REQUEST,
                    Dest::Broadcast,
                    true,
                    Fields {
                        ciaddr: Ipv4Addr::UNSPECIFIED,
                        requested: Some(h),
                        server: None,
                    },
                );
                self.next = Some(now + self.backoff());
                vec![a]
            }
            None => self.discover(now),
        }
    }

    fn discover(&mut self, now: Instant) -> Vec<Action> {
        self.state = State::Selecting;
        self.new_xid(now);
        self.offer = None;
        let a = self.send(now, msg::DISCOVER, Dest::Broadcast, true, NONE);
        self.next = Some(now + self.backoff());
        vec![a]
    }

    /// Timer expiry: retransmissions, T1 (renew), T2 (rebind) and lease expiry.
    pub fn on_timer(&mut self, now: Instant) -> Vec<Action> {
        if self.next.is_none_or(|n| now < n) {
            return vec![];
        }
        match self.state {
            State::Init => {
                self.acquire_start = now;
                self.discover(now)
            }
            State::Selecting => {
                self.attempts += 1;
                let a = self.send(now, msg::DISCOVER, Dest::Broadcast, true, NONE);
                self.next = Some(now + self.backoff());
                vec![a]
            }
            State::Requesting | State::InitReboot => {
                self.attempts += 1;
                let limit = if self.state == State::Requesting {
                    REQUEST_TRIES
                } else {
                    REBOOT_TRIES
                };
                if self.attempts >= limit {
                    return self.discover(now); // no answer: start over
                }
                let (ip, sid) = self
                    .offer
                    .unwrap_or((Ipv4Addr::UNSPECIFIED, Ipv4Addr::UNSPECIFIED));
                let sid = (self.state == State::Requesting).then_some(sid);
                let a = self.send(
                    now,
                    msg::REQUEST,
                    Dest::Broadcast,
                    true,
                    Fields {
                        ciaddr: Ipv4Addr::UNSPECIFIED,
                        requested: Some(ip),
                        server: sid,
                    },
                );
                self.next = Some(now + self.backoff());
                vec![a]
            }
            State::Bound | State::Renewing | State::Rebinding => self.lease_timer(now),
        }
    }

    fn lease_timer(&mut self, now: Instant) -> Vec<Action> {
        let Some(l) = self.lease.clone() else {
            return self.discover(now);
        };
        let (Some(t2), Some(exp)) = (l.rebind_at(), l.expires_at()) else {
            self.next = None; // infinite lease
            return vec![];
        };
        if now >= exp {
            self.lease = None;
            let mut v = vec![Action::Lost {
                reason: format!("lease on {} expired", l.ip),
            }];
            self.acquire_start = now;
            v.extend(self.discover(now));
            return v;
        }
        if now >= t2 {
            if self.state != State::Rebinding {
                self.state = State::Rebinding;
                self.new_xid(now);
            }
            let a = self.send(
                now,
                msg::REQUEST,
                Dest::Broadcast,
                false,
                Fields {
                    ciaddr: l.ip,
                    requested: None,
                    server: None,
                },
            );
            self.next = Some(retry_at(now, exp));
            return vec![a];
        }
        if self.state == State::Bound {
            self.state = State::Renewing;
            self.new_xid(now);
        }
        let a = self.send(
            now,
            msg::REQUEST,
            Dest::Unicast(l.server),
            false,
            Fields {
                ciaddr: l.ip,
                requested: None,
                server: None,
            },
        );
        self.next = Some(retry_at(now, t2));
        vec![a]
    }

    /// A reply from a server (already checked to be addressed to port 68).
    pub fn on_reply(&mut self, now: Instant, r: &Reply) -> Vec<Action> {
        if r.xid != self.xid || r.chaddr != self.mac {
            return vec![];
        }
        match (self.state, r.msg_type) {
            (State::Selecting, msg::OFFER) => {
                let Some(sid) = r.server_id else {
                    return vec![];
                };
                if r.yiaddr.is_unspecified() || r.yiaddr.is_broadcast() {
                    return vec![];
                }
                self.state = State::Requesting;
                self.offer = Some((r.yiaddr, sid));
                self.attempts = 0;
                let a = self.send(
                    now,
                    msg::REQUEST,
                    Dest::Broadcast,
                    true,
                    Fields {
                        ciaddr: Ipv4Addr::UNSPECIFIED,
                        requested: Some(r.yiaddr),
                        server: Some(sid),
                    },
                );
                self.next = Some(now + self.backoff());
                vec![a]
            }
            (
                State::Requesting | State::InitReboot | State::Renewing | State::Rebinding,
                msg::ACK,
            ) => {
                if r.yiaddr.is_unspecified() || r.yiaddr.is_broadcast() {
                    return vec![];
                }
                if self.state == State::Requesting
                    && self.offer.is_some_and(|(ip, _)| ip != r.yiaddr)
                {
                    return vec![]; // an ACK for an address we did not request
                }
                let renewed = matches!(self.state, State::Renewing | State::Rebinding);
                let fallback = self
                    .lease
                    .as_ref()
                    .map(|l| l.server)
                    .or(self.offer.map(|(_, s)| s))
                    .unwrap_or(Ipv4Addr::UNSPECIFIED);
                let lease = Lease::from_reply(r, fallback, now);
                self.state = State::Bound;
                self.offer = None;
                self.next = lease.renew_at();
                self.lease = Some(lease.clone());
                vec![Action::Bound {
                    lease,
                    took: now.saturating_duration_since(self.acquire_start),
                    renewed,
                }]
            }
            (
                State::Requesting | State::InitReboot | State::Renewing | State::Rebinding,
                msg::NAK,
            ) => {
                let why = r
                    .message
                    .clone()
                    .filter(|m| !m.is_empty())
                    .unwrap_or_else(|| "no reason given".into());
                let mut v = Vec::new();
                if let Some(l) = self.lease.take() {
                    v.push(Action::Lost {
                        reason: format!("server refused {} (NAK: {why})", l.ip),
                    });
                }
                // RFC 2131 3.1: restart at INIT; a short pause avoids a NAK storm.
                self.state = State::Init;
                self.offer = None;
                self.acquire_start = now;
                self.next = Some(now + Duration::from_secs(1));
                v
            }
            _ => vec![],
        }
    }

    /// DHCPRELEASE for the current lease (unicast to its server), then forget it.
    pub fn release(&mut self, now: Instant) -> Option<Action> {
        let l = self.lease.take()?;
        self.state = State::Init;
        self.new_xid(now);
        self.next = None;
        Some(self.send(
            now,
            msg::RELEASE,
            Dest::Unicast(l.server),
            false,
            Fields {
                ciaddr: l.ip,
                requested: None,
                server: Some(l.server),
            },
        ))
    }
}

/// Half the remaining time until `end`, at least a minute, never past `end`.
fn retry_at(now: Instant, end: Instant) -> Instant {
    let half = end.saturating_duration_since(now) / 2;
    (now + half.max(MIN_RENEW_RETRY)).min(end)
}

#[cfg(test)]
mod tests {
    use super::super::wire::{opt, parse_reply, server_reply};
    use super::*;

    const MAC: [u8; 6] = [2, 0x55, 0x4e, 0x4f, 0x51, 1];
    const SRV: Ipv4Addr = Ipv4Addr::new(10, 55, 0, 1);
    const IP: Ipv4Addr = Ipv4Addr::new(10, 55, 0, 23);

    fn sent(a: &[Action]) -> (u8, Dest, bool, wire::Request) {
        match a.iter().find(|a| matches!(a, Action::Send { .. })) {
            Some(Action::Send {
                packet,
                dest,
                raw,
                kind,
            }) => {
                let p = packet;
                let xid = u32::from_be_bytes([p[4], p[5], p[6], p[7]]);
                let ciaddr = Ipv4Addr::new(p[12], p[13], p[14], p[15]);
                (
                    *kind,
                    dest.clone(),
                    *raw,
                    wire::Request {
                        msg_type: *kind,
                        xid,
                        secs: 0,
                        mac: MAC,
                        ciaddr,
                        requested: None,
                        server_id: None,
                        hostname: None,
                        broadcast_flag: false,
                    },
                )
            }
            _ => panic!("no packet sent in {a:?}"),
        }
    }

    fn reply(t: u8, xid: u32, ip: Ipv4Addr, lease: u32) -> Reply {
        let extra = vec![
            (opt::SUBNET_MASK, vec![255, 255, 255, 0]),
            (opt::ROUTER, SRV.octets().to_vec()),
            (opt::DNS, SRV.octets().to_vec()),
        ];
        parse_reply(&server_reply(t, xid, MAC, ip, SRV, Some(lease), &extra)).unwrap()
    }

    fn bound(c: &mut Client, t0: Instant) -> u32 {
        let a = c.start(t0, None);
        let (k, d, raw, r) = sent(&a);
        assert_eq!((k, d, raw), (msg::DISCOVER, Dest::Broadcast, true));
        let a = c.on_reply(
            t0 + Duration::from_millis(5),
            &reply(msg::OFFER, r.xid, IP, 3600),
        );
        let (k, _, raw, r2) = sent(&a);
        assert_eq!((k, raw, r2.xid), (msg::REQUEST, true, r.xid));
        let a = c.on_reply(
            t0 + Duration::from_millis(9),
            &reply(msg::ACK, r.xid, IP, 3600),
        );
        match &a[..] {
            [
                Action::Bound {
                    lease,
                    took,
                    renewed: false,
                },
            ] => {
                assert_eq!(lease.ip, IP);
                assert_eq!(lease.prefix, 24);
                assert_eq!(lease.gateway, Some(SRV));
                assert_eq!((lease.t1, lease.t2), (1800, 3150));
                assert_eq!(*took, Duration::from_millis(9));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(c.state(), State::Bound);
        r.xid
    }

    #[test]
    fn dora() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, Some("OSSC".into()), 42, t0);
        bound(&mut c, t0);
        assert!(!c.needs_raw());
        assert_eq!(
            c.next_deadline(),
            Some(t0 + Duration::from_millis(9) + Duration::from_secs(1800))
        );
    }

    #[test]
    fn ignores_foreign_replies() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 7, t0);
        let a = c.start(t0, None);
        let xid = sent(&a).3.xid;
        assert!(
            c.on_reply(t0, &reply(msg::OFFER, xid.wrapping_add(1), IP, 60))
                .is_empty()
        );
        let mut other = reply(msg::OFFER, xid, IP, 60);
        other.chaddr = [9; 6];
        assert!(c.on_reply(t0, &other).is_empty());
        assert!(c.on_reply(t0, &reply(msg::ACK, xid, IP, 60)).is_empty()); // ACK while selecting
        assert_eq!(c.state(), State::Selecting);
    }

    #[test]
    fn discover_backs_off_and_never_gives_up() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 3, t0);
        c.start(t0, None);
        let mut now = t0;
        let mut gaps = Vec::new();
        for _ in 0..9 {
            let n = c.next_deadline().unwrap();
            gaps.push((n - now).as_secs());
            now = n;
            assert_eq!(sent(&c.on_timer(now)).0, msg::DISCOVER);
        }
        assert_eq!(gaps, vec![1, 2, 4, 8, 16, 32, 64, 64, 64]);
        assert!(c.on_timer(now).is_empty(), "not due yet");
    }

    #[test]
    fn renew_then_rebind_then_expire() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 9, t0);
        bound(&mut c, t0);
        let acq = t0 + Duration::from_millis(9);
        // T1: unicast renew over UDP, ciaddr set
        let t1 = acq + Duration::from_secs(1800);
        let a = c.on_timer(t1);
        let (k, d, raw, r) = sent(&a);
        assert_eq!(
            (k, d, raw, r.ciaddr),
            (msg::REQUEST, Dest::Unicast(SRV), false, IP)
        );
        assert_eq!(c.state(), State::Renewing);
        // retry after half of the remaining 1350 s = 675 s
        assert_eq!(c.next_deadline(), Some(t1 + Duration::from_secs(675)));
        // T2: broadcast rebind
        let t2 = acq + Duration::from_secs(3150);
        let a = c.on_timer(t2);
        let (k, d, raw, _) = sent(&a);
        assert_eq!((k, d, raw), (msg::REQUEST, Dest::Broadcast, false));
        assert_eq!(c.state(), State::Rebinding);
        // expiry: Lost, then a fresh DISCOVER
        let exp = acq + Duration::from_secs(3600);
        let a = c.on_timer(exp);
        assert!(matches!(&a[0], Action::Lost { .. }));
        assert_eq!(sent(&a).0, msg::DISCOVER);
        assert!(c.lease().is_none());
        assert!(c.needs_raw());
    }

    #[test]
    fn renew_ack_extends_lease() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 11, t0);
        bound(&mut c, t0);
        let t1 = t0 + Duration::from_secs(1801);
        let xid = sent(&c.on_timer(t1)).3.xid;
        let a = c.on_reply(t1, &reply(msg::ACK, xid, IP, 7200));
        match &a[..] {
            [
                Action::Bound {
                    lease,
                    renewed: true,
                    ..
                },
            ] => assert_eq!(lease.secs, 7200),
            other => panic!("{other:?}"),
        }
        assert_eq!(c.state(), State::Bound);
        assert_eq!(c.next_deadline(), Some(t1 + Duration::from_secs(3600)));
    }

    #[test]
    fn nak_while_renewing_drops_the_lease() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 13, t0);
        bound(&mut c, t0);
        let t1 = t0 + Duration::from_secs(1801);
        let xid = sent(&c.on_timer(t1)).3.xid;
        let a = c.on_reply(t1, &reply(msg::NAK, xid, Ipv4Addr::UNSPECIFIED, 0));
        assert!(matches!(&a[..], [Action::Lost { .. }]));
        assert_eq!(c.state(), State::Init);
        // a second later it starts over
        assert_eq!(
            sent(&c.on_timer(t1 + Duration::from_secs(1))).0,
            msg::DISCOVER
        );
    }

    #[test]
    fn init_reboot_asks_for_the_old_address() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 17, t0);
        let a = c.start(t0, Some(IP));
        let Action::Send {
            packet,
            raw: true,
            kind: msg::REQUEST,
            ..
        } = &a[0]
        else {
            panic!("{a:?}")
        };
        // option 50 = the hint, no server id
        let mut o = Vec::new();
        super::super::wire::tests_collect(&packet[240..], &mut o);
        assert!(
            o.iter()
                .any(|(c, v)| *c == opt::REQUESTED_IP && v == &IP.octets())
        );
        assert!(o.iter().all(|(c, _)| *c != opt::SERVER_ID));
        let xid = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
        let a = c.on_reply(
            t0 + Duration::from_millis(3),
            &reply(msg::ACK, xid, IP, 600),
        );
        assert!(matches!(&a[..], [Action::Bound { renewed: false, .. }]));
    }

    #[test]
    fn init_reboot_without_answer_falls_back_to_discover() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 19, t0);
        c.start(t0, Some(IP));
        let mut kinds = Vec::new();
        for _ in 0..3 {
            let n = c.next_deadline().unwrap();
            kinds.push(sent(&c.on_timer(n)).0);
        }
        assert_eq!(kinds, vec![msg::REQUEST, msg::REQUEST, msg::DISCOVER]);
        assert_eq!(c.state(), State::Selecting);
    }

    #[test]
    fn requesting_without_ack_restarts() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 23, t0);
        let xid = sent(&c.start(t0, None)).3.xid;
        c.on_reply(t0, &reply(msg::OFFER, xid, IP, 60));
        let mut kinds = Vec::new();
        for _ in 0..4 {
            let n = c.next_deadline().unwrap();
            kinds.push(sent(&c.on_timer(n)).0);
        }
        assert_eq!(
            kinds,
            vec![msg::REQUEST, msg::REQUEST, msg::REQUEST, msg::DISCOVER]
        );
    }

    #[test]
    fn ack_for_other_address_is_ignored() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 29, t0);
        let xid = sent(&c.start(t0, None)).3.xid;
        c.on_reply(t0, &reply(msg::OFFER, xid, IP, 60));
        assert!(
            c.on_reply(t0, &reply(msg::ACK, xid, Ipv4Addr::new(10, 55, 0, 99), 60))
                .is_empty()
        );
        assert_eq!(c.state(), State::Requesting);
    }

    #[test]
    fn odd_timers_are_sanitised() {
        let now = Instant::now();
        let mut r = reply(msg::ACK, 1, IP, 100);
        r.t1 = Some(90);
        r.t2 = Some(50); // T2 before T1: ignore both
        let l = Lease::from_reply(&r, SRV, now);
        assert_eq!((l.t1, l.t2), (50, 87));
        r.lease = Some(u32::MAX);
        let l = Lease::from_reply(&r, SRV, now);
        assert!(l.infinite());
        assert_eq!(l.left(now), None);
        assert_eq!(l.renew_at(), None);
    }

    #[test]
    fn release_goes_to_the_server() {
        let t0 = Instant::now();
        let mut c = Client::new(MAC, None, 31, t0);
        bound(&mut c, t0);
        let a = c.release(t0).unwrap();
        let (k, d, raw, r) = sent(std::slice::from_ref(&a));
        assert_eq!(
            (k, d, raw, r.ciaddr),
            (msg::RELEASE, Dest::Unicast(SRV), false, IP)
        );
        assert!(c.lease().is_none());
        assert!(c.release(t0).is_none());
    }
}
