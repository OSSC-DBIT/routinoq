//! apt's NeverAutoRemove root set: the patterns in /etc/apt/apt.conf.d (Debian's 01autoremove and
//! the kernel list apt-auto-removal generates), plus the installed kernels' versions.

use regex_lite::Regex;
use std::path::Path;

/// Debian's /etc/apt/apt.conf.d/01autoremove, used when no apt configuration directory exists
/// (e.g. when planning from a copied status file on another machine).
pub const DEBIAN_DEFAULT: &[&str] =
    &["^firmware-linux.*", "^linux-firmware$", "^linux-image-[a-z0-9]*$", "^linux-image-[a-z0-9]*-[a-z0-9]*$"];

fn strip_comments(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        rest = rest[i..].find("*/").map_or("", |j| &rest[i + j + 2..]);
    }
    out.push_str(rest);
    out.lines()
        .map(|l| {
            let mut in_q = false;
            let mut end = l.len();
            for (i, c) in l.char_indices() {
                match c {
                    '"' => in_q = !in_q,
                    '#' if !in_q => { end = i; break; }
                    '/' if !in_q && l[i..].starts_with("//") => { end = i; break; }
                    _ => {}
                }
            }
            &l[..end]
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn quoted(s: &str) -> Vec<String> {
    s.split('"').skip(1).step_by(2).map(str::to_string).collect()
}

/// Every string given to NeverAutoRemove, in `NeverAutoRemove { "a"; "b"; };` or
/// `APT::NeverAutoRemove:: "a";` form.
pub fn parse_never_auto_remove(conf: &str) -> Vec<String> {
    let text = strip_comments(conf);
    let mut out = Vec::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("NeverAutoRemove") {
        rest = rest[i + "NeverAutoRemove".len()..].trim_start_matches([':', ' ', '\t', '\n']);
        if let Some(body) = rest.strip_prefix('{') {
            let end = body.find('}').unwrap_or(body.len());
            out.extend(quoted(&body[..end]));
            rest = &body[end..];
        } else if rest.starts_with('"') {
            let end = rest.find(';').unwrap_or(rest.len());
            out.extend(quoted(&rest[..end]));
            rest = &rest[end..];
        }
    }
    out
}

/// Patterns from DIR's files (apt reads them in name order; only names apt accepts), or the
/// Debian default when DIR does not exist.
pub fn load(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return DEBIAN_DEFAULT.iter().map(|s| s.to_string()).collect();
    };
    let mut files: Vec<_> = rd
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
                    && (!n.contains('.') || n.ends_with(".conf"))
            })
        })
        .collect();
    files.sort();
    files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).flat_map(|t| parse_never_auto_remove(&t)).collect()
}

/// The root-set matcher: NeverAutoRemove patterns (case-insensitive, as apt compiles them) plus
/// `^linux-.*-<version>$` for every installed kernel version (apt protects the running and the
/// newest kernels; here every installed kernel counts, which is the same with two kernels).
pub struct RootSet(Vec<Regex>);

impl RootSet {
    pub fn new(patterns: &[String], kernel_versions: &[String]) -> Self {
        let mut res: Vec<Regex> = patterns.iter().filter_map(|p| Regex::new(&format!("(?i){p}")).ok()).collect();
        for v in kernel_versions {
            let esc: String = v.chars().flat_map(|c| {
                let special = r"\.+*?()|[]{}^$".contains(c);
                special.then_some('\\').into_iter().chain(std::iter::once(c))
            }).collect();
            if let Ok(r) = Regex::new(&format!("^linux-.*-{esc}$")) {
                res.push(r);
            }
        }
        RootSet(res)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.0.iter().any(|r| r.is_match(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_debian_forms() {
        let conf = "APT\n{\n  NeverAutoRemove\n  {\n\t\"^firmware-linux.*\";  // comment\n\t\"^linux-firmware$\";\n  };\n  /* x \"no\" */\n};\n\
                    APT::NeverAutoRemove:: \"^foo$\"; # hash\n";
        assert_eq!(parse_never_auto_remove(conf), ["^firmware-linux.*", "^linux-firmware$", "^foo$"]);
    }

    #[test]
    fn root_set() {
        let pats: Vec<String> = DEBIAN_DEFAULT.iter().map(|s| s.to_string()).collect();
        let rs = RootSet::new(&pats, &["7.2.11-arduino1+".to_string()]);
        assert!(rs.contains("linux-image-arm64"));
        assert!(rs.contains("Firmware-Linux-free"));
        assert!(rs.contains("linux-headers-7.2.11-arduino1+"));
        assert!(!rs.contains("linux-base"));
        assert!(!rs.contains("linux-image-7.2.11-arduino1+x"));
        assert!(load(Path::new("/nonexistent-apt-conf")).len() == DEBIAN_DEFAULT.len());
    }
}
