//! apt's mark-and-sweep (pkgDepCache::MarkRequired/MarkPackage/Sweep) over installed packages:
//! from the root set, follow Pre-Depends, Depends and (optionally) Recommends; every installed
//! package that satisfies an alternative is marked: the real package if its version matches, and
//! every installed provider whose Provides satisfies it. What is installed but unmarked is garbage.

use crate::status::{Package, Rel};
use crate::version;
use std::collections::HashMap;

pub struct Index<'a> {
    pkgs: &'a [Package],
    by_name: HashMap<&'a str, Vec<usize>>,
    providers: HashMap<&'a str, Vec<(usize, Option<&'a str>)>>,
}

impl<'a> Index<'a> {
    pub fn new(pkgs: &'a [Package]) -> Self {
        let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut providers: HashMap<&str, Vec<(usize, Option<&str>)>> = HashMap::new();
        for (i, p) in pkgs.iter().enumerate().filter(|(_, p)| p.installed) {
            by_name.entry(p.name.as_str()).or_default().push(i);
            for (v, ver) in &p.provides {
                providers.entry(v.as_str()).or_default().push((i, ver.as_deref()));
            }
        }
        Index { pkgs, by_name, providers }
    }

    /// Installed packages that satisfy one alternative.
    fn satisfying(&self, r: &Rel) -> Vec<usize> {
        let mut out = Vec::new();
        let any = r.arch.as_deref() == Some("any");
        let arch_ok = |p: &Package| match r.arch.as_deref() {
            None | Some("native") => true,
            // apt: "name:any" is satisfied only by a Multi-Arch: allowed package
            Some("any") => p.multi_arch == "allowed",
            Some(a) => p.arch == a,
        };
        // the virtual part: providers from their installed version
        if !any {
            for &(i, pv) in self.providers.get(r.name.as_str()).into_iter().flatten() {
                let ok = match (&r.op, &r.version) {
                    (Some(op), Some(want)) => pv.is_some_and(|have| version::satisfies(have, op, want)),
                    _ => true, // unversioned dependency: any Provides counts
                };
                if ok {
                    out.push(i);
                }
            }
        }
        // the real package
        for &i in self.by_name.get(r.name.as_str()).into_iter().flatten() {
            let p = &self.pkgs[i];
            let ok = match (&r.op, &r.version) {
                (Some(op), Some(want)) => version::satisfies(&p.version, op, want),
                _ => true,
            };
            if ok && arch_ok(p) {
                out.push(i);
            }
        }
        out
    }

    /// Mark everything reachable from `roots`; returns the marked flags.
    pub fn mark(&self, roots: &[usize], follow_recommends: bool) -> Vec<bool> {
        let mut marked = vec![false; self.pkgs.len()];
        let mut stack: Vec<usize> = roots.to_vec();
        while let Some(i) = stack.pop() {
            if marked[i] || !self.pkgs[i].installed {
                continue;
            }
            marked[i] = true;
            let p = &self.pkgs[i];
            let recs: &[Vec<Rel>] = if follow_recommends { &p.recommends } else { &[] };
            for dep in p.pre_depends.iter().chain(&p.depends).chain(recs) {
                for alt in dep {
                    stack.extend(self.satisfying(alt).into_iter().filter(|&j| !marked[j]));
                }
            }
        }
        marked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::parse_status;

    const S: &str = "Package: root\nStatus: install ok installed\nVersion: 1\nDepends: a (>= 2) | b, virt\nRecommends: rec\n\n\
        Package: a\nStatus: install ok installed\nVersion: 2.1\n\n\
        Package: b\nStatus: install ok installed\nVersion: 1\n\n\
        Package: prov\nStatus: install ok installed\nVersion: 1\nProvides: virt\nDepends: perl:any\n\n\
        Package: perl\nStatus: install ok installed\nVersion: 5\nMulti-Arch: allowed\n\n\
        Package: rec\nStatus: install ok installed\nVersion: 1\n\n\
        Package: old\nStatus: install ok installed\nVersion: 1\nProvides: virt2 (= 3)\n\n\
        Package: gone\nStatus: deinstall ok config-files\nVersion: 1\n";

    fn names(pkgs: &[Package], marked: &[bool]) -> Vec<String> {
        let mut v: Vec<String> = pkgs.iter().zip(marked).filter(|(_, m)| **m).map(|(p, _)| p.name.clone()).collect();
        v.sort();
        v
    }

    #[test]
    fn alternatives_providers_recommends() {
        let pkgs = parse_status(S);
        let idx = Index::new(&pkgs);
        let m = idx.mark(&[0], true);
        // both installed alternatives of "a (>= 2) | b" are kept, as apt does
        assert_eq!(names(&pkgs, &m), ["a", "b", "perl", "prov", "rec", "root"]);
        let m = idx.mark(&[0], false);
        assert_eq!(names(&pkgs, &m), ["a", "b", "perl", "prov", "root"]);
    }

    #[test]
    fn versions_and_arch_qualifiers() {
        let pkgs = parse_status(
            "Package: r\nStatus: install ok installed\nVersion: 1\nDepends: a (>= 3), v2 (>= 2), x:any\n\n\
             Package: a\nStatus: install ok installed\nVersion: 2\n\n\
             Package: p\nStatus: install ok installed\nVersion: 1\nProvides: v2 (= 3)\n\n\
             Package: x\nStatus: install ok installed\nVersion: 1\nMulti-Arch: foreign\n",
        );
        let m = Index::new(&pkgs).mark(&[0], true);
        assert_eq!(names(&pkgs, &m), ["p", "r"]); // a too old, x not M-A allowed
    }
}
