//! /run/routerd/status.json (docs/status-files.md) and the background writer that also persists
//! the lease files. All file I/O runs on tokio's blocking pool, never on the runtime thread that
//! answers DNS and DHCP.

use crate::config::fmt_mac;
use crate::dhcp::leases::write_atomic;
use crate::state::{Shared, unix_now};
use crate::warn;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// How often the status file is refreshed even without lease changes.
pub const STATUS_EVERY: Duration = Duration::from_secs(5);

/// $RUNTIME_DIRECTORY (systemd RuntimeDirectory=) or /run/routerd.
pub fn runtime_dir() -> PathBuf {
    std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/routerd"))
}

/// A JSON string literal.
fn js(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The status document, exactly the shape of docs/status-files.md.
pub fn render(shared: &Shared, now: u64) -> String {
    let cfg = shared.config();
    let v6 = cfg.ipv6.as_ref().map(|_| shared.v6());
    let mono = std::time::Instant::now();
    let mut o = String::with_capacity(1024);
    let _ = write!(o, "{{\"version\":1,\"updated\":{now},\"lans\":[");
    for (i, l) in shared.lans.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        let _ = write!(
            o,
            "{{\"name\":{},\"interface\":{},\"address\":{}",
            js(&l.lan.name),
            js(&l.lan.interface),
            js(&l.lan.address())
        );
        if let Some(lan6) = v6.as_ref().and_then(|s| s.lan(i)) {
            let addrs: Vec<String> = lan6.plan.dns().iter().map(|a| js(&a.to_string())).collect();
            let prefixes: Vec<String> = lan6
                .plan
                .prefixes
                .iter()
                .filter(|a| a.lifetimes(mono).1 > 0)
                .map(|a| {
                    let (pl, vl) = a.lifetimes(mono);
                    format!(
                        "{{\"prefix\":{},\"source\":\"{}\",\"preferred_s\":{pl},\"valid_s\":{vl},\"deprecated\":{}}}",
                        js(&a.prefix.to_string()),
                        a.source.name(),
                        a.deprecated
                    )
                })
                .collect();
            let _ = write!(
                o,
                ",\"ipv6\":{{\"addresses\":[{}],\"prefixes\":[{}],\"router_lifetime\":{}}}",
                addrs.join(","),
                prefixes.join(","),
                lan6.plan.router_lifetime
            );
        }
        o.push('}');
    }
    o.push_str("],\"leases\":[");
    let mut first = true;
    for l in &shared.lans {
        let live = l.leases().live(now);
        for (ip, mac, name, expires, is_static) in live {
            if !first {
                o.push(',');
            }
            first = false;
            let host = name.as_deref().map_or("null".to_string(), js);
            let _ = write!(
                o,
                "{{\"lan\":{},\"ip\":\"{ip}\",\"mac\":\"{}\",\"hostname\":{host},\"expires_in\":{},\"static\":{is_static}}}",
                js(&l.lan.name),
                fmt_mac(&mac),
                expires.saturating_sub(now)
            );
        }
    }
    let ups: Vec<String> = shared.upstreams().list().iter().map(|a| js(&a.to_string())).collect();
    let (entries, hits, misses) = {
        let c = shared.cache();
        (c.len(), c.hits, c.misses)
    };
    let _ = write!(
        o,
        "],\"dns\":{{\"upstreams\":[{}],\"cache_entries\":{entries},\"hits\":{hits},\"misses\":{misses},\"blocked\":{},\"blocklist_domains\":{},\"adblock\":{}",
        ups.join(","),
        shared.blocked.load(Ordering::Relaxed),
        shared.blocklist().len(),
        cfg.dns.blocking.enabled
    );
    // Berserk mode, only while it is really in force (its lists loaded, its end ahead)
    if let (Some(t), Some(s)) = (cfg.dns.blocking.strict_until.filter(|t| now < *t), shared.strict()) {
        let _ = write!(o, ",\"strict\":{{\"until\":{t},\"domains\":{}}}", s.len());
    }
    o.push('}');
    let profiles = shared.profiles();
    if !profiles.is_empty() {
        let cats = shared.categories();
        o.push_str(",\"profiles\":[");
        for (i, p) in profiles.list.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let c = &p.cfg;
            let macs: Vec<String> = c.macs.iter().map(|m| js(&fmt_mac(m))).collect();
            let names: Vec<String> = c.categories.iter().map(|n| js(n)).collect();
            let domains = c.block.len() + c.categories.iter().filter_map(|n| cats.map.get(n)).map(|x| x.list.len()).sum::<usize>();
            let _ = write!(
                o,
                "{{\"name\":{},\"macs\":[{}],\"categories\":[{}],\"safesearch\":{},\"block\":{},\"allow\":{},\"domains\":{domains},\"queries\":{},\"blocked\":{}}}",
                js(&c.name),
                macs.join(","),
                names.join(","),
                c.safesearch,
                c.block.len(),
                c.allow.len(),
                p.queries.load(Ordering::Relaxed),
                p.blocked.load(Ordering::Relaxed)
            );
        }
        o.push_str("],\"categories\":[");
        let mut list: Vec<_> = cats.map.values().collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        for (i, c) in list.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let _ = write!(
                o,
                "{{\"name\":{},\"domains\":{},\"loaded\":{},\"error\":{}}}",
                js(&c.name),
                c.list.len(),
                c.loaded,
                c.error.as_deref().map_or("null".to_string(), js)
            );
        }
        let n = shared.neighbours.lock().unwrap_or_else(|e| e.into_inner());
        let _ = write!(o, "],\"neighbours\":{{\"ok\":{},\"entries\":{}}}", n.ok, n.len());
    }
    if !cfg.routes.is_empty() {
        let states = shared.route_states.lock().unwrap_or_else(|e| e.into_inner()).clone();
        o.push_str(",\"routes\":[");
        for (i, r) in cfg.routes.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let iface = r.lan.and_then(|l| shared.lans.get(l)).map_or("null".to_string(), |l| js(&l.lan.interface));
            let (state, detail) = match states.get(i) {
                Some(crate::routes::State::Installed) => ("installed", None),
                Some(crate::routes::State::Waiting(w)) => ("waiting", Some(w.clone())),
                Some(crate::routes::State::Error(e)) => ("error", Some(e.clone())),
                None => ("waiting", Some("not tried yet".to_string())),
            };
            let _ = write!(
                o,
                "{{\"dest\":{},\"gateway\":{},\"interface\":{iface},\"metric\":{},\"state\":\"{state}\",\"detail\":{}}}",
                js(&r.dest_text()),
                js(&r.gateway.to_string()),
                r.metric,
                detail.as_deref().map_or("null".to_string(), js)
            );
        }
        o.push(']');
    }
    if let Some(s) = &v6 {
        let opt = |p: Option<crate::ipv6::prefix::Prefix6>| p.map_or("null".to_string(), |p| js(&p.to_string()));
        let _ = write!(o, ",\"ipv6\":{{\"ula\":{},\"delegated\":{},\"wan_default_route\":{}}}", opt(s.ula), opt(s.delegated), s.wan_default);
    }
    o.push_str("}\n");
    o
}

/// Writes the status file atomically with mode 0644 (readable by rweb under any UMask).
pub fn write_status(path: &Path, text: &str) -> std::io::Result<()> {
    write_atomic(path, text)?;
    set_mode_0644(path)
}

#[cfg(unix)]
fn set_mode_0644(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
}

#[cfg(not(unix))]
fn set_mode_0644(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Lease texts of every LAN whose table changed, plus the status document; built under the locks
/// (fast), written outside them.
fn snapshot(shared: &Shared, all_leases: bool) -> (Vec<(PathBuf, String)>, String) {
    let mut files = Vec::new();
    for l in &shared.lans {
        if all_leases {
            files.push((l.lease_path.clone(), l.leases().to_text()));
        }
    }
    (files, render(shared, unix_now()))
}

/// Writes everything now, on the calling thread (shutdown path).
pub fn flush_blocking(shared: &Shared, status_path: &Path) {
    let (files, status) = snapshot(shared, true);
    for (p, t) in files {
        if let Err(e) = write_atomic(&p, &t) {
            warn!("saving leases to {} failed: {e}", p.display());
        }
    }
    if let Err(e) = write_status(status_path, &status) {
        warn!("status file {}: {e}", status_path.display());
    }
}

/// Background task: on every lease change writes the lease files and the status file; otherwise
/// refreshes the status file every STATUS_EVERY. Writes are coalesced: changes that arrive while
/// a write is running are picked up by the next round.
pub async fn persist_loop(shared: Arc<Shared>, status_path: PathBuf) {
    let mut tick = tokio::time::interval(STATUS_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut status_warned = false;
    loop {
        let leases_changed = tokio::select! {
            _ = shared.leases_changed.notified() => true,
            _ = tick.tick() => false,
        };
        let (files, status) = snapshot(&shared, leases_changed);
        let path = status_path.clone();
        let res = tokio::task::spawn_blocking(move || {
            let mut errs = Vec::new();
            for (p, t) in files {
                if let Err(e) = write_atomic(&p, &t) {
                    errs.push(format!("saving leases to {} failed: {e}", p.display()));
                }
            }
            let status_err = write_status(&path, &status).err().map(|e| format!("status file {}: {e}", path.display()));
            (errs, status_err)
        })
        .await;
        match res {
            Ok((errs, status_err)) => {
                for e in errs {
                    warn!("{e}");
                }
                match status_err {
                    Some(e) if !status_warned => {
                        status_warned = true;
                        warn!("{e} (further status file errors are not logged)");
                    }
                    Some(_) => {}
                    None => status_warned = false,
                }
            }
            Err(e) => warn!("persist task: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn json_escaping() {
        assert_eq!(js("a\"b\\c\nd\u{1}"), "\"a\\\"b\\\\c\\nd\\u0001\"");
    }

    #[test]
    fn status_document_shape() {
        let cfg = Config::parse(
            "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\n\
             pool_end = \"10.42.0.199\"\n[[dhcp.static]]\nmac = \"02:00:00:00:00:01\"\nip = \"10.42.0.10\"\nname = \"nas\"\n\
             [[lan]]\nname = \"guest\"\n[dns]\nupstreams = [\"192.168.2.1\"]\n[dns.blocking]\nenabled = true\n",
        )
        .unwrap();
        let s = Shared::new(cfg, "/nonexistent/leases".into());
        s.lans[0].leases().bind([2, 0, 0, 0, 0, 1], "10.42.0.10".parse().unwrap(), 1000, 3600, None);
        s.lans[1].leases().bind([2, 0, 0, 0, 0, 2], "10.43.0.100".parse().unwrap(), 1000, 3600, Some("phone".into()));
        let doc = render(&s, 1100);
        let want = "{\"version\":1,\"updated\":1100,\"lans\":[{\"name\":\"lan\",\"interface\":\"wlan0\",\"address\":\"10.42.0.1/24\"},\
                    {\"name\":\"guest\",\"interface\":\"wlan0g\",\"address\":\"10.43.0.1/24\"}],\"leases\":[\
                    {\"lan\":\"lan\",\"ip\":\"10.42.0.10\",\"mac\":\"02:00:00:00:00:01\",\"hostname\":\"nas\",\"expires_in\":3500,\"static\":true},\
                    {\"lan\":\"guest\",\"ip\":\"10.43.0.100\",\"mac\":\"02:00:00:00:00:02\",\"hostname\":\"phone\",\"expires_in\":3500,\"static\":false}],\
                    \"dns\":{\"upstreams\":[\"192.168.2.1:53\"],\"cache_entries\":0,\"hits\":0,\"misses\":0,\"blocked\":0,\
                    \"blocklist_domains\":0,\"adblock\":true}}\n";
        assert_eq!(doc, want);
    }

    #[test]
    fn berserk_shows_only_while_in_force() {
        let s = Shared::new(
            Config::parse(
                "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n\
                 [dns]\nupstreams = [\"192.168.2.1\"]\n[dns.blocking]\nstrict_until = 2000\n",
            )
            .unwrap(),
            "/nonexistent/leases".into(),
        );
        assert!(!render(&s, 1100).contains("strict"), "lists not loaded: not claimed");
        s.set_strict(Some(crate::dns::block::Blocklist::build(&[], &["ads.example".into()], &[]).0));
        assert!(render(&s, 1100).contains("\"adblock\":false,\"strict\":{\"until\":2000,\"domains\":1}}"), "{}", render(&s, 1100));
        assert!(!render(&s, 2000).contains("strict"), "over");
    }

    #[test]
    fn ipv6_fields_are_additive() {
        use crate::ipv6::plan::{Adv, LanPlan, Source};
        use crate::ipv6::prefix::Prefix6;
        use crate::ipv6::{LanV6, V6Snapshot};
        let text = "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n\
                    [[lan]]\nname = \"guest\"\n[dns]\nupstreams = [\"192.168.2.1\"]\n";
        let off = Shared::new(Config::parse(text).unwrap(), "/nonexistent/leases".into());
        assert!(!render(&off, 1).contains("ipv6"), "no [ipv6]: the document is unchanged");
        let s = Shared::new(Config::parse(&format!("{text}[ipv6]\n")).unwrap(), "/nonexistent/leases".into());
        let p = |x: &str| Prefix6::parse(x).unwrap();
        let lan = LanV6 {
            plan: LanPlan {
                prefixes: vec![
                    Adv { prefix: p("fd12:3456:789a::/64"), source: Source::Ula, preferred_until: None, valid_until: None, deprecated: false },
                    // a deprecated prefix whose lifetime just ran out (dropped at the next plan): not listed
                    Adv { prefix: p("2001:db8::/64"), source: Source::Delegated, preferred_until: None, valid_until: Some(std::time::Instant::now()), deprecated: true },
                ],
                router_lifetime: 0,
            },
            ifindex: Some(2),
            mac: None,
            mtu: None,
        };
        s.v6.send_replace(Arc::new(V6Snapshot { generation: 1, lans: vec![Some(lan), None], ula: Some(p("fd12:3456:789a::/48")), delegated: None, wan_default: false }));
        let doc = render(&s, 5);
        assert!(doc.contains("{\"name\":\"lan\",\"interface\":\"wlan0\",\"address\":\"10.42.0.1/24\",\"ipv6\":{\"addresses\":[\"fd12:3456:789a::1\"],\
                              \"prefixes\":[{\"prefix\":\"fd12:3456:789a::/64\",\"source\":\"ula\",\"preferred_s\":2700,\"valid_s\":5400,\"deprecated\":false}],\"router_lifetime\":0}}"), "{doc}");
        assert!(doc.contains("{\"name\":\"guest\",\"interface\":\"wlan0g\",\"address\":\"10.43.0.1/24\"}"), "{doc}");
        assert!(doc.ends_with(",\"ipv6\":{\"ula\":\"fd12:3456:789a::/48\",\"delegated\":null,\"wan_default_route\":false}}\n"), "{doc}");
    }

    #[test]
    fn status_file_mode_and_flush() {
        let dir = std::env::temp_dir().join(format!("routerd-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = Config::parse(
            "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n\
             [[lan]]\nname = \"guest\"\n[dns]\nupstreams = [\"1.1.1.1\"]\n",
        )
        .unwrap();
        let s = Shared::new(cfg, dir.join("leases"));
        s.lans[1].leases().bind([2, 0, 0, 0, 0, 2], "10.43.0.100".parse().unwrap(), 1000, 3600, None);
        let sp = dir.join("status.json");
        flush_blocking(&s, &sp);
        assert!(std::fs::read_to_string(dir.join("leases.guest")).unwrap().contains("10.43.0.100"));
        assert_eq!(std::fs::read_to_string(dir.join("leases")).unwrap(), "");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&sp).unwrap().permissions().mode() & 0o777, 0o644);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
