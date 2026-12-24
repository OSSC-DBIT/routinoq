//! `wand --dry-run`: what wand would do on this machine right now, without changing anything.

use super::rtnl::Rtnl;
use crate::config::{Config, Method};
use crate::route::LinkInfo;
use std::path::Path;

pub fn run(cfg: &Config) -> Result<(), String> {
    println!("config ok: {}", cfg.summary());
    let mut rt = Rtnl::open().map_err(|e| format!("rtnetlink: {e}"))?;
    let links = rt.links().map_err(|e| format!("reading interfaces: {e}"))?;
    let addrs = rt.addrs().unwrap_or_default();
    let routes = rt.routes().unwrap_or_default();
    let mut claimed: Vec<u32> = Vec::new();
    for w in &cfg.wans {
        let found: Vec<&LinkInfo> = links
            .iter()
            .filter(|l| w.iface.matches(&l.name) && !claimed.contains(&l.ifindex))
            .collect();
        let Some(l) = found.first() else {
            println!(
                "wan {}: no interface matching {} yet; would wait for one to appear",
                w.name, w.iface
            );
            continue;
        };
        claimed.push(l.ifindex);
        if found.len() > 1 {
            println!(
                "wan {}: {} interfaces match {}; would use the first, {}",
                w.name,
                found.len(),
                w.iface,
                l.name
            );
        }
        let have: Vec<String> = addrs
            .iter()
            .filter(|a| a.ifindex == l.ifindex)
            .map(|a| format!("{}/{}", a.ip, a.prefix))
            .collect();
        let defaults: Vec<String> = routes
            .iter()
            .filter(|r| r.is_default_v4() && r.ifindex == Some(l.ifindex))
            .map(|r| {
                format!(
                    "via {} metric {} proto {}",
                    r.gateway.map_or("-".into(), |g| g.to_string()),
                    r.metric,
                    r.proto
                )
            })
            .collect();
        println!(
            "wan {}: {} (index {}, {}, {}), addresses [{}], default routes [{}]",
            w.name,
            l.name,
            l.ifindex,
            if l.admin_up() {
                "up"
            } else {
                "down: would set it up"
            },
            if l.carrier() {
                "carrier"
            } else {
                "no carrier: would wait"
            },
            have.join(", "),
            defaults.join("; ")
        );
        match &w.method {
            Method::Dhcp => {
                let hint = addrs
                    .iter()
                    .find(|a| a.ifindex == l.ifindex && !a.ip.is_link_local())
                    .map(|a| a.ip);
                match hint {
                    Some(h) => println!(
                        "  would run DHCP, first asking for {h} again (INIT-REBOOT), then DISCOVER"
                    ),
                    None => println!("  would run DHCP (DISCOVER)"),
                }
            }
            Method::Static {
                address,
                prefix,
                gateway,
                dns,
            } => println!(
                "  would set {address}/{prefix}, gateway {}, dns {:?}",
                gateway.map_or("-".into(), |g| g.to_string()),
                dns
            ),
        }
        println!(
            "  route metric {} while active, {} as a backup; other default routes on {} would be removed",
            cfg.failover.active_metric, w.metric, l.name
        );
    }
    let others: Vec<String> = routes
        .iter()
        .filter(|r| r.is_default_v4() && r.ifindex.is_some_and(|i| !claimed.contains(&i)))
        .map(|r| {
            let dev = r
                .ifindex
                .and_then(|i| links.iter().find(|l| l.ifindex == i))
                .map_or("?".into(), |l| l.name.clone());
            format!(
                "{dev} via {} metric {}",
                r.gateway.map_or("-".into(), |g| g.to_string()),
                r.metric
            )
        })
        .collect();
    if !others.is_empty() {
        println!(
            "default routes on interfaces wand does not manage (left alone): {}",
            others.join("; ")
        );
    }
    if cfg.dns.write {
        let link = std::fs::read_link("/etc/resolv.conf").ok();
        let ok = link.as_deref() == Some(cfg.dns.resolv_conf.as_path())
            || cfg.dns.resolv_conf == Path::new("/etc/resolv.conf");
        println!(
            "dns: would write {}; /etc/resolv.conf {}",
            cfg.dns.resolv_conf.display(),
            if ok {
                "points there".to_string()
            } else {
                format!("does NOT point there ({:?}); see README", link)
            }
        );
    }
    if cfg.time.enabled {
        println!(
            "time: SNTP to {:?} (dhcp servers first: {}), every {} s; clock file {} (saved every 5 min); boot epoch file {}",
            cfg.time.servers,
            cfg.time.use_dhcp_servers,
            cfg.time.interval.as_secs(),
            cfg.time.clock_file.display(),
            cfg.time.epoch_file.as_ref().map_or("off".into(), |p| p.display().to_string())
        );
    }
    Ok(())
}
