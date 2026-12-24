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

/// The time in the clock file, if it holds a sane one.
fn saved(path: &Path) -> Option<i64> {
    let s = std::fs::read_to_string(path).ok()?.trim().parse::<i64>().ok()?;
    SANE.contains(&s).then_some(s)
}

/// Keep the saved time (and the boot epoch file) current. With `synced` the clock is trusted and
/// always recorded; without it (no server answered yet) only a time later than the saved one is:
/// the clock then runs from the last saved time, so it can only be closer to the truth, and a
/// power cut must never leave a file that sends the next boot further into the past.
pub fn keep(path: &Path, epoch: Option<&Path>, synced: bool) -> io::Result<()> {
    let now = now_ns().div_euclid(NS) as i64;
    if !SANE.contains(&now) {
        return Ok(());
    }
    // each file has its own forward-only check: one failing never holds the other back
    let file = if synced || saved(path).is_none_or(|s| s < now) { save(path) } else { Ok(()) };
    let ep = epoch.map_or(Ok(()), |e| touch_epoch(e, synced));
    file.and(ep)
}

/// Set the modification time of systemd's epoch file (`/var/lib/systemd/timesync/clock`) to now.
/// PID 1 moves the clock forward to that time first thing at boot, before any unit or timer runs
/// (it is how the board started at a 2-day-old time on 2026-12-16: timesyncd is off, so nothing
/// kept it current). Unsynced, never move it backwards. The file must exist and belong to root
/// (`deploy harden`): wand has no CAP_FOWNER, and does not create files outside its own directory.
pub fn touch_epoch(path: &Path, synced: bool) -> io::Result<()> {
    let f = std::fs::File::open(path)?;
    let now = SystemTime::now();
    if !synced && f.metadata()?.modified().is_ok_and(|m| m >= now) {
        return Ok(());
    }
    f.set_modified(now)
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("wand-clock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&d);
        d
    }

    #[test]
    fn keep_never_moves_the_saved_time_back_unless_synced() {
        let (c, e) = (tmp("c"), tmp("e"));
        let future = now_ns().div_euclid(NS) as i64 + 86_400;
        std::fs::write(&c, format!("{future}\n")).unwrap();
        let f = std::fs::File::create(&e).unwrap();
        let ahead = SystemTime::now() + Duration::from_secs(86_400);
        f.set_modified(ahead).unwrap();
        keep(&c, Some(&e), false).unwrap();
        assert_eq!(saved(&c), Some(future), "unsynced: a later saved time stays");
        assert_eq!(std::fs::metadata(&e).unwrap().modified().unwrap(), ahead);
        keep(&c, Some(&e), true).unwrap();
        assert!(saved(&c).unwrap() < future, "synced: the clock is trusted");
        assert!(std::fs::metadata(&e).unwrap().modified().unwrap() < ahead);
        let _ = (std::fs::remove_file(&c), std::fs::remove_file(&e));
    }

    #[test]
    fn keep_moves_an_old_time_forward_and_needs_the_epoch_file() {
        let (c, e) = (tmp("c2"), tmp("e2"));
        std::fs::write(&c, "1797431264\n").unwrap();
        assert!(keep(&c, Some(&e), false).is_err(), "a missing epoch file is reported, not created");
        assert!(!e.exists());
        assert!(saved(&c).unwrap() > 1_797_431_264, "the clock file was still written first");
        std::fs::File::create(&e).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_431_264)).unwrap();
        keep(&c, Some(&e), false).unwrap();
        let m = std::fs::metadata(&e).unwrap().modified().unwrap();
        assert!(SystemTime::now().duration_since(m).unwrap() < Duration::from_secs(5));
        std::fs::write(&c, "garbage").unwrap();
        keep(&c, None, false).unwrap();
        assert!(saved(&c).is_some(), "an unreadable file is replaced");
        let _ = (std::fs::remove_file(&c), std::fs::remove_file(&e));
    }
}
