//! Setting the system clock (CAP_SYS_TIME) and the clock file that carries the last known time
//! across reboots: the board has no battery-backed RTC, so without it every boot starts in 1970
//! (or wherever the kernel/image left it) until SNTP answers.

use crate::sntp::unix_nanos;
use std::io;
use std::path::Path;
use std::time::SystemTime;

const NS: i128 = 1_000_000_000;
/// Clock-file times outside this range are ignored (2024-01-01 .. 2100-01-01).
const SANE: std::ops::Range<i64> = 1_704_067_200..4_102_444_800;

pub fn now_ns() -> i128 {
    unix_nanos(SystemTime::now())
}

/// Set CLOCK_REALTIME to `unix_ns`.
pub fn set(unix_ns: i128) -> io::Result<()> {
    let ts = libc::timespec {
        tv_sec: unix_ns.div_euclid(NS) as libc::time_t,
        tv_nsec: unix_ns.rem_euclid(NS) as libc::c_long,
    };
    // SAFETY: `ts` is a valid, initialised timespec that outlives the call; clock_settime only
    // reads it. There is no safe wrapper for this syscall in std.
    if unsafe { libc::clock_settime(libc::CLOCK_REALTIME, &ts) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Step the clock by `offset_ns` (measured just before).
pub fn step_by(offset_ns: i128) -> io::Result<()> {
    set(now_ns() + offset_ns)
}

/// Record the current time in the clock file.
pub fn save(path: &Path) -> io::Result<()> {
    let secs = now_ns().div_euclid(NS);
    crate::resolv::write_atomic(path, &format!("{secs}\n")).map(drop)
}

/// At start: if the clock is behind the saved time, move it forward to the saved time (never
/// backwards: a clock that is ahead is SNTP's job). Returns the seconds it moved.
pub fn restore(path: &Path) -> io::Result<Option<i64>> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let Ok(saved) = text.trim().parse::<i64>() else {
        return Ok(None);
    };
    if !SANE.contains(&saved) {
        return Ok(None);
    }
    let now = now_ns().div_euclid(NS) as i64;
    if now >= saved {
        return Ok(None);
    }
    set(i128::from(saved) * NS)?;
    Ok(Some(saved - now))
}
