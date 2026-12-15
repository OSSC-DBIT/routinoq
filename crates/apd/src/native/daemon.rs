//! apd with `backend = "native"` (Linux only): the start-up steps, log lines and status file of
//! run.rs, with apd's own AP in place of the wpa_supplicant processes; one process and one event
//! loop for the main and the guest BSS.
//!
//! [`run`] returns `Ok(())` after SIGTERM/SIGINT. Any other end (no candidate channel started,
//! the radio cannot do it, a failure while running, even a panic) is returned as an error after
//! everything native is released (APs stopped, owner sockets closed, guest interface deleted,
//! wlan0 back to station mode), so that the caller can start wpa_supplicant instead.

use crate::config::{Config, Guest, Psk, derive_guest_mac};
use crate::native::linux::{self, BssSpec, Radio};
use crate::run::{self, GUEST_RETRY_FIRST, GUEST_RETRY_MAX, Prepared, STATUS_EVERY, ms};
use crate::select::Choice;
use crate::status::{self, ApStatus, ClientStatus};
use crate::{debug, info, warn};
use nl80211::ap::ApCaps;
use nl80211::consts::IFTYPE_STATION;
use nl80211::rtnl::Route;
use nl80211::{Nl80211, Wiphy, mac_string, width_mhz};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// The native backend's daemon; see the module docs. `started`: when apd started (log lines).
pub fn run(
    cfg: &Config,
    psk: &Psk,
    guest_psk: Option<&Psk>,
    term: &AtomicBool,
    started: Instant,
) -> Result<(), String> {
    match std::panic::catch_unwind(AssertUnwindSafe(|| {
        run_inner(cfg, psk, guest_psk, term, started)
    })) {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "?".into());
            // the owner sockets were closed while unwinding: the kernel has stopped the APs
            Err(format!("panicked: {msg}"))
        }
    }
}

enum GuestState {
    Off,
    Up { ifindex: u32, up_since: u64 },
    Retry { at: Instant, backoff: Duration },
}

enum Ended {
    Stopped,
    ApStopped,
    /// Clients associate but no EAPOL ever arrives: the EAPOL path does not work here.
    Broken(String),
}

/// Handshakes that time out without one EAPOL frame from the station, before any handshake
/// has completed, after which the native AP is considered unusable on this radio.
const SILENT_FAILURES_MAX: u32 = 3;

struct Session<'a> {
    cfg: &'a Config,
    radio: Radio,
    rt: &'a mut Route,
    caps: ApCaps,
    wiphy: Wiphy,
    country: String,
    ch: Choice,
    main_ifindex: u32,
    main_mac: Option<[u8; 6]>,
    main_up_since: u64,
    guest: Option<(&'a Guest, &'a Psk)>,
    guest_state: GuestState,
}

fn run_inner(
    cfg: &Config,
    psk: &Psk,
    guest_psk: Option<&Psk>,
    term: &AtomicBool,
    started: Instant,
) -> Result<(), String> {
    let mut rt = Route::open().map_err(|e| format!("rtnetlink: {e}"))?;
    // status.json's directory (systemd's RuntimeDirectory, or /run/apd when run by hand)
    if !cfg.runtime_dir.exists() {
        use std::os::unix::fs::DirBuilderExt;
        if let Err(e) = std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&cfg.runtime_dir)
        {
            warn!("{}: {e}", cfg.runtime_dir.display());
        }
    }
    let guest = cfg.guest.as_ref().zip(guest_psk);
    if let Some((g, _)) = guest {
        if let Ok(mut nl) = Nl80211::open() {
            run::remove_stale_guest(g, &mut nl);
        }
    }
    let mut address_added: Option<u32> = None;
    let mut main_ifindex: Option<u32> = None;
    let result = (|| -> Result<(), String> {
        loop {
            if term.load(Ordering::Relaxed) {
                return Ok(());
            }
            run::write_status_file(cfg, &cfg.country, Vec::new());
            let p = match run::prepare(cfg, false, term) {
                Ok(p) => p,
                Err(e) if term.load(Ordering::Relaxed) => {
                    debug!("{e}");
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            main_ifindex = Some(p.ifindex);
            let mut session = Session::start(cfg, psk, guest, &p, &mut rt, term)?;
            // (g) LAN address and link
            let t = Instant::now();
            match session
                .rt
                .add_addr(p.ifindex, cfg.lan_ip, cfg.lan_prefix)
                .and_then(|()| session.rt.set_link(p.ifindex, true))
            {
                Ok(()) => {
                    address_added = Some(p.ifindex);
                    info!(
                        "step address: {}/{} on {} in {} ms",
                        cfg.lan_ip,
                        cfg.lan_prefix,
                        cfg.interface,
                        ms(t)
                    );
                }
                Err(e) => crate::error!(
                    "step address: {}/{} on {}: {e}",
                    cfg.lan_ip,
                    cfg.lan_prefix,
                    cfg.interface
                ),
            }
            // (h) what the kernel actually runs
            let actual = session.radio.nl.interface(p.ifindex).ok();
            let width = actual
                .as_ref()
                .and_then(|i| i.width.and_then(width_mhz))
                .map_or("?".to_string(), |w| w.to_string());
            let ch = session.ch.clone();
            info!(
                "AP up on ch {} ({}, {} MHz; asked for {} MHz) in {} ms since apd start, {} ms since boot",
                ch.channel,
                if ch.freq < 3000 { "2.4 GHz" } else { "5 GHz" },
                width,
                ch.width,
                ms(started),
                run::since_boot_ms().map_or("?".into(), |m| m.to_string())
            );
            let ended = session.supervise(term);
            session.stop_all();
            match ended {
                Ended::Stopped => return Ok(()),
                Ended::Broken(why) => return Err(why),
                Ended::ApStopped => {
                    warn!("the AP stopped; choosing a channel again");
                    linux::make_station_interface(&mut session.radio.nl, session.rt, p.ifindex);
                }
            }
        }
    })();
    if let Some(idx) = address_added {
        if let Err(e) = rt.del_addr(idx, cfg.lan_ip, cfg.lan_prefix) {
            warn!("removing {}/{}: {e}", cfg.lan_ip, cfg.lan_prefix);
        }
    }
    if let (Some(idx), Ok(mut nl)) = (main_ifindex, Nl80211::open()) {
        linux::make_station_interface(&mut nl, &mut rt, idx);
    }
    match &result {
        Ok(()) => {
            let _ = std::fs::remove_file(cfg.status_path());
            info!("stopped after {} s", started.elapsed().as_secs());
        }
        Err(_) => {
            // a leftover guest interface is removed by whoever starts next
            if let (Some((g, _)), Ok(mut nl)) = (guest, Nl80211::open()) {
                run::remove_stale_guest(g, &mut nl);
            }
        }
    }
    result
}

impl<'a> Session<'a> {
    /// Steps (e)-(f): the radio's capabilities, then the first candidate channel that starts.
    fn start(
        cfg: &'a Config,
        psk: &'a Psk,
        guest: Option<(&'a Guest, &'a Psk)>,
        p: &Prepared,
        rt: &'a mut Route,
        term: &AtomicBool,
    ) -> Result<Session<'a>, String> {
        let mut radio = Radio::open(cfg.native.max_stations as usize)?;
        let caps = radio
            .nl
            .ap_caps(p.wiphy)
            .map_err(|e| format!("phy {} capabilities: {e}", p.wiphy))?;
        let wiphy = radio
            .nl
            .wiphy(p.wiphy)
            .map_err(|e| format!("phy {}: {e}", p.wiphy))?;
        linux::check_caps(&caps, &wiphy)?;
        if let Some(m) = caps.max_ap_assoc_sta {
            radio.max_stations = radio.max_stations.min(m as usize);
        }
        let country = p.country.clone().unwrap_or_else(|| cfg.country.clone());
        let spec = BssSpec {
            label: "ap",
            client_prefix: "",
            iface: &cfg.interface,
            ifindex: p.ifindex,
            ssid: &cfg.ssid,
            psk,
            isolate: false,
        };
        for ch in &p.candidates {
            let t = Instant::now();
            let now = radio.now();
            let limit = radio.max_stations;
            match linux::start_bss(
                cfg,
                &mut radio.nl,
                rt,
                &caps,
                &wiphy,
                &country,
                &spec,
                ch,
                now,
                limit,
            ) {
                Ok(b) => {
                    // the kernel's view settles it, as with wpa_supplicant
                    let on_air = radio
                        .nl
                        .interface(p.ifindex)
                        .is_ok_and(|i| i.iftype == nl80211::consts::IFTYPE_AP && i.freq.is_some());
                    radio.bsses.push(b);
                    if !on_air {
                        let _ = radio.stop_bss(0);
                        warn!(
                            "could not start the AP on {}: START_AP succeeded but the interface is not beaconing",
                            ch.describe()
                        );
                        continue;
                    }
                    info!(
                        "step ap: native AP beaconing on {} after {} ms",
                        ch.describe(),
                        ms(t)
                    );
                    return Ok(Session {
                        cfg,
                        radio,
                        rt,
                        caps,
                        wiphy,
                        country,
                        ch: ch.clone(),
                        main_ifindex: p.ifindex,
                        main_mac: p.mac,
                        main_up_since: status::unix_now(),
                        guest,
                        guest_state: if guest.is_some() {
                            GuestState::Retry {
                                at: Instant::now(),
                                backoff: GUEST_RETRY_FIRST,
                            }
                        } else {
                            GuestState::Off
                        },
                    });
                }
                Err(e) if term.load(Ordering::Relaxed) => return Err(format!("stopped ({e})")),
                Err(e) => warn!("could not start the AP on {}: {e}", ch.describe()),
            }
        }
        Err("no candidate channel started with the native backend".into())
    }

    fn supervise(&mut self, term: &AtomicBool) -> Ended {
        let mut dirty = true;
        let mut last_status = Instant::now();
        let mut silent_warned = false;
        loop {
            if term.load(Ordering::Relaxed) {
                return Ended::Stopped;
            }
            if self.radio.turn() {
                dirty = true;
            }
            if self
                .radio
                .index_of(self.main_ifindex)
                .is_none_or(|i| self.radio.bsses[i].stopped)
            {
                return Ended::ApStopped;
            }
            if self.tend_guest(term) {
                dirty = true;
            }
            let completed: u64 = self.radio.bsses.iter().map(|b| b.bss.completed).sum();
            let silent: u32 = self.radio.bsses.iter().map(|b| b.bss.silent_failures).sum();
            if completed == 0 && silent >= SILENT_FAILURES_MAX && !silent_warned {
                let why = format!(
                    "{silent} clients associated but sent no EAPOL frame and no handshake has \
                     completed: the EAPOL path ({}) does not seem to work on this radio",
                    self.radio.bsses.first().map_or("?", |b| b.eapol.name())
                );
                if self.cfg.native.fallback {
                    return Ended::Broken(why);
                }
                warn!("{why}; native_fallback is off, staying native");
                silent_warned = true;
            }
            if dirty || last_status.elapsed() >= STATUS_EVERY {
                self.write_status();
                dirty = false;
                last_status = Instant::now();
            }
        }
    }

    fn ap_status(
        &mut self,
        role: &'static str,
        ifindex: u32,
        ssid: &[u8],
        up_since: u64,
    ) -> Option<ApStatus> {
        let i = self.radio.index_of(ifindex)?;
        let dump = self.radio.station_dump(i);
        let clients = self.radio.bsses[i]
            .bss
            .authorized()
            .iter()
            .map(|m| {
                dump.iter()
                    .find(|s| s.mac == *m)
                    .map(ClientStatus::from_station)
                    .unwrap_or(ClientStatus {
                        mac: mac_string(m),
                        signal_dbm: None,
                        connected_s: None,
                        inactive_ms: None,
                        rx_bitrate_mbps: None,
                        tx_bitrate_mbps: None,
                        rx_bytes: None,
                        tx_bytes: None,
                    })
            })
            .collect();
        let width = self
            .radio
            .nl
            .interface(ifindex)
            .ok()
            .and_then(|i| i.width.and_then(width_mhz))
            .unwrap_or(self.ch.width);
        Some(ApStatus {
            role,
            interface: self.radio.bsses[i].iface.clone(),
            ssid: String::from_utf8_lossy(ssid).into_owned(),
            channel: self.ch.channel,
            freq: self.ch.freq,
            width,
            band: status::band_label(self.ch.freq),
            up_since,
            clients,
        })
    }

    fn write_status(&mut self) {
        let mut aps = Vec::new();
        let (main, ssid, up) = (self.main_ifindex, self.cfg.ssid.clone(), self.main_up_since);
        aps.extend(self.ap_status("lan", main, &ssid, up));
        if let (Some((g, _)), GuestState::Up { ifindex, up_since }) =
            (self.guest, &self.guest_state)
        {
            let (idx, since) = (*ifindex, *up_since);
            aps.extend(self.ap_status("guest", idx, &g.ssid, since));
        }
        run::write_status_file(self.cfg, &self.country, aps);
    }

    /// Start, watch and retry the guest; true if status.json should be refreshed.
    fn tend_guest(&mut self, term: &AtomicBool) -> bool {
        let Some((g, gpsk)) = self.guest else {
            return false;
        };
        match self.guest_state {
            GuestState::Off => false,
            GuestState::Retry { at, backoff } if Instant::now() >= at => {
                match self.start_guest(g, gpsk) {
                    Ok(ifindex) => {
                        self.guest_state = GuestState::Up {
                            ifindex,
                            up_since: status::unix_now(),
                        };
                        true
                    }
                    Err(e) if term.load(Ordering::Relaxed) => {
                        debug!("guest: {e}");
                        self.guest_state = GuestState::Off;
                        false
                    }
                    Err(e) => {
                        warn!(
                            "guest AP: {e}; the main AP keeps running; retrying in {} s",
                            backoff.as_secs()
                        );
                        self.guest_state = GuestState::Retry {
                            at: Instant::now() + backoff,
                            backoff: (backoff * 2).min(GUEST_RETRY_MAX),
                        };
                        false
                    }
                }
            }
            GuestState::Retry { .. } => false,
            GuestState::Up { ifindex, .. } => {
                let stopped = self
                    .radio
                    .index_of(ifindex)
                    .is_none_or(|i| self.radio.bsses[i].stopped);
                if !stopped {
                    return false;
                }
                warn!(
                    "guest AP stopped; restarting in {} s",
                    GUEST_RETRY_FIRST.as_secs()
                );
                self.stop_guest(g, ifindex);
                self.guest_state = GuestState::Retry {
                    at: Instant::now() + GUEST_RETRY_FIRST,
                    backoff: GUEST_RETRY_FIRST * 2,
                };
                true
            }
        }
    }

    /// The guest BSS: its interface on the same phy, AP on the main AP's channel, its address.
    fn start_guest(&mut self, g: &Guest, gpsk: &Psk) -> Result<u32, String> {
        let t = Instant::now();
        run::remove_stale_guest(g, &mut self.radio.nl);
        let mac = g.mac.or_else(|| self.main_mac.map(derive_guest_mac));
        let iface = self
            .radio
            .nl
            .new_interface(self.wiphy.index, &g.interface, IFTYPE_STATION, mac)
            .map_err(|e| format!("creating {} on phy {}: {e}", g.interface, self.wiphy.index))?;
        let idx = iface.ifindex;
        info!(
            "step guest interface: {} ifindex {idx} mac {} on phy {} in {} ms",
            g.interface,
            iface
                .mac
                .or(mac)
                .map_or("?".to_string(), |m| mac_string(&m)),
            self.wiphy.index,
            ms(t)
        );
        let spec = BssSpec {
            label: "guest ap",
            client_prefix: "guest ",
            iface: &g.interface,
            ifindex: idx,
            ssid: &g.ssid,
            psk: gpsk,
            isolate: g.isolate,
        };
        let t_ap = Instant::now();
        let now = self.radio.now();
        let limit = self.radio.room_for(None);
        match linux::start_bss(
            self.cfg,
            &mut self.radio.nl,
            self.rt,
            &self.caps,
            &self.wiphy,
            &self.country,
            &spec,
            &self.ch,
            now,
            limit,
        ) {
            Ok(b) => self.radio.bsses.push(b),
            Err(e) => {
                if let Err(d) = self.radio.nl.del_interface(idx) {
                    warn!("guest: removing {}: {d}", g.interface);
                }
                return Err(e);
            }
        }
        info!(
            "step guest ap: native AP beaconing on {} after {} ms",
            self.ch.describe(),
            ms(t_ap)
        );
        if let Err(e) = self
            .rt
            .add_addr(idx, g.ip, g.prefix)
            .and_then(|()| self.rt.set_link(idx, true))
        {
            self.stop_guest(g, idx);
            return Err(format!(
                "address {}/{} on {}: {e}",
                g.ip, g.prefix, g.interface
            ));
        }
        info!(
            "guest AP up on ch {} as {} ({} {}/{}) in {} ms",
            self.ch.channel,
            String::from_utf8_lossy(&g.ssid),
            g.interface,
            g.ip,
            g.prefix,
            ms(t)
        );
        Ok(idx)
    }

    fn stop_guest(&mut self, g: &Guest, ifindex: u32) {
        if let Some(i) = self.radio.index_of(ifindex) {
            drop(self.radio.stop_bss(i));
        }
        if let Err(e) = self.rt.del_addr(ifindex, g.ip, g.prefix) {
            debug!("guest: removing {}/{}: {e}", g.ip, g.prefix);
        }
        match self.radio.nl.del_interface(ifindex) {
            Ok(()) => info!("guest: {} removed", g.interface),
            Err(e) => warn!("guest: removing {}: {e}", g.interface),
        }
    }

    /// The guest first (both share one channel), then the main BSS.
    fn stop_all(&mut self) {
        if let (Some((g, _)), GuestState::Up { ifindex, .. }) = (self.guest, &self.guest_state) {
            let idx = *ifindex;
            self.stop_guest(g, idx);
        }
        self.guest_state = GuestState::Off;
        while !self.radio.bsses.is_empty() {
            drop(self.radio.stop_bss(0));
        }
    }
}

/// --dry-run with `backend = "native"`: the radio's capabilities and the frames START_AP would
/// carry for the first candidate (read-only nl80211 queries).
pub fn dry_run(cfg: &Config, p: &Prepared, first: &Choice) -> Result<(), String> {
    let mut nl = Nl80211::open().map_err(|e| format!("nl80211: {e}"))?;
    let caps = nl
        .ap_caps(p.wiphy)
        .map_err(|e| format!("phy {} capabilities: {e}", p.wiphy))?;
    let wiphy = nl
        .wiphy(p.wiphy)
        .map_err(|e| format!("phy {}: {e}", p.wiphy))?;
    let country = p.country.clone().unwrap_or_else(|| cfg.country.clone());
    let own = p.mac.unwrap_or([0; 6]);
    print!(
        "{}",
        crate::native::plan::describe(&caps, &wiphy, own, &cfg.ssid, first, &country, cfg)
    );
    if let Some(g) = &cfg.guest {
        let gmac = g
            .mac
            .or_else(|| p.mac.map(derive_guest_mac))
            .unwrap_or([0; 6]);
        let ies = linux::ap_params(gmac, &g.ssid, first, &country, &caps, &wiphy).build();
        println!("  guest beacon tail: {}", crate::native::ie::Hex(&ies.tail));
    }
    Ok(())
}
