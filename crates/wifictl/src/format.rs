//! Text output. `caps` keeps the layout of system/wifi-caps.py so results stay comparable.
// Only the Linux build calls these; the macOS build exists for the tests.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use nl80211::{
    Band, Bss, Interface, RegDomain, Station, Wiphy, freq_to_channel, iftype_name, mac_string,
    width_mhz,
};
use std::collections::BTreeMap;
use std::fmt::Write;

fn mode_list(types: &[u32]) -> String {
    types
        .iter()
        .map(|t| iftype_name(*t))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn caps(wiphys: &[Wiphy], regs: &[RegDomain]) -> String {
    let mut o = String::new();
    for w in wiphys {
        let name = if w.name.is_empty() {
            w.index.to_string()
        } else {
            w.name.clone()
        };
        let _ = writeln!(o, "== {name}");
        let _ = writeln!(o, "interface modes: {}", mode_list(&w.modes));
        if let (Some(tx), Some(rx)) = (w.antenna_tx, w.antenna_rx) {
            let _ = writeln!(o, "antennas: tx mask 0x{tx:x}, rx mask 0x{rx:x}");
        }
        let _ = writeln!(
            o,
            "can run at the same time (each line is one allowed combination):"
        );
        for c in &w.combinations {
            let parts: Vec<String> = c
                .limits
                .iter()
                .map(|l| format!("{} x {{{}}}", l.max, mode_list(&l.types)))
                .collect();
            let _ = writeln!(
                o,
                "  {}; total <= {}; different channels <= {}{}",
                parts.join(" + "),
                c.max_interfaces,
                c.num_channels,
                if c.beacon_interval_match {
                    "; STA/AP beacon intervals must match"
                } else {
                    ""
                }
            );
        }
        for b in w.bands.values() {
            let caps = match (b.ht, b.vht) {
                (true, true) => "HT+VHT",
                (true, false) => "HT",
                (false, true) => "VHT",
                (false, false) => "legacy",
            };
            let label =
                Band::from_nl(b.id).map_or_else(|| b.id.to_string(), |x| x.label().to_string());
            let _ = writeln!(o, "band {label} ({caps}):");
            for ch in b.channels.values() {
                let mut flags = Vec::new();
                if ch.disabled {
                    flags.push("disabled");
                }
                if ch.no_ir {
                    flags.push("no-IR(no AP)");
                }
                if ch.radar {
                    flags.push("radar/DFS");
                }
                if ch.indoor_only {
                    flags.push("indoor-only");
                }
                let pwr = ch
                    .max_power_mbm
                    .map_or(String::new(), |p| format!("{:4.1} dBm", p as f64 / 100.0));
                let num = freq_to_channel(ch.freq).map_or_else(|| "?".into(), |n| n.to_string());
                let _ = writeln!(
                    o,
                    "  ch {num:>3} {} MHz  {pwr}  {}",
                    ch.freq,
                    flags.join(" ")
                );
            }
        }
    }
    for r in regs {
        match r.wiphy {
            None => {
                let _ = writeln!(o, "regulatory domain (country): {}", r.alpha2);
            }
            Some(p) => {
                let _ = writeln!(
                    o,
                    "regulatory domain of phy {p} (self-managed): {}",
                    r.alpha2
                );
            }
        }
        for rule in &r.rules {
            let _ = writeln!(
                o,
                "  {}-{} MHz @ {} MHz, {:.0} dBm  {}",
                rule.start_khz / 1000,
                rule.end_khz / 1000,
                rule.max_bw_khz / 1000,
                rule.max_eirp_mbm as f64 / 100.0,
                rule.flag_names().join(" ")
            );
        }
    }
    o
}

pub fn scan(head: &str, bss: &[Bss]) -> String {
    let mut o = String::new();
    let mut sorted: Vec<&Bss> = bss.iter().collect();
    sorted.sort_by_key(|b| std::cmp::Reverse(b.signal_mbm.unwrap_or(i32::MIN)));
    let _ = writeln!(o, "{head}: {} BSS", bss.len());
    for b in &sorted {
        let sig = b.signal_mbm.map_or("     ?    ".into(), |s| {
            format!("{:6.1} dBm", s as f64 / 100.0)
        });
        let ch = freq_to_channel(b.freq).map_or_else(|| "?".into(), |n| n.to_string());
        let _ = writeln!(
            o,
            "  {sig}  ch {ch:>3} {} MHz  {}  {}{}",
            b.freq,
            mac_string(&b.bssid),
            b.ssid_lossy(),
            if b.associated { "  (associated)" } else { "" }
        );
    }
    let mut per: BTreeMap<u32, usize> = BTreeMap::new();
    for b in bss {
        *per.entry(b.freq).or_default() += 1;
    }
    let use_line: Vec<String> = per
        .iter()
        .map(|(f, n)| {
            format!(
                "ch {}: {n}",
                freq_to_channel(*f).map_or_else(|| f.to_string(), |c| c.to_string())
            )
        })
        .collect();
    let _ = writeln!(
        o,
        "channel use: {}",
        if use_line.is_empty() {
            "-".into()
        } else {
            use_line.join(", ")
        }
    );
    o
}

pub fn iface(i: &Interface) -> String {
    let mut s = format!(
        "{} (ifindex {}, phy {}): {}",
        i.name,
        i.ifindex,
        i.wiphy,
        iftype_name(i.iftype)
    );
    if let Some(m) = &i.mac {
        let _ = write!(s, ", mac {}", mac_string(m));
    }
    match i.freq {
        Some(f) => {
            let ch = freq_to_channel(f).map_or_else(|| "?".into(), |c| c.to_string());
            let _ = write!(s, ", ch {ch} {f} MHz");
            if let Some(w) = i.width.and_then(width_mhz) {
                let _ = write!(s, ", width {w} MHz");
            }
            if let Some(c) = i.center_freq1.filter(|c| Some(*c) != i.freq) {
                let _ = write!(s, " (center {c} MHz)");
            }
        }
        None => s.push_str(", not on a channel"),
    }
    if let Some(p) = i.txpower_mbm {
        let _ = write!(s, ", tx power {:.1} dBm", p as f64 / 100.0);
    }
    if let Some(ssid) = &i.ssid {
        let _ = write!(s, ", ssid {}", String::from_utf8_lossy(ssid));
    }
    s
}

pub fn stations(st: &[Station]) -> String {
    let mut o = format!("{} station(s)\n", st.len());
    for s in st {
        // "n/a": the driver reports no rate for that direction (ath10k on this board sends no TX
        // rate for AP clients); a rate computed from MCS fields counts as reported
        let mbit =
            |r: Option<u32>| r.map_or("n/a".into(), |v| format!("{:.1} Mbit/s", v as f64 / 10.0));
        let _ = writeln!(
            o,
            "  {}  signal {} dBm  inactive {} ms  connected {} s  tx {}  rx {}  bytes rx {} tx {}",
            mac_string(&s.mac),
            s.signal_dbm.map_or("?".into(), |v| v.to_string()),
            s.inactive_ms.map_or("?".into(), |v| v.to_string()),
            s.connected_s.map_or("?".into(), |v| v.to_string()),
            mbit(s.tx_bitrate),
            mbit(s.rx_bitrate),
            s.rx_bytes.map_or("?".into(), |v| v.to_string()),
            s.tx_bytes.map_or("?".into(), |v| v.to_string()),
        );
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use nl80211::consts::*;

    #[test]
    fn station_lines_show_known_and_unknown_rates() {
        let s = Station {
            mac: [0x2e, 0x8f, 0xc0, 0x85, 0xb5, 0xa5],
            signal_dbm: Some(-57),
            inactive_ms: Some(804),
            connected_s: Some(197),
            rx_bitrate: Some(963),
            tx_bitrate: None,
            rx_bytes: Some(10),
            tx_bytes: Some(20),
            ..Default::default()
        };
        let out = stations(&[
            s.clone(),
            Station {
                tx_bitrate: Some(4333),
                ..s
            },
        ]);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "2 station(s)");
        assert!(lines[1].contains("tx n/a  rx 96.3 Mbit/s"), "{}", lines[1]);
        assert!(
            lines[2].contains("tx 433.3 Mbit/s  rx 96.3 Mbit/s"),
            "{}",
            lines[2]
        );
    }
    use nl80211::{BandInfo, Channel, Combination, Limit, RegRule};

    fn ch(freq: u32, pwr: u32, no_ir: bool, radar: bool, disabled: bool) -> (u32, Channel) {
        (
            freq,
            Channel {
                freq,
                no_ir,
                radar,
                disabled,
                max_power_mbm: Some(pwr),
                ..Default::default()
            },
        )
    }

    /// Lines copied from the Python tool's output on the board (testdata-private/wifi-caps.txt).
    #[test]
    fn caps_matches_the_python_layout() {
        let mut w = Wiphy {
            index: 0,
            name: "phy0".into(),
            modes: vec![
                IFTYPE_ADHOC,
                IFTYPE_STATION,
                IFTYPE_AP,
                IFTYPE_MONITOR,
                IFTYPE_P2P_CLIENT,
                IFTYPE_P2P_GO,
                IFTYPE_P2P_DEVICE,
            ],
            antenna_tx: Some(1),
            antenna_rx: Some(1),
            combinations: vec![
                Combination {
                    limits: vec![
                        Limit {
                            max: 2,
                            types: vec![IFTYPE_STATION],
                        },
                        Limit {
                            max: 2,
                            types: vec![IFTYPE_AP, IFTYPE_P2P_CLIENT, IFTYPE_P2P_GO],
                        },
                        Limit {
                            max: 1,
                            types: vec![IFTYPE_P2P_DEVICE],
                        },
                    ],
                    max_interfaces: 4,
                    num_channels: 1,
                    beacon_interval_match: false,
                },
                Combination {
                    limits: vec![
                        Limit {
                            max: 1,
                            types: vec![IFTYPE_STATION],
                        },
                        Limit {
                            max: 1,
                            types: vec![IFTYPE_ADHOC],
                        },
                    ],
                    max_interfaces: 2,
                    num_channels: 1,
                    beacon_interval_match: false,
                },
            ],
            ..Default::default()
        };
        w.bands.insert(
            BAND_2GHZ,
            BandInfo {
                id: BAND_2GHZ,
                ht: true,
                vht: false,
                channels: [
                    ch(2412, 2000, false, false, false),
                    ch(2467, 2000, true, false, false),
                ]
                .into(),
            },
        );
        w.bands.insert(
            BAND_5GHZ,
            BandInfo {
                id: BAND_5GHZ,
                ht: true,
                vht: true,
                channels: [
                    ch(5260, 2400, true, true, false),
                    ch(5865, 3000, true, false, true),
                ]
                .into(),
            },
        );
        let reg = RegDomain {
            alpha2: "IN".into(),
            wiphy: None,
            rules: vec![
                RegRule {
                    start_khz: 2_402_000,
                    end_khz: 2_482_000,
                    max_bw_khz: 40_000,
                    max_eirp_mbm: 3000,
                    flags: 0,
                },
                RegRule {
                    start_khz: 5_250_000,
                    end_khz: 5_350_000,
                    max_bw_khz: 80_000,
                    max_eirp_mbm: 2400,
                    flags: RRF_DFS,
                },
            ],
        };
        let out = caps(&[w], &[reg]);
        let expected = "\
== phy0
interface modes: IBSS, station, AP, monitor, P2P-client, P2P-GO, P2P-device
antennas: tx mask 0x1, rx mask 0x1
can run at the same time (each line is one allowed combination):
  2 x {station} + 2 x {AP, P2P-client, P2P-GO} + 1 x {P2P-device}; total <= 4; different channels <= 1
  1 x {station} + 1 x {IBSS}; total <= 2; different channels <= 1
band 2.4 GHz (HT):
  ch   1 2412 MHz  20.0 dBm\x20\x20
  ch  12 2467 MHz  20.0 dBm  no-IR(no AP)
band 5 GHz (HT+VHT):
  ch  52 5260 MHz  24.0 dBm  no-IR(no AP) radar/DFS
  ch 173 5865 MHz  30.0 dBm  disabled no-IR(no AP)
regulatory domain (country): IN
  2402-2482 MHz @ 40 MHz, 30 dBm\x20\x20
  5250-5350 MHz @ 80 MHz, 24 dBm  DFS
";
        assert_eq!(out, expected);
        // and every line we print in that layout also occurs in the Python output, when available
        if let Ok(py) = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../testdata-private/wifi-caps.txt"
        )) {
            for line in out
                .lines()
                .filter(|l| !l.starts_with("  ch") && !l.contains("MHz @"))
            {
                assert!(
                    py.lines().any(|p| p == line),
                    "line not in the Python output: {line:?}"
                );
            }
        }
    }

    #[test]
    fn scan_sorts_by_signal_and_counts_channels() {
        let b = |s: i32, f: u32, last: u8| Bss {
            bssid: [2, 0, 0, 0, 0, last],
            freq: f,
            signal_mbm: Some(s),
            ssid: Some(b"net".to_vec()),
            seen_ms_ago: None,
            associated: false,
        };
        let out = scan(
            "scan Completed in 3100 ms",
            &[b(-7000, 2437, 1), b(-4000, 5745, 2), b(-5500, 2437, 3)],
        );
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "scan Completed in 3100 ms: 3 BSS");
        assert!(lines[1].contains("-40.0 dBm") && lines[1].contains("ch 149"));
        assert!(lines[3].contains("-70.0 dBm"));
        assert_eq!(lines[4], "channel use: ch 6: 2, ch 149: 1");
        assert_eq!(scan("x", &[]).lines().last(), Some("channel use: -"));
    }

    #[test]
    fn iface_line() {
        let i = Interface {
            ifindex: 4,
            name: "wlan0".into(),
            iftype: IFTYPE_AP,
            wiphy: 0,
            freq: Some(5180),
            width: Some(CHAN_WIDTH_80),
            center_freq1: Some(5210),
            txpower_mbm: Some(2300),
            ..Default::default()
        };
        assert_eq!(
            iface(&i),
            "wlan0 (ifindex 4, phy 0): AP, ch 36 5180 MHz, width 80 MHz (center 5210 MHz), tx power 23.0 dBm"
        );
    }
}
