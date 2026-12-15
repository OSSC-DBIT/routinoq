//! apt's repository indexes (/var/lib/apt/lists/*_Packages): apt builds its cache from them before
//! the dpkg status file, so for an installed version that the archive also lists, apt (and so
//! python-apt) uses the archive's Priority, Section and Installed-Size (the archive "overrides";
//! e.g. Debian ships whiptail as optional but the archive lists it as important).

use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Override {
    pub priority: Option<String>,
    pub section: Option<String>,
    pub installed_kib: Option<u64>,
}

/// (package, version, architecture) -> archive fields, for the wanted triples only.
pub type Overrides = HashMap<(String, String, String), Override>;

/// Read every uncompressed `*_Packages` file in DIR (name order; the first listing of a version
/// wins). A missing directory gives no overrides. Compressed indexes are skipped.
pub fn load(dir: &Path, wanted: &HashSet<(String, String, String)>) -> Overrides {
    let mut out = Overrides::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    let mut files: Vec<_> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with("_Packages")))
        .collect();
    files.sort();
    for f in files {
        if let Ok(text) = std::fs::read_to_string(&f) {
            scan(&text, wanted, &mut out);
        }
    }
    out
}

pub fn scan(text: &str, wanted: &HashSet<(String, String, String)>, out: &mut Overrides) {
    let mut cur: [Option<&str>; 6] = [None; 6]; // package, version, arch, priority, section, size
    let mut flush = |c: &mut [Option<&str>; 6]| {
        if let (Some(p), Some(v), Some(a)) = (c[0], c[1], c[2]) {
            let key = (p.to_string(), v.to_string(), a.to_string());
            if wanted.contains(&key) && !out.contains_key(&key) {
                out.insert(key, Override {
                    priority: c[3].map(|s| s.to_ascii_lowercase()),
                    section: c[4].map(str::to_string),
                    installed_kib: c[5].and_then(|s| s.parse().ok()),
                });
            }
        }
        *c = [None; 6];
    };
    for line in text.lines() {
        if line.is_empty() {
            flush(&mut cur);
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        if k.starts_with([' ', '\t']) {
            continue;
        }
        let slot = match k {
            "Package" => 0,
            "Version" => 1,
            "Architecture" => 2,
            "Priority" => 3,
            "Section" => 4,
            "Installed-Size" => 5,
            _ => continue,
        };
        cur[slot] = Some(v.trim());
    }
    flush(&mut cur);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_listing_wins_and_only_wanted() {
        let mut want = HashSet::new();
        want.insert(("whiptail".to_string(), "0.52.25-1".to_string(), "arm64".to_string()));
        let mut out = Overrides::new();
        scan("Package: whiptail\nVersion: 0.52.25-1\nArchitecture: arm64\nPriority: important\nSection: utils\nInstalled-Size: 70\nDescription: x\n continued: line\n\n\
              Package: other\nVersion: 1\nArchitecture: arm64\nPriority: required\n", &want, &mut out);
        scan("Package: whiptail\nVersion: 0.52.25-1\nArchitecture: arm64\nPriority: optional\n", &want, &mut out);
        assert_eq!(out.len(), 1);
        let o = &out[&("whiptail".into(), "0.52.25-1".into(), "arm64".into())];
        assert_eq!(o.priority.as_deref(), Some("important"));
        assert_eq!(o.installed_kib, Some(70));
        assert!(load(Path::new("/nonexistent-lists"), &want).is_empty());
    }
}
