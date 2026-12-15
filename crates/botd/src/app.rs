//! What the frontends and the background loops share: the config, the command context (sources,
//! probe, status), the redactor, the notification queues and the monotonic clock.

use crate::commands::{Ctx, Frontend};
use crate::config::{Config, Switches};
use crate::report::Report;
use crate::secret::Redactor;
use crate::status::{self, Shared};
use crate::timefmt::unix_now;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::mpsc;

/// Exit code for "retrying cannot help" (a rejected token, disallowed intents, nothing
/// configured): the unit's RestartPreventExitStatus= keeps systemd from restarting botd.
pub const EXIT_FATAL: u8 = 78;
/// Don't post "router online" again when the previous one is this recent (restart loop).
pub const ONLINE_REPEAT_S: u64 = 600;
/// Access requests are saved to the state directory at most this often (flash wear), and at stop.
pub const ACCESS_SAVE_S: u64 = 60;

pub struct App {
    pub cfg: Config,
    pub ctx: Ctx,
    pub redactor: Redactor,
    pub status_path: PathBuf,
    base: tokio::time::Instant,
    /// The last "router online" post of an earlier run (from `online_stamp`).
    prev_online_post: Option<u64>,
    /// `$STATE_DIRECTORY/last-online` (systemd StateDirectory=botd; only botd reads it). None
    /// outside systemd: then every start posts.
    online_stamp: Option<PathBuf>,
    discord_q: Option<mpsc::Sender<Report>>,
    telegram_q: Option<mpsc::Sender<Report>>,
    /// `$STATE_DIRECTORY/access-requests.json` (None outside systemd: kept in memory only).
    access_file: Option<PathBuf>,
    access_dirty: AtomicBool,
    access_saved: Mutex<Option<tokio::time::Instant>>,
}

impl App {
    pub fn new(
        cfg: Config,
        ctx: Ctx,
        redactor: Redactor,
        status_path: PathBuf,
        online_stamp: Option<PathBuf>,
        discord_q: Option<mpsc::Sender<Report>>,
        telegram_q: Option<mpsc::Sender<Report>>,
    ) -> App {
        let prev_online_post = online_stamp.as_deref().and_then(read_stamp);
        App {
            cfg,
            ctx,
            redactor,
            status_path,
            base: tokio::time::Instant::now(),
            prev_online_post,
            online_stamp,
            discord_q,
            telegram_q,
            access_file: None,
            access_dirty: AtomicBool::new(false),
            access_saved: Mutex::new(None),
        }
    }

    /// Keep the access requests in this file across restarts.
    pub fn with_access_file(mut self, p: Option<PathBuf>) -> App {
        self.access_file = p;
        self
    }

    /// A chat that is not allowed sent /start or /id: remember it (no message text) for rweb's
    /// Telegram access page, and publish it at once.
    pub fn access_request(&self, chat: &crate::telegram::update::Chat, now: u64) {
        status::update(self.status(), |s| {
            crate::telegram::access::record(&mut s.access_requests, chat.id, chat.kind.as_deref(), &chat.display_name(), chat.username.as_deref(), now);
        });
        self.access_dirty.store(true, Ordering::Relaxed);
        self.write_status();
    }

    /// Save the access requests if they changed and the last save is ACCESS_SAVE_S old (or
    /// `force`, at stop).
    pub fn persist_access(&self, force: bool) {
        let Some(p) = &self.access_file else { return };
        if !self.access_dirty.load(Ordering::Relaxed) {
            return;
        }
        let mut last = self.access_saved.lock().unwrap_or_else(|e| e.into_inner());
        if !force && last.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(ACCESS_SAVE_S)) {
            return;
        }
        let list = status::update(self.status(), |s| s.access_requests.clone());
        match crate::telegram::access::save(p, &list) {
            Ok(()) => {
                self.access_dirty.store(false, Ordering::Relaxed);
                *last = Some(tokio::time::Instant::now());
            }
            Err(e) => crate::debug!("{}: {e}", p.display()),
        }
    }

    pub fn status(&self) -> &Shared {
        &self.ctx.status
    }

    /// Milliseconds since start (the gateway's clock).
    pub fn mono_ms(&self) -> u64 {
        self.base.elapsed().as_millis() as u64
    }

    pub fn mono_base(&self) -> tokio::time::Instant {
        self.base
    }

    pub fn switches(&self, f: Frontend) -> Option<Switches> {
        match f {
            Frontend::Discord => self.discord_q.as_ref().and(self.cfg.discord.as_ref()).map(|d| d.notify),
            Frontend::Telegram => self.telegram_q.as_ref().and(self.cfg.telegram.as_ref()).map(|t| t.notify),
        }
    }

    /// Queue a notification for one frontend (dropped, and counted, if its queue is full).
    pub fn queue(&self, f: Frontend, r: Report) {
        let q = match f {
            Frontend::Discord => &self.discord_q,
            Frontend::Telegram => &self.telegram_q,
        };
        if let Some(q) = q {
            match q.try_send(r) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    crate::warn!("{}: notification queue full, dropping one", f.name());
                    status::update(self.status(), |s| s.frontend(f).notifications_failed += 1);
                }
                // the frontend stopped for good (its error is in the log already)
                Err(mpsc::error::TrySendError::Closed(r)) => crate::debug!("{}: stopped, not posting \"{}\"", f.name(), r.title),
            }
        }
    }

    /// A frontend became ready for the first time: post "router online" there if wanted.
    pub fn first_ready(&self, f: Frontend) {
        let Some(sw) = self.switches(f) else { return };
        let now = unix_now();
        let n = crate::notify::Notice::Online;
        if !crate::notify::wanted(&sw, n.kind()) {
            return;
        }
        let snap = self.ctx.sources.snapshot(now);
        if !online_due(self.prev_online_post, now, snap.uptime_s) {
            crate::info!("{}: not repeating \"router online\" (posted less than {} min ago, same boot)", f.name(), ONLINE_REPEAT_S / 60);
            return;
        }
        self.queue(f, crate::views::notice(&n, &snap, self.cfg.mac_bytes_shown));
        status::update(self.status(), |s| s.last_online_post = Some(now));
        if let Some(p) = &self.online_stamp {
            if let Err(e) = std::fs::write(p, format!("{now}\n")) {
                crate::debug!("{}: {e}", p.display());
            }
        }
    }

    /// Record an error for the status file (redacted) and log it.
    pub fn error(&self, f: Frontend, msg: &str) {
        let red = self.redactor.redact(msg);
        crate::warn!("{}: {red}", f.name());
        status::update(self.status(), |s| s.frontend(f).error(unix_now(), &red, &self.redactor));
    }

    pub fn write_status(&self) {
        let snapshot = status::update(self.status(), |s| {
            s.updated = unix_now();
            s.clone()
        });
        if let Err(e) = status::write(&self.status_path, &snapshot) {
            crate::debug!("status {}: {e}", self.status_path.display());
        }
    }
}

fn read_stamp(p: &std::path::Path) -> Option<u64> {
    std::fs::read_to_string(p).ok()?.trim().parse().ok()
}

/// Post "router online"? Not when the last post was less than [`ONLINE_REPEAT_S`] ago in this
/// same boot (a restart loop); always after a reboot (the stamp predates the boot).
pub fn online_due(prev: Option<u64>, now: u64, uptime_s: Option<u64>) -> bool {
    let Some(t) = prev else { return true };
    let booted_at = uptime_s.map(|u| now.saturating_sub(u));
    let same_boot = booted_at.is_none_or(|b| t >= b);
    !(same_boot && now.saturating_sub(t) < ONLINE_REPEAT_S && t <= now)
}

/// `$STATE_DIRECTORY/last-online` (the first directory if systemd lists several).
pub fn online_stamp_path() -> Option<PathBuf> {
    let d = std::env::var_os("STATE_DIRECTORY")?;
    let first = d.to_string_lossy().split(':').next()?.to_string();
    (!first.is_empty()).then(|| PathBuf::from(first).join("last-online"))
}

/// Resolves once the shutdown flag is set (the watch guard is dropped before returning, so the
/// future stays Send).
pub async fn stopped(rx: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = rx.wait_for(|s| *s).await;
}

/// Back off: 2 s doubling up to `cap`.
pub fn backoff(failures: u32, cap: std::time::Duration) -> std::time::Duration {
    std::time::Duration::from_secs(2u64.saturating_pow(failures.min(16)).max(2)).min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_repeat_rule() {
        let now = 1_797_224_703;
        assert!(online_due(None, now, Some(30)), "first ever");
        assert!(!online_due(Some(now - 120), now, Some(3600)), "restarted 2 min after the last post, same boot");
        assert!(online_due(Some(now - 700), now, Some(3600)), "more than 10 min ago");
        assert!(online_due(Some(now - 120), now, Some(60)), "the stamp is from before this boot");
        assert!(!online_due(Some(now - 120), now, None), "no uptime: assume the same boot");
        assert!(online_due(Some(now + 5000), now, Some(60)), "stamp from the future (clock was off): post");
    }

    #[test]
    fn backoff_steps() {
        let cap = std::time::Duration::from_secs(300);
        let v: Vec<u64> = (0..10).map(|f| backoff(f, cap).as_secs()).collect();
        assert_eq!(v, [2, 2, 4, 8, 16, 32, 64, 128, 256, 300]);
    }
}
