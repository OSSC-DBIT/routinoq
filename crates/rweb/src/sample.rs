//! What the statistics sampler reads on each tick: interface counters (/sys/class/net), CPU time
//! (/proc/stat), memory, load and temperatures (status::system), and the daemons' status files
//! together with their modification time, which is when their counters were taken. Plain files
//! only: rweb.service has no netlink socket, and ProtectProc=invisible leaves all of these readable.

use crate::config::StatusPaths;
use crate::status::{self, ApdStatus, Loaded, RouterdStatus, WandState, WgdStatus};
use serde::de::DeserializeOwned;
use std::path::Path;
use std::time::UNIX_EPOCH;

/// At most this many interfaces are tracked (enx* names change with every USB Ethernet adapter).
pub const MAX_IFACES: usize = 8;

/// The zone of an interface rweb keeps statistics for (docs/status-files.md, "Zones").
pub fn zone(name: &str) -> Option<&'static str> {
    match name {
        "wlan0" => Some("lan"),
        "wlan0g" => Some("guest"),
        "wg0" => Some("vpn"),
        "usb0" => Some("wan"),
        n if n.len() > 3 && n.len() <= 15 && n.starts_with("enx") && n[3..].bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) => Some("wan"),
        _ => None,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct IfCounters {
    pub name: String,
    /// Changes when the interface is deleted and created again (its counters restart).
    pub ifindex: Option<u32>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_packets: u64,
    pub tx_packets: u64,
    pub rx_errors: u64,
    pub tx_errors: u64,
    pub rx_dropped: u64,
    pub tx_dropped: u64,
}

/// Jiffies from the aggregate "cpu" line of /proc/stat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTimes {
    pub total: u64,
    pub idle: u64,
}

/// A status file's content and its modification time (unix seconds, sub-second precision).
pub struct Timed<T> {
    pub at: f64,
    pub v: T,
}

#[derive(Default)]
pub struct Raw {
    pub ifaces: Vec<IfCounters>,
    pub cpu: Option<CpuTimes>,
    pub mem_total_kb: Option<u64>,
    pub mem_avail_kb: Option<u64>,
    pub load1: Option<f64>,
    pub temps: Vec<(String, f64)>,
    pub routerd: Option<Timed<RouterdStatus>>,
    pub apd: Option<Timed<ApdStatus>>,
    pub wgd: Option<Timed<WgdStatus>>,
    /// The interface of wand's active uplink.
    pub wan_active: Option<String>,
}

pub fn collect(p: &StatusPaths) -> Raw {
    let sys = status::system(&p.proc_root, &p.sys_root);
    Raw {
        ifaces: read_ifaces(&p.sys_root),
        cpu: std::fs::read_to_string(p.proc_root.join("stat")).ok().as_deref().and_then(parse_proc_stat),
        mem_total_kb: sys.mem_total_kb,
        mem_avail_kb: sys.mem_available_kb,
        load1: sys.load.map(|l| l.0),
        temps: sys.temps,
        routerd: timed(&p.routerd),
        apd: timed(&p.apd),
        wgd: timed(&p.wgd),
        wan_active: match status::load::<WandState>(&p.wand) {
            Loaded::Ok(w, _) => active_wan(&w),
            _ => None,
        },
    }
}

fn timed<T: DeserializeOwned>(path: &Path) -> Option<Timed<T>> {
    let at = std::fs::metadata(path).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
    match status::load::<T>(path) {
        Loaded::Ok(v, _) => Some(Timed { at, v }),
        _ => None,
    }
}

pub fn active_wan(w: &WandState) -> Option<String> {
    w.wans.iter().find(|x| x.active || w.active.as_deref() == Some(x.name.as_str())).and_then(|x| x.interface.clone())
}

/// The zone interfaces present under <sys>/class/net, sorted by name, at most MAX_IFACES.
pub fn read_ifaces(sys_root: &Path) -> Vec<IfCounters> {
    let dir = sys_root.join("class/net");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .map(|d| d.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| zone(n).is_some()).collect())
        .unwrap_or_default();
    names.sort();
    names.truncate(MAX_IFACES);
    names.into_iter().filter_map(|n| read_iface(&dir.join(&n), n)).collect()
}

fn read_iface(dir: &Path, name: String) -> Option<IfCounters> {
    let num = |p: &Path| std::fs::read_to_string(p).ok().and_then(|t| t.trim().parse::<u64>().ok());
    let st = dir.join("statistics");
    let c = |k: &str| num(&st.join(k));
    Some(IfCounters {
        ifindex: num(&dir.join("ifindex")).and_then(|i| u32::try_from(i).ok()),
        rx_bytes: c("rx_bytes")?,
        tx_bytes: c("tx_bytes")?,
        rx_packets: c("rx_packets").unwrap_or(0),
        tx_packets: c("tx_packets").unwrap_or(0),
        rx_errors: c("rx_errors").unwrap_or(0),
        tx_errors: c("tx_errors").unwrap_or(0),
        rx_dropped: c("rx_dropped").unwrap_or(0),
        tx_dropped: c("tx_dropped").unwrap_or(0),
        name,
    })
}

/// "cpu  user nice system idle iowait irq softirq steal guest guest_nice": busy is everything
/// but idle and iowait; guest time is already part of user/nice, so only the first 8 are summed.
pub fn parse_proc_stat(text: &str) -> Option<CpuTimes> {
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    if v.len() < 4 {
        return None;
    }
    let total = v.iter().take(8).sum();
    let idle = v[3] + v.get(4).copied().unwrap_or(0);
    Some(CpuTimes { total, idle })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::PathBuf;

    /// /proc/stat from a 4-core Cortex-A53 (QRB2210), Debian 13.
    pub const PROC_STAT: &str = "cpu  18394 52 9530 1418871 1215 0 1398 0 0 0
cpu0 4862 9 2620 353790 353 0 1046 0 0 0
cpu1 4440 15 2232 355284 284 0 143 0 0 0
cpu2 4602 13 2353 354875 305 0 107 0 0 0
cpu3 4489 13 2324 354921 272 0 101 0 0 0
intr 3521774 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1095411 0 0 0 0 0 0 0 0 0 0
ctxt 6034119
btime 1797178177
processes 4416
procs_running 1
procs_blocked 0
softirq 1742151 1 330165 13 112430 0 0 71391 646046 0 582105
";

    pub const MEMINFO: &str = "MemTotal:        3755752 kB
MemFree:         3051384 kB
MemAvailable:    3317464 kB
Buffers:           26128 kB
Cached:           353724 kB
SwapCached:            0 kB
Active:           226436 kB
Inactive:         298292 kB
SwapTotal:             0 kB
SwapFree:              0 kB
Dirty:                 8 kB
AnonPages:        145012 kB
Mapped:           164052 kB
Shmem:              1264 kB
KReclaimable:      27200 kB
Slab:              71324 kB
SReclaimable:      27200 kB
SUnreclaim:        44124 kB
KernelStack:        3920 kB
PageTables:         4372 kB
CommitLimit:     1877876 kB
Committed_AS:     755264 kB
VmallocTotal:   133141626880 kB
VmallocUsed:       21420 kB
CmaTotal:          32768 kB
CmaFree:           29924 kB
";

    pub fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rweb-sample-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A fake /sys/class/net/<name> with the given counters.
    pub fn fake_iface(sys: &Path, name: &str, ifindex: u32, rx: u64, tx: u64) {
        let d = sys.join("class/net").join(name);
        std::fs::create_dir_all(d.join("statistics")).unwrap();
        std::fs::write(d.join("ifindex"), format!("{ifindex}\n")).unwrap();
        for (k, v) in [("rx_bytes", rx), ("tx_bytes", tx), ("rx_packets", rx / 1000), ("tx_packets", tx / 1000), ("rx_errors", 1), ("tx_errors", 0), ("rx_dropped", 2), ("tx_dropped", 0)] {
            std::fs::write(d.join("statistics").join(k), format!("{v}\n")).unwrap();
        }
    }

    #[test]
    fn proc_stat_and_meminfo() {
        let c = parse_proc_stat(PROC_STAT).unwrap();
        assert_eq!(c.total, 18394 + 52 + 9530 + 1418871 + 1215 + 1398);
        assert_eq!(c.idle, 1418871 + 1215);
        assert_eq!(status::parse_meminfo(MEMINFO), (Some(3_755_752), Some(3_317_464)));
        // old kernels: only 4 fields; garbage and a missing aggregate line
        assert_eq!(parse_proc_stat("cpu 1 2 3 4\n"), Some(CpuTimes { total: 10, idle: 4 }));
        assert_eq!(parse_proc_stat("cpu0 1 2 3 4\n"), None);
        assert_eq!(parse_proc_stat("cpu 1 x 3 4\n"), None);
        assert_eq!(parse_proc_stat("cpu 1 2\n"), None);
        assert_eq!(status::parse_meminfo("garbage"), (None, None));
    }

    #[test]
    fn zones() {
        for (n, z) in [("wlan0", "lan"), ("wlan0g", "guest"), ("wg0", "vpn"), ("usb0", "wan"), ("enx00e04c680123", "wan")] {
            assert_eq!(zone(n), Some(z), "{n}");
        }
        for n in ["lo", "eth0", "wlan1", "enx", "enx00E04C680123", "enx00e04c6801234", "enx../../x", "docker0"] {
            assert_eq!(zone(n), None, "{n}");
        }
    }

    #[test]
    fn interfaces_from_fake_sysfs() {
        let d = tmp("net");
        let sys = d.join("sys");
        fake_iface(&sys, "wlan0", 3, 1000, 2000);
        fake_iface(&sys, "enx00e04c680123", 7, 5, 6);
        fake_iface(&sys, "eth0", 2, 9, 9); // not a zone interface
        std::fs::create_dir_all(sys.join("class/net/lo")).unwrap();
        // an interface whose counters are unreadable is skipped
        std::fs::create_dir_all(sys.join("class/net/usb0/statistics")).unwrap();
        let v = read_ifaces(&sys);
        let names: Vec<&str> = v.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["enx00e04c680123", "wlan0"]);
        assert_eq!((v[1].ifindex, v[1].rx_bytes, v[1].tx_bytes, v[1].rx_packets, v[1].rx_dropped), (Some(3), 1000, 2000, 1, 2));
        assert!(read_ifaces(&d.join("none")).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn collect_from_fixture_tree() {
        let d = tmp("collect");
        let (p, s) = (d.join("proc"), d.join("sys"));
        std::fs::create_dir_all(&p).unwrap();
        std::fs::create_dir_all(s.join("class/thermal/thermal_zone0")).unwrap();
        std::fs::write(p.join("stat"), PROC_STAT).unwrap();
        std::fs::write(p.join("meminfo"), MEMINFO).unwrap();
        std::fs::write(p.join("loadavg"), "0.42 0.30 0.20 1/180 4242\n").unwrap();
        std::fs::write(s.join("class/thermal/thermal_zone0/temp"), "47300\n").unwrap();
        std::fs::write(s.join("class/thermal/thermal_zone0/type"), "cpu0-thermal\n").unwrap();
        fake_iface(&s, "usb0", 4, 10, 20);
        std::fs::write(d.join("routerd.json"), r#"{"version":1,"dns":{"hits":5,"misses":2,"blocked":1}}"#).unwrap();
        std::fs::write(d.join("wand.json"), r#"{"active":"server","wans":[{"name":"server","interface":"usb0","active":true}]}"#).unwrap();
        std::fs::write(d.join("apd.json"), "{broken").unwrap();
        let paths = StatusPaths {
            routerd: d.join("routerd.json"),
            apd: d.join("apd.json"),
            wand: d.join("wand.json"),
            wgd: d.join("missing.json"),
            alertd: d.join("missing.json"),
            botd: d.join("missing.json"),
            sqmd: d.join("missing.json"),
            upnpd: d.join("missing.json"),
            ledd: d.join("missing.json"),
            ddnsd: d.join("missing.json"),
            proc_root: p,
            sys_root: s,
            localtime: d.join("localtime"),
            zoneinfo: d.join("zoneinfo"),
        };
        let r = collect(&paths);
        assert_eq!(r.ifaces.len(), 1);
        assert!(r.cpu.is_some() && r.mem_avail_kb == Some(3_317_464) && r.load1 == Some(0.42));
        assert_eq!(r.temps, vec![("cpu0-thermal".to_string(), 47.3)]);
        let rd = r.routerd.as_ref().unwrap();
        assert_eq!(rd.v.dns.hits, 5);
        assert!(rd.at > 1.0e9);
        assert!(r.apd.is_none() && r.wgd.is_none());
        assert_eq!(r.wan_active.as_deref(), Some("usb0"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
