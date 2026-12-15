//! Notifications: state changes found by comparing snapshots, with an injected clock (`mono`:
//! monotonic seconds; `snap.now`: wall clock). Pure; the daemon polls every 5 s and routes each
//! [`Notice`] to the frontends whose switch for its [`Kind`] is on.
//!
//! - Temperature: alertd's `state` going ok -> hot and hot -> ok. A missing or stale alertd file
//!   is ignored (no "back to normal" because alertd stopped); without alertd nothing is posted.
//! - WAN: the WAN's up/down state must hold for `wan_debounce_s` before it is reported.
//! - New Wi-Fi device: a MAC that stays connected for `new_device_debounce_s` and was not seen in
//!   the last 12 h; guests only with `new_device_guests`.
//! - Daily summary: once per local day at `daily_summary_time`, never right after a start that
//!   happens after that time, and not while the clock is unsynced.
//!
//! The first observation of each state is the baseline: nothing is posted for it (the "router
//! online" message shows the state at start).

use crate::config::{Detect, Switches};
use crate::sources::Snapshot;
use crate::timefmt::{SANE_UNIX, local_day_minute};
use std::collections::HashMap;

/// A device not seen for this long is "new" again when it returns.
pub const DEVICE_FORGET_S: u64 = 12 * 3600;
const MAX_DEVICES: usize = 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Online,
    Hot { temp_c: Option<f64>, zone: Option<String>, threshold_c: Option<f64>, since: Option<u64> },
    Normal { temp_c: Option<f64>, zone: Option<String>, hot_for_s: Option<u64> },
    WanDown { iface: Option<String>, since: u64 },
    WanUp { iface: Option<String>, address: Option<String>, gateway: Option<String>, down_for_s: u64 },
    Daily,
    NewDevice { mac: String, role: String, signal_dbm: Option<i32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Online,
    Temperature,
    Wan,
    Daily,
    NewDevice,
}

impl Notice {
    pub fn kind(&self) -> Kind {
        match self {
            Notice::Online => Kind::Online,
            Notice::Hot { .. } | Notice::Normal { .. } => Kind::Temperature,
            Notice::WanDown { .. } | Notice::WanUp { .. } => Kind::Wan,
            Notice::Daily => Kind::Daily,
            Notice::NewDevice { .. } => Kind::NewDevice,
        }
    }
}

pub fn wanted(sw: &Switches, k: Kind) -> bool {
    match k {
        Kind::Online => sw.online,
        Kind::Temperature => sw.temperature,
        Kind::Wan => sw.wan,
        Kind::Daily => sw.daily_summary,
        Kind::NewDevice => sw.new_device,
    }
}

/// The switches of all frontends together: what the notifier has to watch.
pub fn union(a: &[Switches]) -> Switches {
    let any = |f: fn(&Switches) -> bool| a.iter().any(f);
    Switches {
        online: any(|s| s.online),
        temperature: any(|s| s.temperature),
        wan: any(|s| s.wan),
        daily_summary: any(|s| s.daily_summary),
        new_device: any(|s| s.new_device),
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    up: bool,
    mono: u64,
    wall: u64,
}

#[derive(Clone, Copy, Debug)]
struct Device {
    present_since: Option<u64>,
    last_seen: u64,
    announced: bool,
}

pub struct Notifier {
    detect: Detect,
    utc_offset_s: i32,
    want: Switches,
    hot: Option<bool>,
    hot_since: Option<u64>,
    wan: Option<bool>,
    wan_candidate: Option<Candidate>,
    wan_down_since: Option<u64>,
    devices: HashMap<String, Device>,
    devices_baselined: bool,
    daily_last_day: Option<i64>,
}

impl Notifier {
    pub fn new(detect: Detect, utc_offset_s: i32, want: Switches) -> Notifier {
        Notifier {
            detect,
            utc_offset_s,
            want,
            hot: None,
            hot_since: None,
            wan: None,
            wan_candidate: None,
            wan_down_since: None,
            devices: HashMap::new(),
            devices_baselined: false,
            daily_last_day: None,
        }
    }

    pub fn step(&mut self, s: &Snapshot, mono: u64) -> Vec<Notice> {
        let mut out = Vec::new();
        if self.want.temperature {
            self.temperature(s, &mut out);
        }
        if self.want.wan {
            self.wan(s, mono, &mut out);
        }
        if self.want.new_device {
            self.devices(s, mono, &mut out);
        }
        if self.want.daily_summary {
            self.daily(s, &mut out);
        }
        out
    }

    fn temperature(&mut self, s: &Snapshot, out: &mut Vec<Notice>) {
        let Some(a) = s.alertd.fresh() else { return };
        let Some(hot) = a.hot() else { return };
        match self.hot {
            None => {
                self.hot = Some(hot);
                self.hot_since = if hot { a.hot_since.or(Some(s.now)) } else { None };
            }
            Some(prev) if prev == hot => {}
            Some(_) => {
                self.hot = Some(hot);
                if hot {
                    self.hot_since = a.hot_since.or(Some(s.now));
                    out.push(Notice::Hot {
                        temp_c: a.temperature_c,
                        zone: a.zone.clone(),
                        threshold_c: a.threshold_c,
                        since: self.hot_since,
                    });
                } else {
                    let hot_for_s = self.hot_since.take().map(|t| s.now.saturating_sub(t));
                    out.push(Notice::Normal { temp_c: a.temperature_c, zone: a.zone.clone(), hot_for_s });
                }
            }
        }
    }

    fn wan(&mut self, s: &Snapshot, mono: u64, out: &mut Vec<Notice>) {
        let up = s.wan.up;
        let Some(reported) = self.wan else {
            self.wan = Some(up);
            if !up {
                self.wan_down_since = Some(mono);
            }
            return;
        };
        if reported == up {
            self.wan_candidate = None; // a flap shorter than the debounce
            return;
        }
        let c = match self.wan_candidate {
            Some(c) if c.up == up => c,
            _ => {
                let c = Candidate { up, mono, wall: s.now };
                self.wan_candidate = Some(c);
                c
            }
        };
        if mono.saturating_sub(c.mono) < self.detect.wan_debounce_s {
            return;
        }
        self.wan = Some(up);
        self.wan_candidate = None;
        if up {
            let down_for_s = self.wan_down_since.take().map(|d| c.mono.saturating_sub(d)).unwrap_or(0);
            out.push(Notice::WanUp {
                iface: s.wan.iface.clone(),
                address: s.wan.address.clone(),
                gateway: s.wan.gateway.clone(),
                down_for_s,
            });
        } else {
            self.wan_down_since = Some(c.mono);
            out.push(Notice::WanDown { iface: s.wan.iface.clone(), since: c.wall });
        }
    }

    fn devices(&mut self, s: &Snapshot, mono: u64, out: &mut Vec<Notice>) {
        let Some(apd) = s.apd.fresh() else { return };
        let mut present: Vec<(String, &str, Option<i32>)> = Vec::new();
        for ap in &apd.aps {
            let watched = ap.role == "lan" || (ap.role == "guest" && self.detect.new_device_guests);
            if watched {
                for c in &ap.clients {
                    present.push((c.mac.to_ascii_lowercase(), ap.role.as_str(), c.signal_dbm));
                }
            }
        }
        let baseline = !self.devices_baselined;
        self.devices_baselined = true;
        let mut seen_now = std::collections::HashSet::new();
        for (mac, role, signal) in &present {
            seen_now.insert(mac.clone());
            let d = self.devices.entry(mac.clone()).or_insert(Device { present_since: None, last_seen: mono, announced: baseline });
            if d.present_since.is_none() {
                d.present_since = Some(mono);
            }
            d.last_seen = mono;
            if !d.announced && mono.saturating_sub(d.present_since.unwrap_or(mono)) >= self.detect.new_device_debounce_s {
                d.announced = true;
                out.push(Notice::NewDevice { mac: mac.clone(), role: role.to_string(), signal_dbm: *signal });
            }
        }
        // gone: no longer continuously present; forgotten after DEVICE_FORGET_S
        self.devices.retain(|mac, d| {
            if !seen_now.contains(mac) {
                d.present_since = None;
            }
            mono.saturating_sub(d.last_seen) <= DEVICE_FORGET_S
        });
        if self.devices.len() > MAX_DEVICES {
            let mut v: Vec<(String, u64)> = self.devices.iter().map(|(k, d)| (k.clone(), d.last_seen)).collect();
            v.sort_by_key(|(_, t)| *t);
            for (k, _) in v.iter().take(self.devices.len() - MAX_DEVICES) {
                self.devices.remove(k);
            }
        }
    }

    fn daily(&mut self, s: &Snapshot, out: &mut Vec<Notice>) {
        if s.now < SANE_UNIX {
            return;
        }
        let (day, minute) = local_day_minute(s.now, self.utc_offset_s);
        let target = self.detect.daily_summary_min;
        match self.daily_last_day {
            None => self.daily_last_day = Some(if minute >= target { day } else { day - 1 }),
            Some(last) if day > last && minute >= target => {
                self.daily_last_day = Some(day);
                out.push(Notice::Daily);
            }
            Some(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Switches;
    use crate::sources::Doc;
    use crate::sources::tests::{FIXTURE_NOW, fixture};

    const ALL: Switches = Switches { online: true, temperature: true, wan: true, daily_summary: true, new_device: true };

    fn detect() -> Detect {
        Detect { wan_debounce_s: 20, daily_summary_min: 21 * 60, new_device_debounce_s: 60, new_device_guests: false }
    }

    fn notifier() -> Notifier {
        Notifier::new(detect(), 19_800, ALL)
    }

    /// A snapshot at wall time `now` (alertd and apd files kept fresh).
    fn at(now: u64) -> Snapshot {
        let mut s = fixture();
        s.now = now;
        if let Doc::Present { age_s, .. } = &mut s.alertd {
            *age_s = Some(3);
        }
        if let Doc::Present { age_s, .. } = &mut s.apd {
            *age_s = Some(3);
        }
        s
    }

    fn set_hot(s: &mut Snapshot, hot: bool) {
        if let Doc::Present { v, .. } = &mut s.alertd {
            v.state = Some(if hot { "hot" } else { "ok" }.into());
            v.hot_since = hot.then_some(FIXTURE_NOW - 100);
            v.temperature_c = Some(if hot { 47.0 } else { 43.0 });
        }
    }

    #[test]
    fn temperature_transitions() {
        let mut n = Notifier::new(detect(), 0, Switches { temperature: true, ..Switches { online: false, temperature: false, wan: false, daily_summary: false, new_device: false } });
        let mut s = at(FIXTURE_NOW);
        assert!(n.step(&s, 0).is_empty(), "baseline ok");
        set_hot(&mut s, true);
        let v = n.step(&s, 5);
        assert_eq!(v, [Notice::Hot { temp_c: Some(47.0), zone: Some("cpuss1-thermal".into()), threshold_c: Some(45.0), since: Some(FIXTURE_NOW - 100) }]);
        assert!(n.step(&s, 10).is_empty(), "still hot: once");
        // alertd stops: no "normal" from a stale or missing file
        let mut stale = s.clone();
        if let Doc::Present { age_s, .. } = &mut stale.alertd {
            *age_s = Some(600);
        }
        assert!(n.step(&stale, 15).is_empty());
        let mut gone = s.clone();
        gone.alertd = Doc::Absent;
        assert!(n.step(&gone, 20).is_empty());
        let mut s2 = at(FIXTURE_NOW + 800);
        set_hot(&mut s2, false);
        assert_eq!(n.step(&s2, 25), [Notice::Normal { temp_c: Some(43.0), zone: Some("cpuss1-thermal".into()), hot_for_s: Some(900) }]);
        // unknown state strings are ignored
        if let Doc::Present { v, .. } = &mut s2.alertd {
            v.state = Some("warming".into());
        }
        assert!(n.step(&s2, 30).is_empty());
    }

    #[test]
    fn hot_at_start_is_the_baseline() {
        let mut n = notifier();
        let mut s = at(FIXTURE_NOW);
        set_hot(&mut s, true);
        assert!(n.step(&s, 0).iter().all(|x| x.kind() != Kind::Temperature));
        let mut s2 = at(FIXTURE_NOW + 200);
        set_hot(&mut s2, false);
        let v: Vec<Notice> = n.step(&s2, 5).into_iter().filter(|x| x.kind() == Kind::Temperature).collect();
        assert_eq!(v, [Notice::Normal { temp_c: Some(43.0), zone: Some("cpuss1-thermal".into()), hot_for_s: Some(300) }]);
    }

    #[test]
    fn wan_debounced() {
        let mut n = Notifier::new(detect(), 0, Switches { online: false, temperature: false, wan: true, daily_summary: false, new_device: false });
        let up = at(FIXTURE_NOW);
        let mut down = up.clone();
        down.wan.up = false;
        assert!(n.step(&up, 0).is_empty(), "baseline");
        // a 15 s flap is not reported
        assert!(n.step(&down, 5).is_empty());
        assert!(n.step(&down, 15).is_empty());
        assert!(n.step(&up, 20).is_empty());
        assert!(n.step(&up, 60).is_empty());
        // down for good: reported 20 s after it started, with the time it started
        let mut d2 = down.clone();
        d2.now = FIXTURE_NOW + 100;
        assert!(n.step(&d2, 100).is_empty());
        let mut d3 = down.clone();
        d3.now = FIXTURE_NOW + 115;
        assert!(n.step(&d3, 115).is_empty());
        let mut d4 = down.clone();
        d4.now = FIXTURE_NOW + 120;
        assert_eq!(n.step(&d4, 120), [Notice::WanDown { iface: Some("usb0".into()), since: FIXTURE_NOW + 100 }]);
        assert!(n.step(&d4, 125).is_empty(), "once");
        // back up at 400, reported at 420: down for 300 s
        assert!(n.step(&up, 400).is_empty());
        assert_eq!(
            n.step(&up, 420),
            [Notice::WanUp { iface: Some("usb0".into()), address: Some("10.55.0.2/24".into()), gateway: Some("10.55.0.1".into()), down_for_s: 300 }]
        );
    }

    #[test]
    fn wan_down_at_start_then_up() {
        let mut n = notifier();
        let mut down = at(FIXTURE_NOW);
        down.wan.up = false;
        let wan = |v: Vec<Notice>| v.into_iter().filter(|x| x.kind() == Kind::Wan).collect::<Vec<_>>();
        assert!(wan(n.step(&down, 0)).is_empty());
        let up = at(FIXTURE_NOW);
        assert!(wan(n.step(&up, 50)).is_empty());
        let v = wan(n.step(&up, 70));
        assert!(matches!(&v[..], [Notice::WanUp { down_for_s: 50, .. }]), "{v:?}");
    }

    #[test]
    fn new_devices_debounced_guests_excluded() {
        let mut n = Notifier::new(detect(), 0, Switches { online: false, temperature: false, wan: false, daily_summary: false, new_device: true });
        let s = at(FIXTURE_NOW);
        assert!(n.step(&s, 0).is_empty(), "devices present at start are known");
        let mut s2 = s.clone();
        if let Doc::Present { v, .. } = &mut s2.apd {
            let mut c = v.aps[0].clients[0].clone();
            c.mac = "AA:BB:CC:00:00:99".into();
            c.signal_dbm = Some(-50);
            v.aps[0].clients.push(c.clone());
            let mut g = c;
            g.mac = "de:ad:be:ef:00:99".into();
            v.aps[1].clients.push(g);
        }
        assert!(n.step(&s2, 10).is_empty(), "not yet: debounce");
        assert!(n.step(&s2, 40).is_empty());
        assert_eq!(n.step(&s2, 70), [Notice::NewDevice { mac: "aa:bb:cc:00:00:99".into(), role: "lan".into(), signal_dbm: Some(-50) }]);
        assert!(n.step(&s2, 80).is_empty(), "once");
        // leaves and comes back within 12 h: not new
        assert!(n.step(&s, 100).is_empty());
        assert!(n.step(&s2, 200).is_empty());
        assert!(n.step(&s2, 400).is_empty());
        // gone for more than 12 h: new again (after the debounce)
        assert!(n.step(&s, 500).is_empty());
        let later = 500 + DEVICE_FORGET_S + 10;
        assert!(n.step(&s, later).is_empty());
        assert!(n.step(&s2, later + 5).is_empty());
        assert_eq!(n.step(&s2, later + 70).len(), 1);
        // a device that drops out before the debounce restarts its wait
        let mut g = Notifier::new(Detect { new_device_guests: true, ..detect() }, 0, ALL);
        assert!(g.step(&s, 0).iter().all(|x| x.kind() != Kind::NewDevice));
        assert!(g.step(&s2, 10).is_empty());
        assert!(g.step(&s, 50).is_empty());
        assert!(g.step(&s2, 60).is_empty());
        let v: Vec<Notice> = g.step(&s2, 120).into_iter().filter(|x| x.kind() == Kind::NewDevice).collect();
        assert_eq!(v.len(), 2, "guests watched when enabled: {v:?}");
        // a stale apd file changes nothing
        let mut st = s2.clone();
        if let Doc::Present { age_s, .. } = &mut st.apd {
            *age_s = Some(3600);
        }
        assert!(Notifier::new(detect(), 0, ALL).step(&st, 0).is_empty());
    }

    #[test]
    fn daily_summary_local_time() {
        let mut n = Notifier::new(detect(), 19_800, Switches { online: false, temperature: false, wan: false, daily_summary: true, new_device: false });
        // FIXTURE_NOW is 10:35 in India; the summary is due at 21:00 (15:30 UTC)
        let t = |h_after: u64| at(FIXTURE_NOW + h_after);
        assert!(n.step(&t(0), 0).is_empty());
        assert!(n.step(&t(10 * 3600), 1).is_empty(), "20:35 local");
        assert_eq!(n.step(&t(10 * 3600 + 25 * 60 + 1), 2), [Notice::Daily], "21:00 local");
        assert!(n.step(&t(10 * 3600 + 40 * 60), 3).is_empty(), "once a day");
        assert!(n.step(&t(34 * 3600), 4).is_empty(), "next day 20:35");
        assert_eq!(n.step(&t(34 * 3600 + 30 * 60), 5), [Notice::Daily]);
        // started after the time: waits for the next day
        let mut late = Notifier::new(detect(), 19_800, ALL);
        let ev = late.step(&t(11 * 3600), 0);
        assert!(!ev.contains(&Notice::Daily));
        // unsynced clock (1970): nothing, then a sane clock initialises without posting
        let mut u = Notifier::new(detect(), 19_800, ALL);
        assert!(!u.step(&at(1000), 0).contains(&Notice::Daily));
        assert!(!u.step(&t(11 * 3600), 1).contains(&Notice::Daily));
    }

    #[test]
    fn kinds_and_routing() {
        let d = crate::config::DISCORD_DEFAULTS;
        let t = crate::config::TELEGRAM_DEFAULTS;
        assert!(wanted(&d, Kind::Temperature) && !wanted(&t, Kind::Temperature));
        assert!(wanted(&t, Kind::Wan) && wanted(&t, Kind::Online));
        let u = union(&[d, t]);
        assert!(u.temperature && u.wan && u.online && !u.daily_summary && !u.new_device);
        assert_eq!(Notice::WanDown { iface: None, since: 0 }.kind(), Kind::Wan);
        // disabled kinds are not even watched
        let mut n = Notifier::new(detect(), 0, Switches { online: true, temperature: false, wan: false, daily_summary: false, new_device: false });
        let mut s = at(FIXTURE_NOW);
        n.step(&s, 0);
        s.wan.up = false;
        set_hot(&mut s, true);
        assert!(n.step(&s, 100).is_empty() && n.step(&s, 200).is_empty());
    }
}
