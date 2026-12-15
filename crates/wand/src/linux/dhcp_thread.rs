//! One thread per DHCP WAN: drives the client state machine with real sockets and reports
//! leases to the main loop. The packet socket is open only while there is no address (it sees
//! every IPv4 packet on the link that passes the filter); renew/rebind use a UDP socket.

use super::sockets::{RawDhcp, dhcp_udp};
use crate::dhcp::client::{Action, Client, Dest, Lease, State};
use crate::dhcp::{ipudp, wire};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Longest wait on a socket before checking for commands.
const POLL: Duration = Duration::from_millis(500);

pub enum Cmd {
    Stop { release: bool },
}

pub enum DhcpEvent {
    State(&'static str),
    Bound {
        lease: Lease,
        took: Duration,
        renewed: bool,
    },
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
    pub hostname: Option<String>,
    pub hint: Option<Ipv4Addr>,
    pub seed: u64,
}

pub fn spawn<E: Send + 'static>(
    p: Params,
    tx: Sender<E>,
    wrap: impl Fn(DhcpEvent) -> E + Send + 'static,
) -> std::io::Result<Handle> {
    let (ctx, crx) = channel();
    let join = std::thread::Builder::new()
        .name(format!("wand-dhcp-{}", p.ifname))
        .spawn(move || run(p, crx, move |e| tx.send(wrap(e)).is_ok()))?;
    Ok(Handle {
        tx: ctx,
        join: Some(join),
    })
}

fn run(p: Params, cmds: Receiver<Cmd>, emit: impl Fn(DhcpEvent) -> bool) {
    let mut c = Client::new(p.mac, p.hostname.clone(), p.seed, Instant::now());
    let mut acts = c.start(Instant::now(), p.hint);
    let mut raw: Option<RawDhcp> = None;
    let mut udp: Option<UdpSocket> = None;
    let mut last_state: Option<State> = None;
    let mut ip_id = p.seed as u16;
    let mut buf = vec![0u8; 2048];
    let mut last_err: Option<(String, Instant)> = None;
    let mut complain = |what: String| {
        // one line per distinct problem per minute
        let now = Instant::now();
        if last_err
            .as_ref()
            .is_none_or(|(w, t)| *w != what || now.duration_since(*t) > Duration::from_secs(60))
        {
            crate::warn!("dhcp {}: {what}", p.ifname);
            last_err = Some((what, now));
        }
    };

    loop {
        for a in acts.drain(..) {
            match a {
                Action::Send {
                    packet,
                    dest,
                    raw: true,
                    kind,
                } => {
                    if raw.is_none() {
                        match RawDhcp::open(p.ifindex) {
                            Ok(r) => raw = Some(r),
                            Err(e) => complain(format!("packet socket: {e}")),
                        }
                    }
                    let dst = match dest {
                        Dest::Broadcast => Ipv4Addr::BROADCAST,
                        Dest::Unicast(ip) => ip,
                    };
                    let frame = ipudp::build(
                        Ipv4Addr::UNSPECIFIED,
                        dst,
                        wire::CLIENT_PORT,
                        wire::SERVER_PORT,
                        ip_id,
                        &packet,
                    );
                    ip_id = ip_id.wrapping_add(1);
                    if let Some(r) = &raw {
                        match r.send(&frame) {
                            Ok(()) => {
                                crate::debug!("dhcp {}: sent {}", p.ifname, wire::msg::name(kind))
                            }
                            Err(e) => complain(format!("sending {}: {e}", wire::msg::name(kind))),
                        }
                    }
                }
                Action::Send {
                    packet,
                    dest,
                    raw: false,
                    kind,
                } => {
                    if udp.is_none() {
                        match dhcp_udp(&p.ifname) {
                            Ok(u) => udp = Some(u),
                            Err(e) => complain(format!("UDP socket: {e}")),
                        }
                    }
                    let dst = match dest {
                        Dest::Broadcast => Ipv4Addr::BROADCAST,
                        Dest::Unicast(ip) => ip,
                    };
                    if let Some(u) = &udp {
                        match u.send_to(&packet, SocketAddrV4::new(dst, wire::SERVER_PORT)) {
                            Ok(_) => crate::debug!(
                                "dhcp {}: sent {} to {dst}",
                                p.ifname,
                                wire::msg::name(kind)
                            ),
                            Err(e) => {
                                complain(format!("sending {} to {dst}: {e}", wire::msg::name(kind)))
                            }
                        }
                    }
                }
                Action::Bound {
                    lease,
                    took,
                    renewed,
                } => {
                    if !emit(DhcpEvent::Bound {
                        lease,
                        took,
                        renewed,
                    }) {
                        return;
                    }
                }
                Action::Lost { reason } => {
                    if !emit(DhcpEvent::Lost(reason)) {
                        return;
                    }
                }
            }
        }
        if last_state != Some(c.state()) {
            last_state = Some(c.state());
            if !emit(DhcpEvent::State(c.state().name())) {
                return;
            }
        }
        if !c.needs_raw() {
            raw = None;
        }
        if !matches!(c.state(), State::Renewing | State::Rebinding) {
            udp = None;
        }

        let now = Instant::now();
        let until = c.next_deadline().map(|d| d.saturating_duration_since(now));
        let got: Option<Vec<u8>> = match c.state() {
            State::Selecting | State::Requesting | State::InitReboot => {
                match cmds.try_recv() {
                    Ok(Cmd::Stop { release }) => return stop(&mut c, release, &p),
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => {}
                }
                let wait = until.unwrap_or(POLL).min(POLL);
                match &raw {
                    Some(r) => match r.recv(&mut buf, wait) {
                        Ok(Some((n, check_udp))) => {
                            ipudp::parse_checked(&buf[..n], wire::CLIENT_PORT, check_udp)
                                .map(|(_, _, pl)| pl.to_vec())
                        }
                        Ok(None) => None,
                        Err(e) => {
                            complain(format!("receiving: {e}"));
                            std::thread::sleep(wait);
                            None
                        }
                    },
                    None => {
                        std::thread::sleep(wait);
                        None
                    }
                }
            }
            State::Renewing | State::Rebinding => {
                match cmds.try_recv() {
                    Ok(Cmd::Stop { release }) => return stop(&mut c, release, &p),
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => {}
                }
                let wait = until
                    .unwrap_or(POLL)
                    .min(POLL)
                    .max(Duration::from_millis(1));
                match &udp {
                    Some(u) => {
                        let _ = u.set_read_timeout(Some(wait));
                        match u.recv_from(&mut buf) {
                            Ok((n, _)) => Some(buf[..n].to_vec()),
                            Err(_) => None,
                        }
                    }
                    None => {
                        std::thread::sleep(wait);
                        None
                    }
                }
            }
            // Bound (waiting for T1) or Init (pausing after a NAK): nothing to listen to.
            State::Bound | State::Init => {
                let wait = until.unwrap_or(Duration::from_secs(3600));
                match cmds.recv_timeout(wait) {
                    Ok(Cmd::Stop { release }) => return stop(&mut c, release, &p),
                    Err(RecvTimeoutError::Disconnected) => return,
                    Err(RecvTimeoutError::Timeout) => None,
                }
            }
        };
        let now = Instant::now();
        if let Some(payload) = got {
            if let Ok(r) = wire::parse_reply(&payload) {
                acts = c.on_reply(now, &r);
            }
        }
        if acts.is_empty() {
            acts = c.on_timer(now);
        }
    }
}

fn stop(c: &mut Client, release: bool, p: &Params) {
    if !release {
        return;
    }
    if let Some(Action::Send {
        packet,
        dest: Dest::Unicast(srv),
        ..
    }) = c.release(Instant::now())
    {
        match dhcp_udp(&p.ifname)
            .and_then(|u| u.send_to(&packet, SocketAddrV4::new(srv, wire::SERVER_PORT)))
        {
            Ok(_) => crate::info!("dhcp {}: released the lease to {srv}", p.ifname),
            Err(e) => crate::warn!("dhcp {}: release to {srv}: {e}", p.ifname),
        }
    }
}
