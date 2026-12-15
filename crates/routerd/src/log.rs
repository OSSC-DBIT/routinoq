//! One-line logging to stderr. Under systemd (JOURNAL_STREAM set) every line starts with a
//! syslog priority prefix (`<6>`), which journald turns into the entry's priority.

use std::fmt;
use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const ERR: u8 = 3;
pub const WARN: u8 = 4;
pub const INFO: u8 = 6;
pub const DEBUG: u8 = 7;

fn journald() -> bool {
    static J: OnceLock<bool> = OnceLock::new();
    *J.get_or_init(|| std::env::var_os("JOURNAL_STREAM").is_some())
}

pub fn debug_enabled() -> bool {
    static D: OnceLock<bool> = OnceLock::new();
    *D.get_or_init(|| std::env::var_os("ROUTERD_DEBUG").is_some())
}

pub fn emit(level: u8, args: fmt::Arguments) {
    if level == DEBUG && !debug_enabled() {
        return;
    }
    let mut e = std::io::stderr().lock();
    let _ = if journald() {
        writeln!(e, "<{level}>{args}")
    } else {
        let name = match level {
            ERR => "error",
            WARN => "warn",
            DEBUG => "debug",
            _ => "info",
        };
        writeln!(e, "{name}: {args}")
    };
}

#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::log::emit($crate::log::INFO, format_args!($($t)*)) } }
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::log::emit($crate::log::WARN, format_args!($($t)*)) } }
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::log::emit($crate::log::ERR, format_args!($($t)*)) } }
#[macro_export]
macro_rules! debug { ($($t:tt)*) => { $crate::log::emit($crate::log::DEBUG, format_args!($($t)*)) } }

/// Allows at most `max` events per 60 s window; the rest are counted and reported when the
/// next window opens. Used for anything a remote peer can trigger (malformed packets, floods).
pub struct RateLimit {
    max: u32,
    window: AtomicU64,
    count: AtomicU32,
}

impl RateLimit {
    pub const fn new(max: u32) -> Self {
        RateLimit { max, window: AtomicU64::new(0), count: AtomicU32::new(0) }
    }

    /// Returns (allowed, suppressed_in_previous_window).
    pub fn check(&self) -> (bool, u32) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() / 60).unwrap_or(0);
        let mut dropped = 0;
        if self.window.swap(now, Ordering::Relaxed) != now {
            let c = self.count.swap(0, Ordering::Relaxed);
            dropped = c.saturating_sub(self.max);
        }
        let c = self.count.fetch_add(1, Ordering::Relaxed);
        (c < self.max, dropped)
    }
}

/// Logs through a rate limiter: `limited!(LIMITER, WARN, "...", args)`.
#[macro_export]
macro_rules! limited {
    ($rl:expr, $lvl:expr, $($t:tt)*) => {{
        let (ok, dropped) = $rl.check();
        if dropped > 0 {
            $crate::log::emit($crate::log::WARN, format_args!("{} similar messages suppressed", dropped));
        }
        if ok {
            $crate::log::emit($lvl, format_args!($($t)*));
        }
    }};
}
