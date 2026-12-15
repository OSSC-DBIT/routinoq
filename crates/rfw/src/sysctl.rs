//! Router sysctls, written straight to /proc/sys. rp_filter is strict (1) on internal zones and
//! loose (2) on upstream (masq) zones, so a second WAN link (failover) is not dropped; interfaces
//! that appear later (the USB link when the cable is plugged in) start loose via conf/default.
//! The nft anti-spoofing rules cover the internal zones regardless.

use crate::config::Config;
use std::fs;
use std::path::Path;

pub const PROC_SYS: &str = "/proc/sys";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub key: String,
    pub value: &'static str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Set { old: String },
    Unchanged,
    Absent,
    Failed(String),
}

fn s(key: impl Into<String>, value: &'static str) -> Setting {
    Setting { key: key.into(), value }
}

/// Existing IPv4 interfaces as /proc/sys sees them (without all, default and lo).
pub fn interfaces(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(root.join("net/ipv4/conf"))
        .map(|d| d.filter_map(|e| e.ok()?.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    v.retain(|n| n != "all" && n != "default" && n != "lo");
    v.sort();
    v
}

pub fn plan(cfg: &Config, ifaces: &[String]) -> Vec<Setting> {
    let mut v = vec![
        s("net/ipv4/ip_forward", "1"),
        s("net/ipv4/tcp_syncookies", "1"),
        s("net/ipv4/icmp_echo_ignore_broadcasts", "1"),
    ];
    for c in ["all", "default"] {
        v.push(s(format!("net/ipv4/conf/{c}/accept_redirects"), "0"));
        v.push(s(format!("net/ipv4/conf/{c}/send_redirects"), "0"));
        v.push(s(format!("net/ipv4/conf/{c}/accept_source_route"), "0"));
        v.push(s(format!("net/ipv4/conf/{c}/log_martians"), "1"));
    }
    // the kernel uses max(all, interface) for rp_filter: let the interface value decide
    v.push(s("net/ipv4/conf/all/rp_filter", "0"));
    v.push(s("net/ipv4/conf/default/rp_filter", "2"));
    for i in ifaces {
        if let Some(z) = cfg.zones.iter().find(|z| z.interfaces.iter().any(|m| m.matches(i))) {
            v.push(s(format!("net/ipv4/conf/{i}/rp_filter"), if z.masq { "2" } else { "1" }));
            // send_redirects is "all OR interface", so existing interfaces need their own 0
            v.push(s(format!("net/ipv4/conf/{i}/send_redirects"), "0"));
        }
    }
    for c in ["all", "default"] {
        v.push(s(format!("net/ipv6/conf/{c}/accept_redirects"), "0"));
        v.push(s(format!("net/ipv6/conf/{c}/accept_source_route"), "0"));
    }
    if cfg.defaults.ipv6 {
        // Router: forward IPv6. With forwarding on, the kernel ignores RAs on interfaces whose
        // accept_ra is 1 (the LANs: routerd sends RAs there); wand sets accept_ra = 2 on the WANs.
        v.push(s("net/ipv6/conf/all/forwarding", "1"));
        for i in ifaces {
            if cfg.zones.iter().any(|z| !z.masq && !z.masq6 && z.interfaces.iter().any(|m| m.matches(i))) {
                // NetworkManager's "ipv6.method disabled" leaves this at 1 on an AP interface
                v.push(s(format!("net/ipv6/conf/{i}/disable_ipv6"), "0"));
            }
        }
    }
    v
}

pub fn apply(root: &Path, plan: &[Setting]) -> Vec<(Setting, Outcome)> {
    plan.iter()
        .map(|st| {
            let path = root.join(&st.key);
            let outcome = match fs::read_to_string(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Outcome::Absent,
                Err(e) => Outcome::Failed(e.to_string()),
                Ok(old) if old.trim() == st.value => Outcome::Unchanged,
                Ok(old) => match fs::write(&path, format!("{}\n", st.value)) {
                    Ok(()) => Outcome::Set { old: old.trim().to_string() },
                    Err(e) => Outcome::Failed(e.to_string()),
                },
            };
            (st.clone(), outcome)
        })
        .collect()
}

pub fn dotted(key: &str) -> String {
    key.replace('/', ".")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, EXAMPLE};

    #[test]
    fn plan_and_apply_on_a_fake_proc() {
        let root = std::env::temp_dir().join(format!("rfw-sysctl-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["net/ipv4/conf/all", "net/ipv4/conf/default", "net/ipv4/conf/lo", "net/ipv4/conf/wlan0", "net/ipv4/conf/enx207bd51a908d", "net/ipv4/conf/docker0"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(root.join("net/ipv4/ip_forward"), "0\n").unwrap();
        fs::write(root.join("net/ipv4/tcp_syncookies"), "1\n").unwrap();
        for i in ["wlan0", "enx207bd51a908d", "docker0"] {
            fs::write(root.join(format!("net/ipv4/conf/{i}/rp_filter")), "0\n").unwrap();
            fs::write(root.join(format!("net/ipv4/conf/{i}/send_redirects")), "1\n").unwrap();
        }
        let cfg = Config::parse(EXAMPLE).unwrap();
        let ifs = interfaces(&root);
        assert_eq!(ifs, ["docker0", "enx207bd51a908d", "wlan0"]);
        let plan = plan(&cfg, &ifs);
        assert!(plan.contains(&s("net/ipv4/conf/wlan0/rp_filter", "1")), "lan strict");
        assert!(plan.contains(&s("net/ipv4/conf/enx207bd51a908d/rp_filter", "2")), "wan loose");
        assert!(!plan.iter().any(|p| p.key.contains("docker0")), "passthrough interfaces are left alone");
        let res = apply(&root, &plan);
        let get = |k: &str| res.iter().find(|(st, _)| st.key == k).map(|(_, o)| o);
        assert_eq!(get("net/ipv4/ip_forward"), Some(&Outcome::Set { old: "0".into() }));
        assert_eq!(get("net/ipv4/tcp_syncookies"), Some(&Outcome::Unchanged));
        assert_eq!(get("net/ipv6/conf/all/accept_redirects"), Some(&Outcome::Absent));
        assert_eq!(fs::read_to_string(root.join("net/ipv4/ip_forward")).unwrap(), "1\n");
        assert_eq!(fs::read_to_string(root.join("net/ipv4/conf/wlan0/send_redirects")).unwrap(), "0\n");
        assert_eq!(dotted("net/ipv4/ip_forward"), "net.ipv4.ip_forward");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ipv6_forwarding_only_when_configured() {
        let ifs: Vec<String> = ["wlan0", "wlan0g", "usb0", "docker0"].iter().map(|s| s.to_string()).collect();
        let cfg = Config::parse(EXAMPLE).unwrap();
        let p = plan(&cfg, &ifs);
        assert!(p.contains(&s("net/ipv6/conf/all/forwarding", "1")));
        assert!(p.contains(&s("net/ipv6/conf/wlan0/disable_ipv6", "0")) && p.contains(&s("net/ipv6/conf/wlan0g/disable_ipv6", "0")));
        assert!(!p.iter().any(|x| x.key == "net/ipv6/conf/usb0/disable_ipv6"), "WAN interfaces are wand's");
        assert!(!p.iter().any(|x| x.key.contains("docker0")));
        let off = Config::parse(&EXAMPLE.replace("ipv6 = true", "ipv6 = false")).unwrap();
        assert!(!plan(&off, &ifs).iter().any(|x| x.key.contains("forwarding") || x.key.contains("disable_ipv6")), "as before");
    }
}
