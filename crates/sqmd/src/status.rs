//! /run/sqmd/status.json: the contract in docs/status-files.md (read by rweb and `sqmd status`).

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub enabled: bool,
    /// "disabled" | "waiting" (no WAN default route yet) | "active" | "error" | "stopped"
    pub state: String,
    /// the WAN interface being shaped
    pub interface: Option<String>,
    /// "cake" | "fallback" (htb + fq_codel) | null when nothing is shaped
    pub mode: Option<String>,
    /// why cake is not in use, e.g. "cake 225000 kbit/s (upload) on usb0: ENOENT (2): Specified qdisc kind is unknown"
    pub fallback_reason: Option<String>,
    pub download_kbit: u64,
    pub upload_kbit: u64,
    pub egress: Option<SideStatus>,
    pub ingress: Option<SideStatus>,
    /// why downloads are not shaped although download_kbit > 0
    pub ingress_note: Option<String>,
    /// last error (apply failed, config reload refused, ...)
    pub error: Option<String>,
    pub options: Options,
    /// the automatic rates; absent when `auto` is off
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<AutoStatus>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct AutoStatus {
    /// "quiet" (little traffic, the rates stay) | "adjusting" | "no answers" (busy, but nothing
    /// answers the pings: the rates stay) | "waiting" (nothing is shaped yet) | "error"
    pub state: String,
    /// extra delay right now, ms (null without enough answers)
    pub delay_ms: Option<u32>,
    /// the usual round trip without load, ms
    pub base_rtt_ms: Option<u32>,
    pub download: Option<AutoDir>,
    pub upload: Option<AutoDir>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct AutoDir {
    /// the rate in place now
    pub kbit: u64,
    pub min_kbit: u64,
    pub max_kbit: u64,
    /// how often it was cut since the shaping started
    pub cuts: u64,
}

impl AutoDir {
    pub fn of(d: &crate::auto::Dir) -> AutoDir {
        AutoDir { kbit: d.kbit(), min_kbit: d.bounds.min, max_kbit: d.bounds.max, cuts: d.cuts }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct SideStatus {
    /// the device whose root qdisc shapes this direction ("usb0", or the ifb for downloads)
    pub device: String,
    /// "cake" | "htb+fq_codel"
    pub qdisc: String,
    pub kbit: u64,
    pub sent_bytes: u64,
    pub sent_packets: u64,
    pub drops: u64,
    pub overlimits: u64,
    pub backlog_bytes: u64,
    pub qlen: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Options {
    pub diffserv: String,
    pub nat: bool,
    pub per_host_fairness: bool,
    pub wash: bool,
    pub ack_filter: String,
    pub linklayer: String,
    pub overhead: Option<i32>,
    pub mpu: u32,
    pub rtt_ms: u32,
}

impl Options {
    pub fn of(c: &crate::config::Config) -> Options {
        Options {
            diffserv: c.diffserv.name().into(),
            nat: c.nat,
            per_host_fairness: c.per_host_fairness,
            wash: c.wash,
            ack_filter: c.ack_filter.name().into(),
            linklayer: c.linklayer.name().into(),
            overhead: c.overhead,
            mpu: c.mpu,
            rtt_ms: c.rtt_ms,
        }
    }
}

/// The counters of one shaped direction from a qdisc dump: bytes/packets from the root qdisc
/// (cake, or htb), drops and backlog from wherever they are counted (fq_codel counts its own
/// drops under htb).
pub fn side_status(side: &crate::shaper::Side, qdiscs: &[crate::tc::QdiscInfo]) -> SideStatus {
    use crate::tc::{LEAF_HANDLE, ROOT_HANDLE};
    let on = |h: u32| qdiscs.iter().find(|q| q.ifindex == side.device.ifindex && q.handle == h);
    let mut s = SideStatus { device: side.device.name.clone(), qdisc: side.kind.name().into(), kbit: side.kbit, ..Default::default() };
    if let Some(r) = on(ROOT_HANDLE) {
        s.sent_bytes = r.bytes;
        s.sent_packets = r.packets;
        s.drops = u64::from(r.drops);
        s.overlimits = u64::from(r.overlimits);
        s.backlog_bytes = u64::from(r.backlog);
        s.qlen = u64::from(r.qlen);
    }
    if let Some(l) = on(LEAF_HANDLE) {
        s.drops = s.drops.max(u64::from(l.drops));
        s.backlog_bytes = s.backlog_bytes.max(u64::from(l.backlog));
        s.qlen = s.qlen.max(u64::from(l.qlen));
    }
    s
}

/// Is everything sqmd put in place still there? (Someone may have run `tc qdisc del`, or the
/// interface may have been re-created.) Err says what is missing.
pub fn intact(a: &crate::shaper::Applied, qdiscs: &[crate::tc::QdiscInfo]) -> Result<(), String> {
    use crate::tc::{INGRESS_HANDLE, ROOT_HANDLE, TC_H_INGRESS, TC_H_ROOT};
    let has = |ifindex: u32, handle: u32, parent: u32| qdiscs.iter().any(|q| q.ifindex == ifindex && q.handle == handle && q.parent == parent);
    for side in [&a.egress, &a.ingress].into_iter().flatten() {
        if !has(side.device.ifindex, ROOT_HANDLE, TC_H_ROOT) {
            return Err(format!("the root qdisc on {} is gone", side.device.name));
        }
    }
    if a.ingress.is_some() && !has(a.wan.ifindex, INGRESS_HANDLE, TC_H_INGRESS) {
        return Err(format!("the ingress qdisc on {} is gone", a.wan.name));
    }
    Ok(())
}

/// $RUNTIME_DIRECTORY (systemd's RuntimeDirectory=sqmd) or /run/sqmd; SQMD_STATUS overrides the file.
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("SQMD_STATUS") {
        return PathBuf::from(p);
    }
    let dir = std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/sqmd"));
    dir.join("status.json")
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Write atomically (temp file + rename), mode 0644.
pub fn write(path: &Path, s: &Status) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.write_all(b"\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
    }
    std::fs::rename(&tmp, path)
}

pub fn read(path: &Path) -> Result<Status, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e} (is sqmd running?)", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

pub fn render(s: &Status) -> String {
    let mut out = format!(
        "sqmd {}{} (updated {} s ago)\n",
        s.state,
        s.interface.as_ref().map(|i| format!(" on {i}")).unwrap_or_default(),
        unix_now().saturating_sub(s.updated)
    );
    if let Some(m) = &s.mode {
        out.push_str(&format!("  mode {m}\n"));
    }
    if let Some(r) = &s.fallback_reason {
        out.push_str(&format!("  cake not used: {r}\n"));
    }
    for (name, side) in [("upload  ", &s.egress), ("download", &s.ingress)] {
        match side {
            Some(d) => out.push_str(&format!(
                "  {name} {} kbit/s  {} on {}  sent {} ({} packets)  dropped {}  backlog {}\n",
                d.kbit,
                d.qdisc,
                d.device,
                bytes(d.sent_bytes),
                d.sent_packets,
                d.drops,
                bytes(d.backlog_bytes)
            )),
            None if s.state == "active" => out.push_str(&format!("  {name} not shaped\n")),
            None => {}
        }
    }
    if let Some(n) = &s.ingress_note {
        out.push_str(&format!("  downloads not shaped: {n}\n"));
    }
    if let Some(e) = &s.error {
        out.push_str(&format!("  error: {e}\n"));
    }
    if let Some(a) = &s.auto {
        out.push_str(&format!(
            "  automatic rates: {}{}{}\n",
            a.state,
            a.delay_ms.map(|d| format!(", {d} ms of extra delay")).unwrap_or_default(),
            a.error.as_ref().map(|e| format!(" ({e})")).unwrap_or_default()
        ));
        for (name, d) in [("upload  ", &a.upload), ("download", &a.download)] {
            if let Some(d) = d {
                out.push_str(&format!("    {name} {} kbit/s now, {} to {}, cut {} times\n", d.kbit, d.min_kbit, d.max_kbit, d.cuts));
            }
        }
    }
    let o = &s.options;
    out.push_str(&format!(
        "  options {}{}{}{} ack-filter {} linklayer {}{} rtt {} ms\n",
        o.diffserv,
        if o.nat { " nat" } else { "" },
        if o.per_host_fairness { " per-host" } else { " triple-isolate" },
        if o.wash { " wash" } else { "" },
        o.ack_filter,
        o.linklayer,
        o.overhead.map(|v| format!(" overhead {v} mpu {}", o.mpu)).unwrap_or_else(|| " raw".into()),
        o.rtt_ms
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shaper::{Applied, Kind, Link, Side};
    use crate::tc::{QdiscInfo, HTB_CLASS, INGRESS_HANDLE, LEAF_HANDLE, ROOT_HANDLE, TC_H_INGRESS, TC_H_ROOT};

    #[test]
    fn counters_and_integrity() {
        let usb = Link { name: "usb0".into(), ifindex: 3 };
        let ifb = Link { name: "ifb4wan".into(), ifindex: 9 };
        let a = Applied {
            wan: usb.clone(),
            egress: Some(Side { device: usb.clone(), kbit: 10000, kind: Kind::HtbFqCodel }),
            ingress: Some(Side { device: ifb.clone(), kbit: 20000, kind: Kind::Cake }),
            filter: None,
            fallback_reason: None,
            ingress_note: None,
        };
        let q = |ifindex, handle, parent, kind: &str, bytes, drops, backlog| QdiscInfo {
            ifindex,
            handle,
            parent,
            kind: kind.into(),
            bytes,
            packets: bytes / 1000,
            drops,
            backlog,
            ..Default::default()
        };
        let mut dump = vec![
            q(3, ROOT_HANDLE, TC_H_ROOT, "htb", 50_000, 1, 0),
            q(3, LEAF_HANDLE, HTB_CLASS, "fq_codel", 49_000, 7, 3000),
            q(3, INGRESS_HANDLE, TC_H_INGRESS, "ingress", 0, 0, 0),
            q(9, ROOT_HANDLE, TC_H_ROOT, "cake", 900_000, 2, 100),
            q(5, ROOT_HANDLE, TC_H_ROOT, "cake", 1, 1, 1),
        ];
        assert_eq!(intact(&a, &dump), Ok(()));
        let up = side_status(a.egress.as_ref().unwrap(), &dump);
        assert_eq!((up.sent_bytes, up.sent_packets, up.drops, up.backlog_bytes), (50_000, 50, 7, 3000));
        assert_eq!(up.qdisc, "htb+fq_codel");
        let down = side_status(a.ingress.as_ref().unwrap(), &dump);
        assert_eq!((down.device.as_str(), down.sent_bytes, down.drops), ("ifb4wan", 900_000, 2));
        dump.retain(|x| x.kind != "ingress");
        assert_eq!(intact(&a, &dump), Err("the ingress qdisc on usb0 is gone".into()));
        dump.retain(|x| x.ifindex != 9);
        assert_eq!(intact(&a, &dump), Err("the root qdisc on ifb4wan is gone".into()));
    }

    #[test]
    fn round_trip_and_render() {
        let s = Status {
            version: 1,
            updated: unix_now(),
            enabled: true,
            state: "active".into(),
            interface: Some("usb0".into()),
            mode: Some("fallback".into()),
            fallback_reason: Some("cake ...: ENOENT (2)".into()),
            download_kbit: 76500,
            upload_kbit: 225000,
            egress: Some(SideStatus { device: "usb0".into(), qdisc: "htb+fq_codel".into(), kbit: 225000, sent_bytes: 3 << 20, ..Default::default() }),
            ingress: None,
            ingress_note: Some("create ifb4wan (ifb): ENOENT (2)".into()),
            error: None,
            options: Options::of(&crate::config::Config::parse("").unwrap()),
            auto: None,
        };
        let dir = std::env::temp_dir().join(format!("sqmd-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("status.json");
        write(&p, &s).unwrap();
        assert_eq!(read(&p).unwrap(), s);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["egress"]["sent_bytes"], 3 << 20);
        assert!(v["ingress"].is_null());
        std::fs::remove_dir_all(&dir).unwrap();
        let r = render(&s);
        assert!(r.contains("active on usb0") && r.contains("mode fallback") && r.contains("3.0 MiB"), "{r}");
        assert!(r.contains("downloads not shaped: create ifb4wan"), "{r}");
        assert!(r.contains("diffserv4 nat per-host wash ack-filter off linklayer ethernet overhead 38 mpu 84"), "{r}");
        assert!(v.get("auto").is_none() && !r.contains("automatic"), "fixed rates: the file is as before");
        let up = AutoDir { kbit: 180_000, min_kbit: 54_000, max_kbit: 250_000, cuts: 2 };
        let s = Status { auto: Some(AutoStatus { state: "adjusting".into(), delay_ms: Some(12), upload: Some(up), ..Default::default() }), ..s };
        assert_eq!(serde_json::from_str::<Status>(&serde_json::to_string(&s).unwrap()).unwrap(), s);
        let r = render(&s);
        assert!(r.contains("automatic rates: adjusting, 12 ms of extra delay\n    upload   180000 kbit/s now, 54000 to 250000, cut 2 times"), "{r}");
    }
}
