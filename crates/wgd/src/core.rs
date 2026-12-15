//! The WireGuard device core, independent of TUN and sockets so it can be tested in process.
//!
//! boringtun's `Tunn` does the protocol for one peer (handshake, sessions, timers, cookies); this
//! module does what boringtun's own `device` does around it: it routes datagrams to the right
//! peer (handshake initiations by the sender's static key, everything else by our receiver
//! index), routes outgoing IP packets by longest-prefix match on allowed IPs, enforces cryptokey
//! routing on the way in (the inner source address must belong to the peer that sent it), updates
//! peer endpoints when they roam, and rate-limits handshakes before the expensive DH (cookies
//! under load), exactly like the reference implementation.

use crate::allowed::{Net, Table};
use crate::keys::Key;
use boringtun::noise::errors::WireGuardError;
use boringtun::noise::handshake::parse_handshake_anon;
use boringtun::noise::rate_limiter::RateLimiter;
use boringtun::noise::{Packet, Tunn, TunnResult};
use boringtun::x25519::{PublicKey, StaticSecret};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Handshakes per second the whole device accepts before it answers with cookies (as boringtun's
/// device). Each peer's `Tunn` also has its own limiter (10/s).
const HANDSHAKE_RATE_LIMIT: u64 = 100;
/// Largest UDP payload plus room for WireGuard's 32-byte overhead.
const BUF_LEN: usize = 65_536 + 64;
/// Indices are 24 bits (boringtun shifts them left by 8 for its session ring).
const MAX_INDEX: u32 = (1 << 24) - 1;

/// What the device asks the outside world to do.
pub trait Io {
    fn send_udp(&mut self, to: SocketAddr, data: &[u8]);
    fn write_tun(&mut self, packet: &[u8]);
}

/// A peer as configured (keys already loaded, endpoint already resolved).
#[derive(Clone, Debug)]
pub struct PeerSpec {
    pub name: String,
    pub public_key: Key,
    pub preshared_key: Option<Key>,
    pub allowed_ips: Vec<Net>,
    pub persistent_keepalive: Option<u16>,
    pub endpoint: Option<SocketAddr>,
}

struct PeerState {
    spec: PeerSpec,
    tunn: Tunn,
    index: u32,
    endpoint: Option<SocketAddr>,
    last_log: Option<Instant>,
    /// Since when a handshake initiation of ours has gone unanswered (the VPN client's "down").
    init_since: Option<Instant>,
}

/// A handshake initiation (message type 1) leaves: remember when the first unanswered one went.
fn note_sent(init_since: &mut Option<Instant>, pkt: &[u8]) {
    if pkt.first() == Some(&1) && init_since.is_none() {
        *init_since = Some(Instant::now());
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeerStatus {
    pub name: String,
    pub public_key: String,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub last_handshake_s: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counters {
    /// Packets from the tunnel with no peer for their destination.
    pub no_route: u64,
    /// Decrypted packets whose inner source was not in the sending peer's allowed IPs.
    pub spoofed: u64,
    /// Datagrams that matched no peer, failed MAC checks, or failed to decrypt.
    pub rejected: u64,
    /// Cookie replies sent because the device was under handshake load.
    pub cookies: u64,
}

pub struct Device {
    private: StaticSecret,
    public: PublicKey,
    limiter: Arc<RateLimiter>,
    peers: Vec<PeerState>,
    by_index: HashMap<u32, usize>,
    by_key: HashMap<[u8; 32], usize>,
    routes: Table<usize>,
    next_index: u32,
    buf: Vec<u8>,
    last_reset: Instant,
    pub counters: Counters,
}

fn log_limited(last: &mut Option<Instant>, f: impl FnOnce()) {
    let now = Instant::now();
    if last.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(10)) {
        *last = Some(now);
        f();
    }
}

impl Device {
    pub fn new(private: Key, peers: Vec<PeerSpec>) -> Device {
        let secret = private.secret();
        let public = PublicKey::from(&secret);
        let mut d = Device {
            limiter: Arc::new(RateLimiter::new(&public, HANDSHAKE_RATE_LIMIT)),
            private: secret,
            public,
            peers: Vec::new(),
            by_index: HashMap::new(),
            by_key: HashMap::new(),
            routes: Table::default(),
            next_index: 1,
            buf: vec![0u8; BUF_LEN],
            last_reset: Instant::now(),
            counters: Counters::default(),
        };
        d.set_peers(peers);
        d
    }

    pub fn public_key(&self) -> Key {
        Key(self.public.to_bytes())
    }

    fn alloc_index(&mut self) -> u32 {
        let i = self.next_index;
        self.next_index = if self.next_index >= MAX_INDEX { 1 } else { self.next_index + 1 };
        i
    }

    fn new_tunn(&self, spec: &PeerSpec, index: u32) -> Tunn {
        Tunn::new(
            self.private.clone(),
            PublicKey::from(spec.public_key.0),
            spec.preshared_key.map(|k| k.0),
            spec.persistent_keepalive,
            index,
            None,
        )
    }

    /// Replace the peer set (start-up and SIGHUP reload). A peer whose key, preshared key and
    /// keepalive are unchanged keeps its `Tunn`, so its session and learned endpoint survive.
    pub fn set_peers(&mut self, specs: Vec<PeerSpec>) {
        let mut old: HashMap<[u8; 32], PeerState> =
            self.peers.drain(..).map(|p| (p.spec.public_key.0, p)).collect();
        let mut peers = Vec::with_capacity(specs.len());
        for spec in specs {
            let state = match old.remove(&spec.public_key.0) {
                Some(mut p)
                    if p.spec.preshared_key == spec.preshared_key
                        && p.spec.persistent_keepalive == spec.persistent_keepalive =>
                {
                    if spec.endpoint.is_some() && spec.endpoint != p.spec.endpoint {
                        p.endpoint = spec.endpoint;
                    }
                    p.spec = spec;
                    p
                }
                _ => {
                    let index = self.alloc_index();
                    PeerState {
                        tunn: self.new_tunn(&spec, index),
                        endpoint: spec.endpoint,
                        spec,
                        index,
                        last_log: None,
                        init_since: None,
                    }
                }
            };
            peers.push(state);
        }
        self.peers = peers;
        self.by_index = self.peers.iter().enumerate().map(|(i, p)| (p.index, i)).collect();
        self.by_key = self.peers.iter().enumerate().map(|(i, p)| (p.spec.public_key.0, i)).collect();
        self.routes = Table::default();
        for (i, p) in self.peers.iter().enumerate() {
            for net in &p.spec.allowed_ips {
                self.routes.insert(*net, i);
            }
        }
    }

    /// Set (or change) a peer's endpoint, e.g. once its host name resolves.
    pub fn set_endpoint(&mut self, name: &str, addr: SocketAddr) {
        if let Some(p) = self.peers.iter_mut().find(|p| p.spec.name == name) {
            p.endpoint = Some(addr);
        }
    }

    /// Send a handshake initiation to every peer that has an endpoint and a keepalive and no
    /// session yet, so a router behind NAT reaches out to its hub right away instead of waiting
    /// for traffic. Safe to call again (after a reload or a late DNS answer).
    pub fn start(&mut self, io: &mut impl Io) {
        let Device { peers, buf, .. } = self;
        for p in peers.iter_mut() {
            if p.tunn.stats().0.is_some() {
                continue; // already has a session
            }
            if let (Some(ep), Some(_)) = (p.endpoint, p.spec.persistent_keepalive) {
                if let TunnResult::WriteToNetwork(pkt) = p.tunn.format_handshake_initiation(buf, false) {
                    note_sent(&mut p.init_since, pkt);
                    io.send_udp(ep, pkt);
                }
            }
        }
    }

    /// Start a handshake with peer `name` now (the VPN client: after boringtun gave up, on an
    /// idle session that is getting old, after a new endpoint or a WAN change). `force` restarts
    /// one in progress. Returns whether an initiation was sent.
    pub fn kick(&mut self, name: &str, force: bool, io: &mut impl Io) -> bool {
        let Device { peers, buf, .. } = self;
        let Some(p) = peers.iter_mut().find(|p| p.spec.name == name) else { return false };
        let Some(ep) = p.endpoint else { return false };
        if force {
            p.init_since = None; // a new attempt (new address or NAT mapping): count from now
        }
        match p.tunn.format_handshake_initiation(buf, force) {
            TunnResult::WriteToNetwork(pkt) => {
                note_sent(&mut p.init_since, pkt);
                io.send_udp(ep, pkt);
                true
            }
            _ => false,
        }
    }

    /// Peer `name`: (time since its session's handshake, how long an initiation has gone
    /// unanswered). None if there is no such peer.
    pub fn handshake_info(&self, name: &str) -> Option<(Option<Duration>, Option<Duration>)> {
        let p = self.peers.iter().find(|p| p.spec.name == name)?;
        Some((p.tunn.time_since_last_handshake(), p.init_since.map(|t| t.elapsed())))
    }

    /// The endpoint peer `name` is sent to now.
    pub fn endpoint_of(&self, name: &str) -> Option<SocketAddr> {
        self.peers.iter().find(|p| p.spec.name == name).and_then(|p| p.endpoint)
    }

    /// An IP packet read from the TUN device.
    pub fn tun_packet(&mut self, packet: &[u8], io: &mut impl Io) {
        let Some(dst) = Tunn::dst_address(packet) else { return };
        let Some(&pos) = self.routes.lookup(dst) else {
            self.counters.no_route += 1;
            return;
        };
        let Device { peers, buf, .. } = self;
        let p = &mut peers[pos];
        match p.tunn.encapsulate(packet, buf) {
            TunnResult::WriteToNetwork(out) => {
                if let Some(ep) = p.endpoint {
                    note_sent(&mut p.init_since, out);
                    io.send_udp(ep, out);
                }
                // without an endpoint (a road warrior that has not connected yet) the packet is
                // queued inside Tunn and sent once the peer's first handshake arrives
            }
            TunnResult::Err(e) => {
                let name = p.spec.name.clone();
                log_limited(&mut p.last_log, || crate::debug!("peer {name}: encapsulate: {e:?}"));
            }
            _ => {}
        }
    }

    /// A UDP datagram received from `from`.
    pub fn udp_packet(&mut self, from: SocketAddr, data: &[u8], io: &mut impl Io) {
        let Device { private, public, limiter, peers, by_index, by_key, routes, buf, counters, .. } = self;
        // MAC check and load-based cookies before anything expensive (as boringtun's device).
        let packet = match limiter.verify_packet(Some(from.ip()), data, buf) {
            Ok(p) => p,
            Err(TunnResult::WriteToNetwork(cookie)) => {
                counters.cookies += 1;
                io.send_udp(from, cookie);
                return;
            }
            Err(_) => {
                counters.rejected += 1;
                return;
            }
        };
        let pos = match &packet {
            Packet::HandshakeInit(p) => parse_handshake_anon(private, public, p)
                .ok()
                .and_then(|h| by_key.get(&h.peer_static_public).copied()),
            Packet::HandshakeResponse(p) => by_index.get(&(p.receiver_idx >> 8)).copied(),
            Packet::PacketCookieReply(p) => by_index.get(&(p.receiver_idx >> 8)).copied(),
            Packet::PacketData(p) => by_index.get(&(p.receiver_idx >> 8)).copied(),
        };
        let Some(pos) = pos else {
            counters.rejected += 1;
            return;
        };
        let p = &mut peers[pos];
        let handshake = matches!(packet, Packet::HandshakeResponse(_) | Packet::HandshakeInit(_));
        let mut first = true;
        loop {
            let r = if first {
                p.tunn.decapsulate(Some(from.ip()), data, buf)
            } else {
                // flush packets queued while the handshake was in progress
                p.tunn.decapsulate(None, &[], buf)
            };
            let was_first = first;
            first = false;
            if was_first && handshake && !matches!(r, TunnResult::Err(_)) {
                p.init_since = None; // answered (or the peer started one itself): a session
            }
            match r {
                TunnResult::WriteToNetwork(out) => {
                    // authenticated: the peer is at `from` now (roaming)
                    p.endpoint = Some(from);
                    io.send_udp(from, out);
                }
                TunnResult::WriteToTunnelV4(inner, src) => {
                    p.endpoint = Some(from);
                    if routes.lookup(IpAddr::V4(src)) == Some(&pos) {
                        io.write_tun(inner);
                    } else {
                        counters.spoofed += 1;
                    }
                    break;
                }
                TunnResult::WriteToTunnelV6(inner, src) => {
                    p.endpoint = Some(from);
                    if routes.lookup(IpAddr::V6(src)) == Some(&pos) {
                        io.write_tun(inner);
                    } else {
                        counters.spoofed += 1;
                    }
                    break;
                }
                TunnResult::Done => {
                    if first_was_data(&packet) {
                        p.endpoint = Some(from); // an authenticated keepalive
                    }
                    break;
                }
                TunnResult::Err(e) => {
                    counters.rejected += 1;
                    if !matches!(e, WireGuardError::DuplicateCounter) {
                        let name = p.spec.name.clone();
                        log_limited(&mut p.last_log, || crate::debug!("peer {name}: {e:?} from {from}"));
                    }
                    break;
                }
            }
        }
    }

    /// Call every 250 ms: handshake retries, keepalives, session expiry; and once a second the
    /// device-wide handshake counter is reset.
    pub fn tick(&mut self, io: &mut impl Io) {
        if self.last_reset.elapsed() >= Duration::from_secs(1) {
            self.limiter.reset_count();
            self.last_reset = Instant::now();
        }
        let Device { peers, buf, .. } = self;
        for p in peers.iter_mut() {
            match p.tunn.update_timers(buf) {
                TunnResult::WriteToNetwork(out) => {
                    if let Some(ep) = p.endpoint {
                        note_sent(&mut p.init_since, out);
                        io.send_udp(ep, out);
                    }
                }
                TunnResult::Err(WireGuardError::ConnectionExpired) => {}
                TunnResult::Err(e) => {
                    let name = p.spec.name.clone();
                    log_limited(&mut p.last_log, || crate::debug!("peer {name}: timers: {e:?}"));
                }
                _ => {}
            }
        }
    }

    pub fn peer_status(&self) -> Vec<PeerStatus> {
        self.peers
            .iter()
            .map(|p| {
                let (last, tx, rx, _, _) = p.tunn.stats();
                PeerStatus {
                    name: p.spec.name.clone(),
                    public_key: p.spec.public_key.to_base64(),
                    allowed_ips: p.spec.allowed_ips.iter().map(|n| n.to_string()).collect(),
                    endpoint: p.endpoint.map(|e| e.to_string()),
                    last_handshake_s: last.map(|d| d.as_secs()),
                    rx_bytes: rx as u64,
                    tx_bytes: tx as u64,
                }
            })
            .collect()
    }
}

fn first_was_data(p: &Packet) -> bool {
    matches!(p, Packet::PacketData(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, UdpSocket};

    /// Minimal IPv4/UDP packet with a valid header checksum.
    fn ipv4_packet(src: Ipv4Addr, dst: Ipv4Addr, payload: &[u8]) -> Vec<u8> {
        let total = 20 + 8 + payload.len();
        let mut p = vec![0u8; total];
        p[0] = 0x45;
        p[2..4].copy_from_slice(&(total as u16).to_be_bytes());
        p[8] = 64;
        p[9] = 17;
        p[12..16].copy_from_slice(&src.octets());
        p[16..20].copy_from_slice(&dst.octets());
        let mut sum: u32 = 0;
        for c in p[..20].chunks(2) {
            sum += u32::from(u16::from_be_bytes([c[0], c[1]]));
        }
        while sum > 0xffff {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        p[10..12].copy_from_slice(&(!(sum as u16)).to_be_bytes());
        p[20..22].copy_from_slice(&40000u16.to_be_bytes());
        p[22..24].copy_from_slice(&53u16.to_be_bytes());
        p[24..26].copy_from_slice(&((8 + payload.len()) as u16).to_be_bytes());
        p[28..].copy_from_slice(payload);
        p
    }

    /// Real UDP over loopback; TUN writes are collected.
    struct LoopIo<'a> {
        sock: &'a UdpSocket,
        tun: Vec<Vec<u8>>,
    }
    impl Io for LoopIo<'_> {
        fn send_udp(&mut self, to: SocketAddr, data: &[u8]) {
            self.sock.send_to(data, to).unwrap();
        }
        fn write_tun(&mut self, packet: &[u8]) {
            self.tun.push(packet.to_vec());
        }
    }

    /// Deliver every datagram waiting on `sock` to `dev`.
    fn pump(dev: &mut Device, sock: &UdpSocket, io: &mut LoopIo) -> usize {
        let mut n = 0;
        let mut b = vec![0u8; 65_536];
        while let Ok((len, from)) = sock.recv_from(&mut b) {
            dev.udp_packet(from, &b[..len], io);
            n += 1;
        }
        n
    }

    fn sock() -> UdpSocket {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
        s
    }

    fn net(s: &str) -> Net {
        s.parse().unwrap()
    }

    #[test]
    fn handshake_and_data_both_ways_over_loopback_udp() {
        let server_key = Key::generate_private().unwrap();
        let client_key = Key::generate_private().unwrap();
        let (ss, cs) = (sock(), sock());
        let mut server = Device::new(
            server_key,
            vec![PeerSpec {
                name: "phone".into(),
                public_key: client_key.public(),
                preshared_key: None,
                allowed_ips: vec![net("10.44.0.2/32")],
                persistent_keepalive: None,
                endpoint: None, // a road warrior: learned from its first handshake
            }],
        );
        let psk = None;
        let mut client = Device::new(
            client_key,
            vec![PeerSpec {
                name: "router".into(),
                public_key: server.public_key(),
                preshared_key: psk,
                allowed_ips: vec![net("0.0.0.0/0")],
                persistent_keepalive: None,
                endpoint: Some(ss.local_addr().unwrap()),
            }],
        );
        let mut sio = LoopIo { sock: &ss, tun: vec![] };
        let mut cio = LoopIo { sock: &cs, tun: vec![] };

        // client -> server: the first packet triggers the handshake and is queued meanwhile
        let up = ipv4_packet(Ipv4Addr::new(10, 44, 0, 2), Ipv4Addr::new(10, 42, 0, 1), b"query");
        client.tun_packet(&up, &mut cio);
        assert_eq!(pump(&mut server, &ss, &mut sio), 1, "handshake initiation");
        assert_eq!(pump(&mut client, &cs, &mut cio), 1, "handshake response");
        pump(&mut server, &ss, &mut sio); // the queued data packet (and keepalive, if any)
        assert_eq!(sio.tun, vec![up.clone()], "server delivers the client's packet to its TUN");

        // server -> client: uses the endpoint learned from the handshake
        let down = ipv4_packet(Ipv4Addr::new(10, 42, 0, 1), Ipv4Addr::new(10, 44, 0, 2), b"answer");
        server.tun_packet(&down, &mut sio);
        pump(&mut client, &cs, &mut cio);
        assert_eq!(cio.tun, vec![down]);

        let st = server.peer_status();
        assert_eq!(st[0].name, "phone");
        assert_eq!(st[0].endpoint, Some(cs.local_addr().unwrap().to_string()));
        assert!(st[0].last_handshake_s.is_some());
        assert!(st[0].rx_bytes > 0 && st[0].tx_bytes > 0);

        // cryptokey routing: an inner source outside the peer's allowed IPs is dropped
        let spoof = ipv4_packet(Ipv4Addr::new(10, 44, 0, 99), Ipv4Addr::new(10, 42, 0, 1), b"spoof");
        client.tun_packet(&spoof, &mut cio);
        pump(&mut server, &ss, &mut sio);
        assert_eq!(sio.tun.len(), 1, "spoofed packet must not reach the TUN");
        assert_eq!(server.counters.spoofed, 1);

        // no route: a destination no peer owns is dropped on the server
        let nowhere = ipv4_packet(Ipv4Addr::new(10, 42, 0, 1), Ipv4Addr::new(10, 44, 0, 77), b"x");
        server.tun_packet(&nowhere, &mut sio);
        assert_eq!(server.counters.no_route, 1);
    }

    #[test]
    fn unknown_peer_and_garbage_are_rejected() {
        let server_key = Key::generate_private().unwrap();
        let stranger = Key::generate_private().unwrap();
        let (ss, cs) = (sock(), sock());
        let mut server = Device::new(server_key, vec![]);
        let mut intruder = Device::new(
            stranger,
            vec![PeerSpec {
                name: "router".into(),
                public_key: server.public_key(),
                preshared_key: None,
                allowed_ips: vec![net("0.0.0.0/0")],
                persistent_keepalive: None,
                endpoint: Some(ss.local_addr().unwrap()),
            }],
        );
        let mut sio = LoopIo { sock: &ss, tun: vec![] };
        let mut iio = LoopIo { sock: &cs, tun: vec![] };
        let pkt = ipv4_packet(Ipv4Addr::new(10, 44, 0, 9), Ipv4Addr::new(10, 42, 0, 1), b"hi");
        intruder.tun_packet(&pkt, &mut iio);
        pump(&mut server, &ss, &mut sio);
        assert!(sio.tun.is_empty());
        assert_eq!(server.counters.rejected, 1, "initiation from an unknown key");
        let from: SocketAddr = "127.0.0.1:9".parse().unwrap();
        server.udp_packet(from, &[1, 0, 0, 0, 9, 9], &mut sio);
        server.udp_packet(from, &[], &mut sio);
        server.udp_packet(from, &[4; 200], &mut sio);
        assert_eq!(server.counters.rejected, 4);
        // silence: nothing may be sent back to unauthenticated junk
        cs.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
        let mut b = [0u8; 64];
        assert!(cs.recv_from(&mut b).is_err());
    }

    #[test]
    fn reload_keeps_sessions_of_unchanged_peers() {
        let server_key = Key::generate_private().unwrap();
        let a = Key::generate_private().unwrap().public();
        let b = Key::generate_private().unwrap().public();
        let spec = |name: &str, k: Key, ip: &str| PeerSpec {
            name: name.into(),
            public_key: k,
            preshared_key: None,
            allowed_ips: vec![net(ip)],
            persistent_keepalive: None,
            endpoint: None,
        };
        let mut d = Device::new(server_key, vec![spec("a", a, "10.44.0.2/32"), spec("b", b, "10.44.0.3/32")]);
        let idx_a = d.peers[0].index;
        d.set_peers(vec![spec("a-renamed", a, "10.44.0.12/32")]);
        assert_eq!(d.peers.len(), 1);
        assert_eq!(d.peers[0].index, idx_a, "same key keeps its Tunn/index");
        assert_eq!(d.routes.lookup("10.44.0.12".parse().unwrap()), Some(&0));
        assert_eq!(d.routes.lookup("10.44.0.3".parse().unwrap()), None);
        let mut with_psk = spec("a", a, "10.44.0.2/32");
        with_psk.preshared_key = Some(Key([5; 32]));
        d.set_peers(vec![with_psk]);
        assert_ne!(d.peers[0].index, idx_a, "a new preshared key needs a new Tunn");
    }
}
