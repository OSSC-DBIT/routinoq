//! DNS blocking (ad/tracker/malware lists).
//!
//! Storage: every blocked domain is kept only as a 64-bit SipHash of its DNS wire form, in one
//! sorted `Vec<u64>` (8 bytes per domain; 200k domains = 1.6 MB). A query name is checked by
//! hashing each of its suffixes (the suffixes of a wire name are slices of the same buffer, so
//! nothing is allocated) and binary-searching the vector. Blocking `example.com` therefore blocks
//! every name under it. The hasher's keys are random per load, so list contents cannot be
//! crafted to collide; the chance that an unlisted name matches by accident is about
//! (suffixes x domains) / 2^64 per query (~4e-14 for 200k domains), i.e. negligible.
//!
//! The allow list (small, from the config) is exact and wins over any block entry, for the
//! allowed name and everything under it.
//!
//! List formats accepted, one entry per line (`#` and `!` start comments):
//! - hosts files: `0.0.0.0 ads.example.com [more names]` (also 127.0.0.1, ::, ::1)
//! - plain domains: `ads.example.com`
//! - adblock-style DNS rules: `||ads.example.com^` (optionally `$important`);
//!   `@@||cdn.example.com^` adds an allow entry
//!
//! Anything else (wildcards, paths, cosmetic filters, rules with other options) is skipped.
//! List entries need at least two labels, so a stray `com` line cannot block a whole TLD.

use std::collections::HashSet;
use std::hash::{BuildHasher, RandomState};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub struct Blocklist {
    hasher: RandomState,
    hashes: Vec<u64>,
    allow: HashSet<Vec<u8>>,
    /// Files the list was built from, with their mtimes (change detection).
    pub sources: Vec<(PathBuf, Option<SystemTime>)>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct LoadReport {
    pub files: usize,
    pub lines: usize,
    pub accepted: usize,
    pub skipped: usize,
    pub unreadable: Vec<String>,
}

impl Blocklist {
    pub fn empty() -> Blocklist {
        Blocklist { hasher: RandomState::new(), hashes: Vec::new(), allow: HashSet::new(), sources: Vec::new() }
    }

    /// Distinct blocked domains.
    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    /// Approximate heap use in bytes.
    pub fn heap_bytes(&self) -> usize {
        self.hashes.capacity() * 8 + self.allow.iter().map(|a| a.capacity() + 24).sum::<usize>() + self.allow.capacity() * 8
    }

    /// Builds the list from file patterns plus inline deny/allow names (already normalized).
    pub fn build(patterns: &[PathBuf], deny: &[String], allow: &[String]) -> (Blocklist, LoadReport) {
        let mut b = Builder::new();
        for d in deny {
            b.block(d);
        }
        for a in allow {
            b.allow(a);
        }
        let mut report = LoadReport::default();
        let mut sources = Vec::new();
        for path in expand(patterns) {
            let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
            match std::fs::read(&path) {
                Ok(bytes) => {
                    report.files += 1;
                    let text = String::from_utf8_lossy(&bytes);
                    for line in text.lines() {
                        report.lines += 1;
                        let n = b.line(line);
                        if n == 0 && !is_comment_or_blank(line) {
                            report.skipped += 1;
                        }
                        report.accepted += n;
                    }
                }
                Err(e) => report.unreadable.push(format!("{}: {e}", path.display())),
            }
            sources.push((path, mtime));
        }
        let mut list = b.finish();
        list.sources = sources;
        (list, report)
    }

    /// Whether the (lowercased, uncompressed) wire name is blocked.
    pub fn is_blocked(&self, wire_name: &[u8]) -> bool {
        if self.hashes.is_empty() {
            return false;
        }
        if !self.allow.is_empty() && Suffixes::new(wire_name).any(|i| self.allow.contains(&wire_name[i..])) {
            return false;
        }
        Suffixes::new(wire_name).any(|i| self.hashes.binary_search(&self.hasher.hash_one(&wire_name[i..])).is_ok())
    }

    /// Whether any source file appeared, disappeared or changed since the build.
    pub fn sources_changed(&self, patterns: &[PathBuf]) -> bool {
        let now: Vec<(PathBuf, Option<SystemTime>)> = expand(patterns)
            .into_iter()
            .map(|p| {
                let m = std::fs::metadata(&p).and_then(|m| m.modified()).ok();
                (p, m)
            })
            .collect();
        now != self.sources
    }
}

/// Start offsets of every suffix of a wire name that has at least one label (the name itself,
/// then without its first label, ...), excluding the root. Allocation-free.
struct Suffixes<'a> {
    name: &'a [u8],
    i: usize,
}

impl<'a> Suffixes<'a> {
    fn new(name: &'a [u8]) -> Self {
        Suffixes { name, i: 0 }
    }
}

impl Iterator for Suffixes<'_> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let len = *self.name.get(self.i)? as usize;
        if len == 0 || self.i + 1 + len > self.name.len() {
            return None;
        }
        let start = self.i;
        self.i += 1 + len;
        Some(start)
    }
}

struct Builder {
    hasher: RandomState,
    hashes: Vec<u64>,
    allow: HashSet<Vec<u8>>,
}

impl Builder {
    fn new() -> Builder {
        Builder { hasher: RandomState::new(), hashes: Vec::new(), allow: HashSet::new() }
    }

    fn block(&mut self, domain: &str) {
        let w = wire(domain);
        self.hashes.push(self.hasher.hash_one(&w[..]));
    }

    fn allow(&mut self, domain: &str) {
        self.allow.insert(wire(domain));
    }

    /// Parses one list line; returns how many block entries it added.
    fn line(&mut self, line: &str) -> usize {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('!') || line.starts_with('[') {
            return 0;
        }
        if let Some(rest) = line.strip_prefix("@@||") {
            if let Some(d) = adblock_domain(rest).and_then(|d| normalize_domain(d, 2)) {
                self.allow(&d);
            }
            return 0;
        }
        if let Some(rest) = line.strip_prefix("||") {
            return match adblock_domain(rest).and_then(|d| normalize_domain(d, 2)) {
                Some(d) => {
                    self.block(&d);
                    1
                }
                None => 0,
            };
        }
        let mut tok = line.split_whitespace();
        let first = tok.next().unwrap_or("");
        if matches!(first, "0.0.0.0" | "127.0.0.1" | "::" | "::1" | "::0" | "0:0:0:0:0:0:0:0") {
            let mut n = 0;
            for name in tok {
                if matches!(name, "localhost" | "localhost.localdomain" | "local" | "broadcasthost" | "ip6-localhost" | "ip6-loopback") {
                    continue;
                }
                if let Some(d) = normalize_domain(name, 2) {
                    self.block(&d);
                    n += 1;
                }
            }
            return n;
        }
        if tok.next().is_some() {
            return 0; // two words that are not a hosts line
        }
        match normalize_domain(first, 2) {
            Some(d) => {
                self.block(&d);
                1
            }
            None => 0,
        }
    }

    fn finish(mut self) -> Blocklist {
        self.hashes.sort_unstable();
        self.hashes.dedup();
        self.hashes.shrink_to_fit();
        Blocklist { hasher: self.hasher, hashes: self.hashes, allow: self.allow, sources: Vec::new() }
    }
}

/// `ads.example.com^` or `ads.example.com^$important` -> `ads.example.com`; other options or
/// patterns are not plain domain rules.
fn adblock_domain(rest: &str) -> Option<&str> {
    let (d, opts) = rest.split_once('^')?;
    match opts {
        "" | "|" | "$important" => Some(d),
        _ => None,
    }
}

fn is_comment_or_blank(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#') || t.starts_with('!') || t.starts_with('[')
}

/// Lowercases and checks a domain (labels of [a-z0-9-_], 1-63 bytes, total <= 253, at least
/// `min_labels` labels, last label not all digits so addresses are not taken for names).
pub fn normalize_domain(s: &str, min_labels: usize) -> Option<String> {
    let d = s.trim().trim_end_matches('.').to_ascii_lowercase();
    if d.is_empty() || d.len() > 253 {
        return None;
    }
    let mut n = 0;
    let mut last = "";
    for l in d.split('.') {
        if l.is_empty() || l.len() > 63 || !l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
            return None;
        }
        n += 1;
        last = l;
    }
    if n < min_labels || last.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(d)
}

/// Wire form (length-prefixed labels + root) of a normalized domain.
fn wire(domain: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(domain.len() + 2);
    for l in domain.split('.') {
        v.push(l.len() as u8);
        v.extend_from_slice(l.as_bytes());
    }
    v.push(0);
    v
}

/// Expands patterns (`*`/`?` in the file name only) to existing regular files, sorted.
pub fn expand(patterns: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in patterns {
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if !name.contains(['*', '?']) {
            if p.is_file() {
                out.push(p.clone());
            }
            continue;
        }
        let dir = p.parent().unwrap_or(Path::new("/"));
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        let mut found: Vec<PathBuf> = rd
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file() || t.is_symlink()))
            .filter(|e| glob_match(name.as_bytes(), e.file_name().to_string_lossy().as_bytes()))
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        found.sort();
        out.extend(found);
    }
    out.dedup();
    out
}

/// `*` (any run) and `?` (one byte) matching, iterative with backtracking to the last star.
fn glob_match(pat: &[u8], s: &[u8]) -> bool {
    let (mut p, mut i) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while i < s.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == s[i]) {
            p += 1;
            i += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = Some(p);
            mark = i;
            p += 1;
        } else if let Some(sp) = star {
            p = sp + 1;
            mark += 1;
            i = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns::wire::encode_name;
    use std::time::Instant;

    fn list(lines: &str, allow: &[&str]) -> Blocklist {
        let mut b = Builder::new();
        for l in lines.lines() {
            b.line(l);
        }
        for a in allow {
            b.allow(a);
        }
        b.finish()
    }

    fn blocked(l: &Blocklist, name: &str) -> bool {
        l.is_blocked(&encode_name(name))
    }

    #[test]
    fn formats_and_subdomains() {
        let l = list(
            "# comment\n! adblock comment\n[Adblock Plus 2.0]\n0.0.0.0 ads.example.com tracker.example.net # x\n\
             127.0.0.1 localhost\nplain.example.org\n||ad.server.io^\n||imp.server.io^$important\n\
             ||opt.server.io^$third-party\n*.wild.example\nexample.com/path\ncom\n1.2.3.4\n@@||ok.ad.server.io^\n",
            &[],
        );
        assert_eq!(l.len(), 5, "ads, tracker, plain, ad.server, imp.server");
        for n in ["ads.example.com", "x.ADS.example.com", "tracker.example.net", "plain.example.org", "ad.server.io", "a.b.ad.server.io", "imp.server.io"] {
            assert!(blocked(&l, n), "{n}");
        }
        for n in ["example.com", "example.net", "opt.server.io", "wild.example", "localhost", "com", "ok.ad.server.io", "x.ok.ad.server.io"] {
            assert!(!blocked(&l, n), "{n}");
        }
    }

    #[test]
    fn allow_wins_and_empty_list() {
        let l = list("example.com\n", &["cdn.example.com"]);
        assert!(blocked(&l, "ads.example.com"));
        assert!(!blocked(&l, "cdn.example.com"));
        assert!(!blocked(&l, "img.cdn.example.com"));
        assert!(!Blocklist::empty().is_blocked(&encode_name("anything.com")));
    }

    #[test]
    fn normalization() {
        assert_eq!(normalize_domain("Ads.Example.COM.", 2).as_deref(), Some("ads.example.com"));
        assert_eq!(normalize_domain("_dmarc.example.com", 2).as_deref(), Some("_dmarc.example.com"));
        assert_eq!(normalize_domain("com", 2), None);
        assert_eq!(normalize_domain("com", 1).as_deref(), Some("com"));
        assert_eq!(normalize_domain("bad..name", 1), None);
        assert_eq!(normalize_domain("10.0.0.1", 1), None);
        assert_eq!(normalize_domain(&"a".repeat(64), 1), None);
        assert_eq!(normalize_domain("sp ace.com", 1), None);
    }

    #[test]
    fn globbing() {
        assert!(glob_match(b"*.txt", b"a.txt"));
        assert!(glob_match(b"*.txt", b".txt"));
        assert!(!glob_match(b"*.txt", b"a.txt.bak"));
        assert!(glob_match(b"list-?.txt", b"list-1.txt"));
        assert!(glob_match(b"a*b*c", b"axxbyyc"));
        assert!(!glob_match(b"a*b*c", b"axxbyy"));
    }

    #[test]
    fn files_and_change_detection() {
        let dir = std::env::temp_dir().join(format!("routerd-block-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("one.txt"), "0.0.0.0 a.example.com\nnonsense line here\n").unwrap();
        std::fs::write(dir.join("two.txt"), "||b.example.com^\n").unwrap();
        std::fs::write(dir.join("ignored.bak"), "c.example.com\n").unwrap();
        let pat = vec![dir.join("*.txt")];
        let (l, r) = Blocklist::build(&pat, &["deny.example.org".into()], &["ok.a.example.com".into()]);
        assert_eq!((r.files, r.accepted, r.skipped), (2, 2, 1));
        assert_eq!(l.len(), 3);
        assert!(blocked(&l, "x.a.example.com") && blocked(&l, "b.example.com") && blocked(&l, "deny.example.org"));
        assert!(!blocked(&l, "c.example.com") && !blocked(&l, "ok.a.example.com"));
        assert!(!l.sources_changed(&pat));
        std::fs::write(dir.join("three.txt"), "d.example.com\n").unwrap();
        assert!(l.sources_changed(&pat));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 200k domains: memory and lookup cost. Numbers print with `--nocapture`; run in release
    /// mode for meaningful timings.
    #[test]
    fn scale_200k() {
        let mut text = String::with_capacity(200_000 * 30);
        for i in 0..200_000u32 {
            text.push_str(&format!("0.0.0.0 host{i}.tracker{}.example{}.com\n", i % 977, i % 13));
        }
        let t0 = Instant::now();
        let mut b = Builder::new();
        for line in text.lines() {
            b.line(line);
        }
        let l = b.finish();
        let build = t0.elapsed();
        assert_eq!(l.len(), 200_000);
        let names: Vec<Vec<u8>> = (0..100_000u32)
            .map(|i| encode_name(&format!("www.host{}.tracker{}.example{}.com", i * 2, (i * 2) % 977, (i * 2) % 13)))
            .chain((0..100_000u32).map(|i| encode_name(&format!("cdn{i}.good-site.org"))))
            .collect();
        let t1 = Instant::now();
        let hits = names.iter().filter(|n| l.is_blocked(n)).count();
        let per = t1.elapsed() / names.len() as u32;
        assert_eq!(hits, 100_000);
        eprintln!(
            "blocklist 200k domains: {:.2} MB heap, built in {:?}, {:?} per lookup (mix of 4-label hits and 3-label misses)",
            l.heap_bytes() as f64 / 1e6,
            build,
            per
        );
        assert!(l.heap_bytes() < 2_000_000);
    }
}
