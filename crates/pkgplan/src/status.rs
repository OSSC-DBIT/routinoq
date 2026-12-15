//! /var/lib/dpkg/status: deb822 paragraphs, and the fields the planner needs.

use std::collections::HashMap;

/// One alternative of a dependency: `name[:arch] [(op version)]`.
#[derive(Debug, Clone, PartialEq)]
pub struct Rel {
    pub name: String,
    /// Architecture qualifier: `any`, `native`, or an architecture name.
    pub arch: Option<String>,
    pub op: Option<String>,
    pub version: Option<String>,
}

/// A dependency: alternatives separated by `|`.
pub type Dep = Vec<Rel>;

#[derive(Debug, Clone, Default)]
pub struct Package {
    pub name: String,
    pub arch: String,
    pub version: String,
    /// dpkg's installed state is not "not-installed" or "config-files" (apt's CurrentVer is set).
    pub installed: bool,
    /// Selection "hold".
    pub hold: bool,
    pub essential: bool,
    /// `Important: yes` or `Protected: yes` (apt's Flag::Important).
    pub protected: bool,
    pub priority: String,
    pub section: String,
    /// Installed-Size in KiB (0 when absent).
    pub installed_kib: u64,
    pub multi_arch: String,
    pub depends: Vec<Dep>,
    pub pre_depends: Vec<Dep>,
    pub recommends: Vec<Dep>,
    /// (virtual name, provided version)
    pub provides: Vec<(String, Option<String>)>,
}

/// Split a deb822 file into paragraphs of (lower-case field name, value). Continuation lines are
/// joined with newlines; malformed lines are ignored.
pub fn paragraphs(text: &str) -> Vec<HashMap<String, String>> {
    let mut out = Vec::new();
    let mut cur: HashMap<String, String> = HashMap::new();
    let mut last: Option<String> = None;
    for line in text.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            last = None;
        } else if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(v) = last.as_ref().and_then(|k| cur.get_mut(k)) {
                v.push('\n');
                v.push_str(line.trim());
            }
        } else if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            cur.insert(k.clone(), v.trim().to_string());
            last = Some(k);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Parse a relationship field (`a (>= 1) | b:any, c`).
pub fn parse_deps(field: &str) -> Vec<Dep> {
    field
        .split(',')
        .map(|group| group.split('|').filter_map(parse_rel).collect::<Vec<_>>())
        .filter(|d| !d.is_empty())
        .collect()
}

fn parse_rel(s: &str) -> Option<Rel> {
    let s = s.trim();
    // name[:arch], then an optional (op version); architecture restrictions [..] and build
    // profiles <..> (source packages only) after it are ignored
    let end = s.find(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '<')).unwrap_or(s.len());
    let name_part = &s[..end];
    if name_part.is_empty() {
        return None;
    }
    let (name, arch) = match name_part.split_once(':') {
        Some((n, a)) => (n.to_string(), Some(a.to_string())),
        None => (name_part.to_string(), None),
    };
    let (mut op, mut version) = (None, None);
    if let Some(r) = s[end..].trim_start().strip_prefix('(') {
        let inner = r.split(')').next().unwrap_or("").trim();
        let n = inner.find(|ch: char| !matches!(ch, '<' | '>' | '=')).unwrap_or(inner.len());
        let (o, v) = inner.split_at(n);
        if !o.is_empty() && !v.trim().is_empty() {
            op = Some(o.to_string());
            version = Some(v.trim().to_string());
        }
    }
    Some(Rel { name, arch, op, version })
}

fn parse_provides(field: &str) -> Vec<(String, Option<String>)> {
    parse_deps(field)
        .into_iter()
        .flatten()
        .map(|r| (r.name, if r.op.as_deref() == Some("=") { r.version } else { None }))
        .collect()
}

pub fn parse_status(text: &str) -> Vec<Package> {
    paragraphs(text)
        .into_iter()
        .filter_map(|p| {
            let f = |k: &str| p.get(k).cloned().unwrap_or_default();
            let name = f("package");
            if name.is_empty() {
                return None;
            }
            let status: Vec<String> = f("status").split_whitespace().map(str::to_string).collect();
            let state = status.get(2).map(String::as_str).unwrap_or("not-installed");
            let yes = |k: &str| f(k).eq_ignore_ascii_case("yes");
            Some(Package {
                name,
                arch: f("architecture"),
                version: f("version"),
                installed: !matches!(state, "not-installed" | "config-files"),
                hold: status.first().map(String::as_str) == Some("hold"),
                essential: yes("essential"),
                protected: yes("important") || yes("protected"),
                priority: f("priority").to_ascii_lowercase(),
                section: f("section"),
                installed_kib: f("installed-size").trim().parse().unwrap_or(0),
                multi_arch: f("multi-arch").to_ascii_lowercase(),
                depends: parse_deps(&f("depends")),
                pre_depends: parse_deps(&f("pre-depends")),
                recommends: parse_deps(&f("recommends")),
                provides: parse_provides(&f("provides")),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relations() {
        let d = parse_deps("libc6 (>= 2.38), perl:any, default-dbus-system-bus | dbus-system-bus,\n debconf (>= 0.5) | debconf-2.0");
        assert_eq!(d.len(), 4);
        assert_eq!(d[0][0], Rel { name: "libc6".into(), arch: None, op: Some(">=".into()), version: Some("2.38".into()) });
        assert_eq!(d[1][0].arch.as_deref(), Some("any"));
        assert_eq!(d[2].len(), 2);
        assert_eq!(d[3][1].name, "debconf-2.0");
        assert!(parse_deps("").is_empty());
        let lt = parse_deps("x (<< 2.0) [amd64] <!nocheck>");
        assert_eq!((lt[0][0].op.as_deref(), lt[0][0].version.as_deref()), (Some("<<"), Some("2.0")));
        assert!(parse_deps(" , | ,(>= 1)").is_empty());
        let p = parse_provides("dbus-system-bus (= 1.16.2-2), default-dbus-system-bus");
        assert_eq!(p, vec![("dbus-system-bus".into(), Some("1.16.2-2".into())), ("default-dbus-system-bus".into(), None)]);
    }

    #[test]
    fn status_paragraphs() {
        let s = "Package: a\nStatus: install ok installed\nPriority: required\nInstalled-Size: 10\nDepends: b,\n c\nEssential: yes\n\n\
                 Package: b\nStatus: deinstall ok config-files\n\nPackage: c\nStatus: hold ok installed\nProtected: yes\n\n junk\nnot a field\n";
        let p = parse_status(s);
        assert_eq!(p.len(), 3);
        assert!(p[0].installed && p[0].essential && p[0].installed_kib == 10 && p[0].depends.len() == 2);
        assert!(!p[1].installed);
        assert!(p[2].installed && p[2].hold && p[2].protected);
    }
}
