//! Per-client DNS filtering ("parental controls" content filter): profiles of devices (by MAC)
//! with category lists, their own block and allow names, and SafeSearch.
//!
//! The decision for one query (`decide`) runs before the shared cache, so a filtered or rewritten
//! answer for one client is never served to another, and an unfiltered cached answer never
//! reaches a filtered client:
//!   1. the profile's `allow` names (and everything under them) are never blocked;
//!   2. the profile's `block` names and its categories block;
//!   3. the global blocklist ([dns.blocking]) blocks if it applies to the LAN;
//!   4. SafeSearch rewrites Google/Bing/YouTube/DuckDuckGo names to their safe front ends.
//!
//! Local names (router.lan, DHCP clients) are answered before any of this and never blocked.

use super::block::Blocklist;
use super::wire;
use crate::config::{Mac, ProfileConfig};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// One profile at run time: its lists built, its counters.
pub struct ProfileRt {
    pub cfg: ProfileConfig,
    block: Blocklist,
    allow: Blocklist,
    pub queries: AtomicU64,
    pub blocked: AtomicU64,
}

impl ProfileRt {
    pub fn allows(&self, name: &[u8]) -> bool {
        self.allow.is_blocked(name)
    }
}

/// Every profile and the MAC -> profile index.
#[derive(Default)]
pub struct Profiles {
    pub list: Vec<ProfileRt>,
    by_mac: HashMap<Mac, usize>,
}

impl Profiles {
    /// Builds the profiles; counters of profiles with the same name carry over from `old`.
    pub fn build(cfgs: &[ProfileConfig], old: Option<&Profiles>) -> Profiles {
        let mut list = Vec::with_capacity(cfgs.len());
        let mut by_mac = HashMap::new();
        for (i, c) in cfgs.iter().enumerate() {
            let prev = old.and_then(|o| o.list.iter().find(|p| p.cfg.name == c.name));
            let (q, b) = prev.map_or((0, 0), |p| (p.queries.load(Ordering::Relaxed), p.blocked.load(Ordering::Relaxed)));
            for m in &c.macs {
                by_mac.insert(*m, i);
            }
            list.push(ProfileRt {
                cfg: c.clone(),
                block: Blocklist::build(&[], &c.block, &[]).0,
                allow: Blocklist::build(&[], &c.allow, &[]).0,
                queries: AtomicU64::new(q),
                blocked: AtomicU64::new(b),
            });
        }
        Profiles { list, by_mac }
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn of(&self, mac: &Mac) -> Option<&ProfileRt> {
        self.by_mac.get(mac).map(|&i| &self.list[i])
    }

    /// Category names used by any profile (sorted, distinct).
    pub fn categories(&self) -> Vec<String> {
        let mut v: Vec<String> = self.list.iter().flat_map(|p| p.cfg.categories.iter().cloned()).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// One loaded category list.
pub struct Category {
    pub name: String,
    pub path: PathBuf,
    pub list: Blocklist,
    pub loaded: bool,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Categories {
    pub map: HashMap<String, Category>,
}

impl Categories {
    /// Loads `<dir>/<name>.txt` for each name (a missing file blocks nothing; reported).
    pub fn load(dir: &std::path::Path, names: &[String]) -> Categories {
        let mut map = HashMap::new();
        for n in names {
            let path = dir.join(format!("{n}.txt"));
            let (list, loaded, error) = if path.is_file() {
                let (l, r) = Blocklist::build(std::slice::from_ref(&path), &[], &[]);
                let err = r.unreadable.first().cloned();
                (l, err.is_none(), err)
            } else {
                (Blocklist::empty(), false, Some(format!("{} is missing (the blocklists timer downloads it)", path.display())))
            };
            map.insert(n.clone(), Category { name: n.clone(), path, list, loaded, error });
        }
        Categories { map }
    }

    /// Whether any listed file appeared, changed or disappeared since the load, or the set differs.
    pub fn stale(&self, dir: &std::path::Path, names: &[String]) -> bool {
        if names.len() != self.map.len() || names.iter().any(|n| !self.map.contains_key(n)) {
            return true;
        }
        self.map.values().any(|c| {
            let now_file = dir.join(format!("{}.txt", c.name)).is_file();
            now_file != c.loaded || (c.loaded && c.list.sources_changed(std::slice::from_ref(&c.path)))
        })
    }

    pub fn blocks(&self, names: &[String], wire_name: &[u8]) -> bool {
        names.iter().any(|n| self.map.get(n).is_some_and(|c| c.list.is_blocked(wire_name)))
    }
}

/// What to do with a query that is not a local name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Forward (or answer from the cache) as usual.
    Pass,
    /// Answer blocked.
    Block,
    /// Answer with a CNAME to this SafeSearch host (wire form) and its addresses.
    SafeSearch(&'static [u8]),
}

/// The decision for `name` (lowercased wire form) from a client in `profile` (None: no profile),
/// with the global blocklist applying to its LAN or not.
pub fn decide(name: &[u8], profile: Option<&ProfileRt>, cats: &Categories, global: Option<&Blocklist>) -> Verdict {
    let allowed = profile.is_some_and(|p| p.allows(name));
    if !allowed {
        if let Some(p) = profile {
            if p.block.is_blocked(name) || cats.blocks(&p.cfg.categories, name) {
                return Verdict::Block;
            }
        }
        if global.is_some_and(|g| g.is_blocked(name)) {
            return Verdict::Block;
        }
    }
    if profile.is_some_and(|p| p.cfg.safesearch) {
        if let Some(t) = safesearch_target(name) {
            return Verdict::SafeSearch(t);
        }
    }
    Verdict::Pass
}

pub const GOOGLE_SAFE: &[u8] = b"\x0fforcesafesearch\x06google\x03com\x00";
pub const BING_SAFE: &[u8] = b"\x06strict\x04bing\x03com\x00";
pub const YOUTUBE_SAFE: &[u8] = b"\x08restrict\x07youtube\x03com\x00";
pub const DDG_SAFE: &[u8] = b"\x04safe\x0aduckduckgo\x03com\x00";

/// The SafeSearch front end for a search or video site's name, if it is one:
/// `google.<tld>` and `www.google.<tld>` (tld: one or two short labels, e.g. com, co.in, com.au),
/// `bing.com`/`www.bing.com`, YouTube's web and API hosts, `duckduckgo.com`/`www.duckduckgo.com`.
pub fn safesearch_target(name: &[u8]) -> Option<&'static [u8]> {
    let l = wire::labels(name);
    let l: Vec<&[u8]> = if l.first() == Some(&&b"www"[..]) { l[1..].to_vec() } else { l };
    match l.as_slice() {
        [b"google", tld @ ..] if (1..=2).contains(&tld.len()) && tld.iter().all(|t| (2..=3).contains(&t.len()) && t.iter().all(u8::is_ascii_lowercase)) => {
            Some(GOOGLE_SAFE)
        }
        [b"bing", b"com"] => Some(BING_SAFE),
        [b"duckduckgo", b"com"] => Some(DDG_SAFE),
        _ => {
            const YT: [&[u8]; 5] = [
                b"\x03www\x07youtube\x03com\x00",
                b"\x01m\x07youtube\x03com\x00",
                b"\x08youtubei\x0agoogleapis\x03com\x00",
                b"\x07youtube\x0agoogleapis\x03com\x00",
                b"\x03www\x10youtube-nocookie\x03com\x00",
            ];
            YT.contains(&name).then_some(YOUTUBE_SAFE)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::wire::encode_name;

    fn p(name: &str, block: &[&str], allow: &[&str], cats: &[&str], safe: bool) -> ProfileConfig {
        ProfileConfig {
            name: name.into(),
            macs: vec![[2, 0, 0, 0, 0, 1]],
            categories: cats.iter().map(|s| s.to_string()).collect(),
            block: block.iter().map(|s| s.to_string()).collect(),
            allow: allow.iter().map(|s| s.to_string()).collect(),
            safesearch: safe,
        }
    }

    #[test]
    fn safesearch_names() {
        for (n, t) in [
            ("www.google.com", GOOGLE_SAFE),
            ("google.com", GOOGLE_SAFE),
            ("www.google.co.in", GOOGLE_SAFE),
            ("google.com.au", GOOGLE_SAFE),
            ("www.bing.com", BING_SAFE),
            ("bing.com", BING_SAFE),
            ("www.youtube.com", YOUTUBE_SAFE),
            ("m.youtube.com", YOUTUBE_SAFE),
            ("youtubei.googleapis.com", YOUTUBE_SAFE),
            ("youtube.googleapis.com", YOUTUBE_SAFE),
            ("www.youtube-nocookie.com", YOUTUBE_SAFE),
            ("duckduckgo.com", DDG_SAFE),
        ] {
            assert_eq!(safesearch_target(&encode_name(n)), Some(t), "{n}");
        }
        for n in ["mail.google.com", "google.googleapis.com", "maps.google.co.in", "forcesafesearch.google.com", "youtube.com.evil.net", "bing.com.au", "www.google.c0m"] {
            assert_eq!(safesearch_target(&encode_name(n)), None, "{n}");
        }
        assert_eq!(wire::name_to_string(GOOGLE_SAFE), "forcesafesearch.google.com");
        assert_eq!(wire::name_to_string(BING_SAFE), "strict.bing.com");
        assert_eq!(wire::name_to_string(YOUTUBE_SAFE), "restrict.youtube.com");
        assert_eq!(wire::name_to_string(DDG_SAFE), "safe.duckduckgo.com");
    }

    #[test]
    fn decision_order() {
        let set = Profiles::build(&[p("kids", &["tiktok.com", "school.example.org"], &["school.example.org", "ok.ads.example"], &["adult"], true)], None);
        let kid = set.of(&[2, 0, 0, 0, 0, 1]);
        assert!(kid.is_some() && set.of(&[2, 0, 0, 0, 0, 9]).is_none());
        let dir = std::env::temp_dir().join(format!("routerd-cats-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("adult.txt"), "0.0.0.0 adult.example\n").unwrap();
        let cats = Categories::load(&dir, &set.categories());
        assert!(cats.map["adult"].loaded && cats.map["adult"].list.len() == 1);
        let global = Blocklist::build(&[], &["ads.example".into()], &[]).0;
        let n = |s: &str| encode_name(s);
        // profile block, category, global list, allow wins over all, safesearch
        assert_eq!(decide(&n("www.tiktok.com"), kid, &cats, Some(&global)), Verdict::Block);
        assert_eq!(decide(&n("x.adult.example"), kid, &cats, Some(&global)), Verdict::Block);
        assert_eq!(decide(&n("ads.example"), kid, &cats, Some(&global)), Verdict::Block);
        assert_eq!(decide(&n("ok.ads.example"), kid, &cats, Some(&global)), Verdict::Pass, "profile allow wins over the global list");
        assert_eq!(decide(&n("school.example.org"), kid, &cats, Some(&global)), Verdict::Pass, "allow wins over the profile's block");
        assert_eq!(decide(&n("www.google.com"), kid, &cats, Some(&global)), Verdict::SafeSearch(GOOGLE_SAFE));
        assert_eq!(decide(&n("example.org"), kid, &cats, None), Verdict::Pass);
        // no profile: only the global list, never safesearch
        assert_eq!(decide(&n("www.tiktok.com"), None, &cats, Some(&global)), Verdict::Pass);
        assert_eq!(decide(&n("x.adult.example"), None, &cats, Some(&global)), Verdict::Pass);
        assert_eq!(decide(&n("ads.example"), None, &cats, Some(&global)), Verdict::Block);
        assert_eq!(decide(&n("ads.example"), None, &cats, None), Verdict::Pass, "global list off for this LAN");
        assert_eq!(decide(&n("www.google.com"), None, &cats, None), Verdict::Pass);
        // counters carry over a rebuild by name
        kid.unwrap().queries.store(7, Ordering::Relaxed);
        let again = Profiles::build(&[p("kids", &[], &[], &[], false), p("teens", &[], &[], &[], false)], Some(&set));
        assert_eq!(again.list[0].queries.load(Ordering::Relaxed), 7);
        assert_eq!(again.list[1].queries.load(Ordering::Relaxed), 0);
        // a missing category file: reported, blocks nothing; stale once it appears
        let c2 = Categories::load(&dir, &["gambling".to_string()]);
        assert!(!c2.map["gambling"].loaded && c2.map["gambling"].error.as_deref().unwrap().contains("missing"));
        assert!(!c2.stale(&dir, &["gambling".to_string()]));
        std::fs::write(dir.join("gambling.txt"), "bet.example\n").unwrap();
        assert!(c2.stale(&dir, &["gambling".to_string()]));
        assert!(c2.stale(&dir, &["gambling".to_string(), "adult".to_string()]), "a new category is needed");
        assert!(!cats.stale(&dir, &["adult".to_string()]));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
