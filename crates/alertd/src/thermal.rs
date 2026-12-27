//! Thermal zones: /sys/class/thermal/thermal_zone*/{type,temp} (millidegrees Celsius).
//! On the board: cpuss0-thermal, cpuss1-thermal, mapss-thermal, video-thermal, mdm1-thermal,
//! hm-center-thermal, ... A zone whose temp cannot be read (some return EINVAL/ENODATA while
//! their sensor is off) or holds a nonsense value is skipped, never fatal.

use std::path::Path;

pub const SYS_CLASS_THERMAL: &str = "/sys/class/thermal";

#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    /// The zone's `type`, e.g. "cpuss1-thermal".
    pub name: String,
    pub temp_c: f64,
}

/// What the state machine sees: the hottest watched zone.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub zone: String,
    pub temp_c: f64,
    /// false: no zone matched the configured list, so this is the hottest zone of all.
    pub matched: bool,
}

/// Plausible range for a sensor on this board; anything else is a driver placeholder
/// (e.g. -273000 or 0x7fffffff), not a temperature.
const MIN_MC: i64 = -40_000;
const MAX_MC: i64 = 200_000;

pub fn parse_millicelsius(s: &str) -> Option<f64> {
    let v: i64 = s.trim().parse().ok()?;
    (MIN_MC..=MAX_MC).contains(&v).then_some(v as f64 / 1000.0)
}

/// All readable zones, in zone-number order (thermal_zone2 before thermal_zone10).
pub fn read_zones(dir: &Path) -> Vec<Zone> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut numbered: Vec<(u32, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_str()?.strip_prefix("thermal_zone")?.parse::<u32>().ok()?;
            Some((n, e.path()))
        })
        .collect();
    numbered.sort();
    numbered
        .into_iter()
        .filter_map(|(n, p)| {
            let temp_c = parse_millicelsius(&std::fs::read_to_string(p.join("temp")).ok()?)?;
            let name = std::fs::read_to_string(p.join("type"))
                .ok()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| format!("thermal_zone{n}"));
            Some(Zone { name, temp_c })
        })
        .collect()
}

/// `prefix*` matches by prefix, anything else exactly.
pub fn matches(pattern: &str, zone: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => zone.starts_with(prefix),
        None => zone == pattern,
    }
}

fn hottest<'a>(zones: impl Iterator<Item = &'a Zone>) -> Option<&'a Zone> {
    // first of equals wins, so the choice is stable between samples
    zones.fold(None, |best: Option<&Zone>, z| match best {
        Some(b) if b.temp_c >= z.temp_c => Some(b),
        _ => Some(z),
    })
}

/// The hottest zone matching `patterns`; if none matches, the hottest zone of all.
pub fn select(zones: &[Zone], patterns: &[String]) -> Option<Reading> {
    let watched = hottest(zones.iter().filter(|z| patterns.iter().any(|p| matches(p, &z.name))));
    let (z, matched) = match watched {
        Some(z) => (z, true),
        None => (hottest(zones.iter())?, false),
    };
    Some(Reading { zone: z.name.clone(), temp_c: z.temp_c, matched })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secret::tests::tmpdir;

    /// A /sys/class/thermal like the board's, plus the awkward cases.
    pub fn fixture(name: &str, zones: &[(u32, &str, &str)]) -> std::path::PathBuf {
        let d = tmpdir(name);
        for (n, ty, temp) in zones {
            let z = d.join(format!("thermal_zone{n}"));
            std::fs::create_dir_all(&z).unwrap();
            std::fs::write(z.join("type"), format!("{ty}\n")).unwrap();
            if *temp == "<unreadable>" {
                // reading a directory fails like a sensor returning EINVAL
                std::fs::create_dir_all(z.join("temp")).unwrap();
            } else if *temp != "<missing>" {
                std::fs::write(z.join("temp"), format!("{temp}\n")).unwrap();
            }
        }
        std::fs::create_dir_all(d.join("cooling_device0")).unwrap();
        std::fs::write(d.join("cooling_device0/type"), "cpufreq\n").unwrap();
        d
    }

    pub fn board(name: &str) -> std::path::PathBuf {
        fixture(
            name,
            &[
                (0, "cpuss0-thermal", "43100"),
                (1, "cpuss1-thermal", "43400"),
                (2, "mapss-thermal", "44900"),
                (3, "video-thermal", "42000"),
                (4, "mdm1-thermal", "<unreadable>"),
                (5, "hm-center-thermal", "-273000"),
                (6, "pm-thermal", "<missing>"),
                (10, "camera-thermal", "garbage"),
                (11, "", "41000"),
            ],
        )
    }

    #[test]
    fn reads_the_board_tree_skipping_bad_zones() {
        let d = board("thermal");
        let zones = read_zones(&d);
        let names: Vec<&str> = zones.iter().map(|z| z.name.as_str()).collect();
        assert_eq!(names, ["cpuss0-thermal", "cpuss1-thermal", "mapss-thermal", "video-thermal", "thermal_zone11"]);
        assert_eq!(zones[1].temp_c, 43.4);
        let r = select(&zones, &["cpuss*".to_string()]).unwrap();
        assert_eq!(r, Reading { zone: "cpuss1-thermal".into(), temp_c: 43.4, matched: true });
        // explicit list
        let r = select(&zones, &["video-thermal".to_string(), "cpuss0-thermal".to_string()]).unwrap();
        assert_eq!((r.zone.as_str(), r.temp_c), ("cpuss0-thermal", 43.1));
        // nothing matches: the hottest zone of all
        let r = select(&zones, &["gpu*".to_string()]).unwrap();
        assert_eq!(r, Reading { zone: "mapss-thermal".into(), temp_c: 44.9, matched: false });
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn empty_or_missing_tree() {
        let d = fixture("thermal-empty", &[(0, "cpuss0-thermal", "<unreadable>")]);
        assert!(read_zones(&d).is_empty());
        assert_eq!(select(&read_zones(&d), &["cpuss*".to_string()]), None);
        assert!(read_zones(&d.join("nope")).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn values_and_patterns() {
        assert_eq!(parse_millicelsius("45000\n"), Some(45.0));
        assert_eq!(parse_millicelsius("-5000"), Some(-5.0));
        assert_eq!(parse_millicelsius("2147483647"), None);
        assert_eq!(parse_millicelsius(""), None);
        assert_eq!(parse_millicelsius("45.0"), None);
        assert!(matches("cpuss*", "cpuss0-thermal"));
        assert!(!matches("cpuss*", "xcpuss0"));
        assert!(matches("video-thermal", "video-thermal"));
        assert!(!matches("video", "video-thermal"));
        // equal temperatures: the first zone stays chosen
        let z = |n: &str, t| Zone { name: n.into(), temp_c: t };
        let r = select(&[z("cpuss0-thermal", 50.0), z("cpuss1-thermal", 50.0)], &["cpuss*".into()]).unwrap();
        assert_eq!(r.zone, "cpuss0-thermal");
    }
}
