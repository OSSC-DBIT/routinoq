//! A netlink socket (Linux only). The `unsafe` in this crate is confined to this file and
//! `packet.rs`: each block is one syscall (socket, bind, getsockname, setsockopt, sendto, recv,
//! poll) on buffers whose pointer and length come from a live Rust value of the stated size.

use crate::consts::{
    NETLINK_ADD_MEMBERSHIP, NETLINK_CAP_ACK, NETLINK_EXT_ACK, NLM_F_ACK, NLM_F_REQUEST,
};
use crate::msg;
use std::collections::VecDeque;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::time::Duration;

/// Default reply timeout for requests, so a lost reply can never hang a caller.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Socket {
    fd: OwnedFd,
    seq: u32,
    port: u32,
    buf: Vec<u8>,
}

fn cvt(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn kernel_addr() -> libc::sockaddr_nl {
    // SAFETY: sockaddr_nl is a plain C struct; all-zero is a valid value (pid 0 = the kernel).
    let mut a: libc::sockaddr_nl = unsafe { zeroed() };
    a.nl_family = libc::AF_NETLINK as libc::sa_family_t;
    a
}

impl Socket {
    /// Open and bind a netlink socket for `protocol` (NETLINK_GENERIC or NETLINK_ROUTE).
    pub fn open(protocol: i32) -> io::Result<Socket> {
        // SAFETY: plain syscall with constant arguments; the fd is wrapped in an OwnedFd next.
        let raw = cvt(unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_RAW | libc::SOCK_CLOEXEC,
                protocol,
            )
        })?;
        // SAFETY: `raw` was just returned by socket() and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let mut addr = kernel_addr(); // nl_pid 0 at bind time: the kernel assigns our port id
        let len = size_of::<libc::sockaddr_nl>() as libc::socklen_t;
        // SAFETY: `addr` is a valid sockaddr_nl and `len` is its size.
        cvt(unsafe { libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), len) })?;
        let mut got = len;
        // SAFETY: `addr`/`got` describe a writable sockaddr_nl of the given size.
        cvt(unsafe { libc::getsockname(fd.as_raw_fd(), (&raw mut addr).cast(), &mut got) })?;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() | 1);
        let s = Socket {
            fd,
            seq: seed,
            port: addr.nl_pid,
            buf: vec![0; 64 * 1024],
        };
        // Best effort: shorter error messages, extended error info.
        let _ = s.set_int(libc::SOL_NETLINK, NETLINK_CAP_ACK, 1);
        let _ = s.set_int(libc::SOL_NETLINK, NETLINK_EXT_ACK, 1);
        s.set_read_timeout(Some(REQUEST_TIMEOUT))?;
        Ok(s)
    }

    pub fn port(&self) -> u32 {
        self.port
    }

    fn set_int(&self, level: libc::c_int, name: libc::c_int, value: libc::c_int) -> io::Result<()> {
        // SAFETY: `value` is a live c_int and its size is passed.
        cvt(unsafe {
            libc::setsockopt(
                self.fd.as_raw_fd(),
                level,
                name,
                (&raw const value).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        })
        .map(drop)
    }

    /// Receive the multicast group `group` (an id from the generic netlink controller).
    pub fn join_group(&self, group: u32) -> io::Result<()> {
        let g = libc::c_int::try_from(group)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "group id"))?;
        self.set_int(libc::SOL_NETLINK, NETLINK_ADD_MEMBERSHIP, g)
    }

    /// Receive timeout; `None` blocks forever. Durations under 1 ms are rounded up to 1 ms
    /// (a zero timeval would mean "forever").
    pub fn set_read_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        let tv = match t {
            None => libc::timeval {
                tv_sec: 0,
                tv_usec: 0,
            },
            Some(d) => {
                let d = d.max(Duration::from_millis(1));
                libc::timeval {
                    tv_sec: d.as_secs().min(i32::MAX as u64) as libc::time_t,
                    tv_usec: d.subsec_micros() as libc::suseconds_t,
                }
            }
        };
        // SAFETY: `tv` is a live timeval and its size is passed.
        cvt(unsafe {
            libc::setsockopt(
                self.fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_RCVTIMEO,
                (&raw const tv).cast(),
                size_of::<libc::timeval>() as libc::socklen_t,
            )
        })
        .map(drop)
    }

    /// Send one message to the kernel; returns its sequence number.
    pub fn send(&mut self, ty: u16, flags: u16, payload: &[u8]) -> io::Result<u32> {
        self.seq = self.seq.wrapping_add(1);
        let m = msg::build(ty, flags, self.seq, payload);
        let dst = kernel_addr();
        // SAFETY: `m` is a live buffer of m.len() bytes; `dst` is a valid sockaddr_nl.
        let n = unsafe {
            libc::sendto(
                self.fd.as_raw_fd(),
                m.as_ptr().cast(),
                m.len(),
                0,
                (&raw const dst).cast(),
                size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize != m.len() {
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "short netlink send",
            ));
        }
        Ok(self.seq)
    }

    /// Receive one datagram into the internal buffer; a timeout is `ErrorKind::TimedOut`.
    pub fn recv(&mut self) -> io::Result<&[u8]> {
        // SAFETY: `self.buf` is a live, writable buffer of buf.len() bytes.
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                self.buf.as_mut_ptr().cast(),
                self.buf.len(),
                0,
            )
        };
        if n < 0 {
            let e = io::Error::last_os_error();
            return Err(match e.kind() {
                io::ErrorKind::WouldBlock => {
                    io::Error::new(io::ErrorKind::TimedOut, "netlink reply timed out")
                }
                _ => e,
            });
        }
        Ok(&self.buf[..n as usize])
    }

    /// Send a request and collect the payloads of its reply messages: until NLMSG_DONE for a
    /// dump (the kernel sends no ACK after a dump), until the ACK otherwise. A negative error
    /// code becomes an `io::Error` with that errno.
    pub fn request(&mut self, ty: u16, flags: u16, payload: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let seq = self.send(ty, flags | NLM_F_REQUEST | NLM_F_ACK, payload)?;
        let mut out = Vec::new();
        loop {
            let data = self.recv()?;
            for m in msg::iter(data) {
                if m.seq != seq {
                    continue; // a late reply to an earlier, timed-out request, or an event
                }
                if let Some(e) = m.error() {
                    if e == 0 {
                        return Ok(out);
                    }
                    return Err(io::Error::from_raw_os_error(-e));
                }
                if m.is_done() {
                    return Ok(out);
                }
                // A non-dump reply is followed by the ACK (NLM_F_ACK), so keep reading either way.
                out.push(m.payload.to_vec());
            }
        }
    }
}

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

impl Socket {
    /// Receive buffer size (SO_RCVBUF), best effort: a socket that receives frames and events
    /// should not overflow (ENOBUFS) during a burst.
    pub fn set_recv_buffer(&self, bytes: usize) -> io::Result<()> {
        let v = libc::c_int::try_from(bytes).unwrap_or(libc::c_int::MAX);
        self.set_int(libc::SOL_SOCKET, libc::SO_RCVBUF, v)
    }

    /// One datagram if one is waiting, without blocking.
    pub fn try_recv(&mut self) -> io::Result<Option<&[u8]>> {
        // SAFETY: `self.buf` is a live, writable buffer of buf.len() bytes.
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd(),
                self.buf.as_mut_ptr().cast(),
                self.buf.len(),
                libc::MSG_DONTWAIT,
            )
        };
        if n < 0 {
            let e = io::Error::last_os_error();
            return match e.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(None),
                _ => Err(e),
            };
        }
        Ok(Some(&self.buf[..n as usize]))
    }

    /// Like [`Socket::request`] on a socket that also receives events or registered frames:
    /// messages that are not part of the reply are kept in `keep` as (netlink type, payload)
    /// instead of being dropped.
    pub fn request_keep(
        &mut self,
        ty: u16,
        flags: u16,
        payload: &[u8],
        keep: &mut VecDeque<(u16, Vec<u8>)>,
    ) -> io::Result<Vec<Vec<u8>>> {
        let seq = self.send(ty, flags | NLM_F_REQUEST | NLM_F_ACK, payload)?;
        let mut out = Vec::new();
        loop {
            let data = self.recv()?;
            let mut done: Option<io::Result<()>> = None;
            for m in msg::iter(data) {
                if m.seq != seq || done.is_some() {
                    keep.push_back((m.ty, m.payload.to_vec()));
                    continue;
                }
                if let Some(e) = m.error() {
                    done = Some(if e == 0 {
                        Ok(())
                    } else {
                        Err(io::Error::from_raw_os_error(-e))
                    });
                } else if m.is_done() {
                    done = Some(Ok(()));
                } else {
                    out.push(m.payload.to_vec());
                }
            }
            if let Some(d) = done {
                return d.map(|()| out);
            }
        }
    }
}

/// Wait until one of `fds` is readable (or has an error) or `timeout` passes; one flag per fd.
/// An interrupted wait returns all false.
pub fn poll(fds: &[BorrowedFd<'_>], timeout: Duration) -> io::Result<Vec<bool>> {
    let mut p: Vec<libc::pollfd> = fds
        .iter()
        .map(|f| libc::pollfd {
            fd: f.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        })
        .collect();
    // round up: a timeout under 1 ms must not become a busy loop of zero-timeout polls
    let ms = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int;
    // SAFETY: `p` is a live, writable array of p.len() pollfd structs.
    let r = unsafe { libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, ms) };
    if r < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(vec![false; p.len()]);
        }
        return Err(e);
    }
    Ok(p.iter()
        .map(|x| x.revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0)
        .collect())
}
