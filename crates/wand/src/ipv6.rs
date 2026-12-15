//! Pure IPv6 helpers for the WAN side: the per-interface sysctls, the DHCPv6 binding file that
//! lets a restarted wand Rebind its prefix instead of asking for a new one, and the Router
//! Solicitation wand sends when it turns RAs on for a link that is already up (the kernel only
//! solicits when the link comes up).

use crate::dhcp6::client::{Binding, Lease6};
use serde::{Deserialize, Serialize};
use std::net::Ipv6Addr;
use std::path::Path;
use std::time::Instant;

/// The sysctls for IPv6 on WAN `ifname`, in the order they are written: RA handling first, so
/// that enabling IPv6 last (when NetworkManager had disabled it) starts with the right settings
/// and the kernel's own Router Solicitations go out.
/// - accept_ra = 2: take RAs even though the router forwards.
/// - ra_defrtr_metric: the RA default route gets the WAN's backup metric (Linux 5.12+; the active
///   WAN gets an extra route at the active metric from wand).
pub fn sysctls(ifname: &str, slaac: bool, metric: u32) -> Vec<(String, String)> {
    let c = |k: &str| format!("net/ipv6/conf/{ifname}/{k}");
    vec![
        (c("accept_ra"), "2".into()),
        (c("accept_ra_defrtr"), "1".into()),
        (c("accept_ra_pinfo"), "1".into()),
        (c("autoconf"), if slaac { "1" } else { "0" }.into()),
        (c("ra_defrtr_metric"), metric.to_string()),
        (c("disable_ipv6"), "0".into()),
    ]
}

/// Writes `list` under `root` (normally /proc/sys). Returns the failures; a setting the kernel
/// does not have (ra_defrtr_metric before 5.12) is skipped quietly.
pub fn apply_sysctls(root: &Path, list: &[(String, String)]) -> Vec<String> {
    let mut errs = Vec::new();
    for (k, v) in list {
        let p = root.join(k);
        match std::fs::read_to_string(&p) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if !k.ends_with("ra_defrtr_metric") {
                    errs.push(format!("{}: not there (is IPv6 enabled in the kernel?)", k.replace('/', ".")));
                }
            }
            Ok(old) if old.trim() == v => {}
            _ => {
                if let Err(e) = std::fs::write(&p, format!("{v}\n")) {
                    errs.push(format!("{} = {v}: {e}", k.replace('/', ".")));
                }
            }
        }
    }
    errs
}

/// A Router Solicitation with our link-layer address (RFC 4861 4.1); the kernel adds the checksum.
pub fn router_solicitation(mac: [u8; 6]) -> Vec<u8> {
    let mut v = vec![133, 0, 0, 0, 0, 0, 0, 0, 1, 1];
    v.extend_from_slice(&mac);
    v
}

pub const ALL_ROUTERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 2);

// ---------------------------------------------------------------- the binding file

#[derive(Serialize, Deserialize)]
struct SavedLease {
    addr: Ipv6Addr,
    len: u8,
    /// Unix seconds; null = infinite.
    preferred_until: Option<u64>,
    valid_until: Option<u64>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    server: String,
    prefixes: Vec<SavedLease>,
    addrs: Vec<SavedLease>,
    dns: Vec<Ipv6Addr>,
    domains: Vec<String>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0 && s.len() <= 260)
        .then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>())
        .flatten()
}

/// The binding as a file: deadlines in unix seconds, so they survive a restart.
pub fn save_binding(b: &Binding, now: Instant, now_unix: u64) -> String {
    let conv = |l: &Lease6| {
        let elapsed = now.saturating_duration_since(l.acquired).as_secs();
        let at = |s: u32| (s != u32::MAX).then(|| now_unix + u64::from(s).saturating_sub(elapsed));
        SavedLease { addr: l.addr, len: l.len, preferred_until: at(l.preferred), valid_until: at(l.valid) }
    };
    let s = Saved {
        server: hex(&b.server),
        prefixes: b.prefixes.iter().map(conv).collect(),
        addrs: b.addrs.iter().map(conv).collect(),
        dns: b.dns.clone(),
        domains: b.domains.clone(),
    };
    serde_json::to_string(&s).unwrap_or_default() + "\n"
}

/// A saved binding back on the monotonic clock; None if unreadable or nothing is left valid.
pub fn load_binding(text: &str, now: Instant, now_unix: u64) -> Option<Binding> {
    let s: Saved = serde_json::from_str(text).ok()?;
    let conv = |l: &SavedLease| -> Option<Lease6> {
        let left = |u: Option<u64>| u.map_or(u32::MAX, |u| u.saturating_sub(now_unix).min(u64::from(u32::MAX - 1)) as u32);
        let valid = left(l.valid_until);
        (valid > 0).then(|| Lease6 { addr: l.addr, len: l.len, preferred: left(l.preferred_until).min(valid), valid, acquired: now })
    };
    let b = Binding {
        server: unhex(&s.server)?,
        prefixes: s.prefixes.iter().filter_map(conv).filter(|l| (1..=64).contains(&l.len)).collect(),
        addrs: s.addrs.iter().filter_map(conv).collect(),
        dns: s.dns,
        domains: s.domains.into_iter().filter(|d| crate::config::valid_dns_name(d)).collect(),
        t1: 0,
        t2: 0,
        renewed: now,
    };
    (!b.is_empty()).then_some(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn sysctl_plan_and_apply() {
        let l = sysctls("usb0", true, 100);
        assert_eq!(l[0], ("net/ipv6/conf/usb0/accept_ra".to_string(), "2".to_string()));
        assert_eq!(l.last().unwrap(), &("net/ipv6/conf/usb0/disable_ipv6".to_string(), "0".to_string()), "enable last");
        assert!(l.contains(&("net/ipv6/conf/usb0/ra_defrtr_metric".into(), "100".into())));
        assert!(sysctls("usb0", false, 1).contains(&("net/ipv6/conf/usb0/autoconf".into(), "0".into())));
        let root = std::env::temp_dir().join(format!("wand-sysctl6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("net/ipv6/conf/usb0")).unwrap();
        for k in ["accept_ra", "accept_ra_defrtr", "accept_ra_pinfo", "autoconf"] {
            std::fs::write(root.join(format!("net/ipv6/conf/usb0/{k}")), "1\n").unwrap();
        }
        std::fs::write(root.join("net/ipv6/conf/usb0/disable_ipv6"), "1\n").unwrap();
        let errs = apply_sysctls(&root, &l);
        assert!(errs.is_empty(), "no ra_defrtr_metric (old kernel) is fine: {errs:?}");
        assert_eq!(std::fs::read_to_string(root.join("net/ipv6/conf/usb0/accept_ra")).unwrap(), "2\n");
        assert_eq!(std::fs::read_to_string(root.join("net/ipv6/conf/usb0/disable_ipv6")).unwrap(), "0\n");
        let errs = apply_sysctls(&root, &sysctls("enx1", true, 200));
        assert_eq!(errs.len(), 5, "{errs:?}");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn rs_layout() {
        assert_eq!(router_solicitation([2, 0, 0, 0, 0, 9]), [133, 0, 0, 0, 0, 0, 0, 0, 1, 1, 2, 0, 0, 0, 0, 9]);
    }

    #[test]
    fn binding_survives_a_restart() {
        let t0 = Instant::now();
        let lease = |a: &str, len, pl, vl| Lease6 { addr: a.parse().unwrap(), len, preferred: pl, valid: vl, acquired: t0 };
        let b = Binding {
            server: vec![0, 3, 0, 1, 2, 0, 0, 0, 0, 1],
            prefixes: vec![lease("2001:db8:0:10::", 60, 3600, 7200), lease("2001:db8:0:20::", 60, 0, 30)],
            addrs: vec![lease("2001:db8::77", 128, u32::MAX, u32::MAX)],
            dns: vec!["2001:db8::53".parse().unwrap()],
            domains: vec!["lab.example".into(), "bad name".into()],
            t1: 1800,
            t2: 2880,
            renewed: t0,
        };
        let now = t0 + Duration::from_secs(100);
        let text = save_binding(&b, now, 1_000_000);
        // wand restarts 50 s later
        let t1 = Instant::now() + Duration::from_secs(1);
        let back = load_binding(&text, t1, 1_000_050).unwrap();
        assert_eq!(back.server, b.server);
        assert_eq!(back.prefixes.len(), 1, "the prefix that ran out is gone");
        assert_eq!((back.prefixes[0].preferred, back.prefixes[0].valid), (3600 - 150, 7200 - 150));
        assert_eq!((back.addrs[0].preferred, back.addrs[0].valid), (u32::MAX, u32::MAX));
        assert_eq!(back.domains, vec!["lab.example".to_string()]);
        assert!(load_binding(&text, t1, 2_000_000).is_some(), "the infinite address keeps it alive");
        let only_pd = Binding { addrs: vec![], ..b };
        assert!(load_binding(&save_binding(&only_pd, now, 1_000_000), t1, 2_000_000).is_none(), "all expired");
        assert!(load_binding("{}", t1, 0).is_none() && load_binding("junk", t1, 0).is_none());
        assert_eq!(unhex("0a0B"), Some(vec![10, 11]));
        assert_eq!(unhex("abc"), None);
    }
}
