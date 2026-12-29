//! The sockets wand needs: the DHCP packet socket (AF_PACKET + classic BPF filter), the DHCP UDP
//! socket for renew/rebind/release, and the health probes (ICMP ping socket, TCP fallback).
//! socket2 provides safe wrappers for everything except building a `sockaddr_ll` and enabling
//! PACKET_AUXDATA (one setsockopt).

use socket2::{Domain, MaybeUninitSlice, MsgHdrMut, Protocol, SockAddr, SockAddrStorage, SockFilter, Socket, Type};
use std::io::{self, Read};
use std::mem::MaybeUninit;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

/// Only IPv4/UDP to port 68, not fragmented. On a SOCK_DGRAM packet socket the program sees the
/// packet from the IP header on. (Same program `tcpdump -dd udp dst port 68` gives for raw IP.)
const FILTER: [SockFilter; 9] = [
    SockFilter::new(0x30, 0, 0, 9),  // ldb [9]            ; IP protocol
    SockFilter::new(0x15, 0, 6, 17), // jeq #17 ? next : drop
    SockFilter::new(0x28, 0, 0, 6),  // ldh [6]            ; flags + fragment offset
    SockFilter::new(0x45, 4, 0, 0x1fff), // jset #0x1fff ? drop : next
    SockFilter::new(0xb1, 0, 0, 0),  // ldxb 4*([0]&0xf)   ; X = IP header length
    SockFilter::new(0x48, 0, 0, 2),  // ldh [x+2]          ; UDP destination port
    SockFilter::new(0x15, 0, 1, 68), // jeq #68 ? accept : drop
    SockFilter::new(0x06, 0, 0, 0x0004_0000), // ret #262144 (accept)
    SockFilter::new(0x06, 0, 0, 0),  // ret #0 (drop)
];

fn link_addr(ifindex: u32, dest: Option<[u8; 6]>) -> SockAddr {
    let mut st = SockAddrStorage::zeroed();
    // SAFETY: sockaddr_ll is one of this platform's sockaddr types and fits in the storage
    // (view_as asserts the size); the storage is zeroed and the fields we need are set below.
    let ll = unsafe { st.view_as::<libc::sockaddr_ll>() };
    ll.sll_family = libc::AF_PACKET as libc::c_ushort;
    ll.sll_protocol = (libc::ETH_P_IP as u16).to_be();
    ll.sll_ifindex = ifindex as libc::c_int;
    if let Some(m) = dest {
        ll.sll_halen = 6;
        ll.sll_addr[..6].copy_from_slice(&m);
    }
    // SAFETY: the storage holds an initialised sockaddr_ll and the length is exactly its size.
    unsafe {
        SockAddr::new(
            st,
            std::mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t,
        )
    }
}

/// DHCP before the interface has an address: IPv4/UDP frames we build ourselves.
pub struct RawDhcp {
    sock: Socket,
    ifindex: u32,
}

impl RawDhcp {
    pub fn open(ifindex: u32) -> io::Result<RawDhcp> {
        // Protocol 0: no packets until bind() names ETH_P_IP, so nothing slips in before the filter.
        let sock = Socket::new(Domain::PACKET, Type::DGRAM, Some(Protocol::from(0)))?;
        sock.attach_filter(&FILTER)?;
        enable_auxdata(&sock)?;
        sock.bind(&link_addr(ifindex, None))?;
        Ok(RawDhcp { sock, ifindex })
    }

    /// Send an IPv4 datagram to the Ethernet broadcast address.
    pub fn send(&self, ip_datagram: &[u8]) -> io::Result<()> {
        self.sock
            .send_to(ip_datagram, &link_addr(self.ifindex, Some([0xff; 6])))
            .map(drop)
    }

    /// One packet and whether its UDP checksum may be checked, or `None` after `timeout`.
    /// The second value is false when the kernel says the checksum was never filled in
    /// (TP_STATUS_CSUMNOTREADY: the packet was generated on this machine, e.g. over veth or a
    /// gadget with checksum offload) or was already verified by the hardware (TP_STATUS_CSUM_VALID).
    pub fn recv(&self, buf: &mut [u8], timeout: Duration) -> io::Result<Option<(usize, bool)>> {
        self.sock
            .set_read_timeout(Some(timeout.max(Duration::from_millis(1))))?;
        let mut control = [MaybeUninit::<u8>::uninit(); 64];
        // SAFETY-free view: socket2 takes the buffer as MaybeUninit and only writes into it.
        let data: &mut [MaybeUninit<u8>] =
            unsafe { &mut *(buf as *mut [u8] as *mut [MaybeUninit<u8>]) };
        let mut bufs = [MaybeUninitSlice::new(data)];
        let mut msg = MsgHdrMut::new().with_buffers(&mut bufs).with_control(&mut control);
        match self.sock.recvmsg(&mut msg, 0) {
            Ok(n) => {
                let clen = msg.control_len();
                // The kernel initialised the first `clen` bytes of `control`.
                let ctrl: Vec<u8> = control[..clen].iter().map(|b| unsafe { b.assume_init() }).collect();
                Ok(Some((n, checksum_checkable(&ctrl))))
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

const SOL_PACKET: libc::c_int = 263;
const PACKET_AUXDATA: libc::c_int = 8;
const TP_STATUS_CSUMNOTREADY: u32 = 1 << 3;
const TP_STATUS_CSUM_VALID: u32 = 1 << 7;

fn enable_auxdata(sock: &Socket) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    let one: libc::c_int = 1;
    // SAFETY: a plain int option on a socket we own; pointer and length describe `one`.
    let r = unsafe {
        libc::setsockopt(
            sock.as_raw_fd(),
            SOL_PACKET,
            PACKET_AUXDATA,
            (&one as *const libc::c_int).cast(),
            std::mem::size_of::<libc::c_int>() as libc::socklen_t,
        )
    };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Walk the control messages (struct cmsghdr: usize len, i32 level, i32 type, aligned data) and
/// read tpacket_auxdata.tp_status. No auxdata: check the checksum.
fn checksum_checkable(ctrl: &[u8]) -> bool {
    const W: usize = std::mem::size_of::<usize>();
    let align = |n: usize| (n + W - 1) & !(W - 1);
    let hdr = align(W + 8);
    let mut off = 0;
    while off + hdr <= ctrl.len() {
        let mut lb = [0u8; W];
        lb.copy_from_slice(&ctrl[off..off + W]);
        let len = usize::from_ne_bytes(lb);
        if len < hdr || off + len > ctrl.len() {
            break;
        }
        let level = i32::from_ne_bytes(ctrl[off + W..off + W + 4].try_into().unwrap_or([0; 4]));
        let typ = i32::from_ne_bytes(ctrl[off + W + 4..off + W + 8].try_into().unwrap_or([0; 4]));
        if level == SOL_PACKET && typ == PACKET_AUXDATA && len >= hdr + 4 {
            let status = u32::from_ne_bytes(ctrl[off + hdr..off + hdr + 4].try_into().unwrap_or([0; 4]));
            return status & (TP_STATUS_CSUMNOTREADY | TP_STATUS_CSUM_VALID) == 0;
        }
        off += align(len);
    }
    true
}

/// UDP 0.0.0.0:68 on one interface, for RENEW (unicast), REBIND (broadcast) and RELEASE once
/// the address is configured. Bound to 0.0.0.0 so broadcast replies arrive too.
pub fn dhcp_udp(ifname: &str) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_broadcast(true)?;
    s.bind_device(Some(ifname.as_bytes()))?;
    s.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 68).into())?;
    Ok(s.into())
}

fn icmp_checksum(b: &[u8]) -> u16 {
    let mut acc: u32 = b
        .chunks(2)
        .map(|c| u32::from(u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])))
        .sum();
    while acc > 0xffff {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    !(acc as u16)
}

/// How long a ping may still be answered after its round is over (from sending it).
const LATE: Duration = Duration::from_secs(10);

/// A ping without an answer in time. Its socket stays open, so a late answer is still seen.
pub struct Unanswered {
    s: Socket,
    seq: u16,
    t0: Instant,
}

impl Unanswered {
    /// The answer, if it is there now (never waits). The time is as exact as the calls are frequent.
    pub fn late(&self) -> Option<Duration> {
        self.s.set_nonblocking(true).ok()?;
        let mut buf = [0u8; 256];
        while let Ok(n) = (&self.s).read(&mut buf) {
            if is_reply(&buf[..n], self.seq) {
                return Some(self.t0.elapsed());
            }
        }
        None
    }
    pub fn expired(&self) -> bool {
        self.t0.elapsed() >= LATE
    }
}

/// Ping sockets deliver only replies to our identifier; check type and sequence.
fn is_reply(p: &[u8], seq: u16) -> bool {
    p.len() >= 8 && p[0] == 0 && p[6..8] == seq.to_be_bytes()
}

/// Is `target` reachable through `ifname`? Round-trip time on success; without an answer in time the
/// ping itself, if it was sent (a TCP connect is given up at the limit). Uses an ICMP "ping"
/// socket (no raw-socket privilege needed when net.ipv4.ping_group_range allows it); if that is
/// not allowed, a TCP connect to port 53 (an answer, even a refusal, proves the path).
pub fn probe(ifname: &str, target: Ipv4Addr, timeout: Duration, seq: u16) -> Result<Duration, Option<Unanswered>> {
    match Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4)) {
        Ok(s) => ping(s, ifname, target, timeout, seq),
        Err(e) if matches!(e.raw_os_error(), Some(libc::EACCES) | Some(libc::EPERM)) => {
            tcp_probe(ifname, target, 53, timeout).map_err(|_| None)
        }
        Err(_) => Err(None),
    }
}

fn ping(
    s: Socket,
    ifname: &str,
    target: Ipv4Addr,
    timeout: Duration,
    seq: u16,
) -> Result<Duration, Option<Unanswered>> {
    let t0 = send_ping(&s, ifname, target, seq).map_err(|_| None)?;
    match wait_reply(&s, t0, timeout, seq) {
        Ok(d) => Ok(d),
        Err(e) => Err((e.kind() == io::ErrorKind::TimedOut).then_some(Unanswered { s, seq, t0 })),
    }
}

fn send_ping(s: &Socket, ifname: &str, target: Ipv4Addr, seq: u16) -> io::Result<Instant> {
    s.bind_device(Some(ifname.as_bytes()))?;
    let mut pkt = vec![8u8, 0, 0, 0, 0, 0]; // echo request; the kernel sets the identifier
    pkt.extend_from_slice(&seq.to_be_bytes());
    pkt.extend_from_slice(b"wand-probe");
    let c = icmp_checksum(&pkt);
    pkt[2..4].copy_from_slice(&c.to_be_bytes());
    let t0 = Instant::now();
    s.send_to(&pkt, &SocketAddrV4::new(target, 0).into())?;
    Ok(t0)
}

fn wait_reply(s: &Socket, t0: Instant, timeout: Duration, seq: u16) -> io::Result<Duration> {
    let mut buf = [0u8; 256];
    loop {
        let left = timeout.saturating_sub(t0.elapsed());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "no echo reply"));
        }
        s.set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
        match (&*s).read(&mut buf) {
            Ok(n) if is_reply(&buf[..n], seq) => return Ok(t0.elapsed()),
            Ok(_) => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "no echo reply"));
            }
            Err(e) => return Err(e),
        }
    }
}

fn tcp_probe(ifname: &str, target: Ipv4Addr, port: u16, timeout: Duration) -> io::Result<Duration> {
    let s = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    s.bind_device(Some(ifname.as_bytes()))?;
    let t0 = Instant::now();
    match s.connect_timeout(&SocketAddrV4::new(target, port).into(), timeout) {
        Ok(()) => Ok(t0.elapsed()),
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => Ok(t0.elapsed()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auxdata_status_decides_checksum() {
        const W: usize = std::mem::size_of::<usize>();
        let hdr = (W + 8 + W - 1) & !(W - 1);
        let cmsg = |level: i32, typ: i32, status: u32| {
            let mut v = Vec::new();
            v.extend_from_slice(&(hdr + 20).to_ne_bytes());
            v.extend_from_slice(&level.to_ne_bytes());
            v.extend_from_slice(&typ.to_ne_bytes());
            v.resize(hdr, 0);
            v.extend_from_slice(&status.to_ne_bytes());
            v.extend_from_slice(&[0u8; 16]);
            v.resize((v.len() + W - 1) & !(W - 1), 0);
            v
        };
        assert!(checksum_checkable(&[]));
        assert!(checksum_checkable(&cmsg(SOL_PACKET, PACKET_AUXDATA, 1)));
        assert!(!checksum_checkable(&cmsg(SOL_PACKET, PACKET_AUXDATA, 1 | TP_STATUS_CSUMNOTREADY)));
        assert!(!checksum_checkable(&cmsg(SOL_PACKET, PACKET_AUXDATA, TP_STATUS_CSUM_VALID)));
        assert!(checksum_checkable(&cmsg(1, 2, TP_STATUS_CSUMNOTREADY)));
        assert!(checksum_checkable(&[0xff; 7]));
    }

    #[test]
    fn only_the_reply_to_this_ping_counts() {
        let r = |t: u8, seq: u16| [&[t, 0, 0, 0, 9, 9][..], &seq.to_be_bytes(), b"wand-probe"].concat();
        assert!(is_reply(&r(0, 513), 513));
        assert!(!is_reply(&r(0, 512), 513), "an older ping's");
        assert!(!is_reply(&r(3, 513), 513), "destination unreachable");
        assert!(!is_reply(&r(0, 513)[..7], 513) && !is_reply(&[], 0));
    }

    #[test]
    fn icmp_checksum_known_value() {
        // echo request id 0 seq 1, no payload: 08 00 [f7 fe] 00 00 00 01
        assert_eq!(icmp_checksum(&[8, 0, 0, 0, 0, 0, 0, 1]), 0xf7fe);
    }
}
