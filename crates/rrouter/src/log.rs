//! Logging in the shape of Go's `log/slog` default handler, which arduino-router uses
//! (`main.go` `slog.SetLogLoggerLevel`): `2026/12/13 06:01:28 INFO msg key=value ...` on stderr.
//! Under journald (`JOURNAL_STREAM` set) the timestamp is left out: the journal adds its own.
//! The message texts of the events people grep for are kept identical to the Go router
//! ("Executed after-ready command successfully", "Opened serial connection", ...).

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

static VERBOSE: AtomicBool = AtomicBool::new(false);

/// `-v/--verbose`: slog.LevelDebug instead of slog.LevelInfo.
pub fn set_verbose(on: bool) {
    VERBOSE.store(on, Ordering::Relaxed);
}

pub fn debug_enabled() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

fn journald() -> bool {
    static J: OnceLock<bool> = OnceLock::new();
    *J.get_or_init(|| std::env::var_os("JOURNAL_STREAM").is_some())
}

/// slog's text handler quotes a value when it is empty or contains spaces, '=' or quotes.
fn push_value(out: &mut String, v: &str) {
    if v.is_empty() || v.chars().any(|c| c.is_whitespace() || c == '=' || c == '"' || c.is_control()) {
        let _ = write!(out, "{v:?}");
    } else {
        out.push_str(v);
    }
}

/// UTC civil time from the Unix epoch (the board runs in UTC; no timezone database needed).
fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    // Howard Hinnant's days-to-civil algorithm
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}/{m:02}/{d:02} {:02}:{:02}:{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

pub fn emit(level: &str, msg: &str, kv: &[(&str, &dyn std::fmt::Display)]) {
    if level == "DEBUG" && !debug_enabled() {
        return;
    }
    let mut line = String::with_capacity(64 + msg.len());
    if !journald() {
        line.push_str(&timestamp());
        line.push(' ');
    }
    line.push_str(level);
    line.push(' ');
    line.push_str(msg);
    for (k, v) in kv {
        line.push(' ');
        line.push_str(k);
        line.push('=');
        push_value(&mut line, &v.to_string());
    }
    eprintln!("{line}");
}

#[macro_export]
macro_rules! info {
    ($msg:expr $(, $k:literal => $v:expr)* $(,)?) => {
        $crate::log::emit("INFO", &$msg, &[$(($k, &$v as &dyn ::std::fmt::Display)),*])
    };
}
#[macro_export]
macro_rules! warn {
    ($msg:expr $(, $k:literal => $v:expr)* $(,)?) => {
        $crate::log::emit("WARN", &$msg, &[$(($k, &$v as &dyn ::std::fmt::Display)),*])
    };
}
#[macro_export]
macro_rules! error {
    ($msg:expr $(, $k:literal => $v:expr)* $(,)?) => {
        $crate::log::emit("ERROR", &$msg, &[$(($k, &$v as &dyn ::std::fmt::Display)),*])
    };
}
#[macro_export]
macro_rules! debug {
    ($msg:expr $(, $k:literal => $v:expr)* $(,)?) => {
        if $crate::log::debug_enabled() {
            $crate::log::emit("DEBUG", &$msg, &[$(($k, &$v as &dyn ::std::fmt::Display)),*])
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_quoted_like_slog() {
        let mut s = String::new();
        push_value(&mut s, "/usr/bin/gpioset -c /dev/gpiochip1 -t0 70=1");
        assert_eq!(s, "\"/usr/bin/gpioset -c /dev/gpiochip1 -t0 70=1\"");
        let mut s = String::new();
        push_value(&mut s, "/dev/ttyHS1");
        assert_eq!(s, "/dev/ttyHS1");
        let mut s = String::new();
        push_value(&mut s, "");
        assert_eq!(s, "\"\"");
    }

    #[test]
    fn timestamp_shape() {
        let t = timestamp();
        assert_eq!(t.len(), 19, "{t}");
        assert_eq!(&t[4..5], "/");
        assert_eq!(&t[13..14], ":");
    }
}
