//! One BSS: the station table and its state machine on an injected clock, driving the kernel
//! through [`Driver`]. What hostapd does for a WPA2-PSK BSS on a mac80211 driver
//! (device_ap_sme = 0):
//!
//! ```text
//!  Authentication (open)  -> Authenticated       (entry expires after AUTH_TIMEOUT_MS)
//!  (Re)Association ok     -> NEW_STATION (associated, not authorized), response sent
//!                          -> Associating         (waits for the response's TX status)
//!  response acknowledged  -> message 1           -> Handshake
//!  message 4 valid        -> NEW_KEY (PTK), SET_STATION authorized -> Authorized
//!  deauth/kick            -> Leaving (deauth sent; DEL_STATION once it is acknowledged)
//! ```
//!
//! Also: class-2/3 frames from unknown stations get Deauthentication (reason 6/7, rate
//! limited), unhandled Action frames are returned, probe requests are answered, idle stations
//! are polled and then disassociated, low-ACK reports disconnect, the GTK is rekeyed on a timer
//! with the group key handshake, and a per-station backoff refuses authentication after
//! repeated failed handshakes (a guessed passphrase).

use crate::native::crypto::{Gtk, Pmk, Secret, TK_LEN};
use crate::native::frame::{self, Header};
use crate::native::handshake::{Authenticator, Failure, GroupKey, Keys, Ms, Outcome};
use crate::native::ie::{self, ApIes, Band};
use crate::native::{Mac, eapol};
use std::collections::BTreeMap;

/// An authenticated station that does not associate is forgotten after this.
pub const AUTH_TIMEOUT_MS: Ms = 5_000;
/// Waiting for the (re)association response's TX status; the handshake starts anyway after it.
pub const ASSOC_ACK_TIMEOUT_MS: Ms = 500;
/// Waiting for a Deauthentication's TX status before the station is removed from the kernel.
pub const LEAVE_TIMEOUT_MS: Ms = 1_000;
/// Waiting for the answer to an inactivity poll (NL80211_CMD_PROBE_CLIENT).
pub const PROBE_TIMEOUT_MS: Ms = 2_000;
/// The poll after a low-ACK report waits longer: it is buffered until a power-saving station
/// wakes (a phone in power save may sleep several beacon intervals).
pub const LOW_ACK_PROBE_TIMEOUT_MS: Ms = 10_000;
/// At most one reply per second to class 2/3 frames from one unknown sender.
pub const CLASS3_INTERVAL_MS: Ms = 1_000;
pub const MAX_AID: u16 = 2007;
/// Failed handshakes (with a wrong MIC) allowed before a station is refused for a while.
pub const BACKOFF_FREE: u32 = 2;
pub const BACKOFF_FIRST_MS: Ms = 10_000;
pub const BACKOFF_MAX_MS: Ms = 300_000;
/// A station's failure count is forgotten after this long without failures.
pub const BACKOFF_FORGET_MS: Ms = 600_000;
/// Bound on the backoff and class-3 tables (MAC cycling cannot grow them).
pub const MAX_TRACKED: usize = 256;
/// A rekey that cannot start yet (the previous one has not finished) is retried after this.
pub const REKEY_RETRY_MS: Ms = 60_000;

/// NL80211_CMD_NEW_STATION parameters for an associating station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaParams {
    pub mac: Mac,
    pub aid: u16,
    pub capability: u16,
    pub listen_interval: u16,
    /// Supported + extended supported rates as the station sent them.
    pub rates: Vec<u8>,
    pub ht_cap: Option<[u8; ie::HT_CAP_LEN]>,
    pub vht_cap: Option<[u8; ie::VHT_CAP_LEN]>,
    /// The station's WMM QoS Info (None: not a WMM station).
    pub wmm: Option<u8>,
}

/// What the BSS needs from the kernel (nl80211 on Linux, a recorder in tests).
pub trait Driver {
    /// Send a management frame. `no_ack`: no TX status and no retries (group-addressed or
    /// answers to broadcast probes). Otherwise returns the cookie its TX status will carry.
    fn send_mgmt(&mut self, frame: &[u8], no_ack: bool) -> Result<Option<u64>, String>;
    fn send_eapol(&mut self, sta: &Mac, pdu: &[u8]) -> Result<(), String>;
    /// NEW_STATION: associated, not authorized.
    fn add_station(&mut self, p: &StaParams) -> Result<(), String>;
    /// DEL_STATION (Ok if the kernel has no such station).
    fn remove_station(&mut self, sta: &Mac) -> Result<(), String>;
    fn set_authorized(&mut self, sta: &Mac, on: bool) -> Result<(), String>;
    fn install_ptk(&mut self, sta: &Mac, tk: &Secret<TK_LEN>) -> Result<(), String>;
    /// NEW_KEY for the group key `id` (1 or 2); with `default_tx` also SET_KEY default.
    fn install_gtk(&mut self, id: u8, gtk: &Gtk, default_tx: bool) -> Result<(), String>;
    /// The transmit sequence counter of group key `id` (zeros if unknown).
    fn gtk_rsc(&mut self, id: u8) -> [u8; 8];
    /// Poll an idle station (null frame); the cookie its status will carry.
    fn probe_client(&mut self, sta: &Mac) -> Result<Option<u64>, String>;
    fn random(&mut self, buf: &mut [u8]) -> Result<(), String>;
}

/// What happened, for the log and status.json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Connected(Mac),
    Disconnected { mac: Mac, why: String },
    Info(String),
    Warn(String),
    Debug(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaState {
    Authenticated,
    Associating,
    Handshake,
    Authorized,
    Leaving,
}

struct Sta {
    state: StaState,
    since: Ms,
    deadline: Option<Ms>,
    aid: u16,
    /// The kernel has a station entry for it.
    in_kernel: bool,
    auth: Option<Authenticator>,
    /// The TX status awaited (association response, deauthentication).
    cookie: Option<u64>,
    /// Inactivity poll: (cookie, deadline).
    probe: Option<(Option<u64>, Ms)>,
    /// The pending poll was sent after a low-ACK report (an unanswered one ends with reason 34).
    probe_low_ack: bool,
    /// Any EAPOL frame arrived from it during this association.
    eapol_rx: bool,
}

impl Sta {
    fn new(now: Ms) -> Sta {
        Sta {
            state: StaState::Authenticated,
            since: now,
            deadline: Some(now + AUTH_TIMEOUT_MS),
            aid: 0,
            in_kernel: false,
            auth: None,
            cookie: None,
            probe: None,
            probe_low_ack: false,
            eapol_rx: false,
        }
    }
}

struct Backoff {
    failures: u32,
    until: Ms,
    last: Ms,
}

/// The fixed configuration of one BSS.
pub struct BssConfig {
    pub own: Mac,
    pub ssid: Vec<u8>,
    pub band: Band,
    pub channel: u8,
    pub ies: ApIes,
    pub max_inactivity_ms: Ms,
    /// GTK rekey period (None: never).
    pub gtk_rekey_ms: Option<Ms>,
}

pub struct Bss {
    cfg: BssConfig,
    pmk: Pmk,
    /// Entries (authenticated or associated) this BSS may hold; the caller keeps the sum over
    /// all BSSes of the radio within the radio's station limit.
    pub limit: usize,
    stas: BTreeMap<Mac, Sta>,
    /// GTKs by key id (index 0 = id 1).
    gtks: [Option<Gtk>; 2],
    /// The key id stations are given (the new one during a rekey).
    gtk_id: u8,
    /// The key id the kernel transmits group frames with.
    tx_gtk_id: u8,
    rekey_at: Option<Ms>,
    backoff: BTreeMap<Mac, Backoff>,
    class3: BTreeMap<Mac, Ms>,
    events: Vec<Event>,
    /// Handshakes completed since start.
    pub completed: u64,
    /// Handshakes that timed out without a single EAPOL frame from the station: if the EAPOL
    /// path does not work on this radio, this is all there is.
    pub silent_failures: u32,
}

fn mac_str(m: &Mac) -> String {
    nl80211::mac_string(m)
}

const OFDM_RATES: [u8; 8] = [12, 18, 24, 36, 48, 72, 96, 108];

impl Bss {
    pub fn new(cfg: BssConfig, pmk: Pmk, limit: usize) -> Bss {
        Bss {
            cfg,
            pmk,
            limit,
            stas: BTreeMap::new(),
            gtks: [None, None],
            gtk_id: 1,
            tx_gtk_id: 1,
            rekey_at: None,
            backoff: BTreeMap::new(),
            class3: BTreeMap::new(),
            events: Vec::new(),
            completed: 0,
            silent_failures: 0,
        }
    }

    #[cfg(test)]
    pub fn ies(&self) -> &ApIes {
        &self.cfg.ies
    }

    /// Create the first GTK (key id 1) and install it as the default group key; call right
    /// after START_AP.
    pub fn start(&mut self, now: Ms, drv: &mut dyn Driver) -> Result<(), String> {
        let gtk = random_key(drv)?;
        drv.install_gtk(1, &gtk, true)
            .map_err(|e| format!("installing the group key: {e}"))?;
        self.gtks = [Some(gtk), None];
        self.gtk_id = 1;
        self.tx_gtk_id = 1;
        self.rekey_at = self.cfg.gtk_rekey_ms.map(|p| now + p);
        Ok(())
    }

    /// The events since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Stations that completed the handshake.
    pub fn authorized(&self) -> Vec<Mac> {
        self.stas
            .iter()
            .filter(|(_, s)| s.state == StaState::Authorized)
            .map(|(m, _)| *m)
            .collect()
    }

    pub fn station_count(&self) -> usize {
        self.stas.len()
    }

    #[cfg(test)]
    pub fn state_of(&self, mac: &Mac) -> Option<StaState> {
        self.stas.get(mac).map(|s| s.state)
    }

    /// The earliest time `on_timer` has something to do.
    pub fn next_deadline(&self) -> Option<Ms> {
        self.stas
            .values()
            .flat_map(|s| [s.deadline, s.probe.map(|p| p.1)])
            .flatten()
            .chain(self.rekey_at)
            .min()
    }

    fn debug(&mut self, s: String) {
        self.events.push(Event::Debug(s));
    }

    // -----------------------------------------------------------------------------------------
    // Management frames

    /// A management frame received for this BSS (NL80211_CMD_FRAME).
    pub fn on_frame(&mut self, now: Ms, frame: &[u8], drv: &mut dyn Driver) {
        let Some((h, body)) = frame::split(frame) else {
            return;
        };
        if frame::is_multicast(&h.sa) {
            return;
        }
        if h.fc == frame::FC_PROBE_REQ {
            self.on_probe_req(&h, body, drv);
            return;
        }
        if h.bssid != self.cfg.own || h.da != self.cfg.own {
            return;
        }
        match h.fc {
            frame::FC_AUTH => self.on_auth(now, &h, body, drv),
            frame::FC_ASSOC_REQ => self.on_assoc(now, &h, body, false, drv),
            frame::FC_REASSOC_REQ => self.on_assoc(now, &h, body, true, drv),
            frame::FC_DEAUTH => self.on_leave(now, &h, body, false, drv),
            frame::FC_DISASSOC => self.on_leave(now, &h, body, true, drv),
            frame::FC_ACTION => {
                if let Some(r) = frame::return_action(frame, &self.cfg.own) {
                    let _ = drv.send_mgmt(&r, false);
                }
            }
            _ => {}
        }
        self.finish_rekey(drv);
    }

    fn on_probe_req(&mut self, h: &Header, body: &[u8], drv: &mut dyn Driver) {
        if h.bssid != frame::BROADCAST && h.bssid != self.cfg.own {
            return;
        }
        if !frame::probe_wants(body, &self.cfg.ssid, self.cfg.channel) {
            return;
        }
        let r = frame::probe_resp(&self.cfg.ies.probe_resp, &h.sa);
        // like hostapd: no ACK wait for answers to broadcast probes
        if let Err(e) = drv.send_mgmt(&r, frame::is_multicast(&h.da)) {
            self.debug(format!("probe response to {}: {e}", mac_str(&h.sa)));
        }
    }

    fn send_auth(&mut self, sta: &Mac, alg: u16, seq: u16, status: u16, drv: &mut dyn Driver) {
        let f = frame::auth(&self.cfg.own, sta, alg, seq, status);
        if let Err(e) = drv.send_mgmt(&f, false) {
            self.debug(format!("authentication response to {}: {e}", mac_str(sta)));
        }
    }

    fn blocked(&self, now: Ms, mac: &Mac) -> bool {
        self.backoff.get(mac).is_some_and(|b| now < b.until)
    }

    /// Make room for one more entry: evict the oldest station that only authenticated.
    fn make_room(&mut self) -> bool {
        if self.stas.len() < self.limit {
            return true;
        }
        let oldest = self
            .stas
            .iter()
            .filter(|(_, s)| s.state == StaState::Authenticated)
            .min_by_key(|(_, s)| s.since)
            .map(|(m, _)| *m);
        match oldest {
            Some(m) => {
                self.stas.remove(&m);
                self.debug(format!("{}: forgotten to make room", mac_str(&m)));
                true
            }
            None => false,
        }
    }

    fn on_auth(&mut self, now: Ms, h: &Header, body: &[u8], drv: &mut dyn Driver) {
        let Some(a) = frame::parse_auth(body) else {
            return;
        };
        let sta = h.sa;
        let reply_seq = a.seq.wrapping_add(1);
        if a.alg != frame::AUTH_OPEN {
            self.send_auth(&sta, a.alg, reply_seq, ie::ST_UNSUPPORTED_AUTH_ALG, drv);
            return;
        }
        if a.seq != 1 {
            self.send_auth(&sta, a.alg, reply_seq, ie::ST_UNKNOWN_AUTH_TRANSACTION, drv);
            return;
        }
        if self.blocked(now, &sta) {
            self.debug(format!(
                "{}: authentication refused (backoff after failed handshakes)",
                mac_str(&sta)
            ));
            self.send_auth(&sta, a.alg, reply_seq, ie::ST_UNSPECIFIED, drv);
            return;
        }
        match self.stas.get(&sta).map(|s| s.state) {
            Some(StaState::Authenticated) => {}
            Some(StaState::Leaving) => {
                self.finalize(&sta, drv);
                self.stas.insert(sta, Sta::new(now));
            }
            Some(_) => self.drop_association(now, &sta, "authenticated again", drv),
            None => {
                if !self.make_room() {
                    self.debug(format!(
                        "{}: authentication refused: BSS full",
                        mac_str(&sta)
                    ));
                    self.send_auth(&sta, a.alg, reply_seq, ie::ST_AP_FULL, drv);
                    return;
                }
                self.stas.insert(sta, Sta::new(now));
            }
        }
        if let Some(s) = self.stas.get_mut(&sta) {
            s.deadline = Some(now + AUTH_TIMEOUT_MS);
            s.since = now;
        }
        self.send_auth(&sta, a.alg, reply_seq, ie::ST_SUCCESS, drv);
    }

    /// Back to "authenticated only": the kernel entry goes, the station may associate again.
    fn drop_association(&mut self, now: Ms, mac: &Mac, why: &str, drv: &mut dyn Driver) {
        let Some(s) = self.stas.get_mut(mac) else {
            return;
        };
        let was_authorized = s.state == StaState::Authorized;
        let in_kernel = s.in_kernel;
        *s = Sta {
            since: s.since,
            ..Sta::new(now)
        };
        if in_kernel {
            if let Err(e) = drv.remove_station(mac) {
                self.debug(format!("{}: removing the station: {e}", mac_str(mac)));
            }
        }
        if was_authorized {
            self.events.push(Event::Disconnected {
                mac: *mac,
                why: why.to_string(),
            });
        }
    }

    fn check_assoc(&self, p: &ie::Parsed) -> u16 {
        if p.ssid.as_deref() != Some(&self.cfg.ssid[..]) {
            return ie::ST_UNSPECIFIED;
        }
        if p.rates.is_empty() {
            return ie::ST_UNSPECIFIED;
        }
        let has = |rate: u8| p.rates.iter().any(|r| r & 0x7f == rate);
        if !self.cfg.ies.basic_rates.iter().all(|b| has(*b)) {
            return ie::ST_RATES;
        }
        if self.cfg.band == Band::G2_4 && !OFDM_RATES.iter().any(|r| has(*r)) {
            return ie::ST_RATES; // 802.11b-only stations are not served (no ERP protection)
        }
        match &p.rsne {
            None => ie::ST_INVALID_IE,
            Some(r) => match ie::check_station_rsn(r) {
                Ok(()) => ie::ST_SUCCESS,
                Err(st) => st,
            },
        }
    }

    fn alloc_aid(&self) -> Option<u16> {
        (1..=MAX_AID).find(|a| !self.stas.values().any(|s| s.aid == *a))
    }

    fn refuse_assoc(&mut self, sta: &Mac, reassoc: bool, status: u16, drv: &mut dyn Driver) {
        let rates_ie = self.cfg.ies.assoc_resp_ies[..]
            .get(..2 + usize::from(*self.cfg.ies.assoc_resp_ies.get(1).unwrap_or(&0)))
            .unwrap_or(&[])
            .to_vec();
        let f = frame::assoc_resp(
            &self.cfg.own,
            sta,
            reassoc,
            self.cfg.ies.capab,
            status,
            0,
            &rates_ie,
        );
        let _ = drv.send_mgmt(&f, false);
        self.events.push(Event::Info(format!(
            "{}: {} refused (status {status})",
            mac_str(sta),
            if reassoc {
                "reassociation"
            } else {
                "association"
            }
        )));
    }

    fn on_assoc(&mut self, now: Ms, h: &Header, body: &[u8], reassoc: bool, drv: &mut dyn Driver) {
        let sta = h.sa;
        let Some(state) = self.stas.get(&sta).map(|s| s.state) else {
            // a class 2 frame from a station that has not authenticated
            let f = frame::deauth(
                &self.cfg.own,
                &sta,
                frame::REASON_CLASS2_FROM_NONAUTH,
                false,
            );
            let _ = drv.send_mgmt(&f, false);
            return;
        };
        if state == StaState::Leaving {
            return;
        }
        let Some(req) = frame::parse_assoc_req(body, reassoc) else {
            return;
        };
        let p = ie::parse(req.ies);
        if state != StaState::Authenticated {
            // the station starts over: whatever it had with us is gone
            self.drop_association(now, &sta, "reassociated", drv);
        }
        let status = self.check_assoc(&p);
        if status != ie::ST_SUCCESS {
            self.refuse_assoc(&sta, reassoc, status, drv);
            return;
        }
        let Some(aid) = self.alloc_aid() else {
            self.refuse_assoc(&sta, reassoc, ie::ST_AP_FULL, drv);
            return;
        };
        let params = StaParams {
            mac: sta,
            aid,
            capability: req.capab,
            listen_interval: req.listen_interval,
            rates: p.rates.clone(),
            ht_cap: p.ht_cap.filter(|_| self.cfg.ies.ht),
            vht_cap: p.vht_cap.filter(|_| self.cfg.ies.vht),
            wmm: p.wmm_qos_info,
        };
        if let Err(e) = drv.add_station(&params) {
            self.events.push(Event::Warn(format!(
                "{}: adding the station: {e}",
                mac_str(&sta)
            )));
            self.refuse_assoc(&sta, reassoc, ie::ST_AP_FULL, drv);
            return;
        }
        let mut ies = self.cfg.ies.assoc_resp_ies.clone();
        if p.wmm_qos_info.is_some() {
            ies.extend_from_slice(&self.cfg.ies.wmm);
        }
        let f = frame::assoc_resp(
            &self.cfg.own,
            &sta,
            reassoc,
            self.cfg.ies.capab,
            ie::ST_SUCCESS,
            aid,
            &ies,
        );
        let cookie = match drv.send_mgmt(&f, false) {
            Ok(c) => c,
            Err(e) => {
                let _ = drv.remove_station(&sta);
                self.events.push(Event::Warn(format!(
                    "{}: sending the association response: {e}",
                    mac_str(&sta)
                )));
                return;
            }
        };
        let mut anonce = [0u8; 32];
        if let Err(e) = drv.random(&mut anonce) {
            let _ = drv.remove_station(&sta);
            self.events.push(Event::Warn(e));
            return;
        }
        let rsne = p.rsne.clone().unwrap_or_default();
        let own = self.cfg.own;
        if let Some(s) = self.stas.get_mut(&sta) {
            s.state = StaState::Associating;
            s.aid = aid;
            s.in_kernel = true;
            s.cookie = cookie;
            s.deadline = Some(now + ASSOC_ACK_TIMEOUT_MS);
            s.auth = Some(Authenticator::new(own, sta, rsne, anonce));
        }
        self.debug(format!(
            "{}: {} with AID {aid} ({}{}{})",
            mac_str(&sta),
            if reassoc {
                "reassociated"
            } else {
                "associated"
            },
            if params.ht_cap.is_some() {
                "HT"
            } else {
                "legacy"
            },
            if params.vht_cap.is_some() { "+VHT" } else { "" },
            if params.wmm.is_some() { ", WMM" } else { "" },
        ));
    }

    fn start_handshake(&mut self, now: Ms, mac: &Mac, drv: &mut dyn Driver) {
        let Some(s) = self.stas.get_mut(mac) else {
            return;
        };
        let Some(auth) = s.auth.as_mut() else {
            return;
        };
        let m1 = auth.start(now);
        s.state = StaState::Handshake;
        s.cookie = None;
        s.deadline = auth.deadline();
        if let Err(e) = drv.send_eapol(mac, &m1) {
            self.debug(format!("{}: EAPOL message 1: {e}", mac_str(mac)));
        }
    }

    /// A station's Deauthentication or Disassociation.
    fn on_leave(&mut self, now: Ms, h: &Header, body: &[u8], disassoc: bool, drv: &mut dyn Driver) {
        let sta = h.sa;
        let Some(state) = self.stas.get(&sta).map(|s| s.state) else {
            return;
        };
        let reason = frame::reason(body).unwrap_or(0);
        let why = format!(
            "station {} (reason {reason})",
            if disassoc { "disassociated" } else { "left" }
        );
        if state == StaState::Leaving {
            self.finalize(&sta, drv);
            return;
        }
        self.drop_association(now, &sta, &why, drv);
        if !disassoc {
            self.stas.remove(&sta);
        }
    }

    /// Kernel report of class 3 frames from a station it does not know
    /// (NL80211_CMD_UNEXPECTED_FRAME): tell the sender it is not associated.
    pub fn on_unexpected(&mut self, now: Ms, src: &Mac, drv: &mut dyn Driver) {
        if frame::is_multicast(src) {
            return;
        }
        if self
            .class3
            .get(src)
            .is_some_and(|t| now < t + CLASS3_INTERVAL_MS)
        {
            return;
        }
        bounded_insert(&mut self.class3, *src, now, |t| *t);
        let disassoc = match self.stas.get(src).map(|s| s.state) {
            None => false,
            Some(StaState::Authenticated) => true,
            Some(_) => return, // the kernel knows it; nothing to say
        };
        let f = frame::deauth(
            &self.cfg.own,
            src,
            frame::REASON_CLASS3_FROM_NONASSOC,
            disassoc,
        );
        let _ = drv.send_mgmt(&f, false);
        self.debug(format!(
            "{}: data from a station that is not associated: {}",
            mac_str(src),
            if disassoc {
                "disassociated"
            } else {
                "deauthenticated"
            }
        ));
    }

    /// Kick a station: unauthorize it, send Deauthentication (or Disassociation), and remove it
    /// from the kernel once the frame is acknowledged (or after LEAVE_TIMEOUT_MS).
    pub fn kick(&mut self, now: Ms, mac: &Mac, reason: u16, disassoc: bool, drv: &mut dyn Driver) {
        let Some(s) = self.stas.get_mut(mac) else {
            return;
        };
        if s.state == StaState::Leaving {
            return;
        }
        let was_authorized = s.state == StaState::Authorized;
        let in_kernel = s.in_kernel;
        if was_authorized {
            let _ = drv.set_authorized(mac, false);
        }
        let f = frame::deauth(&self.cfg.own, mac, reason, disassoc);
        let cookie = drv.send_mgmt(&f, false).ok().flatten();
        if let Some(s) = self.stas.get_mut(mac) {
            s.state = StaState::Leaving;
            s.auth = None;
            s.probe = None;
            s.cookie = cookie;
            s.deadline = Some(now + LEAVE_TIMEOUT_MS);
        }
        if !in_kernel {
            self.stas.remove(mac);
        }
        if was_authorized {
            self.events.push(Event::Disconnected {
                mac: *mac,
                why: format!(
                    "{} by the AP (reason {reason})",
                    if disassoc {
                        "disassociated"
                    } else {
                        "deauthenticated"
                    }
                ),
            });
        }
    }

    /// Remove a leaving station for good.
    fn finalize(&mut self, mac: &Mac, drv: &mut dyn Driver) {
        if let Some(s) = self.stas.remove(mac) {
            if s.in_kernel {
                if let Err(e) = drv.remove_station(mac) {
                    self.debug(format!("{}: removing the station: {e}", mac_str(mac)));
                }
            }
        }
    }

    /// TX status of a management frame (NL80211_CMD_FRAME_TX_STATUS).
    pub fn on_tx_status(&mut self, now: Ms, cookie: u64, acked: bool, drv: &mut dyn Driver) {
        let Some((mac, state)) = self
            .stas
            .iter()
            .find(|(_, s)| s.cookie == Some(cookie))
            .map(|(m, s)| (*m, s.state))
        else {
            return;
        };
        match state {
            StaState::Associating if acked => self.start_handshake(now, &mac, drv),
            StaState::Associating => {
                self.debug(format!(
                    "{}: did not acknowledge the association response",
                    mac_str(&mac)
                ));
                self.drop_association(now, &mac, "no ACK", drv);
            }
            StaState::Leaving => self.finalize(&mac, drv),
            _ => {}
        }
        self.finish_rekey(drv);
    }

    // -----------------------------------------------------------------------------------------
    // EAPOL

    /// An EAPOL PDU from a station (control port frame or packet socket).
    pub fn on_eapol(&mut self, now: Ms, src: &Mac, pdu: &[u8], drv: &mut dyn Driver) {
        let Some(state) = self.stas.get(src).map(|s| s.state) else {
            self.debug(format!("{}: EAPOL from an unknown station", mac_str(src)));
            return;
        };
        if !matches!(state, StaState::Handshake | StaState::Authorized) {
            self.debug(format!(
                "{}: EAPOL in state {state:?} dropped",
                mac_str(src)
            ));
            return;
        }
        let rsc = drv.gtk_rsc(self.gtk_id);
        let Some(gtk) = self.gtks[usize::from(self.gtk_id - 1)].as_ref() else {
            return;
        };
        let keys = Keys {
            pmk: &self.pmk,
            ap_rsne: &self.cfg.ies.rsne,
            gtk: GroupKey {
                id: self.gtk_id,
                key: gtk,
                rsc,
            },
        };
        let Some(s) = self.stas.get_mut(src) else {
            return;
        };
        s.eapol_rx = true;
        let Some(auth) = s.auth.as_mut() else {
            return;
        };
        let outcome = match eapol::packet_type(pdu) {
            Some(eapol::TYPE_START) => auth.on_start(now),
            Some(eapol::TYPE_KEY) => auth.on_eapol(now, pdu, &keys),
            Some(t) => {
                self.debug(format!("{}: EAPOL packet type {t} ignored", mac_str(src)));
                return;
            }
            None => return,
        };
        self.apply(now, src, outcome, drv);
        self.finish_rekey(drv);
    }

    fn apply(&mut self, now: Ms, mac: &Mac, outcome: Outcome, drv: &mut dyn Driver) {
        match outcome {
            Outcome::Nothing => {}
            Outcome::Send(f) => {
                if let Err(e) = drv.send_eapol(mac, &f) {
                    self.debug(format!("{}: EAPOL send: {e}", mac_str(mac)));
                }
            }
            Outcome::Ignored(why) => self.debug(format!("{}: EAPOL dropped: {why}", mac_str(mac))),
            Outcome::Complete(tk) => {
                if let Err(e) = drv.install_ptk(mac, &tk) {
                    self.events.push(Event::Warn(format!(
                        "{}: installing the PTK: {e}",
                        mac_str(mac)
                    )));
                    self.kick(now, mac, frame::REASON_UNSPECIFIED, false, drv);
                    return;
                }
                if let Err(e) = drv.set_authorized(mac, true) {
                    self.events
                        .push(Event::Warn(format!("{}: authorizing: {e}", mac_str(mac))));
                    self.kick(now, mac, frame::REASON_UNSPECIFIED, false, drv);
                    return;
                }
                self.backoff.remove(mac);
                self.completed += 1;
                let gtk_id = self.gtk_id;
                let stale = if let Some(s) = self.stas.get_mut(mac) {
                    s.state = StaState::Authorized;
                    s.since = now;
                    s.auth.as_ref().is_some_and(|a| a.gtk_id() != Some(gtk_id))
                } else {
                    false
                };
                self.events.push(Event::Connected(*mac));
                if stale {
                    // a rekey started after its message 3: give it the new GTK now
                    self.start_group(now, mac, drv);
                }
            }
            Outcome::GroupDone => self.debug(format!("{}: group key updated", mac_str(mac))),
            Outcome::Failed(f) => {
                if f.suspicious() {
                    self.note_failure(now, mac);
                }
                if matches!(f, Failure::Timeout { .. })
                    && self.stas.get(mac).is_some_and(|s| !s.eapol_rx)
                {
                    self.silent_failures += 1;
                }
                self.events.push(Event::Info(format!(
                    "{}: handshake failed: {f:?}{}",
                    mac_str(mac),
                    if f.suspicious() {
                        " (wrong passphrase?)"
                    } else {
                        ""
                    }
                )));
                self.kick(now, mac, f.reason(), false, drv);
                return;
            }
        }
        if let Some(s) = self.stas.get_mut(mac) {
            if let Some(a) = s.auth.as_ref() {
                s.deadline = a.deadline();
            }
        }
    }

    fn note_failure(&mut self, now: Ms, mac: &Mac) {
        if !self.backoff.contains_key(mac) && self.backoff.len() >= MAX_TRACKED {
            if let Some(old) = self
                .backoff
                .iter()
                .min_by_key(|(_, b)| b.last)
                .map(|(m, _)| *m)
            {
                self.backoff.remove(&old);
            }
        }
        let b = self.backoff.entry(*mac).or_insert(Backoff {
            failures: 0,
            until: 0,
            last: now,
        });
        b.failures += 1;
        b.last = now;
        if b.failures > BACKOFF_FREE {
            let shift = (b.failures - BACKOFF_FREE - 1).min(16);
            let d = (BACKOFF_FIRST_MS << shift).min(BACKOFF_MAX_MS);
            b.until = now + d;
            let n = b.failures;
            self.events.push(Event::Info(format!(
                "{}: refusing it for {} s after {n} failed handshakes",
                mac_str(mac),
                d / 1000
            )));
        }
    }

    fn start_group(&mut self, now: Ms, mac: &Mac, drv: &mut dyn Driver) {
        let id = self.gtk_id;
        let Some(key) = self.gtks[usize::from(id - 1)].as_ref() else {
            return;
        };
        let g = GroupKey {
            id,
            key,
            rsc: [0; 8],
        };
        let Some(s) = self.stas.get_mut(mac) else {
            return;
        };
        let Some(f) = s.auth.as_mut().and_then(|a| a.start_group(now, &g)) else {
            return;
        };
        s.deadline = s.auth.as_ref().and_then(|a| a.deadline());
        if let Err(e) = drv.send_eapol(mac, &f) {
            self.debug(format!("{}: group message 1: {e}", mac_str(mac)));
        }
    }

    /// Start a GTK rekey: a new key at the other index goes to every authorized station with
    /// the group key handshake; the kernel switches to it once they all have it (hostapd's
    /// order), see `finish_rekey`.
    pub fn rekey(&mut self, now: Ms, drv: &mut dyn Driver) {
        if self.gtk_id != self.tx_gtk_id {
            self.rekey_at = Some(now + REKEY_RETRY_MS);
            return;
        }
        let new_id = 3 - self.tx_gtk_id;
        let key = match random_key(drv) {
            Ok(k) => k,
            Err(e) => {
                self.events.push(Event::Warn(e));
                self.rekey_at = Some(now + REKEY_RETRY_MS);
                return;
            }
        };
        self.gtks[usize::from(new_id - 1)] = Some(key);
        self.gtk_id = new_id;
        self.rekey_at = self.cfg.gtk_rekey_ms.map(|p| now + p);
        for mac in self.authorized() {
            self.start_group(now, &mac, drv);
        }
        self.events.push(Event::Info(format!(
            "group key rekey to key id {new_id} ({} station(s))",
            self.authorized().len()
        )));
        self.finish_rekey(drv);
    }

    /// Once no authorized station still waits for the new GTK, make it the transmit key.
    fn finish_rekey(&mut self, drv: &mut dyn Driver) {
        if self.gtk_id == self.tx_gtk_id {
            return;
        }
        let pending = self.stas.values().any(|s| {
            s.state == StaState::Authorized
                && s.auth.as_ref().is_some_and(|a| a.in_group_handshake())
        });
        if pending {
            return;
        }
        let id = self.gtk_id;
        let Some(key) = self.gtks[usize::from(id - 1)].as_ref() else {
            return;
        };
        match drv.install_gtk(id, key, true) {
            Ok(()) => {
                self.tx_gtk_id = id;
                self.events
                    .push(Event::Info(format!("group key id {id} in use")));
            }
            Err(e) => self
                .events
                .push(Event::Warn(format!("installing group key {id}: {e}"))),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Kernel reports and timers

    /// mac80211 or the firmware reports unacknowledged frames to a station
    /// (NL80211_CMD_NOTIFY_CQM, packet loss). Power-saving phones trigger it while they are
    /// fine: on the board (2026-12-15) the firmware reported "lost 10 frames" about a minute
    /// after every association of a phone 1 m away, and kicking at once (hostapd's
    /// disassoc_low_ack) threw it off again and again. So the station is polled first (a null
    /// frame, buffered until a sleeping station wakes) and disassociated with reason 34 only
    /// when the poll is not acknowledged within LOW_ACK_PROBE_TIMEOUT_MS. During the handshake
    /// the report is ignored: the handshake's own timers end a station that is gone.
    pub fn on_low_ack(&mut self, now: Ms, mac: &Mac, drv: &mut dyn Driver) {
        match self.stas.get(mac) {
            Some(s) if s.state == StaState::Authorized && s.probe.is_none() => {}
            _ => return,
        }
        match drv.probe_client(mac) {
            Ok(cookie) => {
                if let Some(s) = self.stas.get_mut(mac) {
                    s.probe = Some((cookie, now + LOW_ACK_PROBE_TIMEOUT_MS));
                    s.probe_low_ack = true;
                }
                self.debug(format!("{}: frames lost, polling it", mac_str(mac)));
            }
            Err(e) => {
                self.debug(format!("{}: poll failed ({e})", mac_str(mac)));
                self.kick(now, mac, frame::REASON_LOW_ACK, false, drv);
                self.finish_rekey(drv);
            }
        }
    }

    /// A station's inactive time from the kernel's station dump: poll it after
    /// `max_inactivity_ms`, disassociate it if the poll is not acknowledged.
    pub fn on_inactive(&mut self, now: Ms, mac: &Mac, inactive_ms: u32, drv: &mut dyn Driver) {
        let max = self.cfg.max_inactivity_ms;
        let Some(s) = self.stas.get_mut(mac) else {
            return;
        };
        if s.state != StaState::Authorized {
            return;
        }
        if Ms::from(inactive_ms) < max {
            // it sent something recently: alive (this also ends a pending low-ACK poll)
            s.probe = None;
            s.probe_low_ack = false;
            return;
        }
        if s.probe.is_some() {
            return;
        }
        match drv.probe_client(mac) {
            Ok(cookie) => {
                if let Some(s) = self.stas.get_mut(mac) {
                    s.probe = Some((cookie, now + PROBE_TIMEOUT_MS));
                }
                self.debug(format!(
                    "{}: idle for {} s, polling it",
                    mac_str(mac),
                    inactive_ms / 1000
                ));
            }
            Err(e) => {
                self.debug(format!("{}: poll failed ({e})", mac_str(mac)));
                self.kick(now, mac, frame::REASON_INACTIVITY, true, drv);
            }
        }
    }

    /// The answer to an inactivity poll (NL80211_CMD_PROBE_CLIENT event).
    pub fn on_probe_status(
        &mut self,
        now: Ms,
        mac: &Mac,
        cookie: u64,
        acked: bool,
        drv: &mut dyn Driver,
    ) {
        let Some(s) = self.stas.get_mut(mac) else {
            return;
        };
        match s.probe {
            Some((Some(c), _)) if c == cookie => {}
            _ => return,
        }
        s.probe = None;
        let low_ack = std::mem::take(&mut s.probe_low_ack);
        if !acked {
            if low_ack {
                self.debug(format!("{}: the poll after lost frames was not acknowledged", mac_str(mac)));
                self.kick(now, mac, frame::REASON_LOW_ACK, false, drv);
            } else {
                self.kick(now, mac, frame::REASON_INACTIVITY, true, drv);
            }
            self.finish_rekey(drv);
        } else if low_ack {
            self.debug(format!("{}: answered the poll after lost frames: kept", mac_str(mac)));
        }
    }

    pub fn on_timer(&mut self, now: Ms, drv: &mut dyn Driver) {
        let due: Vec<(Mac, StaState)> = self
            .stas
            .iter()
            .filter(|(_, s)| s.deadline.is_some_and(|d| now >= d))
            .map(|(m, s)| (*m, s.state))
            .collect();
        for (mac, state) in due {
            match state {
                StaState::Authenticated => {
                    self.stas.remove(&mac);
                    self.debug(format!("{}: did not associate; forgotten", mac_str(&mac)));
                }
                StaState::Associating => {
                    // no TX status in time: the response most likely went out
                    self.start_handshake(now, &mac, drv);
                }
                StaState::Handshake | StaState::Authorized => {
                    let outcome = match self.stas.get_mut(&mac).and_then(|s| s.auth.as_mut()) {
                        Some(a) => a.on_timer(now),
                        None => Outcome::Nothing,
                    };
                    self.apply(now, &mac, outcome, drv);
                }
                StaState::Leaving => self.finalize(&mac, drv),
            }
        }
        let polls: Vec<(Mac, bool)> = self
            .stas
            .iter()
            .filter(|(_, s)| s.probe.is_some_and(|(_, d)| now >= d))
            .map(|(m, s)| (*m, s.probe_low_ack))
            .collect();
        for (mac, low_ack) in polls {
            self.debug(format!("{}: no answer to the poll", mac_str(&mac)));
            if low_ack {
                self.kick(now, &mac, frame::REASON_LOW_ACK, false, drv);
            } else {
                self.kick(now, &mac, frame::REASON_INACTIVITY, true, drv);
            }
        }
        if self.rekey_at.is_some_and(|t| now >= t) {
            self.rekey(now, drv);
        }
        self.backoff
            .retain(|_, b| now < b.until || now < b.last + BACKOFF_FORGET_MS);
        self.class3.retain(|_, t| now < *t + CLASS3_INTERVAL_MS);
        self.finish_rekey(drv);
    }

    /// Stopping: tell every station (broadcast Deauthentication, reason 3) and forget them; the
    /// kernel drops its entries with STOP_AP.
    pub fn shutdown(&mut self, drv: &mut dyn Driver) {
        let f = frame::deauth(
            &self.cfg.own,
            &frame::BROADCAST,
            frame::REASON_LEAVING,
            false,
        );
        let _ = drv.send_mgmt(&f, true);
        for mac in self.authorized() {
            self.events.push(Event::Disconnected {
                mac,
                why: "AP stopping".into(),
            });
        }
        self.stas.clear();
    }
}

fn random_key(drv: &mut dyn Driver) -> Result<Gtk, String> {
    let mut k = [0u8; 16];
    drv.random(&mut k)?;
    let key = Secret::new(k);
    k.fill(0);
    Ok(key)
}

/// Insert into a table bounded at MAX_TRACKED entries, evicting the oldest by `age`.
fn bounded_insert<V>(map: &mut BTreeMap<Mac, V>, k: Mac, v: V, age: impl Fn(&V) -> Ms) {
    if !map.contains_key(&k) && map.len() >= MAX_TRACKED {
        if let Some(old) = map.iter().min_by_key(|(_, v)| age(v)).map(|(m, _)| *m) {
            map.remove(&old);
        }
    }
    map.insert(k, v);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::crypto::pmk_from_passphrase;
    use crate::native::eapol::KeyFrame;
    use crate::native::handshake::supplicant::Supplicant;
    use crate::native::handshake::{MAX_SENDS, RETRY_MS};
    use crate::native::ie::{ApParams, HtHw, VhtHw};
    use crate::native::testutil::*;

    const AP: Mac = [0x14, 0xb5, 0xcd, 0xe4, 0x19, 0x0b];
    const STA: Mac = [0x7c, 0x64, 0x56, 0x8a, 0xd6, 0x7c];
    const STA2: Mac = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Mgmt(Vec<u8>, bool),
        Eapol(Mac, Vec<u8>),
        Add(StaParams),
        Remove(Mac),
        Authorized(Mac, bool),
        Ptk(Mac, [u8; 16]),
        Gtk(u8, [u8; 16], bool),
        Probe(Mac),
    }

    #[derive(Default)]
    struct Mock {
        calls: Vec<Call>,
        cookie: u64,
        rng: u8,
        fail_add: bool,
    }

    impl Mock {
        fn take(&mut self) -> Vec<Call> {
            std::mem::take(&mut self.calls)
        }
        fn mgmt(&self) -> Vec<Vec<u8>> {
            self.calls
                .iter()
                .filter_map(|c| match c {
                    Call::Mgmt(f, _) => Some(f.clone()),
                    _ => None,
                })
                .collect()
        }
        fn eapol(&self) -> Vec<Vec<u8>> {
            self.calls
                .iter()
                .filter_map(|c| match c {
                    Call::Eapol(_, f) => Some(f.clone()),
                    _ => None,
                })
                .collect()
        }
        fn last_eapol(&self) -> Vec<u8> {
            self.eapol().pop().expect("an EAPOL frame")
        }
    }

    impl Driver for Mock {
        fn send_mgmt(&mut self, frame: &[u8], no_ack: bool) -> Result<Option<u64>, String> {
            self.calls.push(Call::Mgmt(frame.to_vec(), no_ack));
            self.cookie += 1;
            Ok((!no_ack).then_some(self.cookie))
        }
        fn send_eapol(&mut self, sta: &Mac, pdu: &[u8]) -> Result<(), String> {
            self.calls.push(Call::Eapol(*sta, pdu.to_vec()));
            Ok(())
        }
        fn add_station(&mut self, p: &StaParams) -> Result<(), String> {
            if self.fail_add {
                return Err("EBUSY".into());
            }
            self.calls.push(Call::Add(p.clone()));
            Ok(())
        }
        fn remove_station(&mut self, sta: &Mac) -> Result<(), String> {
            self.calls.push(Call::Remove(*sta));
            Ok(())
        }
        fn set_authorized(&mut self, sta: &Mac, on: bool) -> Result<(), String> {
            self.calls.push(Call::Authorized(*sta, on));
            Ok(())
        }
        fn install_ptk(&mut self, sta: &Mac, tk: &Secret<TK_LEN>) -> Result<(), String> {
            self.calls.push(Call::Ptk(*sta, *tk.bytes()));
            Ok(())
        }
        fn install_gtk(&mut self, id: u8, gtk: &Gtk, default_tx: bool) -> Result<(), String> {
            self.calls.push(Call::Gtk(id, *gtk.bytes(), default_tx));
            Ok(())
        }
        fn gtk_rsc(&mut self, _id: u8) -> [u8; 8] {
            [0; 8]
        }
        fn probe_client(&mut self, sta: &Mac) -> Result<Option<u64>, String> {
            self.calls.push(Call::Probe(*sta));
            self.cookie += 1;
            Ok(Some(self.cookie))
        }
        fn random(&mut self, buf: &mut [u8]) -> Result<(), String> {
            self.rng = self.rng.wrapping_add(1);
            buf.fill(self.rng);
            Ok(())
        }
    }

    const PASS: &[u8] = b"correct horse";

    fn bss_on(band: Band, limit: usize) -> (Bss, Mock) {
        let (channel, freq, width, ht40, center, vht) = match band {
            Band::G5 => (36, 5180, 80, 1, Some(5210), true),
            Band::G2_4 => (6, 2437, 20, 0, None, false),
        };
        let p = ApParams {
            own: AP,
            ssid: b"Smile)".to_vec(),
            band,
            channel,
            freq,
            width,
            ht40,
            center_freq: center,
            country: *b"IN",
            channels: vec![(channel, 20)],
            ht: Some(HtHw {
                cap: 0x19ef,
                ampdu_factor: 3,
                ampdu_density: 6,
                mcs: [0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0],
            }),
            vht: vht.then_some(VhtHw {
                cap: 0x338b_79b1,
                mcs: [0xfe, 0xff, 0, 0, 0xfe, 0xff, 0, 0],
            }),
            beacon_int: 100,
        };
        let cfg = BssConfig {
            own: AP,
            ssid: p.ssid.clone(),
            band,
            channel,
            ies: p.build(),
            max_inactivity_ms: 300_000,
            gtk_rekey_ms: Some(86_400_000),
        };
        let mut b = Bss::new(cfg, pmk_from_passphrase(PASS, b"Smile)"), limit);
        let mut d = Mock::default();
        b.start(0, &mut d).unwrap();
        assert_eq!(d.take(), vec![Call::Gtk(1, [1; 16], true)]);
        (b, d)
    }

    fn hdr(fc: u8, sta: &Mac) -> Vec<u8> {
        ie::mgmt_header(fc, &AP, sta, &AP)
    }

    fn auth_frame(sta: &Mac) -> Vec<u8> {
        let mut f = hdr(frame::FC_AUTH, sta);
        f.extend_from_slice(&[0, 0, 1, 0, 0, 0]);
        f
    }

    /// The captured "Smile)" association request (test1.pcap), sent by `sta` to our AP.
    fn assoc_frame(sta: &Mac) -> Vec<u8> {
        let cap = hex(captured::ASSOC_REQ_SMILE);
        let mut f = hdr(frame::FC_ASSOC_REQ, sta);
        f.extend_from_slice(&cap[24..]);
        f
    }

    /// Status of a (re)association response.
    fn status_of(f: &[u8]) -> u16 {
        assert!(matches!(
            f[0],
            frame::FC_ASSOC_RESP | frame::FC_REASSOC_RESP
        ));
        u16::from_le_bytes([f[26], f[27]])
    }

    /// Status of an authentication response.
    fn auth_status(f: &[u8]) -> u16 {
        assert_eq!(f[0], frame::FC_AUTH);
        u16::from_le_bytes([f[28], f[29]])
    }

    fn supplicant(b: &Bss, sta: &Mac, pass: &[u8]) -> Supplicant {
        Supplicant::new(
            pmk_from_passphrase(pass, b"Smile)"),
            AP,
            *sta,
            hex("30140100000fac040100000fac040100000fac020000"),
            b.ies().rsne.clone(),
        )
    }

    /// auth + assoc + ACK; returns the message 1 sent.
    fn associate(b: &mut Bss, d: &mut Mock, now: Ms, sta: &Mac) -> Vec<u8> {
        b.on_frame(now, &auth_frame(sta), d);
        b.on_frame(now, &assoc_frame(sta), d);
        let cookie = d.cookie;
        b.on_tx_status(now + 1, cookie, true, d);
        assert_eq!(b.state_of(sta), Some(StaState::Handshake));
        d.last_eapol()
    }

    fn connect(b: &mut Bss, d: &mut Mock, now: Ms, sta: &Mac) -> Supplicant {
        let m1 = associate(b, d, now, sta);
        let mut s = supplicant(b, sta, PASS);
        let m2 = s.on_msg1(&m1).unwrap();
        b.on_eapol(now + 2, sta, &m2, d);
        let m4 = s.on_msg3(&d.last_eapol()).unwrap();
        b.on_eapol(now + 3, sta, &m4, d);
        assert_eq!(b.state_of(sta), Some(StaState::Authorized));
        s
    }

    #[test]
    fn auth_assoc_handshake_authorized() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        // open-system authentication: success, seq 2
        b.on_frame(0, &auth_frame(&STA), &mut d);
        let calls = d.take();
        let Call::Mgmt(resp, false) = &calls[0] else {
            panic!("{calls:?}")
        };
        assert_eq!(resp[..], frame::auth(&AP, &STA, 0, 2, 0)[..]);
        assert_eq!(b.state_of(&STA), Some(StaState::Authenticated));

        // association: NEW_STATION first, then the response with AID 1
        b.on_frame(5, &assoc_frame(&STA), &mut d);
        let calls = d.take();
        let Call::Add(p) = &calls[0] else {
            panic!("{calls:?}")
        };
        assert_eq!(
            (p.mac, p.aid, p.capability, p.listen_interval),
            (STA, 1, 0x1431, 1)
        );
        assert_eq!(
            p.rates,
            hex("82848b960c12182430 48606c".replace(' ', "").as_str())
        );
        assert_eq!(p.ht_cap.unwrap()[..2], [0xad, 0x01]);
        assert_eq!((p.vht_cap, p.wmm), (None, Some(0)));
        let Call::Mgmt(resp, false) = &calls[1] else {
            panic!("{calls:?}")
        };
        assert_eq!(resp[0], frame::FC_ASSOC_RESP);
        assert_eq!(resp[24..30], [0x11, 0x04, 0, 0, 0x01, 0xc0]); // capab, success, AID 1
        let resp_ies = &resp[30..];
        assert!(ie::elements(resp_ies).any(|(id, b)| id == ie::EID_VENDOR && b[3] == 2));
        assert!(ie::elements(resp_ies).any(|(id, _)| id == ie::EID_HT_OP));
        assert_eq!(b.state_of(&STA), Some(StaState::Associating));
        // no message 1 before the response is acknowledged
        assert!(d.eapol().is_empty());
        b.on_tx_status(6, d.cookie, true, &mut d);
        let m1 = d.last_eapol();
        assert_eq!(b.state_of(&STA), Some(StaState::Handshake));

        let mut s = supplicant(&b, &STA, PASS);
        let m2 = s.on_msg1(&m1).unwrap();
        d.take();
        b.on_eapol(10, &STA, &m2, &mut d);
        let m4 = s.on_msg3(&d.last_eapol()).unwrap();
        d.take();
        b.on_eapol(11, &STA, &m4, &mut d);
        // PTK first, then authorized; the station's TK and the installed one are the same
        assert_eq!(
            d.take(),
            vec![
                Call::Ptk(STA, *s.ptk.as_ref().unwrap().tk.bytes()),
                Call::Authorized(STA, true)
            ]
        );
        assert_eq!(s.gtk, Some((1, vec![1; 16])));
        assert_eq!(b.authorized(), vec![STA]);
        assert!(b.take_events().contains(&Event::Connected(STA)));
        assert_eq!(b.next_deadline(), Some(86_400_000)); // only the rekey timer is left
    }

    #[test]
    fn association_without_authentication_or_with_bad_rsn() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        b.on_frame(0, &assoc_frame(&STA), &mut d);
        assert_eq!(
            d.take(),
            vec![Call::Mgmt(frame::deauth(&AP, &STA, 6, false), false)]
        );
        // 2.4 GHz: an 802.11b-only station (it has the basic rates, but no OFDM) -> 18
        b.on_frame(1, &auth_frame(&STA), &mut d);
        d.take();
        let mut b11 = hdr(frame::FC_ASSOC_REQ, &STA);
        b11.extend_from_slice(&[0x31, 0x04, 0x01, 0x00]);
        b11.extend_from_slice(&hex(
            "0006536d696c6529 010482840b16 30140100000fac040100000fac040100000fac022800"
                .replace(' ', "")
                .as_str(),
        ));
        b.on_frame(2, &b11, &mut d);
        assert_eq!(status_of(&d.mgmt()[0]), ie::ST_RATES);

        let (mut b, mut d) = bss_on(Band::G5, 32);
        // PSK-SHA256 station (captured n-02.cap request body) -> status 43, no NEW_STATION;
        // its SSID is replaced by ours so that the RSNE is what gets refused
        b.on_frame(1, &auth_frame(&STA), &mut d);
        d.take();
        let cap = hex(captured::ASSOC_REQ_N02_PSK_SHA256);
        let mut f = hdr(frame::FC_ASSOC_REQ, &STA);
        f.extend_from_slice(&cap[24..28]);
        f.extend_from_slice(&hex("0006536d696c6529")); // SSID "Smile)"
        f.extend_from_slice(&cap[24 + 4 + 2 + 5..]);
        b.on_frame(2, &f, &mut d);
        let calls = d.take();
        assert_eq!(calls.len(), 1, "{calls:?}");
        let Call::Mgmt(r, _) = &calls[0] else {
            panic!()
        };
        assert_eq!(status_of(r), ie::ST_AKMP);
        assert_eq!(u16::from_le_bytes([r[28], r[29]]), 0); // no AID
        assert_eq!(b.state_of(&STA), Some(StaState::Authenticated));
        // wrong SSID -> 1; without the basic rates 6/12/24 -> 18; no RSNE -> 40
        let mut wrong = assoc_frame(&STA);
        wrong[30] = b'X';
        b.on_frame(3, &wrong, &mut d);
        assert_eq!(status_of(&d.mgmt()[0]), ie::ST_UNSPECIFIED);
        d.take();
        b.on_frame(4, &b11, &mut d);
        assert_eq!(status_of(&d.mgmt()[0]), ie::ST_RATES);
        d.take();
        let mut open = hdr(frame::FC_ASSOC_REQ, &STA);
        open.extend_from_slice(&[0x31, 0x04, 0x01, 0x00]);
        open.extend_from_slice(&hex("0006536d696c6529 01088c129824b048606c"
            .replace(' ', "")
            .as_str()));
        b.on_frame(5, &open, &mut d);
        assert_eq!(status_of(&d.mgmt()[0]), ie::ST_INVALID_IE);
        // shared-key and SAE authentication: status 13; bad transaction number: 14
        d.take();
        let mut sk = auth_frame(&STA2);
        sk[24] = 1;
        b.on_frame(6, &sk, &mut d);
        let mut sae = auth_frame(&STA2);
        sae[24] = 3;
        b.on_frame(6, &sae, &mut d);
        let mut seq3 = auth_frame(&STA2);
        seq3[26] = 3;
        b.on_frame(6, &seq3, &mut d);
        let st: Vec<u16> = d.mgmt().iter().map(|f| auth_status(f)).collect();
        assert_eq!(st, vec![13, 13, 14]);
        assert_eq!(b.state_of(&STA2), None);
    }

    #[test]
    fn five_ghz_vht_station_parameters() {
        let (mut b, mut d) = bss_on(Band::G5, 32);
        b.on_frame(0, &auth_frame(&STA), &mut d);
        // the captured 5 GHz VHT request (n-02.cap) with its AKM changed to PSK and our SSID
        let cap = hex(captured::ASSOC_REQ_N02_PSK_SHA256);
        let mut body = cap[24..28].to_vec();
        body.extend_from_slice(&hex("0006536d696c6529"));
        let mut rest = cap[24 + 4 + 2 + 5..].to_vec();
        let at = rest
            .windows(4)
            .position(|w| w == [0x00, 0x0f, 0xac, 0x06])
            .unwrap();
        rest[at + 3] = 0x02;
        body.extend_from_slice(&rest);
        let mut f = hdr(frame::FC_ASSOC_REQ, &STA);
        f.extend_from_slice(&body);
        d.take();
        b.on_frame(1, &f, &mut d);
        let calls = d.take();
        let Call::Add(p) = &calls[0] else {
            panic!("{calls:?}")
        };
        assert!(p.ht_cap.is_some() && p.vht_cap.is_some() && p.wmm.is_some());
        assert_eq!(p.listen_interval, 20);
        let Call::Mgmt(r, _) = &calls[1] else {
            panic!()
        };
        assert_eq!(status_of(r), 0);
        assert!(ie::elements(&r[30..]).any(|(id, _)| id == ie::EID_VHT_OP));
    }

    #[test]
    fn wrong_passphrase_backoff() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        let mut t = 0;
        for attempt in 1..=3u32 {
            let m1 = associate(&mut b, &mut d, t, &STA);
            let mut s = supplicant(&b, &STA, b"wrong horse");
            let m2 = s.on_msg1(&m1).unwrap();
            d.take();
            b.on_eapol(t + 2, &STA, &m2, &mut d);
            // retransmitted message 1, second wrong answer ends it
            b.on_timer(t + 2 + RETRY_MS, &mut d);
            let m1b = d.last_eapol();
            let m2b = s.on_msg1(&m1b).unwrap();
            d.take();
            b.on_eapol(t + 3 + RETRY_MS, &STA, &m2b, &mut d);
            let calls = d.take();
            assert!(
                calls.contains(&Call::Mgmt(frame::deauth(&AP, &STA, 15, false), false)),
                "attempt {attempt}: {calls:?}"
            );
            assert_eq!(b.state_of(&STA), Some(StaState::Leaving));
            b.on_tx_status(t + 4 + RETRY_MS, d.cookie, true, &mut d);
            assert_eq!(d.take(), vec![Call::Remove(STA)]);
            assert_eq!(b.state_of(&STA), None);
            t += 2 * RETRY_MS;
        }
        // wrong passphrases are not silent failures: the station did answer
        assert_eq!(b.silent_failures, 0);
        // the third failure blocks the station for 10 s
        b.on_frame(t, &auth_frame(&STA), &mut d);
        assert_eq!(auth_status(&d.mgmt()[0]), ie::ST_UNSPECIFIED);
        assert_eq!(b.state_of(&STA), None);
        d.take();
        // others are not affected, and the station is accepted again after the backoff
        b.on_frame(t, &auth_frame(&STA2), &mut d);
        assert_eq!(auth_status(&d.mgmt()[0]), 0);
        d.take();
        b.on_frame(t + BACKOFF_FIRST_MS, &auth_frame(&STA), &mut d);
        assert_eq!(auth_status(&d.mgmt()[0]), 0);
        // and a success clears the record
        d.take();
        let mut s = supplicant(&b, &STA, PASS);
        b.on_frame(t + BACKOFF_FIRST_MS, &assoc_frame(&STA), &mut d);
        b.on_tx_status(t + BACKOFF_FIRST_MS, d.cookie, true, &mut d);
        let m2 = s.on_msg1(&d.last_eapol()).unwrap();
        b.on_eapol(t + BACKOFF_FIRST_MS + 1, &STA, &m2, &mut d);
        let m4 = s.on_msg3(&d.last_eapol()).unwrap();
        b.on_eapol(t + BACKOFF_FIRST_MS + 2, &STA, &m4, &mut d);
        assert_eq!(b.state_of(&STA), Some(StaState::Authorized));
        assert!(b.backoff.is_empty());
        assert_eq!(b.completed, 1);
    }

    #[test]
    fn timeouts() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        // authenticated, never associates: forgotten after AUTH_TIMEOUT_MS
        b.on_frame(0, &auth_frame(&STA), &mut d);
        assert_eq!(b.next_deadline(), Some(AUTH_TIMEOUT_MS));
        b.on_timer(AUTH_TIMEOUT_MS - 1, &mut d);
        assert!(b.state_of(&STA).is_some());
        b.on_timer(AUTH_TIMEOUT_MS, &mut d);
        assert_eq!(b.state_of(&STA), None);

        // association response not acknowledged: kernel entry removed, back to authenticated
        b.on_frame(10_000, &auth_frame(&STA), &mut d);
        b.on_frame(10_000, &assoc_frame(&STA), &mut d);
        d.take();
        b.on_tx_status(10_001, d.cookie, false, &mut d);
        assert_eq!(d.take(), vec![Call::Remove(STA)]);
        assert_eq!(b.state_of(&STA), Some(StaState::Authenticated));

        // no TX status at all: the handshake starts after ASSOC_ACK_TIMEOUT_MS
        b.on_frame(10_002, &assoc_frame(&STA), &mut d);
        d.take();
        b.on_timer(10_002 + ASSOC_ACK_TIMEOUT_MS, &mut d);
        assert_eq!(b.state_of(&STA), Some(StaState::Handshake));
        assert_eq!(d.eapol().len(), 1);

        // the station never answers: message 1 MAX_SENDS times, then deauth reason 15 and
        // removal after LEAVE_TIMEOUT_MS even without a TX status
        let mut t = 10_002 + ASSOC_ACK_TIMEOUT_MS;
        for _ in 1..MAX_SENDS {
            t += RETRY_MS;
            b.on_timer(t, &mut d);
        }
        assert_eq!(d.eapol().len(), MAX_SENDS as usize);
        d.take();
        t += RETRY_MS;
        b.on_timer(t, &mut d);
        assert_eq!(
            d.take(),
            vec![Call::Mgmt(frame::deauth(&AP, &STA, 15, false), false)]
        );
        b.on_timer(t + LEAVE_TIMEOUT_MS, &mut d);
        assert_eq!(d.take(), vec![Call::Remove(STA)]);
        assert_eq!(b.state_of(&STA), None);
        // a timeout without any wrong MIC is not counted against the station, but as a
        // handshake that never heard from the station (a broken EAPOL path looks like this)
        assert!(b.backoff.is_empty());
        assert_eq!((b.silent_failures, b.completed), (1, 0));
    }

    #[test]
    fn reassociation_and_leaving() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        connect(&mut b, &mut d, 0, &STA);
        b.take_events();
        d.take();
        // reassociation from an authorized station: old entry removed, new handshake
        let mut r = hdr(frame::FC_REASSOC_REQ, &STA);
        let cap = hex(captured::ASSOC_REQ_SMILE);
        r.extend_from_slice(&cap[24..28]);
        r.extend_from_slice(&AP);
        r.extend_from_slice(&cap[28..]);
        b.on_frame(100, &r, &mut d);
        let calls = d.take();
        assert_eq!(calls[0], Call::Remove(STA));
        assert!(matches!(&calls[1], Call::Add(p) if p.aid == 1));
        let Call::Mgmt(resp, _) = &calls[2] else {
            panic!()
        };
        assert_eq!(resp[0], frame::FC_REASSOC_RESP);
        assert!(b.take_events().iter().any(|e| matches!(e,
            Event::Disconnected { mac, why } if *mac == STA && why == "reassociated")));
        b.on_tx_status(101, d.cookie, true, &mut d);
        let mut s = supplicant(&b, &STA, PASS);
        let m2 = s.on_msg1(&d.last_eapol()).unwrap();
        b.on_eapol(102, &STA, &m2, &mut d);
        let m4 = s.on_msg3(&d.last_eapol()).unwrap();
        b.on_eapol(103, &STA, &m4, &mut d);
        assert_eq!(b.authorized(), vec![STA]);
        d.take();
        // disassociation: kernel entry removed, still authenticated
        let mut x = hdr(frame::FC_DISASSOC, &STA);
        x.extend_from_slice(&[8, 0]);
        b.on_frame(200, &x, &mut d);
        assert_eq!(d.take(), vec![Call::Remove(STA)]);
        assert_eq!(b.state_of(&STA), Some(StaState::Authenticated));
        assert!(b.take_events().iter().any(|e| matches!(e,
            Event::Disconnected { why, .. } if why == "station disassociated (reason 8)")));
        // deauthentication: gone
        let mut x = hdr(frame::FC_DEAUTH, &STA);
        x.extend_from_slice(&[3, 0]);
        b.on_frame(201, &x, &mut d);
        assert!(d.take().is_empty()); // nothing in the kernel any more
        assert_eq!(b.state_of(&STA), None);
        // frames for another BSSID are ignored
        let mut other = auth_frame(&STA);
        other[16] ^= 1;
        b.on_frame(202, &other, &mut d);
        assert!(d.take().is_empty());
    }

    #[test]
    fn station_limit_and_eviction() {
        let (mut b, mut d) = bss_on(Band::G2_4, 2);
        connect(&mut b, &mut d, 0, &STA);
        // one slot left: an auth-only entry fills it
        b.on_frame(10, &auth_frame(&STA2), &mut d);
        assert_eq!(b.station_count(), 2);
        // a third station evicts the auth-only one, not the associated one
        let third = [0x02, 0, 0, 0, 0, 3];
        d.take();
        b.on_frame(20, &auth_frame(&third), &mut d);
        assert_eq!(auth_status(&d.mgmt()[0]), 0);
        assert_eq!(b.state_of(&STA2), None);
        assert_eq!(b.state_of(&STA), Some(StaState::Authorized));
        // both associated: the next one is refused with 17
        b.on_frame(21, &assoc_frame(&third), &mut d);
        d.take();
        b.on_frame(22, &auth_frame(&STA2), &mut d);
        assert_eq!(auth_status(&d.mgmt()[0]), ie::ST_AP_FULL);
        // kernel refusing NEW_STATION: status 17 too
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        b.on_frame(0, &auth_frame(&STA), &mut d);
        d.fail_add = true;
        d.take();
        b.on_frame(1, &assoc_frame(&STA), &mut d);
        assert_eq!(status_of(&d.mgmt()[0]), ie::ST_AP_FULL);
        assert_eq!(b.state_of(&STA), Some(StaState::Authenticated));
    }

    #[test]
    fn unknown_senders_probes_and_actions() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        // class 3 from an unknown station: deauth reason 7, at most once a second
        b.on_unexpected(0, &STA, &mut d);
        b.on_unexpected(500, &STA, &mut d);
        assert_eq!(
            d.take(),
            vec![Call::Mgmt(frame::deauth(&AP, &STA, 7, false), false)]
        );
        b.on_unexpected(1000, &STA, &mut d);
        assert_eq!(d.take().len(), 1);
        // from an authenticated-only station: disassociation
        b.on_frame(2000, &auth_frame(&STA2), &mut d);
        d.take();
        b.on_unexpected(2000, &STA2, &mut d);
        assert_eq!(
            d.take(),
            vec![Call::Mgmt(frame::deauth(&AP, &STA2, 7, true), false)]
        );
        // the class-3 table stays bounded
        for i in 0..1000u32 {
            let m = [0x02, 0, 0, (i >> 8) as u8, i as u8, 9];
            b.on_unexpected(3000, &m, &mut d);
        }
        assert!(b.class3.len() <= MAX_TRACKED);
        d.take();

        // probe requests: wildcard to broadcast -> no-ACK response with our DA filled in
        let mut p = ie::mgmt_header(
            frame::FC_PROBE_REQ,
            &frame::BROADCAST,
            &STA,
            &frame::BROADCAST,
        );
        p.extend_from_slice(&hex("0000 010882848b960c121824".replace(' ', "").as_str()));
        b.on_frame(4000, &p, &mut d);
        let calls = d.take();
        let Call::Mgmt(r, true) = &calls[0] else {
            panic!("{calls:?}")
        };
        assert_eq!(r[0], frame::FC_PROBE_RESP);
        assert_eq!(r[4..10], STA);
        assert_eq!(r[24..], b.ies().probe_resp[24..]);
        // another SSID: no answer
        let mut q = ie::mgmt_header(
            frame::FC_PROBE_REQ,
            &frame::BROADCAST,
            &STA,
            &frame::BROADCAST,
        );
        q.extend_from_slice(&hex("0003616263"));
        b.on_frame(4001, &q, &mut d);
        assert!(d.take().is_empty());

        // an unhandled action frame is returned with the category's high bit set
        let mut a = hdr(frame::FC_ACTION, &STA);
        a.extend_from_slice(&[0x0a, 0x06, 0x01]);
        b.on_frame(5000, &a, &mut d);
        let calls = d.take();
        let Call::Mgmt(r, false) = &calls[0] else {
            panic!()
        };
        assert_eq!(r[24], 0x8a);
    }

    #[test]
    fn low_ack_poll_timeout_and_activity() {
        let (mut b, mut d) = bss_on(Band::G5, 32);
        connect(&mut b, &mut d, 0, &STA);
        d.take();
        // no answer within LOW_ACK_PROBE_TIMEOUT_MS (not the shorter inactivity timeout)
        b.on_low_ack(1000, &STA, &mut d);
        assert_eq!(d.take(), vec![Call::Probe(STA)]);
        b.on_timer(1000 + PROBE_TIMEOUT_MS, &mut d);
        assert!(!d.take().contains(&Call::Mgmt(frame::deauth(&AP, &STA, 34, false), false)));
        assert_eq!(b.state_of(&STA), Some(StaState::Authorized));
        b.on_timer(1000 + LOW_ACK_PROBE_TIMEOUT_MS, &mut d);
        assert!(d.take().contains(&Call::Mgmt(frame::deauth(&AP, &STA, 34, false), false)));
        // traffic from the station while the poll is pending: alive, the poll is dropped
        connect(&mut b, &mut d, 20_000, &STA2);
        d.take();
        b.on_low_ack(21_000, &STA2, &mut d);
        assert_eq!(d.take(), vec![Call::Probe(STA2)]);
        b.on_inactive(21_500, &STA2, 300, &mut d);
        b.on_timer(21_000 + LOW_ACK_PROBE_TIMEOUT_MS, &mut d);
        assert!(!d.take().iter().any(|c| matches!(c, Call::Mgmt(..))));
        assert_eq!(b.state_of(&STA2), Some(StaState::Authorized));
    }

    #[test]
    fn inactivity_low_ack_and_shutdown() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        connect(&mut b, &mut d, 0, &STA);
        connect(&mut b, &mut d, 0, &STA2);
        d.take();
        b.take_events();
        // under the limit: nothing
        b.on_inactive(1000, &STA, 299_000, &mut d);
        assert!(d.take().is_empty());
        // idle: polled; an acknowledged poll keeps it
        b.on_inactive(1000, &STA, 301_000, &mut d);
        assert_eq!(d.take(), vec![Call::Probe(STA)]);
        b.on_inactive(1500, &STA, 301_500, &mut d); // poll pending: not again
        assert!(d.take().is_empty());
        b.on_probe_status(1600, &STA, d.cookie, true, &mut d);
        assert_eq!(b.state_of(&STA), Some(StaState::Authorized));
        // unacknowledged: disassociated (reason 4), then removed
        b.on_inactive(2000, &STA, 302_000, &mut d);
        let cookie = d.cookie;
        d.take();
        b.on_probe_status(2100, &STA, cookie, false, &mut d);
        assert_eq!(
            d.take(),
            vec![
                Call::Authorized(STA, false),
                Call::Mgmt(frame::deauth(&AP, &STA, 4, true), false)
            ]
        );
        b.on_tx_status(2101, d.cookie, true, &mut d);
        assert_eq!(d.take(), vec![Call::Remove(STA)]);
        // no answer to a poll at all: the same after PROBE_TIMEOUT_MS
        connect(&mut b, &mut d, 3000, &STA);
        d.take();
        b.on_inactive(4000, &STA, 400_000, &mut d);
        b.on_timer(4000 + PROBE_TIMEOUT_MS, &mut d);
        assert!(
            d.take()
                .contains(&Call::Mgmt(frame::deauth(&AP, &STA, 4, true), false))
        );
        // low ACK (power-saving phones trigger it): polled first, an acknowledged poll keeps it
        b.on_low_ack(9000, &STA2, &mut d);
        assert_eq!(d.take(), vec![Call::Probe(STA2)]);
        b.on_low_ack(9100, &STA2, &mut d); // poll pending: not again
        assert!(d.take().is_empty());
        b.on_probe_status(9200, &STA2, d.cookie, true, &mut d);
        assert!(d.take().is_empty());
        assert_eq!(b.state_of(&STA2), Some(StaState::Authorized));
        // a later report whose poll is not acknowledged: deauthentication reason 34
        b.on_low_ack(9300, &STA2, &mut d);
        assert_eq!(d.take(), vec![Call::Probe(STA2)]);
        b.on_probe_status(9400, &STA2, d.cookie, false, &mut d);
        assert!(
            d.take()
                .contains(&Call::Mgmt(frame::deauth(&AP, &STA2, 34, false), false))
        );
        let ev = b.take_events();
        assert!(
            ev.iter()
                .any(|e| matches!(e, Event::Disconnected { mac, .. } if *mac == STA2))
        );
        // shutdown: one broadcast deauthentication, table cleared
        connect(&mut b, &mut d, 10_000, &[0x02, 0, 0, 0, 0, 7]);
        d.take();
        b.shutdown(&mut d);
        assert_eq!(
            d.take(),
            vec![Call::Mgmt(
                frame::deauth(&AP, &frame::BROADCAST, 3, false),
                true
            )]
        );
        assert_eq!(b.station_count(), 0);
    }

    #[test]
    fn group_rekey() {
        let (mut b, mut d) = bss_on(Band::G2_4, 32);
        let mut s1 = connect(&mut b, &mut d, 0, &STA);
        let mut s2 = connect(&mut b, &mut d, 0, &STA2);
        d.take();
        // rekey timer
        b.on_timer(86_400_000, &mut d);
        let calls = d.take();
        let g1: Vec<(Mac, Vec<u8>)> = calls
            .iter()
            .filter_map(|c| match c {
                Call::Eapol(m, f) => Some((*m, f.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(g1.len(), 2);
        // the kernel keeps transmitting with key 1 until both have key 2
        assert!(!calls.iter().any(|c| matches!(c, Call::Gtk(..))));
        let r1 = s1
            .on_group1(&g1.iter().find(|(m, _)| *m == STA).unwrap().1)
            .unwrap();
        b.on_eapol(86_400_001, &STA, &r1, &mut d);
        assert!(!d.take().iter().any(|c| matches!(c, Call::Gtk(..))));
        let r2 = s2
            .on_group1(&g1.iter().find(|(m, _)| *m == STA2).unwrap().1)
            .unwrap();
        b.on_eapol(86_400_002, &STA2, &r2, &mut d);
        let new = s2.gtk.clone().unwrap();
        assert_eq!(new.0, 2);
        assert_eq!(s1.gtk, Some(new.clone()));
        assert_eq!(
            d.take(),
            vec![Call::Gtk(2, new.1.clone().try_into().unwrap(), true)]
        );
        // a station joining now gets key 2 in message 3
        let s3 = connect(&mut b, &mut d, 86_400_010, &[0x02, 0, 0, 0, 0, 9]);
        assert_eq!(s3.gtk.as_ref().map(|g| g.0), Some(2));
        // next rekey goes back to index 1; a station that does not answer is deauthenticated
        // (reason 16) and the switch happens anyway
        d.take();
        b.on_timer(2 * 86_400_000, &mut d);
        let mut t = 2 * 86_400_000;
        for _ in 0..MAX_SENDS {
            t += RETRY_MS;
            b.on_timer(t, &mut d);
        }
        let calls = d.take();
        assert!(calls.contains(&Call::Mgmt(frame::deauth(&AP, &STA, 16, false), false)));
        assert!(calls.iter().any(|c| matches!(c, Call::Gtk(1, _, true))));
        let s4 = connect(&mut b, &mut d, t + 10_000, &[0x02, 0, 0, 0, 0, 0x0a]);
        assert_eq!(s4.gtk.as_ref().map(|g| g.0), Some(1));
        let m1 = KeyFrame::parse(&associate(
            &mut b,
            &mut d,
            t + 20_000,
            &[0x02, 0, 0, 0, 0, 0x0b],
        ))
        .unwrap();
        assert_eq!(m1.key_info, 0x008a);
    }
}
