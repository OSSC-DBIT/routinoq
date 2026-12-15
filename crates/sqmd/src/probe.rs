//! `sqmd probe`: which of the kernel pieces sqmd uses are there, from /sys/module (loaded or
//! built in with parameters), modules.builtin and the module files under /lib/modules. Advisory
//! only: the daemon decides from the kernel's answer to the real request (a module that is not
//! loaded yet is usually loaded by the kernel on first use). Run it from a shell, not from the
//! unit's sandbox, where /lib/modules may be hidden.

use std::path::Path;

/// (module, what sqmd uses it for)
pub const FEATURES: &[(&str, &str)] = &[
    ("sch_cake", "cake shaper"),
    ("sch_htb", "fallback shaper (htb)"),
    ("sch_fq_codel", "fallback AQM (fq_codel)"),
    ("sch_ingress", "ingress hook on the WAN"),
    ("ifb", "download shaping device"),
    ("act_mirred", "redirect WAN ingress to the ifb"),
    ("cls_matchall", "match-all classifier for the redirect"),
    ("cls_u32", "classifier used when matchall is missing"),
    ("nf_conntrack", "cake nat (real hosts behind NAT)"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Avail {
    Loaded,
    BuiltIn,
    /// a module file exists: the kernel loads it on first use
    Module,
    Missing,
    /// /lib/modules could not be read
    Unknown,
}

impl Avail {
    pub fn text(self) -> &'static str {
        match self {
            Avail::Loaded => "loaded",
            Avail::BuiltIn => "built in",
            Avail::Module => "module (loads on first use)",
            Avail::Missing => "NOT FOUND",
            Avail::Unknown => "unknown (/lib/modules not readable)",
        }
    }
}

/// Module names use '_' in /sys/module and either '_' or '-' in file names.
fn file_names(m: &str) -> [String; 2] {
    [m.to_string(), m.replace('_', "-")]
}

/// Look `module` up under `root` (normally "/"), for kernel `release`.
pub fn check(root: &Path, release: &str, module: &str) -> Avail {
    if root.join("sys/module").join(module).is_dir() {
        // also true for built-ins that have parameters; modules.builtin tells them apart
        let builtin = std::fs::read_to_string(root.join("lib/modules").join(release).join("modules.builtin")).unwrap_or_default();
        if !root.join("sys/module").join(module).join("initstate").exists() && builtin_has(&builtin, module) {
            return Avail::BuiltIn;
        }
        return Avail::Loaded;
    }
    let dir = root.join("lib/modules").join(release);
    let Ok(builtin) = std::fs::read_to_string(dir.join("modules.builtin")) else {
        return if dir.is_dir() { Avail::Missing } else { Avail::Unknown };
    };
    if builtin_has(&builtin, module) {
        return Avail::BuiltIn;
    }
    if let Ok(dep) = std::fs::read_to_string(dir.join("modules.dep")) {
        if dep.lines().filter_map(|l| l.split(':').next()).any(|p| module_path_is(p, module)) {
            return Avail::Module;
        }
    }
    Avail::Missing
}

fn module_path_is(path: &str, module: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.split(".ko").next().unwrap_or(file);
    file_names(module).iter().any(|n| n == stem)
}

fn builtin_has(builtin: &str, module: &str) -> bool {
    builtin.lines().any(|l| module_path_is(l.trim(), module))
}

pub fn report(root: &Path) -> String {
    let release = std::fs::read_to_string(root.join("proc/sys/kernel/osrelease")).unwrap_or_default();
    let release = release.trim();
    let mut out = format!("kernel {release}\n");
    for (m, what) in FEATURES {
        out.push_str(&format!("  {m:<13} {:<34} {what}\n", check(root, release, m).text()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_loaded_builtin_module_and_missing() {
        let root = std::env::temp_dir().join(format!("sqmd-probe-{}", std::process::id()));
        let rel = "7.2.11-arduino1+";
        let lm = root.join("lib/modules").join(rel);
        std::fs::create_dir_all(&lm).unwrap();
        std::fs::create_dir_all(root.join("sys/module/sch_htb")).unwrap();
        std::fs::write(root.join("sys/module/sch_htb/initstate"), "live\n").unwrap();
        std::fs::create_dir_all(root.join("sys/module/sch_fq_codel/parameters")).unwrap();
        std::fs::create_dir_all(root.join("proc/sys/kernel")).unwrap();
        std::fs::write(root.join("proc/sys/kernel/osrelease"), format!("{rel}\n")).unwrap();
        std::fs::write(lm.join("modules.builtin"), "kernel/net/sched/sch_fq_codel.ko\nkernel/net/sched/sch_ingress.ko\n").unwrap();
        std::fs::write(
            lm.join("modules.dep"),
            "kernel/net/sched/sch_cake.ko.xz:\nkernel/drivers/net/ifb.ko.zst:\nkernel/net/sched/act_mirred.ko:\n",
        )
        .unwrap();
        assert_eq!(check(&root, rel, "sch_htb"), Avail::Loaded);
        assert_eq!(check(&root, rel, "sch_fq_codel"), Avail::BuiltIn, "in /sys/module without initstate");
        assert_eq!(check(&root, rel, "sch_ingress"), Avail::BuiltIn);
        assert_eq!(check(&root, rel, "sch_cake"), Avail::Module);
        assert_eq!(check(&root, rel, "ifb"), Avail::Module);
        assert_eq!(check(&root, rel, "cls_matchall"), Avail::Missing);
        assert_eq!(check(&root, "other", "sch_cake"), Avail::Unknown);
        let r = report(&root);
        assert!(r.starts_with("kernel 7.2.11-arduino1+"), "{r}");
        assert!(r.contains("cls_matchall  NOT FOUND"), "{r}");
        std::fs::remove_dir_all(&root).unwrap();
        assert!(module_path_is("kernel/net/sched/cls-u32.ko.gz", "cls_u32"));
        assert!(!module_path_is("kernel/net/sched/sch_cake2.ko", "sch_cake"));
    }
}
