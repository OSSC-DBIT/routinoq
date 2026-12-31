//! `--once`: the numbers as plain lines, `name  value`, for a pipe, a script or a quick look.

use crate::fmt;
use crate::sample::{Level, View};
use std::fmt::Write;

pub fn snapshot(v: &View) -> String {
    let mut s = String::new();
    let mut line = |name: &str, words: String| {
        let _ = writeln!(s, "{name:<12}{words}");
    };
    let some = |v: Option<String>| v.unwrap_or_else(|| "–".into());
    line("OSSC Router", v.net.state.words().into());
    for a in &v.alerts {
        line(if a.level == Level::Critical { "CRITICAL" } else { "WARNING" }, a.text.clone());
    }
    line("internet", format!("{} down, {} up, ping {}{}", fmt::rate(v.down), fmt::rate(v.up), some(v.net.ping_ms.map(|p| format!("{p:.0} ms"))), v.net.via.map(|w| format!(", via {w}")).unwrap_or_default()));
    line("uptime", fmt::span(v.uptime_s));
    line("cpu", some(v.cpu.map(|c| format!("{c:.0}%"))));
    line("memory", some(v.mem_percent().map(|p| format!("{p:.0}%"))));
    line("temperature", some(v.temp.c.map(|c| format!("{c:.1} °C{}", if v.temp.hot { ", hot" } else { "" }))));
    match &v.wifi {
        None => line("wi-fi", "not reporting".into()),
        Some(w) if w.is_empty() => line("wi-fi", "off".into()),
        Some(w) => w.iter().for_each(|w| line("wi-fi", format!("{} ({}), {} GHz, channel {}, {} devices", w.ssid, w.net, w.band, w.channel, w.devices))),
    }
    match &v.dns {
        None => line("dns", "not reporting".into()),
        Some(d) => {
            // two looks a second apart are too close for these rates: left out, not shown as a dash
            line("dns", format!("{}{} lookups", d.qps.map(|q| format!("{q:.0} a second, ")).unwrap_or_default(), fmt::thousands(d.queries)));
            line("ads", if d.blocking { format!("{} blocked, {:.1}% of lookups{}", fmt::thousands(d.blocked), d.blocked_percent(), if d.berserk_until.is_some() { ", Berserk mode" } else { "" }) } else { "off".into() });
        }
    }
    line("vpn", v.vpn.as_ref().map_or("off".into(), |w| format!("{} of {} online{}", w.online, w.peers, w.client.map(|c| format!(", client {c}")).unwrap_or_default())));
    line("speed", some(v.sqm.as_ref().map(|q| if q.on { format!("{} down, {} up (Mbit/s)", q.down_kbit / 1000, q.up_kbit / 1000) } else { "off".into() })));
    for d in v.devices.iter().flatten() {
        let name = format!("device {}", d.n);
        let rates = if d.down.is_some() { format!("{} down, {} up, ", fmt::rate(d.down), fmt::rate(d.up)) } else { String::new() };
        line(&name, format!("{rates}{} used, signal {}, online {}{}", fmt::bytes(d.used_bytes()), fmt::signal(d.signal_dbm).1.to_lowercase(), fmt::span(d.connected_s), if d.guest { ", guest" } else { "" }));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::{NetState, tests::view};

    #[test]
    fn snapshot_has_the_key_numbers_and_no_escape_codes() {
        let s = snapshot(&view(5.0));
        assert!(!s.contains('\x1b'), "snapshot must be plain text");
        for words in ["OSSC Router", "online", "12.3 Mbit/s down", "device 1", "85,523 blocked", "42.5 °C", "uptime      1 h 1 min", "ping 3 ms"] {
            assert!(s.contains(words), "{words}\n{s}");
        }
        assert!(!s.contains("WARNING") && !s.contains("CRITICAL"));
    }

    #[test]
    fn offline_shows_an_alert() {
        let mut v = view(5.0);
        v.net.state = NetState::Offline;
        v.alerts = crate::sample::alerts(&v);
        assert!(snapshot(&v).contains("CRITICAL    No internet"));
    }
}
