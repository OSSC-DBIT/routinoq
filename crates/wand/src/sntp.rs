//! SNTP (RFC 4330 subset): build a client request, check a server reply, compute the clock
//! offset and round-trip delay. Times are nanoseconds since the Unix epoch (i128), so a board
//! clock that starts at 1970 (no RTC) is handled the same as one that is nearly right.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds from 1900-01-01 (NTP era 0) to 1970-01-01.
pub const NTP_UNIX_OFFSET: i128 = 2_208_988_800;
const NS: i128 = 1_000_000_000;

/// Unix time in nanoseconds (negative before 1970).
pub fn unix_nanos(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

/// 64-bit NTP timestamp (32.32 fixed point, seconds since 1900, wrapping per era).
pub fn to_ntp(unix_ns: i128) -> u64 {
    let ns = unix_ns + NTP_UNIX_OFFSET * NS;
    let secs = ns.div_euclid(NS);
    let frac = ns.rem_euclid(NS);
    let secs32 = (secs as u64) & 0xffff_ffff;
    let frac32 = ((frac << 32) / NS) as u64;
    (secs32 << 32) | frac32
}

/// Back to Unix nanoseconds. Era: seconds values below 2^31 are taken as era 1 (after
/// 2036-02-07), the rest as era 0, which is right for 1968..2104.
pub fn from_ntp(v: u64) -> i128 {
    let secs = (v >> 32) as i128;
    let frac = (v & 0xffff_ffff) as i128;
    let secs = if secs < (1 << 31) {
        secs + (1 << 32)
    } else {
        secs
    };
    (secs - NTP_UNIX_OFFSET) * NS + ((frac * NS) >> 32)
}

/// A client request (LI 0, version 4, mode 3) carrying our transmit time, which a genuine server
/// echoes back as the originate timestamp.
pub fn request(t1: u64) -> [u8; 48] {
    let mut p = [0u8; 48];
    p[0] = 0x23;
    p[40..48].copy_from_slice(&t1.to_be_bytes());
    p
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// How far our clock is behind the server, in nanoseconds (add it to correct).
    pub offset_ns: i128,
    /// Round-trip delay, nanoseconds.
    pub delay_ns: i128,
    pub stratum: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Short,
    NotServer,
    Version,
    Unsynchronized,
    KissOfDeath,
    Spoofed,
    BadTimestamps,
}

fn ts(p: &[u8], at: usize) -> u64 {
    u64::from_be_bytes([
        p[at],
        p[at + 1],
        p[at + 2],
        p[at + 3],
        p[at + 4],
        p[at + 5],
        p[at + 6],
        p[at + 7],
    ])
}

/// Check a reply to the request sent at `t1` (NTP format) and received at `t4_unix_ns`.
pub fn parse_reply(p: &[u8], t1: u64, t1_unix_ns: i128, t4_unix_ns: i128) -> Result<Sample, Error> {
    if p.len() < 48 {
        return Err(Error::Short);
    }
    let li = p[0] >> 6;
    let vn = (p[0] >> 3) & 7;
    let mode = p[0] & 7;
    if mode != 4 {
        return Err(Error::NotServer);
    }
    if !(3..=4).contains(&vn) {
        return Err(Error::Version);
    }
    let stratum = p[1];
    if stratum == 0 {
        return Err(Error::KissOfDeath);
    }
    if li == 3 || stratum > 15 {
        return Err(Error::Unsynchronized);
    }
    if ts(p, 24) != t1 {
        return Err(Error::Spoofed); // originate must echo our transmit timestamp
    }
    let (t2, t3) = (ts(p, 32), ts(p, 40));
    if t2 == 0 || t3 == 0 {
        return Err(Error::BadTimestamps);
    }
    let (t2, t3) = (from_ntp(t2), from_ntp(t3));
    let offset_ns = ((t2 - t1_unix_ns) + (t3 - t4_unix_ns)) / 2;
    let delay_ns = (t4_unix_ns - t1_unix_ns) - (t3 - t2);
    if delay_ns < 0 || t3 < t2 {
        return Err(Error::BadTimestamps);
    }
    Ok(Sample {
        offset_ns,
        delay_ns,
        stratum,
    })
}

/// Of several samples, the one with the lowest delay is the most accurate (NTP's clock filter idea).
pub fn best(samples: &[Sample]) -> Option<Sample> {
    samples.iter().copied().min_by_key(|s| s.delay_ns)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(t1: u64, t2: i128, t3: i128, stratum: u8) -> [u8; 48] {
        let mut p = [0u8; 48];
        p[0] = 0x24; // LI 0, VN 4, mode 4
        p[1] = stratum;
        p[24..32].copy_from_slice(&t1.to_be_bytes());
        p[32..40].copy_from_slice(&to_ntp(t2).to_be_bytes());
        p[40..48].copy_from_slice(&to_ntp(t3).to_be_bytes());
        p
    }

    #[test]
    fn ntp_conversion_round_trips() {
        for unix_s in [
            0i128,
            1_797_166_528,
            2_085_978_496, /* 2036-02-07 */
            2_200_000_000,
            -1,
        ] {
            let ns = unix_s * NS + 123_456_789;
            let back = from_ntp(to_ntp(ns));
            assert!((back - ns).abs() < 2, "{unix_s}: {ns} -> {back}");
        }
        // 1900-based seconds for 1970-01-01 are 2208988800
        assert_eq!(to_ntp(0) >> 32, 2_208_988_800);
    }

    #[test]
    fn offset_and_delay() {
        // Our clock is 1970 (no RTC); the server's is real time; 20 ms each way, 1 ms in the server.
        let real = 1_797_166_528 * NS;
        let ours = 5 * NS;
        let skew = real - ours;
        let t1u = ours;
        let t1 = to_ntp(t1u);
        let t2 = t1u + skew + 20_000_000;
        let t3 = t2 + 1_000_000;
        let t4u = t1u + 41_000_000;
        let s = parse_reply(&reply(t1, t2, t3, 2), t1, t1u, t4u).unwrap();
        assert!(
            (s.offset_ns - skew).abs() < 1_000,
            "offset {} vs {}",
            s.offset_ns,
            skew
        );
        assert!((s.delay_ns - 40_000_000).abs() < 1_000);
        assert_eq!(s.stratum, 2);
    }

    #[test]
    fn rejects_bad_replies() {
        let t1u = 1_797_166_528 * NS;
        let t1 = to_ntp(t1u);
        let good = reply(t1, t1u + 1_000, t1u + 2_000, 1);
        assert!(parse_reply(&good, t1, t1u, t1u + 5_000).is_ok());
        assert_eq!(parse_reply(&good[..40], t1, t1u, t1u), Err(Error::Short));
        let mut p = good;
        p[0] = 0x23; // mode 3 (a client)
        assert_eq!(parse_reply(&p, t1, t1u, t1u), Err(Error::NotServer));
        let mut p = good;
        p[1] = 0;
        assert_eq!(parse_reply(&p, t1, t1u, t1u), Err(Error::KissOfDeath));
        let mut p = good;
        p[0] = 0xe4; // LI 3: unsynchronized
        assert_eq!(parse_reply(&p, t1, t1u, t1u), Err(Error::Unsynchronized));
        assert_eq!(
            parse_reply(&good, t1 + 1, t1u, t1u + 5_000),
            Err(Error::Spoofed)
        );
        let mut p = good;
        p[0] = 0x0c; // version 1
        assert_eq!(parse_reply(&p, t1, t1u, t1u), Err(Error::Version));
        let mut p = good;
        p[40..48].fill(0);
        assert_eq!(
            parse_reply(&p, t1, t1u, t1u + 5_000),
            Err(Error::BadTimestamps)
        );
    }

    #[test]
    fn request_layout() {
        let r = request(0x0102_0304_0506_0708);
        assert_eq!(r[0], 0x23);
        assert_eq!(&r[40..48], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(r[1..40].iter().all(|&b| b == 0));
    }

    #[test]
    fn best_sample_is_lowest_delay() {
        let a = Sample {
            offset_ns: 10,
            delay_ns: 50,
            stratum: 2,
        };
        let b = Sample {
            offset_ns: 12,
            delay_ns: 20,
            stratum: 2,
        };
        assert_eq!(best(&[a, b]), Some(b));
        assert_eq!(best(&[]), None);
    }
}
