//! Pings for the automatic rates: one non-blocking ICMP "ping" socket on the WAN interface, read from
//! the daemon's poll loop. No privilege is needed where net.ipv4.ping_group_range allows it (Debian's
//! default; wand's health checks rely on it too). Without permission the rates simply stay fixed.

use socket2::{Domain, Protocol, Socket, Type};
use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

/// An answer that takes longer is not waited for.
const GIVE_UP: Duration = Duration::from_secs(10);

pub struct Pinger {
    sock: UdpSocket,
    targets: Vec<Ipv4Addr>,
    seq: u16,
    /// sent and not answered: (sequence number, target, when)
    flying: VecDeque<(u16, usize, Instant)>,
}

/// One answer: from which target, when that ping was sent, and its round trip.
pub struct Answer {
    pub target: usize,
    pub sent: Instant,
    pub rtt: Duration,
}

impl Pinger {
    pub fn open(ifname: &str, targets: &[Ipv4Addr]) -> io::Result<Pinger> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4))?;
        s.bind_device(Some(ifname.as_bytes()))?;
        s.set_nonblocking(true)?;
        // the standard library's UdpSocket reads into plain buffers; it works on any datagram socket
        Ok(Pinger { sock: s.into(), targets: targets.to_vec(), seq: 0, flying: VecDeque::new() })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }

    /// One ping to every target. A target that cannot be reached now is like one that does not answer.
    pub fn send(&mut self) {
        while self.flying.front().is_some_and(|f| f.2.elapsed() > GIVE_UP) {
            self.flying.pop_front();
        }
        for (i, to) in self.targets.iter().enumerate() {
            self.seq = self.seq.wrapping_add(1);
            // echo request; the kernel fills in the identifier and the checksum
            let mut p = vec![8u8, 0, 0, 0, 0, 0];
            p.extend_from_slice(&self.seq.to_be_bytes());
            p.extend_from_slice(b"sqmd-auto");
            let now = Instant::now();
            if self.sock.send_to(&p, SocketAddrV4::new(*to, 0)).is_ok() {
                self.flying.push_back((self.seq, i, now));
            }
        }
    }

    /// The answers that are there now (never waits).
    pub fn answers(&mut self) -> Vec<Answer> {
        let mut out = Vec::new();
        let mut buf = [0u8; 256];
        for _ in 0..256 {
            let (n, from) = match self.sock.recv_from(&mut buf) {
                Ok(r) => r,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => continue, // an ICMP error about one of the pings
            };
            if let Some((target, sent)) = self.matches(&buf[..n], from) {
                out.push(Answer { target, sent, rtt: sent.elapsed() });
            }
        }
        out
    }

    /// An echo reply to a ping that is out, from the address it went to.
    fn matches(&mut self, p: &[u8], from: SocketAddr) -> Option<(usize, Instant)> {
        if p.len() < 8 || p[0] != 0 {
            return None;
        }
        let seq = u16::from_be_bytes([p[6], p[7]]);
        let at = self.flying.iter().position(|f| f.0 == seq && from.ip() == self.targets[f.1])?;
        self.flying.remove(at).map(|f| (f.1, f.2))
    }
}
