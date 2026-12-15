//! Listening sockets with the options routerd needs (socket2; no unsafe).

use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::SocketAddrV4;

/// UDP socket bound to `addr`. On Linux: `device` sets SO_BINDTODEVICE (DHCP must only see the
/// LAN interface), `freebind` allows binding before the address is configured. `reuse` sets
/// SO_REUSEADDR; the DNS socket leaves it off so that another DNS server already on the port
/// (e.g. NetworkManager's dnsmasq in "shared" mode) makes routerd fail loudly at start instead
/// of silently splitting the queries.
pub fn udp(addr: SocketAddrV4, device: Option<&str>, broadcast: bool, freebind: bool, reuse: bool) -> io::Result<std::net::UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(reuse)?;
    if broadcast {
        s.set_broadcast(true)?;
    }
    linux_opts(&s, device, freebind)?;
    s.set_nonblocking(true)?;
    s.bind(&addr.into())?;
    Ok(s.into())
}

pub fn tcp_listener(addr: SocketAddrV4, freebind: bool) -> io::Result<std::net::TcpListener> {
    let s = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    s.set_reuse_address(true)?;
    linux_opts(&s, None, freebind)?;
    s.set_nonblocking(true)?;
    s.bind(&addr.into())?;
    s.listen(64)?;
    Ok(s.into())
}

#[cfg(target_os = "linux")]
fn linux_opts(s: &Socket, device: Option<&str>, freebind: bool) -> io::Result<()> {
    if let Some(d) = device {
        s.bind_device(Some(d.as_bytes()))
            .map_err(|e| io::Error::new(e.kind(), format!("SO_BINDTODEVICE {d}: {e}")))?;
    }
    if freebind {
        s.set_freebind_v4(true)?;
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn linux_opts(_s: &Socket, _device: Option<&str>, _freebind: bool) -> io::Result<()> {
    // Development builds on other systems: no device binding or freebind.
    Ok(())
}
