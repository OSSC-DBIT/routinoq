//! rtime: time zones and weekly schedules for the UNO Q router, without dependencies.
//!
//! - [`Tz`]: a TZif zone file (`/etc/localtime`, `/usr/share/zoneinfo/<Name>`), versions 1-4,
//!   with the POSIX TZ footer for times after the last listed transition. UTC to local and back,
//!   the offset changes in a range (daylight saving time).
//! - [`Window`] / [`Days`]: "on these weekdays from HH:MM to HH:MM" in local time, overnight
//!   windows included, and [`utc_pieces`]: the same as UTC weekday + second ranges for one UTC
//!   offset (what rfw gives nftables, whose `meta day` / `meta hour` match in UTC).
//!
//! Nothing here reads the clock: every function takes the instant, so callers test with fixed
//! times.
#![forbid(unsafe_code)]

pub mod civil;
pub mod posix;
pub mod sched;
pub mod tzif;

pub use civil::Civil;
pub use sched::{DAY_KEYS, DAY_NAMES, DAY_SHORT, Days, UtcPiece, Window, active_at, any_contains, fmt_hm, next_change, parse_hm, utc_pieces};
pub use tzif::{Local, Tz, valid_name, zone_names};

/// Seconds since 1970-01-01 UTC now (0 if the clock is before it).
pub fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}
