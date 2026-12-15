//! One-line logging to stderr. Under systemd (JOURNAL_STREAM set) each line starts with a syslog
//! priority prefix (`<6>`), which journald turns into the entry's priority. Same style as apd/wgd.
//! (No `log` crate logger is installed, so ureq's and rustls's internal logging stays silent.)

use std::fmt;
use std::io::Write;
use std::sync::OnceLock;

pub const ERR: u8 = 3;
pub const WARN: u8 = 4;
pub const INFO: u8 = 6;
pub const DEBUG: u8 = 7;

fn journald() -> bool {
    static J: OnceLock<bool> = OnceLock::new();
    *J.get_or_init(|| std::env::var_os("JOURNAL_STREAM").is_some())
}

fn debug_enabled() -> bool {
    static D: OnceLock<bool> = OnceLock::new();
    *D.get_or_init(|| std::env::var_os("ALERTD_DEBUG").is_some())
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
