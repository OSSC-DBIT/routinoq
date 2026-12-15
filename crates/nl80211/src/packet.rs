//! An AF_PACKET socket for EAPOL (ETH_P_PAE, 0x888e) on one interface (Linux only): how
//! hostapd moves EAPOL frames on mac80211 when nl80211's control port is not used. Datagram
//! mode, so the kernel adds and strips the Ethernet header. Like `socket.rs`, each `unsafe` block
//! is one syscall on live buffers of the stated size.

use crate::consts::ETH_P_PAE;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};

pub struct PaeSocket {
    fd: OwnedFd,
    ifindex: u32,
}

fn sockaddr(ifindex: u32, dest: Option<&[u8; 6]>) -> io::Result<libc::sockaddr_ll> {
    // SAFETY: sockaddr_ll is a plain C struct; all-zero is a valid value.
    let mut a: libc::sockaddr_ll = unsafe { zeroed() };
    a.sll_family = libc::AF_PACKET as libc::c_ushort;
    a.sll_protocol = ETH_P_PAE.to_be();
    a.sll_ifindex = libc::c_int::try_from(ifindex)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "ifindex"))?;
    if let Some(d) = dest {
        a.sll_halen = 6;
        a.sll_addr[..6].copy_from_slice(d);
    }
    Ok(a)
}

impl PaeSocket {
    /// Bind to ETH_P_PAE on `ifindex`, non-blocking. Needs CAP_NET_RAW.
    pub fn open(ifindex: u32) -> io::Result<PaeSocket> {
        // SAFETY: plain syscall with constant arguments; the fd is wrapped in an OwnedFd next.
        let raw = unsafe {
            libc::socket(
                libc::AF_PACKET,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
                libc::c_int::from(ETH_P_PAE.to_be()),
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` was just returned by socket() and nothing else owns it.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let addr = sockaddr(ifindex, None)?;
        // SAFETY: `addr` is a valid sockaddr_ll and its size is passed.
        let r = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&raw const addr).cast(),
                size_of::<libc::sockaddr_ll>() as libc::socklen_t,
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(PaeSocket { fd, ifindex })
    }

    /// Send one EAPOL PDU to `dest` (the kernel builds the Ethernet header from the interface).
    pub fn send(&self, dest: &[u8; 6], pdu: &[u8]) -> io::Result<()> {
        let addr = sockaddr(self.ifindex, Some(dest))?;
        // SAFETY: `pdu` is a live buffer of pdu.len() bytes; `addr` a valid sockaddr_ll.
        let n = unsafe {
            libc::sendto(
                self.fd.as_raw_fd(),
                pdu.as_ptr().cast(),
                pdu.len(),
                0,
                (&raw const addr).cast(),
                size_of::<libc::sockaddr_ll>() as libc::socklen_t,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if n as usize != pdu.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "short EAPOL send"));
        }
        Ok(())
    }

    /// One received EAPOL PDU with its source address, or None when nothing is waiting.
    /// Frames this host sent (PACKET_OUTGOING) are skipped.
    pub fn recv(&self) -> io::Result<Option<([u8; 6], Vec<u8>)>> {
        let mut buf = vec![0u8; 2048];
        loop {
            // SAFETY: sockaddr_ll is a plain C struct; all-zero is a valid value.
            let mut from: libc::sockaddr_ll = unsafe { zeroed() };
            let mut len = size_of::<libc::sockaddr_ll>() as libc::socklen_t;
            // SAFETY: `buf` is a live, writable buffer of buf.len() bytes; `from`/`len`
            // describe a writable sockaddr_ll of the given size.
            let n = unsafe {
                libc::recvfrom(
                    self.fd.as_raw_fd(),
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    libc::MSG_DONTWAIT,
                    (&raw mut from).cast(),
                    &mut len,
                )
            };
            if n < 0 {
                let e = io::Error::last_os_error();
                return match e.kind() {
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Ok(None),
                    _ => Err(e),
                };
            }
            if from.sll_pkttype == libc::PACKET_OUTGOING || from.sll_halen != 6 {
                continue;
            }
            let mut src = [0u8; 6];
            src.copy_from_slice(&from.sll_addr[..6]);
            buf.truncate(n as usize);
            return Ok(Some((src, buf)));
        }
    }

    pub fn ifindex(&self) -> u32 {
        self.ifindex
    }
}

impl AsFd for PaeSocket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}
