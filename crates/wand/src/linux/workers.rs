//! Background workers: health probes and the SNTP client. Both read what they need from
//! `Shared` (updated by the main loop) and report through the main loop's channel.

use super::{clock, sockets};
use crate::config::{Failover, Time};
use crate::sntp;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the workers need from the main loop.
#[derive(Default, Clone)]
pub struct Shared {
    /// (WAN index, interface) of every WAN with a lease and carrier: probed each round.
    pub probe: Vec<(usize, String)>,
    /// A WAN is active (time sync makes sense).
    pub online: bool,
    /// NTP servers from the active WAN's lease (option 42).
    pub dhcp_ntp: Vec<Ipv4Addr>,
}

pub enum WorkerEvent {
    Probe {
        wan: usize,
        rtt: Option<Duration>,
    },
    Time {
        server: String,
        offset_ns: i128,
        delay_ns: i128,
        stepped: bool,
    },
    TimeFailed(String),
}

fn lock(s: &Mutex<Shared>) -> Shared {
    s.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Sleep up to `d`, waking early when `term` is set. Returns false if terminating.
fn nap(d: Duration, term: &AtomicBool) -> bool {
    let step = Duration::from_millis(200);
    let mut left = d;
    while !left.is_zero() {
        if term.load(Ordering::Relaxed) {
            return false;
        }
        let s = left.min(step);
        std::thread::sleep(s);
        left -= s;
    }
    !term.load(Ordering::Relaxed)
}

pub fn spawn_probes<E: Send + 'static>(
    cfg: Failover,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<E>,
    wrap: fn(WorkerEvent) -> E,
    term: Arc<AtomicBool>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("wand-probe".into())
        .spawn(move || {
            let mut seq: u16 = 1;
            while nap(cfg.interval, &term) {
                for (wan, ifname) in lock(&shared).probe {
                    let mut rtt = None;
                    for t in &cfg.probes {
                        seq = seq.wrapping_add(1);
                        if let Ok(r) = sockets::probe(&ifname, *t, cfg.timeout, seq) {
                            rtt = Some(r);
                            break;
                        }
                    }
                    if tx.send(wrap(WorkerEvent::Probe { wan, rtt })).is_err() {
                        return;
                    }
                }
            }
        })?;
    Ok(())
}

/// Up to 4 samples from one server; the lowest-delay one.
fn query(addr: SocketAddr) -> Result<sntp::Sample, String> {
    let s = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    s.connect(addr).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| e.to_string())?;
    let mut samples = Vec::new();
    let mut last = String::from("no reply");
    let mut buf = [0u8; 128];
    for _ in 0..4 {
        let t1u = clock::now_ns();
        let t1 = sntp::to_ntp(t1u);
        if let Err(e) = s.send(&sntp::request(t1)) {
            last = e.to_string();
            continue;
        }
        match s.recv(&mut buf) {
            Ok(n) => match sntp::parse_reply(&buf[..n], t1, t1u, clock::now_ns()) {
                Ok(x) => samples.push(x),
                Err(e) => last = format!("{e:?}"),
            },
            Err(e) => last = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    sntp::best(&samples).ok_or(last)
}

fn candidates(cfg: &Time, sh: &Shared) -> Vec<(String, SocketAddr)> {
    let mut out: Vec<(String, SocketAddr)> = Vec::new();
    let mut push = |label: String, a: SocketAddr| {
        if a.is_ipv4() && !out.iter().any(|(_, b)| *b == a) {
            out.push((label, a));
        }
    };
    if cfg.use_dhcp_servers {
        for ip in &sh.dhcp_ntp {
            push(format!("{ip} (dhcp)"), SocketAddr::from((*ip, 123)));
        }
    }
    for name in &cfg.servers {
        // resolved through /etc/resolv.conf, i.e. the active WAN's DNS
        if let Ok(it) = (name.as_str(), 123).to_socket_addrs() {
            for a in it.filter(SocketAddr::is_ipv4).take(2) {
                push(format!("{name} ({})", a.ip()), a);
            }
        }
    }
    for ip in &cfg.fallback {
        push(ip.to_string(), SocketAddr::from((*ip, 123)));
    }
    out
}

pub fn spawn_time<E: Send + 'static>(
    cfg: Time,
    shared: Arc<Mutex<Shared>>,
    tx: Sender<E>,
    wrap: fn(WorkerEvent) -> E,
    term: Arc<AtomicBool>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("wand-time".into())
        .spawn(move || {
            let mut backoff = Duration::from_secs(15);
            loop {
                // wait for an uplink
                while !lock(&shared).online {
                    if !nap(Duration::from_secs(1), &term) {
                        return;
                    }
                }
                let mut synced = false;
                let mut why = String::from("no servers");
                for (label, addr) in candidates(&cfg, &lock(&shared)) {
                    match query(addr) {
                        Ok(s) => {
                            let stepped = s.offset_ns.abs() > cfg.step_threshold.as_nanos() as i128;
                            if stepped {
                                if let Err(e) = clock::step_by(s.offset_ns) {
                                    why = format!("setting the clock: {e}");
                                    break;
                                }
                            }
                            let _ = clock::save(&cfg.clock_file);
                            synced = true;
                            let ev = WorkerEvent::Time {
                                server: label,
                                offset_ns: s.offset_ns,
                                delay_ns: s.delay_ns,
                                stepped,
                            };
                            if tx.send(wrap(ev)).is_err() {
                                return;
                            }
                            break;
                        }
                        Err(e) => why = format!("{label}: {e}"),
                    }
                }
                let wait = if synced {
                    backoff = Duration::from_secs(15);
                    cfg.interval
                } else {
                    if tx.send(wrap(WorkerEvent::TimeFailed(why))).is_err() {
                        return;
                    }
                    let w = backoff;
                    backoff = (backoff * 2).min(cfg.interval);
                    w
                };
                if !nap(wait, &term) {
                    return;
                }
            }
        })?;
    Ok(())
}
