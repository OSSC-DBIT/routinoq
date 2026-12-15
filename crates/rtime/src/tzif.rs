//! TZif files (RFC 8536, versions 1-4): `/etc/localtime` and `/usr/share/zoneinfo/<Name>`.
//! The 64-bit data block of a v2+ file is used when present; times after the last transition
//! follow the footer's POSIX TZ rule (needed for "slim" files, which list few transitions).

use crate::civil::Civil;
use crate::posix::Posix;
use std::path::{Path, PathBuf};

pub const ZONEINFO: &str = "/usr/share/zoneinfo";
pub const LOCALTIME: &str = "/etc/localtime";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TType {
    /// Seconds east of UTC.
    pub utoff: i32,
    pub dst: bool,
    pub abbr: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tz {
    /// "Asia/Kolkata", "UTC", or what the file was called.
    pub name: String,
    times: Vec<i64>,
    idx: Vec<u8>,
    types: Vec<TType>,
    footer: Option<Posix>,
}

/// A local time and the offset in force.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    pub civil: Civil,
    pub utoff: i32,
    pub dst: bool,
    pub abbr: String,
}

fn be32(b: &[u8]) -> i64 {
    i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn be64(b: &[u8]) -> i64 {
    i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

struct Header {
    version: u8,
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

fn header(b: &[u8]) -> Result<Header, String> {
    if b.len() < 44 || &b[..4] != b"TZif" {
        return Err("not a TZif file".into());
    }
    let n = |i: usize| u32::from_be_bytes([b[20 + 4 * i], b[21 + 4 * i], b[22 + 4 * i], b[23 + 4 * i]]) as usize;
    let h = Header { version: b[4], isutcnt: n(0), isstdcnt: n(1), leapcnt: n(2), timecnt: n(3), typecnt: n(4), charcnt: n(5) };
    if h.typecnt == 0 || h.typecnt > 256 || h.timecnt > 100_000 || h.charcnt > 4096 || h.leapcnt > 1000 {
        return Err("TZif counts out of range".into());
    }
    Ok(h)
}

impl Header {
    fn data_len(&self, tsize: usize) -> usize {
        self.timecnt * tsize + self.timecnt + self.typecnt * 6 + self.charcnt + self.leapcnt * (tsize + 4) + self.isstdcnt + self.isutcnt
    }
}

impl Tz {
    pub fn utc() -> Tz {
        Tz { name: "UTC".into(), times: vec![], idx: vec![], types: vec![TType { utoff: 0, dst: false, abbr: "UTC".into() }], footer: None }
    }

    /// A zone with one fixed offset (tests, and zones like Asia/Kolkata behave the same).
    pub fn fixed(name: &str, utoff: i32) -> Tz {
        Tz { name: name.into(), times: vec![], idx: vec![], types: vec![TType { utoff, dst: false, abbr: name.into() }], footer: None }
    }

    pub fn parse(bytes: &[u8], name: &str) -> Result<Tz, String> {
        let h1 = header(bytes)?;
        let v1_len = 44 + h1.data_len(4);
        if bytes.len() < v1_len {
            return Err("truncated TZif file".into());
        }
        let (h, body, tsize, rest) = if h1.version >= b'2' {
            let b2 = &bytes[v1_len..];
            let h2 = header(b2)?;
            let len = 44 + h2.data_len(8);
            if b2.len() < len {
                return Err("truncated TZif v2 data".into());
            }
            (h2, &b2[44..len], 8, &b2[len..])
        } else {
            (h1, &bytes[44..v1_len], 4, &[][..])
        };
        let mut o = 0;
        let mut times = Vec::with_capacity(h.timecnt);
        for _ in 0..h.timecnt {
            times.push(if tsize == 8 { be64(&body[o..]) } else { be32(&body[o..]) });
            o += tsize;
        }
        let idx: Vec<u8> = body[o..o + h.timecnt].to_vec();
        o += h.timecnt;
        if idx.iter().any(|&i| usize::from(i) >= h.typecnt) {
            return Err("TZif type index out of range".into());
        }
        if times.windows(2).any(|w| w[0] >= w[1]) {
            return Err("TZif transitions out of order".into());
        }
        let ttinfo = &body[o..o + h.typecnt * 6];
        o += h.typecnt * 6;
        let chars = &body[o..o + h.charcnt];
        let mut types = Vec::with_capacity(h.typecnt);
        for t in ttinfo.chunks(6) {
            let utoff = i32::from_be_bytes([t[0], t[1], t[2], t[3]]);
            if !(-89_999..=93_599).contains(&utoff) {
                return Err("TZif offset out of range".into());
            }
            let ai = usize::from(t[5]);
            let abbr = chars.get(ai..).map(|c| c.split(|&b| b == 0).next().unwrap_or(&[])).unwrap_or(&[]);
            types.push(TType { utoff, dst: t[4] != 0, abbr: String::from_utf8_lossy(abbr).into_owned() });
        }
        let footer = if tsize == 8 && rest.first() == Some(&b'\n') {
            let end = rest[1..].iter().position(|&b| b == b'\n').ok_or("TZif footer not terminated")?;
            let s = std::str::from_utf8(&rest[1..1 + end]).map_err(|_| "TZif footer is not text")?;
            if s.is_empty() { None } else { Some(Posix::parse(s)?) }
        } else {
            None
        };
        Ok(Tz { name: name.to_string(), times, idx, types, footer })
    }

    pub fn from_file(path: &Path, name: &str) -> Result<Tz, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.is_file() || meta.len() > 1 << 20 {
            return Err(format!("{}: not a time zone file", path.display()));
        }
        let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Tz::parse(&b, name).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// A zone by its name (`Asia/Kolkata`) from `root` (normally /usr/share/zoneinfo).
    pub fn named(root: &Path, name: &str) -> Result<Tz, String> {
        if name == "UTC" || name == "Etc/UTC" {
            if let Ok(t) = Tz::from_file(&root.join(name), name) {
                return Ok(t);
            }
            return Ok(Tz { name: name.into(), ..Tz::utc() });
        }
        if !valid_name(name) {
            return Err(format!("{name:?} is not a time zone name"));
        }
        Tz::from_file(&root.join(name), name)
    }

    /// The system's zone (/etc/localtime; its name from the symlink), UTC if there is none.
    pub fn system() -> Tz {
        Tz::system_at(Path::new(LOCALTIME))
    }

    pub fn system_at(localtime: &Path) -> Tz {
        let name = system_name_at(localtime).unwrap_or_else(|| "UTC".into());
        Tz::from_file(localtime, &name).unwrap_or_else(|_| Tz::utc())
    }

    /// (utoff, dst, abbreviation) at UTC instant `t`.
    pub fn at(&self, t: i64) -> (i32, bool, &str) {
        let ty = |i: usize| {
            let x = &self.types[i];
            (x.utoff, x.dst, x.abbr.as_str())
        };
        if self.times.is_empty() || t < self.times[0] {
            return match (&self.footer, self.times.is_empty()) {
                (Some(f), true) => f.at(t),
                _ => ty(0),
            };
        }
        let i = match self.times.binary_search(&t) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        if i + 1 == self.times.len() {
            if let Some(f) = &self.footer {
                return f.at(t);
            }
        }
        ty(usize::from(self.idx[i]))
    }

    pub fn utoff(&self, t: i64) -> i32 {
        self.at(t).0
    }

    /// The local wall clock at UTC instant `t`.
    pub fn local(&self, t: i64) -> Local {
        let (utoff, dst, abbr) = self.at(t);
        Local { civil: Civil::from_secs(t + i64::from(utoff)), utoff, dst, abbr: abbr.to_string() }
    }

    /// The UTC instant of a local wall-clock time. In a gap (clocks jump forward) the time just
    /// after it; in an overlap (clocks go back) the earlier of the two.
    pub fn to_utc(&self, local: &Civil) -> i64 {
        let l = local.to_secs();
        let a = l - i64::from(self.utoff(l - i64::from(self.utoff(l))));
        let mut best: Option<i64> = None;
        for off in [self.utoff(a - 86_400), self.utoff(a), self.utoff(a + 86_400)] {
            let t = l - i64::from(off);
            if self.utoff(t) == off && best.is_none_or(|b| t < b) {
                best = Some(t);
            }
        }
        best.unwrap_or(a)
    }

    /// Instants in (from, to] where the offset changes, with the new offset.
    pub fn changes(&self, from: i64, to: i64) -> Vec<(i64, i32)> {
        let mut cands: Vec<i64> = self.times.iter().copied().filter(|&t| t > from && t <= to).collect();
        if let Some(f) = &self.footer {
            let (y0, y1) = (Civil::from_secs(from).year - 1, Civil::from_secs(to).year + 1);
            for y in y0..=y1 {
                if let Some((s, e)) = f.transitions(y) {
                    cands.extend([s, e].into_iter().filter(|&t| t > from && t <= to));
                }
            }
        }
        cands.sort_unstable();
        cands.dedup();
        cands.into_iter().filter(|&t| self.utoff(t) != self.utoff(t - 1)).map(|t| (t, self.utoff(t))).collect()
    }

    /// Whether the offset ever changes after `from` (a zone with daylight saving time).
    pub fn has_dst_after(&self, from: i64) -> bool {
        self.footer.as_ref().is_some_and(|f| f.dst.is_some()) || self.times.last().is_some_and(|&t| t > from)
    }

    /// "UTC+05:30"
    pub fn offset_label(utoff: i32) -> String {
        let sign = if utoff < 0 { '-' } else { '+' };
        let a = utoff.unsigned_abs();
        if a % 60 != 0 {
            format!("UTC{sign}{:02}:{:02}:{:02}", a / 3600, a % 3600 / 60, a % 60)
        } else {
            format!("UTC{sign}{:02}:{:02}", a / 3600, a % 3600 / 60)
        }
    }
}

/// Zone names: `Area/Location[/Sub]` (or `UTC`), parts of letters, digits, `_`, `+`, `-`; no
/// empty, `.` or `..` part; at most 64 bytes. Never a path.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.split('/').all(|p| {
            !p.is_empty() && p != "." && p != ".." && !p.starts_with('-') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'+' || b == b'-')
        })
}

/// The zone name /etc/localtime points to (`.../zoneinfo/Asia/Kolkata` -> `Asia/Kolkata`).
pub fn system_name() -> Option<String> {
    system_name_at(Path::new(LOCALTIME))
}

pub fn system_name_at(localtime: &Path) -> Option<String> {
    let target: PathBuf = std::fs::read_link(localtime).ok()?;
    let s = target.to_string_lossy();
    let name = s.rsplit_once("zoneinfo/").map(|(_, n)| n.to_string())?;
    valid_name(&name).then_some(name)
}

/// Canonical zone names for a picker: zone1970.tab (else zone.tab) of `root`, plus UTC; sorted.
pub fn zone_names(root: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(root.join("zone1970.tab")).or_else(|_| std::fs::read_to_string(root.join("zone.tab"))).unwrap_or_default();
    let mut v: Vec<String> = text
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split('\t').nth(2))
        .map(str::to_string)
        .filter(|n| valid_name(n))
        .collect();
    v.push("UTC".into());
    v.sort();
    v.dedup();
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::civil::days_from_civil;

    fn data(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/testdata/{}.tzif", env!("CARGO_MANIFEST_DIR"), name.replace('/', "_"))).unwrap()
    }

    fn tz(name: &str) -> Tz {
        Tz::parse(&data(name), name).unwrap()
    }

    fn at(y: i64, m: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, m, d) * 86400 + h * 3600 + mi * 60
    }

    #[test]
    fn kolkata_is_utc_plus_five_thirty() {
        let k = tz("Asia/Kolkata");
        let t = at(2026, 12, 14, 18, 0);
        let l = k.local(t);
        assert_eq!((l.utoff, l.dst, l.abbr.as_str()), (19_800, false, "IST"));
        assert_eq!(l.civil.ymd_hms(), "2026-12-14 23:30:00");
        assert_eq!(k.to_utc(&l.civil), t);
        assert!(k.changes(t, t + 400 * 86400).is_empty() && !k.has_dst_after(t));
        assert_eq!(Tz::offset_label(19_800), "UTC+05:30");
        assert_eq!(Tz::offset_label(-3600 * 3 - 1800), "UTC-03:30");
    }

    #[test]
    fn berlin_dst_both_directions() {
        let b = tz("Europe/Berlin");
        assert_eq!(b.utoff(at(2027, 1, 10, 12, 0)), 3600);
        assert_eq!(b.utoff(at(2027, 7, 10, 12, 0)), 7200);
        // 2027-03-28 01:00 UTC: 02:00 CET becomes 03:00 CEST
        let s = at(2027, 3, 28, 1, 0);
        assert_eq!((b.utoff(s - 1), b.utoff(s)), (3600, 7200));
        let ch = b.changes(at(2027, 1, 1, 0, 0), at(2027, 12, 31, 0, 0));
        assert_eq!(ch, vec![(s, 7200), (at(2027, 10, 31, 1, 0), 3600)]);
        // far beyond the table: the footer rule
        assert_eq!(b.utoff(at(2090, 7, 1, 0, 0)), 7200);
        assert_eq!(b.utoff(at(2090, 12, 1, 0, 0)), 3600);
        // a local time in the spring gap and in the autumn overlap
        let gap = Civil { year: 2027, month: 3, day: 28, hour: 2, minute: 30, second: 0, weekday: 6 };
        assert_eq!(b.to_utc(&gap), at(2027, 3, 28, 1, 30), "a non-existent time moves forward by the gap (03:30 CEST)");
        let over = Civil { year: 2027, month: 10, day: 31, hour: 2, minute: 30, second: 0, weekday: 6 };
        assert_eq!(b.to_utc(&over), at(2027, 10, 31, 0, 30), "the first 02:30");
        assert!(b.has_dst_after(at(2027, 1, 1, 0, 0)));
    }

    #[test]
    fn other_zones() {
        let ny = tz("America/New_York");
        assert_eq!(ny.utoff(at(2027, 1, 10, 12, 0)), -5 * 3600);
        assert_eq!(ny.utoff(at(2027, 7, 10, 12, 0)), -4 * 3600);
        assert_eq!(ny.local(at(2027, 7, 10, 12, 0)).abbr, "EDT");
        let lh = tz("Australia/Lord_Howe");
        assert_eq!(lh.utoff(at(2027, 1, 10, 0, 0)), 11 * 3600);
        assert_eq!(lh.utoff(at(2027, 7, 10, 0, 0)), 10 * 3600 + 1800);
        assert_eq!(tz("Asia/Kathmandu").utoff(at(2027, 1, 1, 0, 0)), 5 * 3600 + 45 * 60);
        // Kiritimati skipped 1994-12-31 (UTC-10 to UTC+14)
        let ki = tz("Pacific/Kiritimati");
        assert_eq!(ki.utoff(at(2027, 1, 1, 0, 0)), 14 * 3600);
        assert_eq!(ki.utoff(at(1990, 1, 1, 0, 0)), -10 * 3600);
        let u = tz("UTC");
        assert_eq!(u.utoff(at(2027, 1, 1, 0, 0)), 0);
        assert_eq!(Tz::utc().local(0).civil.ymd_hms(), "1970-01-01 00:00:00");
    }

    #[test]
    fn slim_file_follows_the_footer() {
        // a v2 file with no transitions at all and only the footer (what zic -b slim makes)
        let mut f = Vec::new();
        let hdr = |f: &mut Vec<u8>, typecnt: u32, charcnt: u32| {
            f.extend_from_slice(b"TZif2");
            f.extend_from_slice(&[0; 15]);
            for n in [0u32, 0, 0, 0, typecnt, charcnt] {
                f.extend_from_slice(&n.to_be_bytes());
            }
        };
        hdr(&mut f, 1, 4);
        f.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        f.extend_from_slice(b"UTC\0");
        hdr(&mut f, 1, 4);
        f.extend_from_slice(&3600i32.to_be_bytes());
        f.extend_from_slice(&[0, 0]);
        f.extend_from_slice(b"CET\0");
        f.extend_from_slice(b"\nCET-1CEST,M3.5.0,M10.5.0/3\n");
        let t = Tz::parse(&f, "Slim/Berlin").unwrap();
        assert_eq!(t.utoff(at(2027, 7, 10, 12, 0)), 7200);
        assert_eq!(t.utoff(at(2027, 1, 10, 12, 0)), 3600);
        assert_eq!(t.changes(at(2027, 1, 1, 0, 0), at(2027, 12, 31, 0, 0)).len(), 2);
    }

    #[test]
    fn rejects_bad_files() {
        assert!(Tz::parse(b"", "x").is_err());
        assert!(Tz::parse(b"TZif2 not really a zone file at all, just words ......", "x").is_err());
        let mut b = data("Europe/Berlin");
        b.truncate(b.len() / 2);
        assert!(Tz::parse(&b, "x").is_err());
    }

    #[test]
    fn names() {
        for ok in ["UTC", "Asia/Kolkata", "America/Argentina/Buenos_Aires", "Etc/GMT-5", "Etc/GMT+10"] {
            assert!(valid_name(ok), "{ok}");
        }
        for bad in ["", "/etc/passwd", "../x", "Asia/../../etc", "Asia//Kolkata", "a b", "Asia/Kolkata\n", "-x", &"A".repeat(65)] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        let d = std::env::temp_dir().join(format!("rtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("zoneinfo/Asia")).unwrap();
        std::fs::write(d.join("zoneinfo/Asia/Kolkata"), data("Asia/Kolkata")).unwrap();
        std::fs::write(d.join("zoneinfo/zone1970.tab"), "# comment\nIN\t+2232+08822\tAsia/Kolkata\nDE,DK\t+5230+01322\tEurope/Berlin\tmost of Germany\n").unwrap();
        std::os::unix::fs::symlink(d.join("zoneinfo/Asia/Kolkata"), d.join("localtime")).unwrap();
        assert_eq!(system_name_at(&d.join("localtime")).as_deref(), Some("Asia/Kolkata"));
        let s = Tz::system_at(&d.join("localtime"));
        assert_eq!((s.name.as_str(), s.utoff(0)), ("Asia/Kolkata", 19_800));
        assert_eq!(Tz::system_at(&d.join("missing")), Tz::utc());
        assert_eq!(zone_names(&d.join("zoneinfo")), ["Asia/Kolkata", "Europe/Berlin", "UTC"]);
        assert_eq!(Tz::named(&d.join("zoneinfo"), "Asia/Kolkata").unwrap().utoff(0), 19_800);
        assert!(Tz::named(&d.join("zoneinfo"), "../localtime").is_err());
        assert!(Tz::named(&d.join("zoneinfo"), "Europe/Berlin").is_err(), "not in this root");
        assert_eq!(Tz::named(&d.join("zoneinfo"), "UTC").unwrap().utoff(0), 0);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
