//! The native backend on Linux: [`bss::Driver`] over nl80211, the two EAPOL transports behind
//! [`Eapol`], bringing one BSS up ([`start_bss`]) and the event loop over all BSSes of the
//! radio ([`Radio`]): one poll over the mlme event socket, each BSS's owner socket and packet
//! socket, with the BSS timers as the poll timeout.

use crate::config::{Config, EapolTransport};
use crate::native::Mac;
use crate::native::bss::{Bss, BssConfig, Driver, Event, StaParams};
use crate::native::crypto::{self, Gtk, Secret, TK_LEN};
use crate::native::handshake::Ms;
use crate::native::ie::Band;
pub use crate::native::plan::BssSpec;
pub use crate::native::plan::{ap_params, ap_settings, check_caps, pmk_for};
use crate::select::Choice;
use crate::{debug, info, warn};
use nl80211::ap::{self as nlap, ApCaps, ApEvent, BssParams, NewStation};
use nl80211::apsock::ApOwner;
use nl80211::consts::{CIPHER_CCMP, ETH_P_PAE, IFTYPE_AP, IFTYPE_STATION, MCGRP_MLME};
use nl80211::packet::PaeSocket;
use nl80211::rtnl::Route;
use nl80211::{Events, Nl80211, Wiphy, mac_string};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

/// The longest poll; also how quickly SIGTERM and the guest timers are noticed.
const MAX_WAIT: Duration = Duration::from_millis(250);

/// How EAPOL frames reach and leave one BSS.
pub trait Eapol {
    fn send(&mut self, nl: &mut Nl80211, ifindex: u32, dest: &Mac, pdu: &[u8]) -> io::Result<()>;
    /// A descriptor to poll besides the BSS's owner socket.
    fn fd(&self) -> Option<BorrowedFd<'_>>;
    /// A frame waiting on that descriptor: (source, PDU).
    fn recv(&mut self) -> io::Result<Option<(Mac, Vec<u8>)>>;
    /// START_AP gets NL80211_ATTR_CONTROL_PORT_OVER_NL80211.
    fn over_nl80211(&self) -> bool;
    fn name(&self) -> &'static str;
}

/// EAPOL over nl80211: received frames arrive on the owner socket as CONTROL_PORT_FRAME.
pub struct ControlPort;

impl Eapol for ControlPort {
    fn send(&mut self, nl: &mut Nl80211, ifindex: u32, dest: &Mac, pdu: &[u8]) -> io::Result<()> {
        nl.control_port_tx(ifindex, dest, pdu)
    }
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        None
    }
    fn recv(&mut self) -> io::Result<Option<(Mac, Vec<u8>)>> {
        Ok(None)
    }
    fn over_nl80211(&self) -> bool {
        true
    }
    fn name(&self) -> &'static str {
        "nl80211 control port"
    }
}

impl Eapol for PaeSocket {
    fn send(&mut self, _: &mut Nl80211, _: u32, dest: &Mac, pdu: &[u8]) -> io::Result<()> {
        PaeSocket::send(self, dest, pdu)
    }
    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.as_fd())
    }
    fn recv(&mut self) -> io::Result<Option<(Mac, Vec<u8>)>> {
        PaeSocket::recv(self)
    }
    fn over_nl80211(&self) -> bool {
        false
    }
    fn name(&self) -> &'static str {
        "packet socket"
    }
}

/// [`bss::Driver`] for one BSS over nl80211.
pub struct NlDriver<'a> {
    pub nl: &'a mut Nl80211,
    pub ifindex: u32,
    pub eapol: &'a mut dyn Eapol,
}

fn err(e: io::Error) -> String {
    e.to_string()
}

impl Driver for NlDriver<'_> {
    fn send_mgmt(&mut self, frame: &[u8], no_ack: bool) -> Result<Option<u64>, String> {
        self.nl.send_frame(self.ifindex, frame, no_ack).map_err(err)
    }
    fn send_eapol(&mut self, sta: &Mac, pdu: &[u8]) -> Result<(), String> {
        self.eapol
            .send(self.nl, self.ifindex, sta, pdu)
            .map_err(err)
    }
    fn add_station(&mut self, p: &StaParams) -> Result<(), String> {
        let mut rates = p.rates.clone();
        rates.truncate(32); // NL80211_MAX_SUPP_RATES
        self.nl
            .new_station(&NewStation {
                ifindex: self.ifindex,
                mac: p.mac,
                aid: p.aid,
                capability: p.capability,
                listen_interval: p.listen_interval,
                supported_rates: rates,
                ht_cap: p.ht_cap,
                vht_cap: p.vht_cap,
                wmm_qos_info: p.wmm,
            })
            .map_err(err)
    }
    fn remove_station(&mut self, sta: &Mac) -> Result<(), String> {
        self.nl.del_station(self.ifindex, Some(sta)).map_err(err)
    }
    fn set_authorized(&mut self, sta: &Mac, on: bool) -> Result<(), String> {
        self.nl
            .set_station_authorized(self.ifindex, sta, on)
            .map_err(err)
    }
    fn install_ptk(&mut self, sta: &Mac, tk: &Secret<TK_LEN>) -> Result<(), String> {
        self.nl
            .new_key(self.ifindex, Some(sta), 0, CIPHER_CCMP, tk.bytes())
            .map_err(err)
    }
    fn install_gtk(&mut self, id: u8, gtk: &Gtk, default_tx: bool) -> Result<(), String> {
        self.nl
            .new_key(self.ifindex, None, id, CIPHER_CCMP, gtk.bytes())
            .map_err(err)?;
        if default_tx {
            self.nl
                .set_default_group_key(self.ifindex, id)
                .map_err(err)?;
        }
        Ok(())
    }
    fn gtk_rsc(&mut self, id: u8) -> [u8; 8] {
        self.nl
            .group_key_seq(self.ifindex, id)
            .ok()
            .flatten()
            .unwrap_or([0; 8])
    }
    fn probe_client(&mut self, sta: &Mac) -> Result<Option<u64>, String> {
        self.nl.probe_client(self.ifindex, sta).map_err(err)
    }
    fn random(&mut self, buf: &mut [u8]) -> Result<(), String> {
        crypto::random(buf)
    }
}

/// A running BSS.
pub struct BssRun {
    pub label: &'static str,
    pub client_prefix: &'static str,
    pub iface: String,
    pub ifindex: u32,
    pub owner: ApOwner,
    pub eapol: Box<dyn Eapol>,
    pub bss: Bss,
    /// The kernel stopped this AP (NL80211_CMD_STOP_AP event).
    pub stopped: bool,
}

fn open_eapol(cfg: &Config, caps: &ApCaps, ifindex: u32) -> Result<Box<dyn Eapol>, String> {
    let nl80211_ok = caps.control_port_over_nl80211();
    let packet = || -> Result<Box<dyn Eapol>, String> {
        PaeSocket::open(ifindex)
            .map(|s| Box::new(s) as Box<dyn Eapol>)
            .map_err(|e| format!("EAPOL packet socket: {e}"))
    };
    match cfg.native.eapol_transport {
        EapolTransport::Auto if nl80211_ok => Ok(Box::new(ControlPort)),
        EapolTransport::Auto | EapolTransport::Packet => packet(),
        EapolTransport::Nl80211 if nl80211_ok => Ok(Box::new(ControlPort)),
        EapolTransport::Nl80211 => Err(
            "eapol_transport = \"nl80211\" but the driver has no control port over nl80211".into(),
        ),
    }
}

/// The interface as an AP: link down, type AP, link up (mac80211 cannot change the type of a
/// running interface on this driver).
pub fn make_ap_interface(nl: &mut Nl80211, rt: &mut Route, ifindex: u32) -> Result<(), String> {
    let _ = rt.set_link(ifindex, false);
    nl.set_iftype(ifindex, IFTYPE_AP)
        .map_err(|e| format!("setting the interface to AP mode: {e}"))?;
    rt.set_link(ifindex, true)
        .map_err(|e| format!("interface up: {e}"))
}

/// Back to a station interface (on stop or before a fallback), best effort.
pub fn make_station_interface(nl: &mut Nl80211, rt: &mut Route, ifindex: u32) {
    let _ = rt.set_link(ifindex, false);
    if let Err(e) = nl.set_iftype(ifindex, IFTYPE_STATION) {
        debug!("setting ifindex {ifindex} back to station mode: {e}");
    }
}

/// Steps for one BSS: AP mode, frame registrations, START_AP, SET_BSS, group key.
#[allow(clippy::too_many_arguments)]
pub fn start_bss(
    cfg: &Config,
    nl: &mut Nl80211,
    rt: &mut Route,
    caps: &ApCaps,
    wiphy: &Wiphy,
    country: &str,
    spec: &BssSpec,
    ch: &Choice,
    now: Ms,
    limit: usize,
) -> Result<BssRun, String> {
    make_ap_interface(nl, rt, spec.ifindex)?;
    let own = nl
        .interface(spec.ifindex)
        .map_err(|e| format!("{}: {e}", spec.iface))?
        .mac
        .ok_or("the interface has no MAC address")?;
    let pmk = pmk_for(spec.psk, spec.ssid)?;
    let mut owner = ApOwner::open(nl.family()).map_err(|e| format!("nl80211 socket: {e}"))?;
    for t in nlap::AP_FRAME_TYPES {
        owner
            .register_frame(spec.ifindex, t, &[])
            .map_err(|e| format!("registering frame type {t:#06x}: {e}"))?;
    }
    // every Action frame mac80211 leaves to userspace; unhandled ones are returned (bss.rs)
    owner
        .register_frame(spec.ifindex, nlap::FRAME_TYPE_ACTION, &[])
        .map_err(|e| format!("registering action frames: {e}"))?;
    if let Err(e) = owner.register_unexpected(spec.ifindex) {
        warn!(
            "{}: no reports of frames from unknown stations ({e}); stale clients reconnect slower",
            spec.label
        );
    }
    let mut eapol = open_eapol(cfg, caps, spec.ifindex)?;
    let ies = ap_params(own, spec.ssid, ch, country, caps, wiphy).build();
    let settings = ap_settings(
        spec.ifindex,
        spec.ssid,
        ch,
        &ies,
        caps,
        eapol.over_nl80211(),
    );
    owner
        .start_ap(&settings)
        .map_err(|e| format!("START_AP: {e}"))?;
    let band = if ch.freq < 3000 { Band::G2_4 } else { Band::G5 };
    if let Err(e) = nl.set_bss(&BssParams {
        ifindex: spec.ifindex,
        cts_prot: false,
        short_preamble: false,
        short_slot_time: (band == Band::G2_4).then_some(true),
        ht_opmode: ies.ht.then_some(0),
        ap_isolate: spec.isolate,
        basic_rates: ies.basic_rates.clone(),
    }) {
        if spec.isolate {
            warn!(
                "{}: SET_BSS failed ({e}); clients are NOT isolated from each other at layer 2",
                spec.label
            );
        } else {
            warn!("{}: SET_BSS (basic rates, slot time): {e}", spec.label);
        }
    } else if spec.isolate {
        info!("guest: station-to-station forwarding off (ap_isolate)");
    }
    let mut bss = Bss::new(
        BssConfig {
            own,
            ssid: spec.ssid.to_vec(),
            band,
            channel: ch.channel as u8,
            ies,
            max_inactivity_ms: cfg.native.max_inactivity_s * 1000,
            gtk_rekey_ms: (cfg.native.gtk_rekey_s > 0).then_some(cfg.native.gtk_rekey_s * 1000),
        },
        pmk,
        limit,
    );
    let mut drv = NlDriver {
        nl,
        ifindex: spec.ifindex,
        eapol: eapol.as_mut(),
    };
    bss.start(now, &mut drv)?;
    debug!(
        "{}: EAPOL via {}, probe responses {}",
        spec.label,
        eapol.name(),
        if caps.probe_resp_offload.is_some() {
            "offloaded (template) and answered"
        } else {
            "answered by apd"
        }
    );
    Ok(BssRun {
        label: spec.label,
        client_prefix: spec.client_prefix,
        iface: spec.iface.to_string(),
        ifindex: spec.ifindex,
        owner,
        eapol,
        bss,
        stopped: false,
    })
}

/// All BSSes of the radio and the sockets they share.
pub struct Radio {
    pub nl: Nl80211,
    events: Events,
    clock: Instant,
    /// Station limit over all BSSes.
    pub max_stations: usize,
    pub bsses: Vec<BssRun>,
}

impl Radio {
    pub fn open(max_stations: usize) -> Result<Radio, String> {
        let nl = Nl80211::open().map_err(|e| format!("nl80211: {e}"))?;
        let events = Events::open(nl.family(), &[MCGRP_MLME])
            .map_err(|e| format!("nl80211 mlme events: {e}"))?;
        let _ = events.set_recv_buffer(1 << 20);
        Ok(Radio {
            nl,
            events,
            clock: Instant::now(),
            max_stations,
            bsses: Vec::new(),
        })
    }

    pub fn now(&self) -> Ms {
        self.clock.elapsed().as_millis() as Ms
    }

    /// Room for one BSS: the total limit minus the other BSSes' stations.
    pub fn room_for(&self, ifindex: Option<u32>) -> usize {
        let others: usize = self
            .bsses
            .iter()
            .filter(|b| Some(b.ifindex) != ifindex)
            .map(|b| b.bss.station_count())
            .sum();
        self.max_stations.saturating_sub(others)
    }

    fn rebalance(&mut self) {
        for i in 0..self.bsses.len() {
            let room = self.room_for(Some(self.bsses[i].ifindex));
            self.bsses[i].bss.limit = room;
        }
    }

    pub fn index_of(&self, ifindex: u32) -> Option<usize> {
        self.bsses.iter().position(|b| b.ifindex == ifindex)
    }

    /// Wait (at most until the next BSS timer or `MAX_WAIT`) and handle what arrived; returns
    /// true if a client connected or left (status.json should be refreshed).
    pub fn turn(&mut self) -> bool {
        let now = self.now();
        let next = self
            .bsses
            .iter()
            .filter_map(|b| b.bss.next_deadline())
            .min();
        let mut wait = next.map_or(MAX_WAIT, |d| {
            Duration::from_millis(d.saturating_sub(now)).min(MAX_WAIT)
        });
        if self.events.has_queued() || self.bsses.iter().any(|b| b.owner.has_queued()) {
            wait = Duration::ZERO;
        }
        {
            let mut fds: Vec<BorrowedFd<'_>> = vec![self.events.as_fd()];
            for b in &self.bsses {
                fds.push(b.owner.as_fd());
                if let Some(fd) = b.eapol.fd() {
                    fds.push(fd);
                }
            }
            if let Err(e) = nl80211::socket::poll(&fds, wait) {
                debug!("poll: {e}");
                std::thread::sleep(Duration::from_millis(50));
            }
        }
        // whatever is ready, without blocking: owner sockets, packet sockets, then events
        for i in 0..self.bsses.len() {
            for _ in 0..64 {
                match self.bsses[i].owner.try_next() {
                    Ok(Some((cmd, attrs))) => {
                        if let Some(ev) = ApEvent::parse(cmd, &attrs) {
                            self.dispatch(i, ev);
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        debug!("{}: nl80211 receive: {e}", self.bsses[i].label);
                        break;
                    }
                }
            }
            for _ in 0..64 {
                match self.bsses[i].eapol.recv() {
                    Ok(Some((src, pdu))) => {
                        let now = self.now();
                        self.with_bss(i, |bss, drv| bss.on_eapol(now, &src, &pdu, drv));
                    }
                    Ok(None) => break,
                    Err(e) => {
                        debug!("{}: EAPOL receive: {e}", self.bsses[i].label);
                        break;
                    }
                }
            }
        }
        for _ in 0..256 {
            match self.events.try_next() {
                Ok(Some((cmd, attrs))) => {
                    if let Some(ev) = ApEvent::parse(cmd, &attrs) {
                        if let Some(i) = self.index_of(ev.ifindex()) {
                            self.dispatch(i, ev);
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    // ENOBUFS: events were lost while busy; the timers recover from it
                    debug!("nl80211 events: {e}");
                    break;
                }
            }
        }
        let now = self.now();
        for i in 0..self.bsses.len() {
            self.with_bss(i, |bss, drv| bss.on_timer(now, drv));
        }
        self.rebalance();
        self.log_events()
    }

    /// Run `f` on BSS `i` with its driver.
    pub fn with_bss<R>(&mut self, i: usize, f: impl FnOnce(&mut Bss, &mut NlDriver) -> R) -> R {
        let b = &mut self.bsses[i];
        let mut drv = NlDriver {
            nl: &mut self.nl,
            ifindex: b.ifindex,
            eapol: b.eapol.as_mut(),
        };
        f(&mut b.bss, &mut drv)
    }

    fn dispatch(&mut self, i: usize, ev: ApEvent) {
        let now = self.now();
        let label = self.bsses[i].label;
        match ev {
            ApEvent::Frame {
                frame, signal_dbm, ..
            } => {
                if frame.len() >= 16 && frame[0] != crate::native::frame::FC_PROBE_REQ {
                    debug!(
                        "{label}: rx mgmt {:#04x} from {} ({} dBm)",
                        frame[0],
                        mac_string(&frame[10..16].try_into().unwrap_or([0; 6])),
                        signal_dbm.map_or("?".into(), |s| s.to_string())
                    );
                }
                self.with_bss(i, |bss, drv| bss.on_frame(now, &frame, drv));
            }
            ApEvent::ControlPort {
                src,
                ethertype,
                frame,
                ..
            } if ethertype == ETH_P_PAE => {
                self.with_bss(i, |bss, drv| bss.on_eapol(now, &src, &frame, drv));
            }
            ApEvent::ControlPort { ethertype, .. } => {
                debug!("{label}: control port frame with ethertype {ethertype:#06x} ignored");
            }
            ApEvent::TxStatus { cookie, ack, .. } => {
                self.with_bss(i, |bss, drv| bss.on_tx_status(now, cookie, ack, drv));
            }
            ApEvent::Unexpected { mac, .. } => {
                self.with_bss(i, |bss, drv| bss.on_unexpected(now, &mac, drv));
            }
            ApEvent::ProbeClient {
                mac, cookie, ack, ..
            } => {
                self.with_bss(i, |bss, drv| {
                    bss.on_probe_status(now, &mac, cookie, ack, drv)
                });
            }
            ApEvent::LowAck { mac, packets, .. } => {
                debug!("{label}: {} lost {packets} frames", mac_string(&mac));
                self.with_bss(i, |bss, drv| bss.on_low_ack(now, &mac, drv));
            }
            ApEvent::StopAp { .. } => {
                warn!("{label}: the kernel stopped the AP");
                self.bsses[i].stopped = true;
            }
            ApEvent::ChannelSwitch { freq, .. } => {
                warn!("{label}: channel switched to {freq:?} MHz by the driver");
            }
            ApEvent::NewStation { mac, .. } | ApEvent::DelStation { mac, .. } => {
                debug!("{label}: kernel station event for {}", mac_string(&mac));
            }
        }
    }

    /// Log what the BSSes report; true if a client connected or disconnected.
    fn log_events(&mut self) -> bool {
        let mut changed = false;
        for b in &mut self.bsses {
            for e in b.bss.take_events() {
                match e {
                    Event::Connected(m) => {
                        info!("{}client connected: {}", b.client_prefix, mac_string(&m));
                        changed = true;
                    }
                    Event::Disconnected { mac, why } => {
                        info!(
                            "{}client disconnected: {} ({why})",
                            b.client_prefix,
                            mac_string(&mac)
                        );
                        changed = true;
                    }
                    Event::Info(s) => info!("{}: {s}", b.label),
                    Event::Warn(s) => warn!("{}: {s}", b.label),
                    Event::Debug(s) => debug!("{}: {s}", b.label),
                }
            }
        }
        changed
    }

    /// Feed the kernel's inactive times to the BSS (inactivity polls) and return its stations.
    pub fn station_dump(&mut self, i: usize) -> Vec<nl80211::Station> {
        let ifindex = self.bsses[i].ifindex;
        let stations = self.nl.stations(ifindex).unwrap_or_default();
        let now = self.now();
        for s in &stations {
            if let Some(inactive) = s.inactive_ms {
                self.with_bss(i, |bss, drv| bss.on_inactive(now, &s.mac, inactive, drv));
            }
        }
        stations
    }

    /// Stop BSS `i`: broadcast deauthentication, STOP_AP, owner socket closed.
    pub fn stop_bss(&mut self, i: usize) -> BssRun {
        self.with_bss(i, |bss, drv| bss.shutdown(drv));
        let _ = self.log_events();
        let mut b = self.bsses.remove(i);
        if let Err(e) = b.owner.stop_ap(b.ifindex) {
            debug!("{}: STOP_AP: {e}", b.label);
        }
        b
    }
}
