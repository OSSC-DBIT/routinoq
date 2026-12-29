//! /run/wand/state.json: what the daemon is doing, for `wand status` and `wand wait-online`.

use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Status {
    pub pid: u32,
    /// Seconds since the daemon started (monotonic).
    pub uptime_s: u64,
    pub active: Option<String>,
    /// A WAN with carrier is still acquiring an address (wait-online keeps waiting).
    pub pending: bool,
    pub wans: Vec<WanStatus>,
    pub time: TimeStatus,
    /// IPv6 (only with `[ipv6]` configured): what the LANs should use. routerd reads `delegated`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<Ipv6Summary>,
}

/// A delegated prefix with its remaining lifetimes (seconds, at the time the file was written).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Delegated6 {
    pub prefix: String,
    pub preferred_s: u64,
    pub valid_s: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Ipv6Summary {
    /// The WAN whose IPv6 the LANs follow (its delegated prefix and default route); None: none.
    pub uplink: Option<String>,
    /// That WAN's delegated prefixes, newest first (empty: the LANs use their ULA).
    pub delegated: Vec<Delegated6>,
    /// Some WAN has an IPv6 default route (learned from router advertisements).
    pub default_route: bool,
    /// That WAN's IPv6 DNS servers (DHCPv6).
    pub dns: Vec<String>,
}

/// One WAN's IPv6.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Wan6Status {
    /// DHCPv6 client: init, soliciting, requesting, bound, renewing, rebinding; None: not running.
    pub dhcp6: Option<String>,
    /// Global addresses on the WAN interface (SLAAC and DHCPv6), "address/length".
    pub addresses: Vec<String>,
    pub delegated: Vec<Delegated6>,
    pub dns: Vec<String>,
    pub domains: Vec<String>,
    /// The default router from RAs (link-local) and the seconds its route has left.
    pub router: Option<String>,
    pub router_left_s: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct WanStatus {
    pub name: String,
    pub interface: Option<String>,
    pub method: String,
    /// disabled, no-link, no-carrier, acquiring, bound
    pub state: String,
    pub dhcp: Option<String>,
    pub address: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub domain: Option<String>,
    pub lease_s: Option<u32>,
    pub lease_left_s: Option<u64>,
    pub healthy: bool,
    pub probe_failures: u32,
    pub probe_rtt_ms: Option<f64>,
    /// Only while not `healthy`: pings are answered, but after the time limit (a jammed line, not a
    /// dead one), and this is how long the newest answer took.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub late_rtt_ms: Option<f64>,
    pub metric: Option<u32>,
    pub active: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<Wan6Status>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct TimeStatus {
    pub enabled: bool,
    pub synced: bool,
    pub server: Option<String>,
    pub offset_ms: Option<f64>,
    pub stepped: bool,
}

impl Status {
    /// Ready for `network-online`: a WAN is active, or nothing with carrier is still acquiring
    /// (so a board whose only uplink appears later, e.g. the USB gadget, does not wait in vain).
    pub fn online_or_settled(&self) -> bool {
        self.active.is_some() || (!self.pending && self.uptime_s >= 2)
    }
}

pub fn write(path: &Path, s: &Status) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(s).map_err(std::io::Error::other)?;
    crate::resolv::write_atomic(path, &(text + "\n")).map(drop)
}

pub fn read(path: &Path) -> Result<Status, String> {
    let t = std::fs::read_to_string(path)
        .map_err(|e| format!("{}: {e} (is wand running?)", path.display()))?;
    serde_json::from_str(&t).map_err(|e| format!("{}: {e}", path.display()))
}

fn dur(s: u64) -> String {
    match s {
        0..=119 => format!("{s}s"),
        120..=7199 => format!("{}m", s / 60),
        _ => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

/// Human-readable summary.
pub fn render(s: &Status) -> String {
    let mut out = format!(
        "wand (pid {}, up {}): active WAN {}\n",
        s.pid,
        dur(s.uptime_s),
        s.active.as_deref().unwrap_or("none")
    );
    for w in &s.wans {
        let lease = match (w.lease_left_s, w.lease_s) {
            (Some(l), Some(t)) => format!(", lease {} of {} left", dur(l), dur(u64::from(t))),
            (None, Some(_)) => ", lease infinite".into(),
            _ => String::new(),
        };
        let probes = match (w.probe_rtt_ms, w.healthy) {
            (Some(r), true) => format!("probes ok ({r:.1} ms)"),
            (_, true) => "probes ok".into(),
            (_, false) => match w.late_rtt_ms {
                Some(ms) => format!("probes SLOW (answers take {:.1} s)", ms / 1000.0),
                None => format!("probes FAILING ({} in a row)", w.probe_failures),
            },
        };
        out.push_str(&format!(
            "{} {:<10} {:<10} {:<10} {}{}\n",
            if w.active { "*" } else { " " },
            w.name,
            w.interface.as_deref().unwrap_or("-"),
            w.state,
            w.dhcp
                .as_deref()
                .map(|d| format!("dhcp {d}, "))
                .unwrap_or_default(),
            if w.state == "bound" {
                probes
            } else {
                String::new()
            }
        ));
        if let Some(v6) = &w.ipv6 {
            let pd: Vec<String> = v6.delegated.iter().map(|d| format!("{} ({} left)", d.prefix, dur(d.valid_s))).collect();
            out.push_str(&format!(
                "    ipv6 {} router {} pd {} dns {} dhcp6 {}\n",
                if v6.addresses.is_empty() { "-".into() } else { v6.addresses.join(",") },
                v6.router.as_deref().unwrap_or("-"),
                if pd.is_empty() { "-".into() } else { pd.join(",") },
                if v6.dns.is_empty() { "-".into() } else { v6.dns.join(",") },
                v6.dhcp6.as_deref().unwrap_or("off")
            ));
        }
        if let Some(a) = &w.address {
            out.push_str(&format!(
                "    {a} gw {} dns {}{}{}{}\n",
                w.gateway.as_deref().unwrap_or("-"),
                if w.dns.is_empty() {
                    "-".into()
                } else {
                    w.dns.join(",")
                },
                w.domain
                    .as_deref()
                    .map(|d| format!(" domain {d}"))
                    .unwrap_or_default(),
                w.metric.map(|m| format!(" metric {m}")).unwrap_or_default(),
                lease
            ));
        }
    }
    if let Some(v6) = &s.ipv6 {
        out.push_str(&match (&v6.uplink, v6.delegated.first()) {
            (Some(u), Some(d)) => format!("ipv6: LANs use {} from {u}{}\n", d.prefix, if v6.default_route { "" } else { " (no IPv6 default route yet)" }),
            (Some(u), None) => format!("ipv6: {u} has IPv6 but no delegated prefix; LANs use their ULA\n"),
            (None, _) => "ipv6: no WAN has IPv6; LANs use their ULA\n".into(),
        });
    }
    let t = &s.time;
    if t.enabled {
        out.push_str(&match (t.synced, &t.server, t.offset_ms) {
            (true, Some(srv), Some(o)) => {
                format!(
                    "time: synced with {srv} (offset {o:+.1} ms{})\n",
                    if t.stepped { ", clock stepped" } else { "" }
                )
            }
            _ => "time: not synced yet\n".into(),
        });
    } else {
        out.push_str("time: disabled\n");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Status {
        Status {
            pid: 42,
            uptime_s: 75,
            active: Some("server".into()),
            pending: false,
            wans: vec![
                WanStatus {
                    name: "server".into(),
                    interface: Some("usb0".into()),
                    method: "dhcp".into(),
                    state: "bound".into(),
                    dhcp: Some("bound".into()),
                    address: Some("10.55.0.23/24".into()),
                    gateway: Some("10.55.0.1".into()),
                    dns: vec!["10.55.0.1".into()],
                    domain: None,
                    lease_s: Some(3600),
                    lease_left_s: Some(3500),
                    healthy: true,
                    probe_failures: 0,
                    probe_rtt_ms: Some(3.2),
                    late_rtt_ms: None,
                    metric: Some(10),
                    active: true,
                    ipv6: None,
                },
                WanStatus {
                    name: "ethernet".into(),
                    interface: None,
                    method: "dhcp".into(),
                    state: "no-link".into(),
                    ..Default::default()
                },
            ],
            time: TimeStatus {
                enabled: true,
                synced: true,
                server: Some("10.55.0.1".into()),
                offset_ms: Some(-1.5),
                stepped: false,
            },
            ipv6: None,
        }
    }

    #[test]
    fn json_round_trip_and_render() {
        let s = sample();
        let j = serde_json::to_string(&s).unwrap();
        let back: Status = serde_json::from_str(&j).unwrap();
        assert_eq!(back, s);
        let r = render(&s);
        assert!(r.contains("active WAN server"));
        assert!(r.contains("* server"));
        assert!(
            r.contains("10.55.0.23/24 gw 10.55.0.1 dns 10.55.0.1 metric 10, lease 58m of 60m left")
        );
        assert!(r.contains("ethernet   -          no-link"));
        assert!(r.contains("synced with 10.55.0.1 (offset -1.5 ms)"));
    }

    #[test]
    fn a_slow_line_is_told_from_a_dead_one() {
        let mut s = sample();
        assert!(!serde_json::to_string(&s).unwrap().contains("late_rtt_ms"), "healthy: the document is unchanged");
        (s.wans[0].healthy, s.wans[0].probe_failures, s.wans[0].probe_rtt_ms) = (false, 4, None);
        assert!(render(&s).contains("probes FAILING (4 in a row)"));
        s.wans[0].late_rtt_ms = Some(6800.0);
        let j = serde_json::to_string(&s).unwrap();
        assert!(j.contains("\"late_rtt_ms\":6800.0"), "{j}");
        assert_eq!(serde_json::from_str::<Status>(&j).unwrap(), s);
        assert!(render(&s).contains("probes SLOW (answers take 6.8 s)"));
    }

    #[test]
    fn ipv6_fields_are_additive() {
        let s = sample();
        let j = serde_json::to_string(&s).unwrap();
        assert!(!j.contains("ipv6"), "IPv4 only: the document is unchanged");
        let mut s6 = sample();
        let pd = Delegated6 { prefix: "2001:db8:0:10::/60".into(), preferred_s: 3000, valid_s: 6000 };
        s6.wans[0].ipv6 = Some(Wan6Status {
            dhcp6: Some("bound".into()),
            addresses: vec!["2001:db8::5/64".into()],
            delegated: vec![pd.clone()],
            dns: vec!["2001:db8::53".into()],
            domains: vec![],
            router: Some("fe80::1".into()),
            router_left_s: Some(1700),
        });
        s6.ipv6 = Some(Ipv6Summary { uplink: Some("server".into()), delegated: vec![pd], default_route: true, dns: vec!["2001:db8::53".into()] });
        let j = serde_json::to_string(&s6).unwrap();
        assert!(j.contains("\"ipv6\":{\"uplink\":\"server\",\"delegated\":[{\"prefix\":\"2001:db8:0:10::/60\",\"preferred_s\":3000,\"valid_s\":6000}]"), "{j}");
        assert_eq!(serde_json::from_str::<Status>(&j).unwrap(), s6);
        // an old reader's view (no ipv6 fields) still parses into the new struct
        let old: Status = serde_json::from_str(&serde_json::to_string(&sample()).unwrap()).unwrap();
        assert_eq!(old.ipv6, None);
        let r = render(&s6);
        assert!(r.contains("    ipv6 2001:db8::5/64 router fe80::1 pd 2001:db8:0:10::/60 (100m left) dns 2001:db8::53 dhcp6 bound"), "{r}");
        assert!(r.contains("ipv6: LANs use 2001:db8:0:10::/60 from server"), "{r}");
    }

    #[test]
    fn wait_online_semantics() {
        let mut s = sample();
        assert!(s.online_or_settled());
        s.active = None;
        s.pending = true;
        assert!(!s.online_or_settled());
        s.pending = false;
        s.uptime_s = 0;
        assert!(!s.online_or_settled(), "give links a moment to appear");
        s.uptime_s = 3;
        assert!(s.online_or_settled(), "nothing to wait for");
    }

    #[test]
    fn file_round_trip() {
        let dir = std::env::temp_dir().join(format!("wand-state-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("state.json");
        write(&p, &sample()).unwrap();
        assert_eq!(read(&p).unwrap(), sample());
        assert!(
            read(&dir.join("missing"))
                .unwrap_err()
                .contains("is wand running")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
