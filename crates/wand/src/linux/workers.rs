//! Background workers: health probes and the SNTP client. Both read what they need from
//! `Shared` (updated by the main loop) and report through the main loop's channel.

use super::{clock, sockets};
use crate::config::{Failover, Time};
use crate::sntp;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// A ping of an earlier round was answered after its time limit.
    Late {
        wan: usize,
        rtt: Duration,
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

/// `nap` between two rounds that also hears late answers to the pings still open, so the rounds keep
/// their pace. Each ping is reported at most once.
fn listen(d: Duration, term: &AtomicBool, open: &mut Vec<(usize, sockets::Unanswered)>, mut late: impl FnMut(usize, Duration)) -> bool {
    let until = Instant::now() + d;
    loop {
        open.retain(|(wan, p)| match p.late() {
            Some(rtt) => {
                late(*wan, rtt);
                false
            }
            None => !p.expired(),
        });
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return !term.load(Ordering::Relaxed);
        }
        if !nap(left.min(Duration::from_millis(200)), term) {
            return false;
        }
    }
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
            let mut open: Vec<(usize, sockets::Unanswered)> = Vec::new();
            while listen(cfg.interval, &term, &mut open, |wan, rtt| {
                let _ = tx.send(wrap(WorkerEvent::Late { wan, rtt }));
            }) {
                for (wan, ifname) in lock(&shared).probe {
                    let mut rtt = None;
                    for t in &cfg.probes {
                        seq = seq.wrapping_add(1);
                        match sockets::probe(&ifname, *t, cfg.timeout, seq) {
                            Ok(r) => {
                                rtt = Some(r);
                                break;
                            }
                            Err(p) => open.extend(p.map(|p| (wan, p))),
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
            let mut ever_synced = false;
            let mut keep = KeepTimer::new(std::time::Instant::now());
            loop {
                // wait for an uplink; the time is still saved meanwhile (an offline router too
                // must not boot further in the past after a power cut)
                while !lock(&shared).online {
                    if !nap(Duration::from_secs(1), &term) {
                        return;
                    }
                    if keep.due(std::time::Instant::now()) {
                        keep_clock(&cfg, ever_synced);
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
                            keep_clock(&cfg, true);
                            ever_synced = true;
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
                // Save the time every few minutes, not just at each sync: power cuts are this
                // board's usual shutdown, and the next boot starts from the last saved time.
                let mut left = wait;
                while !left.is_zero() {
                    let s = left.min(Duration::from_secs(1));
                    if !nap(s, &term) {
                        return;
                    }
                    left -= s;
                    if keep.due(std::time::Instant::now()) {
                        keep_clock(&cfg, ever_synced);
                    }
                }
            }
        })?;
    Ok(())
}

/// How often the time worker records the time, online or not.
const KEEP_EVERY: Duration = Duration::from_secs(300);

/// When the time is next due to be saved (monotonic, so a clock step never skips or doubles one).
struct KeepTimer(std::time::Instant);

impl KeepTimer {
    fn new(now: std::time::Instant) -> Self {
        KeepTimer(now + KEEP_EVERY)
    }
    fn due(&mut self, now: std::time::Instant) -> bool {
        if now < self.0 {
            return false;
        }
        self.0 = now + KEEP_EVERY;
        true
    }
}


/// Record the time in the clock file and systemd's epoch file (see `clock::keep`); a failure is
/// logged once per process, it never stops time sync.
pub fn keep_clock(cfg: &Time, synced: bool) {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if let Err(e) = clock::keep(&cfg.clock_file, cfg.epoch_file.as_deref(), synced) {
        if !WARNED.swap(true, Ordering::Relaxed) {
            crate::warn!("time: keeping the saved time ({} / {}): {e}", cfg.clock_file.display(), cfg.epoch_file.as_ref().map_or("no epoch file".into(), |p| p.display().to_string()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_timer_fires_every_five_minutes_whatever_the_caller_does() {
        let t0 = std::time::Instant::now();
        let mut k = KeepTimer::new(t0);
        assert!(!k.due(t0) && !k.due(t0 + Duration::from_secs(299)));
        assert!(k.due(t0 + Duration::from_secs(300)));
        assert!(!k.due(t0 + Duration::from_secs(301)), "not again right away");
        // a long gap (the caller was blocked) gives one save, not a burst
        assert!(k.due(t0 + Duration::from_secs(5000)));
        assert!(!k.due(t0 + Duration::from_secs(5001)));
        assert!(k.due(t0 + Duration::from_secs(5300)));
    }
}
