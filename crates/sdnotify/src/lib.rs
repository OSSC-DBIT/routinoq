//! systemd service notifications, without libsystemd: one datagram to `$NOTIFY_SOCKET`.
//!
//! The daemons use it for the service watchdog: a unit with `WatchdogSec=` (and
//! `NotifyAccess=main`) is killed and restarted by systemd unless the daemon sends `WATCHDOG=1`
//! more often than that. A daemon must send it only from the loop whose progress it proves (its
//! main event loop, or a task on its single-threaded runtime), never from a helper thread of its
//! own: a hung daemon must stop pinging.
//!
//! Without `$WATCHDOG_USEC` (no `WatchdogSec=` in the unit, or run by hand) nothing is sent, so
//! a binary with the pings behaves as before under an older unit.

use std::io;
use std::os::unix::net::UnixDatagram;
use std::time::{Duration, Instant};

/// Where systemd listens: a path, or a Linux abstract name (`@name` in the variable).
fn socket_from(var: Option<&str>) -> Option<String> {
    let v = var?.trim();
    if v.is_empty() { None } else { Some(v.to_string()) }
}

/// How often to ping: half of `$WATCHDOG_USEC`, only when `$WATCHDOG_PID` (if set) is us.
fn interval_from(usec: Option<&str>, pid: Option<&str>, me: u32) -> Option<Duration> {
    if let Some(p) = pid {
        if p.trim().parse::<u32>().ok()? != me {
            return None;
        }
    }
    let us: u64 = usec?.trim().parse().ok().filter(|u| *u > 0)?;
    Some(Duration::from_micros(us / 2).max(Duration::from_millis(500)))
}

fn send_to(path: &str, msg: &str) -> io::Result<()> {
    let sock = UnixDatagram::unbound()?;
    if let Some(name) = path.strip_prefix('@') {
        #[cfg(target_os = "linux")]
        {
            use std::os::linux::net::SocketAddrExt;
            let addr = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes())?;
            sock.send_to_addr(msg.as_bytes(), &addr)?;
            return Ok(());
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = name;
            return Err(io::Error::new(io::ErrorKind::Unsupported, "abstract sockets are Linux-only"));
        }
    }
    sock.send_to(msg.as_bytes(), path)?;
    Ok(())
}

/// The service watchdog, as the environment set it up.
#[derive(Debug)]
pub struct Watchdog {
    socket: String,
    every: Duration,
    last: Option<Instant>,
    failed: bool,
}

impl Watchdog {
    /// None when systemd does not watch this process (no `WatchdogSec=`, or not started by it).
    pub fn from_env() -> Option<Watchdog> {
        let var = |k: &str| std::env::var(k).ok();
        let socket = socket_from(var("NOTIFY_SOCKET").as_deref())?;
        let every = interval_from(var("WATCHDOG_USEC").as_deref(), var("WATCHDOG_PID").as_deref(), std::process::id())?;
        Some(Watchdog { socket, every, last: None, failed: false })
    }

    /// How often `ping` sends (half the watchdog timeout).
    pub fn every(&self) -> Duration {
        self.every
    }

    /// Send `WATCHDOG=1` if half the timeout has passed since the last one (call it from the
    /// loop it vouches for, as often as convenient). An error is reported once (by the return
    /// value), then the pings go on.
    pub fn ping(&mut self) -> Option<io::Error> {
        if self.last.is_some_and(|t| t.elapsed() < self.every) {
            return None;
        }
        self.ping_now()
    }

    /// Send `WATCHDOG=1` now, for a caller with its own timer at `every()` (gating it again
    /// could stretch the gap to almost twice the interval).
    pub fn ping_now(&mut self) -> Option<io::Error> {
        self.last = Some(Instant::now());
        match send_to(&self.socket, "WATCHDOG=1") {
            Ok(()) => {
                self.failed = false;
                None
            }
            Err(e) if !self.failed => {
                self.failed = true;
                Some(e)
            }
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_is_half_the_timeout_and_only_for_us() {
        assert_eq!(interval_from(Some("30000000"), None, 7), Some(Duration::from_secs(15)));
        assert_eq!(interval_from(Some("30000000"), Some("7"), 7), Some(Duration::from_secs(15)));
        assert_eq!(interval_from(Some("30000000"), Some("8"), 7), None, "another process's watchdog");
        assert_eq!(interval_from(None, None, 7), None);
        assert_eq!(interval_from(Some("0"), None, 7), None);
        assert_eq!(interval_from(Some("x"), None, 7), None);
        assert_eq!(interval_from(Some("100"), None, 7), Some(Duration::from_millis(500)), "never a busy loop");
        assert_eq!(socket_from(Some(" ")), None);
        assert_eq!(socket_from(Some("/run/systemd/notify")).as_deref(), Some("/run/systemd/notify"));
    }

    #[test]
    fn pings_reach_the_socket_at_most_once_per_interval() {
        let dir = std::env::temp_dir().join(format!("sdnotify-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notify");
        let rx = UnixDatagram::bind(&path).unwrap();
        rx.set_nonblocking(true).unwrap();
        // no sleeps (the tests run in parallel on a busy machine): the interval is long, and
        // "time has passed" is made by moving the last ping back
        let every = Duration::from_secs(10);
        let mut w = Watchdog { socket: path.to_string_lossy().into_owned(), every, last: None, failed: false };
        let back = |w: &mut Watchdog| w.last = Some(Instant::now() - every - Duration::from_secs(1));
        assert!(w.ping().is_none());
        assert!(w.ping().is_none(), "too soon: not sent");
        let mut buf = [0u8; 64];
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"WATCHDOG=1");
        assert!(rx.recv(&mut buf).is_err(), "only one datagram");
        back(&mut w);
        assert!(w.ping().is_none());
        assert_eq!(rx.recv(&mut buf).unwrap(), 10);
        // ping_now never waits
        assert!(w.ping_now().is_none());
        assert_eq!(rx.recv(&mut buf).unwrap(), 10);
        // a missing socket: reported once, then quiet
        drop(rx);
        std::fs::remove_file(&path).unwrap();
        back(&mut w);
        assert!(w.ping().is_some());
        back(&mut w);
        assert!(w.ping().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
