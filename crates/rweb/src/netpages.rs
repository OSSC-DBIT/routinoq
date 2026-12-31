//! The SQM and UPnP pages. Like pages.rs: pure functions of what they are given, every value
//! escaped (UPnP descriptions are written by LAN clients).

use crate::chart;
use crate::edit;
use crate::html::{bytes, dur};
use crate::status::{Loaded, SqmAuto, SqmDir, SqmdStatus, UpnpdStatus};
use crate::ui::{self, Btn, Tone, badge, card, empty, error_box, field, form, group, kv, note, row, row_html, warn};
use std::fmt::Write as _;
use toml_edit::DocumentMut;

/// A daemon's status file counts as current while updated within this (both write every 5 s).
const FRESH_S: u64 = 30;

fn fresh(updated: u64, mtime: Option<u64>, now: u64) -> bool {
    let at = if updated > 0 { updated } else { mtime.unwrap_or(0) };
    at > 0 && now.saturating_sub(at) <= FRESH_S
}

fn not_installed(icon: &str, title: &str, text: &str) -> String {
    card(&empty(icon, title, Some(text)))
}

/// "76.5 Mbit/s" from kbit/s (0: not shaped).
pub fn kbit_text(k: u64) -> String {
    if k == 0 { "not shaped".into() } else { chart::bits(k as f64 * 1000.0) }
}

/// A form field in Mbit/s from kbit/s: "76.5".
fn mbit_value(k: i64) -> String {
    let m = k as f64 / 1000.0;
    if (m - m.round()).abs() < 1e-9 { format!("{m:.0}") } else { format!("{}", (m * 1000.0).round() / 1000.0) }
}

/// The admin's Mbit/s (decimals allowed) as kbit/s: 0, or within sqmd's limits.
pub fn parse_mbit(s: &str, what: &str) -> Result<i64, String> {
    let t = s.trim().replace(',', ".");
    let m: f64 = t.parse().map_err(|_| format!("{what}: {:?} is not a number of Mbit/s", s.trim().chars().take(20).collect::<String>()))?;
    if !m.is_finite() || m < 0.0 || m > 10_000.0 {
        return Err(format!("{what}: 0 to 10000 Mbit/s"));
    }
    let k = (m * 1000.0).round() as i64;
    if k != 0 && k < crate::guard::SQM_MIN_KBIT {
        return Err(format!("{what}: at least 0.064 Mbit/s (or 0 to leave it unshaped)"));
    }
    Ok(k)
}

fn dir_row(label: &str, icon: &str, d: Option<&SqmDir>, configured: u64, note_text: Option<&str>) -> String {
    match d {
        Some(d) => row(
            Some(icon),
            label,
            Some(&format!("{} on {} · {} sent · {} dropped · {} queued", d.qdisc, d.device, bytes(d.sent_bytes), d.drops, bytes(d.backlog_bytes))),
            Some(&kbit_text(d.kbit)),
        ),
        None => row(Some(icon), label, Some(note_text.unwrap_or(if configured == 0 { "set to 0: not shaped" } else { "not shaped right now" })), Some(&kbit_text(configured))),
    }
}

/// The range of the automatic rate of one direction ("download" or "upload"), kbit/s: what the
/// config says, else sqmd's own defaults (1 Mbit/s, or a quarter of a rate under 4; up to 250 Mbit/s).
pub fn auto_range(doc: &DocumentMut, dir: &str, kbit: i64) -> (i64, i64) {
    let k = |end: &str| doc.get(&format!("{dir}_{end}_kbit")).and_then(|v| v.as_integer());
    let hi = k("max").unwrap_or(kbit.max(250_000).max(k("min").unwrap_or(0)));
    (k("min").unwrap_or((kbit / 4).clamp(crate::guard::SQM_MIN_KBIT, 1000).min(hi)), hi)
}

/// What the automatic rates are doing, in plain words.
fn auto_text(a: &SqmAuto) -> String {
    let delay = a.delay_ms.map(|d| format!(" Extra delay now: {d} ms.")).unwrap_or_default();
    match a.state.as_str() {
        "adjusting" => format!("Following the line.{delay}"),
        "quiet" => "Little traffic: the speeds stay where they are.".into(),
        "no answers" => "Nothing answers the pings, so the speeds stay where they are.".into(),
        "waiting" => "Waiting for an uplink.".into(),
        _ => format!("Not working, the speeds stay where they are: {}", a.error.as_deref().unwrap_or("unknown")),
    }
}

/// The SQM page. `doc`: sqm.toml (Err(None): sqmd not installed). `hint`: the highest
/// download/upload rates seen on the uplink (bit/s) and over what.
pub fn sqm(doc: Result<&DocumentMut, Option<&str>>, st: &Loaded<SqmdStatus>, hint: Option<(f64, f64, String)>, now: u64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let doc = match doc {
        Ok(d) => d,
        Err(None) => {
            out.push_str(&not_installed("gauge", "SQM is not installed", "sqmd keeps pings and calls fast while a download or upload fills the line (cake). On the board: sudo deploy sqm"));
            return out;
        }
        Err(Some(e)) => {
            out.push_str(&error_box(&format!("sqmd's config (sqm.toml) is not readable: {e}")));
            return out;
        }
    };
    let on = edit::get_bool(doc, "enabled").unwrap_or(false);
    let down = doc.get("download_kbit").and_then(|v| v.as_integer()).unwrap_or(76_500);
    let up = doc.get("upload_kbit").and_then(|v| v.as_integer()).unwrap_or(225_000);
    let auto = edit::get_bool(doc, "auto").unwrap_or(false);
    // ---- now
    let mut c = String::from("<div class=\"card\">");
    match st {
        Loaded::Ok(s, mtime) if fresh(s.updated, *mtime, now) || s.state == "stopped" || s.state == "disabled" => {
            let (text, tag) = match s.state.as_str() {
                "active" => (
                    match s.mode.as_deref() {
                        Some("fallback") => format!("Shaping on {} with htb + fq_codel{}", s.interface.as_deref().unwrap_or("-"), s.fallback_reason.as_deref().map(|r| format!(" ({r})")).unwrap_or_default()),
                        _ => format!("Shaping on {} with cake", s.interface.as_deref().unwrap_or("-")),
                    },
                    badge("On", Tone::Solid, true),
                ),
                "waiting" => ("On, waiting for an uplink (no default route yet)".into(), badge("Waiting", Tone::Plain, false)),
                "disabled" => ("Off: nothing is shaped".into(), badge("Off", Tone::Line, false)),
                "error" => (format!("Error: {}", s.error.as_deref().unwrap_or("unknown")), badge("Error", Tone::Solid, false)),
                other => (format!("sqmd says {other:?}"), badge("Stopped", Tone::Line, false)),
            };
            c.push_str(&row_html(Some("gauge"), "Smart queue management", Some(&text), &tag));
            if s.state == "active" || s.state == "waiting" {
                c.push_str(&dir_row("Download", "arrow-down-to-line", s.ingress.as_ref(), s.download_kbit, s.ingress_note.as_deref()));
                c.push_str(&dir_row("Upload", "arrow-up-from-line", s.egress.as_ref(), s.upload_kbit, None));
                if let Some(a) = &s.auto {
                    let tag = match a.state.as_str() {
                        "adjusting" | "quiet" => badge("On", Tone::Solid, true),
                        "error" => badge("Error", Tone::Solid, false),
                        _ => badge("Waiting", Tone::Plain, false),
                    };
                    c.push_str(&row_html(Some("activity"), "Automatic speed", Some(&auto_text(a)), &tag));
                }
            }
        }
        Loaded::Ok(s, mtime) => {
            let age = now.saturating_sub(if s.updated > 0 { s.updated } else { mtime.unwrap_or(0) });
            c.push_str(&row_html(Some("gauge"), "Smart queue management", Some(&format!("sqmd is not running (last update {} ago)", dur(age))), &badge("Stopped", Tone::Line, false)));
        }
        Loaded::Missing => {
            c.push_str(&row_html(Some("gauge"), "Smart queue management", Some(if on { "Not running yet" } else { "Off" }), &badge("Off", Tone::Line, false)));
        }
        Loaded::Bad(e) => c.push_str(&row_html(Some("gauge"), "Smart queue management", Some(&format!("status file unreadable: {e}")), &badge("?", Tone::Line, false))),
    }
    c.push_str("</div>");
    out.push_str(&group("Now", &c, Some("Counters start again when the uplink changes or the settings are saved.")));
    // ---- settings
    let mut hint_text = String::from("About 90 % of what a speed test through this router measures. 0 leaves that direction unshaped.");
    let shaping = matches!(st, Loaded::Ok(s, _) if s.state == "active");
    if let Some((d, u, over)) = &hint {
        if shaping {
            hint_text.push_str(" (While SQM shapes, the highest rates seen are the shaped ones: switch it off for a speed test first.)");
        }
        let _ = write!(
            hint_text,
            " Highest seen on {over}: {} down, {} up; 90 % of that: {} and {} Mbit/s (a hint only: a speed test while nothing else runs is better).",
            chart::bits(*d),
            chart::bits(*u),
            mbit_value((d * 0.9 / 100_000.0).round() as i64 * 100),
            mbit_value((u * 0.9 / 100_000.0).round() as i64 * 100)
        );
    }
    let num = |name: &str, v: i64| ui::input("text", name, &mbit_value(v), " inputmode=\"decimal\" autocomplete=\"off\" required pattern=\"[0-9]+([.,][0-9]+)?\"");
    let ((down_min, down_max), (up_min, up_max)) = (auto_range(doc, "download", down), auto_range(doc, "upload", up));
    let inner = format!(
        "{}{}{}{}{}{}{}{}{}",
        ui::switch_row("enabled", "1", "SQM on", Some("Shape the uplink with cake (htb + fq_codel if the kernel has no cake)"), on),
        field("Download (Mbit/s)", &num("down", down), None),
        field("Upload (Mbit/s)", &num("up", up), Some(&hint_text)),
        ui::switch_row("auto", "1", "Automatic speed", Some("Follows the line: faster while it carries more, slower as soon as everything has to wait. It starts at the two speeds above."), auto),
        field("Lowest download (Mbit/s)", &num("down_min", down_min), None),
        field("Highest download (Mbit/s)", &num("down_max", down_max), None),
        field("Lowest upload (Mbit/s)", &num("up_min", up_min), None),
        field("Highest upload (Mbit/s)", &num("up_max", up_max), Some("Only for the automatic speed. Highest: what the Wi-Fi carries, about 250 here; a full Wi-Fi is not noticed by itself. Lowest: it never goes below this, so stay under what the slowest line you use carries.")),
        ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
    );
    out.push_str(&group(
        "Settings",
        &form("/sqm/save", csrf, "card", &inner),
        Some("Nothing else restarts. Switched off, the line runs without shaping."),
    ));
    out
}

/// "2 min" .. "1 h" for lease limits.
fn secs(s: u32) -> String {
    dur(u64::from(s))
}

/// The UPnP page. `doc`: upnp.toml; `fw`: firewall.toml (its `[upnp] enabled`).
pub fn upnp(doc: Result<&DocumentMut, Option<&str>>, fw: Option<&DocumentMut>, st: &Loaded<UpnpdStatus>, now: u64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let doc = match doc {
        Ok(d) => d,
        Err(None) => {
            out.push_str(&not_installed("arrow-up-down", "UPnP is not installed", "upnpd lets games, consoles and call apps open ports on the router by themselves (UPnP IGD, NAT-PMP, PCP). On the board: sudo deploy upnp"));
            return out;
        }
        Err(Some(e)) => {
            out.push_str(&error_box(&format!("upnpd's config (upnp.toml) is not readable: {e}")));
            return out;
        }
    };
    out.push_str(&warn(
        "UPnP lets any device on the main Wi-Fi open ports from the internet side to itself, without asking you. Malware on a phone or laptop can use it too. Turn it on only while a game console or app needs it, and look at the mappings below now and then.",
    ));
    let on = edit::get_bool(doc, "enabled").unwrap_or(false);
    let fw_on = fw.and_then(|d| edit::get_bool(d, "upnp.enabled")).unwrap_or(false);
    // ---- now
    let mut c = String::from("<div class=\"card\">");
    let running = match st {
        Loaded::Ok(s, mtime) if fresh(s.updated, *mtime, now) => Some(s),
        _ => None,
    };
    match running {
        Some(s) => {
            let (text, tag) = match s.state.as_str() {
                "running" => (format!("Serving the main Wi-Fi; mappings go through {}", s.wan_interface.as_deref().unwrap_or("the uplink")), badge("On", Tone::Solid, true)),
                "no wan" => ("On, but there is no uplink right now".into(), badge("No uplink", Tone::Plain, false)),
                "disabled" => ("Off".into(), badge("Off", Tone::Line, false)),
                other => (format!("upnpd says {other:?}"), badge("?", Tone::Line, false)),
            };
            c.push_str(&row_html(Some("arrow-up-down"), "Automatic port forwarding", Some(&text), &tag));
            let protos: Vec<&str> = [(s.upnp, "UPnP IGD"), (s.natpmp, "NAT-PMP"), (s.pcp, "PCP")].iter().filter(|(on, _)| on.unwrap_or(false)).map(|(_, n)| *n).collect();
            c.push_str(&row(Some("globe"), "External address told to devices", Some("behind the server's NAT, it is a private address"), Some(s.external_ip.as_deref().unwrap_or("-"))));
            c.push_str(&row(Some("list"), "Protocols", s.igd_version.map(|v| format!("IGD v{v}")).as_deref(), Some(&if protos.is_empty() { "-".into() } else { protos.join(", ") })));
            if let Some(f) = &s.firewall {
                c.push_str(&row(Some("shield"), "upnpd's nft table", None, Some(f)));
            }
        }
        None => {
            let why = match st {
                Loaded::Missing => "upnpd is not running".to_string(),
                Loaded::Bad(e) => format!("status file unreadable: {e}"),
                Loaded::Ok(s, mtime) => format!("upnpd is not running (last update {} ago)", dur(now.saturating_sub(if s.updated > 0 { s.updated } else { mtime.unwrap_or(0) }))),
            };
            c.push_str(&row_html(Some("arrow-up-down"), "Automatic port forwarding", Some(&if on { why } else { format!("Off: {why}") }), &badge("Off", Tone::Line, false)));
        }
    }
    c.push_str(&row(
        Some("shield-check"),
        "Firewall",
        Some(if fw.is_none() { "rfw is not deployed" } else if fw_on { "accepts upnpd's mappings from the WAN to the LAN ([upnp] enabled)" } else { "does not let upnpd's mappings in ([upnp] off)" }),
        Some(if fw_on { "on" } else { "off" }),
    ));
    c.push_str("</div>");
    out.push_str(&group("Now", &c, None));
    // ---- switch
    let inner = format!(
        "{}{}{}",
        ui::hidden("enabled", if on { "0" } else { "1" }),
        row_html(
            Some("arrow-up-down"),
            if on { "UPnP and NAT-PMP are on" } else { "UPnP and NAT-PMP are off" },
            Some(if on { "Turning it off removes every mapping and the firewall rule." } else { "Turning it on also lets its mappings through the firewall (rolls back unless you confirm)." }),
            &if on { badge("On", Tone::Solid, false) } else { badge("Off", Tone::Line, false) }
        ),
        ui::actions(&if on { ui::button("Turn UPnP off", Btn::Destructive, Some("power"), false) } else { ui::button("Turn UPnP on", Btn::Primary, Some("power"), false) })
    );
    out.push_str(&group("UPnP, NAT-PMP and PCP", &form("/upnp/switch", csrf, "card", &inner), None));
    // ---- mappings
    let maps = running.map(|s| s.mappings.as_slice()).unwrap_or(&[]);
    let rows: Vec<Vec<String>> = maps
        .iter()
        .map(|m| {
            vec![
                m.description.chars().filter(|c| !c.is_control()).take(64).collect::<String>(),
                m.protocol.clone(),
                m.external_port.to_string(),
                format!("{}:{}", m.internal_ip, m.internal_port),
                match m.source.as_str() {
                    "natpmp" => "NAT-PMP".into(),
                    "pcp" => "PCP".into(),
                    "upnp" => "UPnP".into(),
                    o => o.to_string(),
                },
                m.expires_in.map(dur).unwrap_or_else(|| "-".into()),
            ]
        })
        .collect();
    let list = if rows.is_empty() {
        card(&empty("arrow-up-down", "No mappings", Some(if on { "Devices add them when an app asks; they expire within the lease time." } else { "UPnP is off." })))
    } else {
        ui::table(&["Description (from the device)", "Protocol", "Outside port", "To", "Via", "Expires in"], &rows)
    };
    out.push_str(&group(&format!("Active mappings ({})", maps.len()), &list, Some("A device can only map ports to itself, never to another device or to the router.")));
    // ---- limits
    if let Some(l) = running.and_then(|s| s.limits.as_ref()) {
        let mut items = vec![
            ("Mappings", format!("at most {}, {} per device", l.max_mappings, l.max_per_client)),
            ("Lease", format!("{} to {}", secs(l.min_lease_s), secs(l.max_lease_s))),
            ("Outside ports", l.external_ports.clone()),
            ("Device ports", l.internal_ports.clone()),
        ];
        if let Some(c) = running.and_then(|s| s.counters.as_ref()) {
            items.push(("Requests", format!("{} ({} added, {} refused, {} rate-limited, {} expired)", c.requests, c.mappings_added, c.refused, c.rate_limited, c.expired)));
        }
        out.push_str(&group("Limits", &kv(&items), Some("Set in /etc/rustino/upnp.toml on the board. The router's own ports (SSH, DNS, the web page ...) are never mapped.")));
    } else {
        out.push_str(&note("The limits show while upnpd runs: at most 64 mappings (16 per device), ports 1024-65535, leases up to 1 h."));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::esc;
    use crate::pages::tests::{HOSTILE, assert_clean};
    use crate::status::{Mapping, UpnpLimits};

    #[test]
    fn mbit_fields() {
        assert_eq!(parse_mbit("76.5", "d"), Ok(76_500));
        assert_eq!(parse_mbit(" 0 ", "d"), Ok(0));
        assert_eq!(parse_mbit("225", "d"), Ok(225_000));
        assert_eq!(parse_mbit("0,5", "d"), Ok(500));
        for bad in ["", "x", "-1", "10001", "0.01", "NaN", "inf", "1e9"] {
            assert!(parse_mbit(bad, "d").is_err(), "{bad}");
        }
        assert_eq!((mbit_value(76_500), mbit_value(225_000), mbit_value(64)), ("76.5".into(), "225".into(), "0.064".into()));
        assert_eq!((kbit_text(0), kbit_text(76_500)), ("not shaped".into(), "76.5 Mbit/s".into()));
    }

    #[test]
    fn pages_escape_everything() {
        for h in HOSTILE {
            let q = h.replace('\\', "\\\\").replace('"', "\\\"");
            let sq: DocumentMut = "enabled = true\ndownload_kbit = 50000\nupload_kbit = 0\n".parse().unwrap();
            let st = Loaded::Ok(
                SqmdStatus { auto: Some(SqmAuto { state: h.into(), error: Some(h.into()), ..Default::default() }), updated: 1000, state: "active".into(), interface: Some(h.into()), mode: Some("fallback".into()), fallback_reason: Some(h.into()), error: Some(h.into()), ingress_note: Some(h.into()), egress: Some(SqmDir { device: h.into(), qdisc: h.into(), ..Default::default() }), ..Default::default() },
                Some(1000),
            );
            assert_clean(&sqm(Ok(&sq), &st, Some((1e6, 2e6, h.into())), 1000, h, Some(h)), h);
            let up: DocumentMut = "enabled = true\n".parse().unwrap();
            let fw: DocumentMut = format!("[upnp]\nenabled = true\n[[zone]]\nname = \"{q}\"\n").parse().unwrap();
            let us = Loaded::Ok(
                UpnpdStatus {
                    updated: 1000,
                    state: "running".into(),
                    wan_interface: Some(h.into()),
                    external_ip: Some(h.into()),
                    firewall: Some(h.into()),
                    mappings: vec![Mapping { protocol: h.into(), description: h.into(), internal_ip: h.into(), source: h.into(), external_port: 8080, internal_port: 8080, expires_in: Some(100), enabled: true }],
                    limits: Some(UpnpLimits { external_ports: h.into(), internal_ports: h.into(), ..Default::default() }),
                    ..Default::default()
                },
                Some(1000),
            );
            let page = upnp(Ok(&up), Some(&fw), &us, 1000, h, Some(h));
            assert_clean(&page, h);
            assert!(page.contains(&esc(h)), "the description is shown, escaped");
        }
    }

    #[test]
    fn sqm_and_upnp_states() {
        let sq: DocumentMut = "enabled = false\ndownload_kbit = 76500\nupload_kbit = 225000\n".parse().unwrap();
        let none = sqm(Err(None), &Loaded::Missing, None, 10, "t", None);
        assert!(none.contains("SQM is not installed") && none.contains("sudo deploy sqm") && !none.contains("<form"), "{none}");
        let off = sqm(Ok(&sq), &Loaded::Missing, Some((82_400_000.0, 120_000_000.0, "usb0 in the last 24 h".into())), 10, "t", None);
        assert!(off.contains("value=\"76.5\"") && off.contains("value=\"225\"") && off.contains("<small>Off</small>"), "{off}");
        assert!(off.contains("Highest seen on usb0 in the last 24 h: 82.4 Mbit/s down, 120 Mbit/s up; 90 % of that: 74.2 and 108 Mbit/s"), "{off}");
        assert!(!off.contains("name=\"enabled\" value=\"1\" checked"));
        let st = Loaded::Ok(SqmdStatus { updated: 10, state: "active".into(), interface: Some("usb0".into()), mode: Some("cake".into()), download_kbit: 76_500, upload_kbit: 225_000, egress: Some(SqmDir { device: "usb0".into(), qdisc: "cake".into(), kbit: 225_000, drops: 3, ..Default::default() }), ingress_note: Some("no ifb".into()), ..Default::default() }, None);
        let on = sqm(Ok(&sq), &st, None, 12, "t", None);
        assert!(on.contains("Shaping on usb0 with cake") && on.contains("cake on usb0 · 0 B sent · 3 dropped") && on.contains("<small>no ifb</small>"), "{on}");
        // the automatic speed: off with sqmd's own range filled in, then on
        assert!(on.contains("name=\"auto\" value=\"1\">") && !on.contains("Following the line") && on.contains("name=\"down_min\" value=\"1\"") && on.contains("name=\"up_max\" value=\"250\""), "{on}");
        let sq: DocumentMut = "enabled = true\nauto = true\ndownload_kbit = 79000\nupload_kbit = 0\ndownload_min_kbit = 40000\nupload_max_kbit = 9000\n".parse().unwrap();
        assert_eq!((auto_range(&sq, "download", 79_000), auto_range(&sq, "upload", 0)), ((40_000, 250_000), (64, 9000)));
        for (state, words) in [("adjusting", "Following the line. Extra delay now: 12 ms."), ("quiet", "Little traffic"), ("no answers", "Nothing answers"), ("waiting", "Waiting for an uplink"), ("error", "Not working, the speeds stay where they are: cannot ping")] {
            let a = SqmAuto { state: state.into(), delay_ms: Some(12), error: (state == "error").then(|| "cannot ping".into()), ..Default::default() };
            let st = Loaded::Ok(SqmdStatus { updated: 10, state: "active".into(), download_kbit: 79_000, ingress: Some(SqmDir { kbit: 183_000, ..Default::default() }), auto: Some(a), ..Default::default() }, None);
            let page = sqm(Ok(&sq), &st, None, 12, "t", None);
            assert!(page.contains(words) && page.contains("183 Mbit/s") && page.contains("name=\"auto\" value=\"1\" checked"), "{state}: {page}");
        }
        let up: DocumentMut = "enabled = false\n".parse().unwrap();
        let page = upnp(Ok(&up), None, &Loaded::Missing, 10, "t", None);
        assert!(page.contains("Turn UPnP on") && page.contains("name=\"enabled\" value=\"1\"") && page.contains("No mappings") && page.contains("rfw is not deployed"), "{page}");
        assert!(page.contains("n-warn") && page.contains("Malware"), "the security note");
        assert!(upnp(Err(None), None, &Loaded::Missing, 10, "t", None).contains("sudo deploy upnp"));
    }
}
