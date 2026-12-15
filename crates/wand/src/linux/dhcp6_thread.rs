//! One thread per IPv6 WAN: the DHCPv6 client (UDP [::]:546 bound to the interface; messages go
//! to ff02::1:2) and a few Router Solicitations at start, because the kernel only solicits when a
//! link comes up and wand may turn RAs on for a link that is already up.

use crate::dhcp6::client::{Action, Binding, Client, Options};
use crate::dhcp6::wire::{self, msg};
use socket2::{Domain, Protocol, Socket, Type};
use std::io;
use std::net::{Ipv6Addr, SocketAddrV6, UdpSocket};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(500);
/// A message that could not be sent (no usable link-local address yet: DAD) is retried this often.
const RESEND: Duration = Duration::from_millis(250);
const RS_COUNT: u32 = 3;
const RS_INTERVAL: Duration = Duration::from_secs(4);

pub enum Cmd {
    Stop { release: bool },
}

pub enum Dhcp6Event {
    State(&'static str),
    Bound { binding: Binding, took: Duration, renewed: bool },
    Lost(String),
}

pub struct Handle {
    tx: Sender<Cmd>,
    join: Option<JoinHandle<()>>,
}

impl Handle {
    pub fn stop(mut self, release: bool) {
        let _ = self.tx.send(Cmd::Stop { release });
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

pub struct Params {
    pub ifname: String,
    pub ifindex: u32,
    pub mac: [u8; 6],
    pub duid: Vec<u8>,
    pub iaid: u32,
    pub opts: Options,
    pub dhcpv6: bool,
    pub hint: Option<Binding>,
    pub seed: u64,
}

pub fn spawn<E: Send + 'static>(p: Params, tx: Sender<E>, wrap: impl Fn(Dhcp6Event) -> E + Send + 'static) -> io::Result<Handle> {
    let (ctx, crx) = channel();
    let join = std::thread::Builder::new()
        .name(format!("wand-dhcp6-{}", p.ifname))
        .spawn(move || run(p, crx, move |e| tx.send(wrap(e)).is_ok()))?;
    Ok(Handle { tx: ctx, join: Some(join) })
}

fn udp546(ifname: &str) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(true)?;
    s.set_reuse_address(true)?;
    s.bind_device(Some(ifname.as_bytes()))?;
    s.bind(&SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, wire::CLIENT_PORT, 0, 0).into())?;
    Ok(s.into())
}

fn send_rs(ifname: &str, ifindex: u32, mac: [u8; 6]) -> io::Result<()> {
    let s = Socket::new(Domain::IPV6, Type::RAW, Some(Protocol::ICMPV6))?;
    s.bind_device(Some(ifname.as_bytes()))?;
    s.set_multicast_hops_v6(255)?;
    s.set_multicast_if_v6(ifindex)?;
    let pkt = crate::ipv6::router_solicitation(mac);
    s.send_to(&pkt, &SocketAddrV6::new(crate::ipv6::ALL_ROUTERS, 0, 0, ifindex).into()).map(drop)
}

fn run(p: Params, cmds: Receiver<Cmd>, emit: impl Fn(Dhcp6Event) -> bool) {
    let mut rs_left = RS_COUNT;
    let mut next_rs = Instant::now();
    let mut last_err: Option<(String, Instant)> = None;
    let mut complain = |what: String| {
        let now = Instant::now();
        if last_err.as_ref().is_none_or(|(w, t)| *w != what || now.duration_since(*t) > Duration::from_secs(60)) {
            crate::warn!("dhcp6 {}: {what}", p.ifname);
            last_err = Some((what, now));
        }
    };
    if !p.dhcpv6 {
        // RAs (SLAAC and the default route) only: solicit, then wait to be stopped.
        loop {
            if rs_left > 0 && Instant::now() >= next_rs {
                if let Err(e) = send_rs(&p.ifname, p.ifindex, p.mac) {
                    crate::debug!("dhcp6 {}: router solicitation: {e}", p.ifname);
                }
                rs_left -= 1;
                next_rs = Instant::now() + RS_INTERVAL;
            }
            match cmds.recv_timeout(if rs_left > 0 { RS_INTERVAL } else { Duration::from_secs(3600) }) {
                Ok(Cmd::Stop { .. }) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(_) => {}
            }
        }
    }
    let mut c = Client::new(p.duid.clone(), p.iaid, p.opts, p.seed, Instant::now());
    let mut acts = c.start(Instant::now(), p.hint.clone());
    let mut sock: Option<UdpSocket> = None;
    let mut pending: Option<(Vec<u8>, u8, Instant)> = None;
    let mut last_state = None;
    let dest = SocketAddrV6::new(wire::ALL_SERVERS, wire::SERVER_PORT, 0, p.ifindex);
    let mut buf = vec![0u8; 2048];
    loop {
        if sock.is_none() {
            match udp546(&p.ifname) {
                Ok(s) => sock = Some(s),
                Err(e) => complain(format!("UDP socket [::]:546: {e}")),
            }
        }
        for a in acts.drain(..) {
            match a {
                Action::Send { packet, kind } => pending = Some((packet, kind, Instant::now())),
                Action::Bound { binding, took, renewed } => {
                    if !emit(Dhcp6Event::Bound { binding, took, renewed }) {
                        return;
                    }
                }
                Action::Lost { reason } => {
                    if !emit(Dhcp6Event::Lost(reason)) {
                        return;
                    }
                }
            }
        }
        if let (Some((packet, kind, at)), Some(s)) = (&pending, &sock) {
            if Instant::now() >= *at {
                match s.send_to(packet, dest) {
                    Ok(_) => {
                        crate::debug!("dhcp6 {}: sent {}", p.ifname, msg::name(*kind));
                        pending = None;
                    }
                    Err(e) => {
                        // EADDRNOTAVAIL until the link-local address has passed DAD: retry soon
                        if e.raw_os_error() != Some(99) {
                            complain(format!("sending {}: {e}", msg::name(*kind)));
                        }
                        pending = Some((packet.clone(), *kind, Instant::now() + RESEND));
                    }
                }
            }
        }
        if rs_left > 0 && Instant::now() >= next_rs {
            if let Err(e) = send_rs(&p.ifname, p.ifindex, p.mac) {
                crate::debug!("dhcp6 {}: router solicitation: {e}", p.ifname);
            }
            rs_left -= 1;
            next_rs = Instant::now() + RS_INTERVAL;
        }
        if last_state != Some(c.state()) {
            last_state = Some(c.state());
            if !emit(Dhcp6Event::State(c.state().name())) {
                return;
            }
        }
        match cmds.try_recv() {
            Ok(Cmd::Stop { release }) => {
                if release {
                    if let (Some(Action::Send { packet, .. }), Some(s)) = (c.release(Instant::now()), &sock) {
                        match s.send_to(&packet, dest) {
                            Ok(_) => crate::info!("dhcp6 {}: released the delegated prefix", p.ifname),
                            Err(e) => crate::warn!("dhcp6 {}: release: {e}", p.ifname),
                        }
                    }
                }
                return;
            }
            Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        let now = Instant::now();
        let mut wait = c.next_deadline().map_or(POLL, |d| d.saturating_duration_since(now)).min(POLL);
        if let Some((_, _, at)) = &pending {
            wait = wait.min(at.saturating_duration_since(now));
        }
        if rs_left > 0 {
            wait = wait.min(next_rs.saturating_duration_since(now));
        }
        let wait = wait.max(Duration::from_millis(1));
        let got = match &sock {
            Some(s) => {
                let _ = s.set_read_timeout(Some(wait));
                match s.recv_from(&mut buf) {
                    Ok((n, _)) => Some(buf[..n].to_vec()),
                    Err(_) => None,
                }
            }
            None => {
                std::thread::sleep(wait);
                None
            }
        };
        let now = Instant::now();
        if let Some(m) = got.as_deref().and_then(|b| wire::parse(b).ok()) {
            crate::debug!("dhcp6 {}: got {}", p.ifname, msg::name(m.msg_type));
            acts = c.on_message(now, &m);
        }
        if acts.is_empty() {
            acts = c.on_timer(now);
        }
    }
}
