//! Access point mode (for apd's native backend): what a phy can do as an AP ([`ApCaps`], from
//! the GET_WIPHY dump), the request bodies for running a BSS with userspace MLME (START_AP,
//! SET_BSS, REGISTER_FRAME, FRAME, NEW/SET/DEL_STATION, NEW/SET/GET_KEY, CONTROL_PORT_FRAME,
//! PROBE_CLIENT), and the events such a BSS receives ([`ApEvent`]). Pure code, tested on any OS.
//!
//! Layouts follow net/wireless/nl80211.c (attribute policies and the checks in
//! nl80211_start_ap, nl80211_new_station, nl80211_set_station, nl80211_new_key,
//! nl80211_set_key, nl80211_tx_mgmt, nl80211_tx_control_port) and what hostapd's
//! driver_nl80211.c sends for the same operations.

use crate::attr::{Attrs, Builder, u32_of};
use crate::consts::*;
use std::collections::BTreeMap;

/// Per-band HT/VHT capabilities and rates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BandCaps {
    pub ht_cap: Option<u16>,
    pub ht_mcs: Option<[u8; 16]>,
    pub ampdu_factor: Option<u8>,
    pub ampdu_density: Option<u8>,
    pub vht_cap: Option<u32>,
    pub vht_mcs: Option<[u8; 8]>,
    /// Bitrates in 100 kbit/s.
    pub rates: Vec<u32>,
}

/// What matters about a phy for running an AP with userspace MLME.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApCaps {
    pub feature_flags: u32,
    pub ext_features: Vec<u8>,
    /// The driver has its own AP SME (NL80211_ATTR_DEVICE_AP_SME present): userspace MLME
    /// through management frames is then not how this phy works.
    pub device_ap_sme: bool,
    /// Probe responses are answered by the device from a template (NL80211_ATTR_PROBE_RESP_OFFLOAD).
    pub probe_resp_offload: Option<u32>,
    pub max_ap_assoc_sta: Option<u32>,
    pub ciphers: Vec<u32>,
    pub ap_uapsd: bool,
    pub bands: BTreeMap<u16, BandCaps>,
}

impl ApCaps {
    /// Add what one message of a split GET_WIPHY dump carries.
    pub fn merge(&mut self, a: &Attrs) {
        if let Some(f) = a.u32(ATTR_FEATURE_FLAGS) {
            self.feature_flags = f;
        }
        if let Some(e) = a.get(ATTR_EXT_FEATURES) {
            self.ext_features = e.to_vec();
        }
        if a.has(ATTR_DEVICE_AP_SME) {
            self.device_ap_sme = true;
        }
        if let Some(p) = a.u32(ATTR_PROBE_RESP_OFFLOAD) {
            self.probe_resp_offload = Some(p);
        }
        if let Some(m) = a.u32(ATTR_MAX_AP_ASSOC_STA) {
            self.max_ap_assoc_sta = Some(m);
        }
        if let Some(c) = a.get(ATTR_CIPHER_SUITES) {
            self.ciphers = c.chunks_exact(4).filter_map(u32_of).collect();
        }
        if a.has(ATTR_SUPPORT_AP_UAPSD) {
            self.ap_uapsd = true;
        }
        if let Some(bands) = a.get(ATTR_WIPHY_BANDS) {
            for (id, payload) in crate::attr::iter(bands) {
                let b = self.bands.entry(id).or_default();
                let ba = Attrs::parse(payload);
                if let Some(c) = ba.u16(BAND_ATTR_HT_CAPA) {
                    b.ht_cap = Some(c);
                }
                if let Some(m) = ba.get(BAND_ATTR_HT_MCS_SET).and_then(|m| m.try_into().ok()) {
                    b.ht_mcs = Some(m);
                }
                if let Some(f) = ba.u8(BAND_ATTR_HT_AMPDU_FACTOR) {
                    b.ampdu_factor = Some(f);
                }
                if let Some(d) = ba.u8(BAND_ATTR_HT_AMPDU_DENSITY) {
                    b.ampdu_density = Some(d);
                }
                if let Some(c) = ba.u32(BAND_ATTR_VHT_CAPA) {
                    b.vht_cap = Some(c);
                }
                if let Some(m) = ba
                    .get(BAND_ATTR_VHT_MCS_SET)
                    .and_then(|m| m.try_into().ok())
                {
                    b.vht_mcs = Some(m);
                }
                for r in ba.array(BAND_ATTR_RATES) {
                    if let Some(rate) = Attrs::parse(r).u32(BITRATE_ATTR_RATE) {
                        if !b.rates.contains(&rate) {
                            b.rates.push(rate);
                        }
                    }
                }
            }
        }
    }

    /// Is extended feature `idx` (NL80211_EXT_FEATURE_*) set?
    pub fn ext_feature(&self, idx: u32) -> bool {
        let byte = (idx / 8) as usize;
        self.ext_features
            .get(byte)
            .is_some_and(|b| b & (1 << (idx % 8)) != 0)
    }

    /// EAPOL over nl80211 (NL80211_ATTR_CONTROL_PORT_OVER_NL80211 / CMD_CONTROL_PORT_FRAME).
    pub fn control_port_over_nl80211(&self) -> bool {
        self.ext_feature(EXT_FEATURE_CONTROL_PORT_OVER_NL80211)
    }

    pub fn supports_cipher(&self, suite: u32) -> bool {
        self.ciphers.contains(&suite)
    }
}

/// A channel definition (NL80211_ATTR_WIPHY_FREQ, CHANNEL_WIDTH, CENTER_FREQ1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chandef {
    pub freq: u32,
    /// NL80211_CHAN_WIDTH_*.
    pub width: u32,
    pub center_freq1: u32,
}

impl Chandef {
    /// From a width in MHz and the centre of the 40/80 MHz channel. `ht`: 20 MHz as HT20
    /// (CHAN_WIDTH_20), else 20 MHz without HT.
    pub fn new(freq: u32, width_mhz: u32, center: Option<u32>, ht: bool) -> Chandef {
        let (width, center_freq1) = match width_mhz {
            80 => (CHAN_WIDTH_80, center.unwrap_or(freq)),
            40 => (CHAN_WIDTH_40, center.unwrap_or(freq)),
            _ if ht => (CHAN_WIDTH_20, freq),
            _ => (CHAN_WIDTH_20_NOHT, freq),
        };
        Chandef {
            freq,
            width,
            center_freq1,
        }
    }

    fn put(&self, b: &mut Builder) {
        b.u32(ATTR_WIPHY_FREQ, self.freq)
            .u32(ATTR_CHANNEL_WIDTH, self.width)
            .u32(ATTR_CENTER_FREQ1, self.center_freq1);
    }
}

/// NL80211_CMD_START_AP for a WPA2-PSK/CCMP BSS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApSettings {
    pub ifindex: u32,
    pub head: Vec<u8>,
    pub tail: Vec<u8>,
    /// The probe response template, when the device answers probes itself.
    pub probe_resp: Option<Vec<u8>>,
    pub beacon_interval: u32,
    pub dtim_period: u32,
    pub ssid: Vec<u8>,
    pub chandef: Chandef,
    /// EAPOL frames over nl80211 to this (owner) socket instead of the netdev.
    pub control_port_over_nl80211: bool,
}

fn suites(list: &[u32]) -> Vec<u8> {
    list.iter().flat_map(|s| s.to_ne_bytes()).collect()
}

/// The START_AP body. SOCKET_OWNER makes the kernel stop the AP when the sending socket is
/// closed (also when apd dies); cfg80211 requires it for CONTROL_PORT_OVER_NL80211.
pub fn start_ap(s: &ApSettings) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, s.ifindex)
        .put(ATTR_BEACON_HEAD, &s.head)
        .put(ATTR_BEACON_TAIL, &s.tail)
        .u32(ATTR_BEACON_INTERVAL, s.beacon_interval)
        .u32(ATTR_DTIM_PERIOD, s.dtim_period)
        .put(ATTR_SSID, &s.ssid)
        .u32(ATTR_HIDDEN_SSID, HIDDEN_SSID_NOT_IN_USE)
        .flag(ATTR_PRIVACY)
        .u32(ATTR_AUTH_TYPE, AUTHTYPE_OPEN_SYSTEM)
        .u32(ATTR_WPA_VERSIONS, WPA_VERSION_2)
        .put(ATTR_AKM_SUITES, &suites(&[AKM_PSK]))
        .put(ATTR_CIPHER_SUITES_PAIRWISE, &suites(&[CIPHER_CCMP]))
        .u32(ATTR_CIPHER_SUITE_GROUP, CIPHER_CCMP)
        .flag(ATTR_SOCKET_OWNER);
    if let Some(p) = &s.probe_resp {
        b.put(ATTR_PROBE_RESP, p);
    }
    if s.control_port_over_nl80211 {
        b.flag(ATTR_CONTROL_PORT_OVER_NL80211);
    }
    s.chandef.put(&mut b);
    b.into_vec()
}

/// NL80211_CMD_SET_BSS after START_AP, as hostapd's nl80211_set_bss: protection, preamble,
/// slot time (2.4 GHz only), HT operation mode, AP isolation and the basic rates (500 kbit/s).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BssParams {
    pub ifindex: u32,
    pub cts_prot: bool,
    pub short_preamble: bool,
    pub short_slot_time: Option<bool>,
    pub ht_opmode: Option<u16>,
    pub ap_isolate: bool,
    pub basic_rates: Vec<u8>,
}

pub fn set_bss(p: &BssParams) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, p.ifindex)
        .u8(ATTR_BSS_CTS_PROT, u8::from(p.cts_prot))
        .u8(ATTR_BSS_SHORT_PREAMBLE, u8::from(p.short_preamble));
    if let Some(s) = p.short_slot_time {
        b.u8(ATTR_BSS_SHORT_SLOT_TIME, u8::from(s));
    }
    if let Some(h) = p.ht_opmode {
        b.u16(ATTR_BSS_HT_OPMODE, h);
    }
    b.u8(ATTR_AP_ISOLATE, u8::from(p.ap_isolate))
        .put(ATTR_BSS_BASIC_RATES, &p.basic_rates);
    b.into_vec()
}

/// NL80211_CMD_REGISTER_FRAME: deliver received management frames of `frame_type` (the frame
/// control value, e.g. 0x00b0 for Authentication) whose body starts with `pattern` to this
/// socket. Must be sent after the interface is an AP (cfg80211 checks the iftype's rx types).
pub fn register_frame(ifindex: u32, frame_type: u16, pattern: &[u8]) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex)
        .u16(ATTR_FRAME_TYPE, frame_type)
        .put(ATTR_FRAME_MATCH, pattern);
    b.into_vec()
}

/// NL80211_CMD_FRAME (transmit). `no_ack`: NL80211_ATTR_DONT_WAIT_FOR_ACK (no TX status, and
/// mac80211 sends it without waiting for an ACK). The current channel is used.
pub fn frame(ifindex: u32, frame: &[u8], no_ack: bool) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex).put(ATTR_FRAME, frame);
    if no_ack {
        b.flag(ATTR_DONT_WAIT_FOR_ACK);
    }
    b.into_vec()
}

/// NL80211_CMD_CONTROL_PORT_FRAME (transmit an EAPOL PDU to `dest`). Encrypted once a PTK is
/// installed (CONTROL_PORT_NO_ENCRYPT is not set); no TX status is asked for.
pub fn control_port_frame(ifindex: u32, dest: &[u8; 6], ethertype: u16, pdu: &[u8]) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex)
        .put(ATTR_MAC, dest)
        .u16(ATTR_CONTROL_PORT_ETHERTYPE, ethertype)
        .put(ATTR_FRAME, pdu)
        .flag(ATTR_DONT_WAIT_FOR_ACK);
    b.into_vec()
}

/// NL80211_CMD_NEW_STATION for an associated, not yet authorized station.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStation {
    pub ifindex: u32,
    pub mac: [u8; 6],
    pub aid: u16,
    pub capability: u16,
    pub listen_interval: u16,
    pub supported_rates: Vec<u8>,
    pub ht_cap: Option<[u8; 26]>,
    pub vht_cap: Option<[u8; 12]>,
    /// WMM QoS Info of the station (sets the WME flag; HT/VHT are ignored by cfg80211 without it).
    pub wmm_qos_info: Option<u8>,
}

/// struct nl80211_sta_flag_update { u32 mask; u32 set; }
pub fn sta_flags2(mask: u32, set: u32) -> [u8; 8] {
    let mut v = [0u8; 8];
    v[..4].copy_from_slice(&mask.to_ne_bytes());
    v[4..].copy_from_slice(&set.to_ne_bytes());
    v
}

const fn bit(f: u32) -> u32 {
    1 << f
}

/// The NEW_STATION body. AUTHENTICATED/ASSOCIATED stay out of the mask, so cfg80211 adds the
/// station as authenticated and associated (works with and without FULL_AP_CLIENT_STATE);
/// AUTHORIZED is in the mask and clear: only EAPOL passes until SET_STATION authorizes it.
pub fn new_station(s: &NewStation) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, s.ifindex)
        .put(ATTR_MAC, &s.mac)
        .u16(ATTR_STA_AID, s.aid)
        .u16(ATTR_STA_LISTEN_INTERVAL, s.listen_interval)
        .put(ATTR_STA_SUPPORTED_RATES, &s.supported_rates)
        .u16(ATTR_STA_CAPABILITY, s.capability)
        .u8(ATTR_STA_SUPPORT_P2P_PS, P2P_PS_UNSUPPORTED);
    if let Some(h) = &s.ht_cap {
        b.put(ATTR_HT_CAPABILITY, h);
    }
    if let Some(v) = &s.vht_cap {
        b.put(ATTR_VHT_CAPABILITY, v);
    }
    let mut set = 0;
    if let Some(q) = s.wmm_qos_info {
        set |= bit(STA_FLAG_WME);
        // WMM QoS Info of a station: U-APSD flags in bits 0-3, max SP length in bits 5-6
        b.nested(ATTR_STA_WME, |w| {
            w.u8(STA_WME_UAPSD_QUEUES, q & 0x0f)
                .u8(STA_WME_MAX_SP, (q >> 5) & 0x03);
        });
    }
    let mask = bit(STA_FLAG_AUTHORIZED)
        | bit(STA_FLAG_SHORT_PREAMBLE)
        | bit(STA_FLAG_WME)
        | bit(STA_FLAG_MFP);
    b.put(ATTR_STA_FLAGS2, &sta_flags2(mask, set));
    b.into_vec()
}

/// NL80211_CMD_SET_STATION changing only AUTHORIZED.
pub fn set_station_authorized(ifindex: u32, mac: &[u8; 6], authorized: bool) -> Vec<u8> {
    let mut b = Builder::new();
    let f = bit(STA_FLAG_AUTHORIZED);
    b.u32(ATTR_IFINDEX, ifindex).put(ATTR_MAC, mac).put(
        ATTR_STA_FLAGS2,
        &sta_flags2(f, if authorized { f } else { 0 }),
    );
    b.into_vec()
}

/// NL80211_CMD_DEL_STATION: one station, or all with `None`.
pub fn del_station(ifindex: u32, mac: Option<&[u8; 6]>) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex);
    if let Some(m) = mac {
        b.put(ATTR_MAC, m);
    }
    b.into_vec()
}

/// NL80211_CMD_NEW_KEY: a pairwise key for `mac` (key index 0) or, without a MAC, group key
/// `idx` (the kernel infers the key type from the MAC's presence, as for hostapd's keys).
pub fn new_key(ifindex: u32, mac: Option<&[u8; 6]>, idx: u8, cipher: u32, key: &[u8]) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex);
    if let Some(m) = mac {
        b.put(ATTR_MAC, m);
    }
    b.nested(ATTR_KEY, |k| {
        k.put(KEY_DATA, key)
            .u32(KEY_CIPHER, cipher)
            .u8(KEY_IDX, idx);
    });
    b.into_vec()
}

/// NL80211_CMD_SET_KEY: make group key `idx` the default for multicast transmission.
pub fn set_default_group_key(ifindex: u32, idx: u8) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex);
    b.nested(ATTR_KEY, |k| {
        k.u8(KEY_IDX, idx)
            .flag(KEY_DEFAULT)
            .nested(KEY_DEFAULT_TYPES, |t| {
                t.flag(KEY_DEFAULT_TYPE_MULTICAST);
            });
    });
    b.into_vec()
}

/// NL80211_CMD_GET_KEY for group key `idx` (its reply carries the TX sequence counter).
pub fn get_key(ifindex: u32, idx: u8) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex).u8(ATTR_KEY_IDX, idx);
    b.into_vec()
}

/// The key sequence counter in a GET_KEY reply (top-level or nested), as an RSC field
/// (little-endian, 8 octets).
pub fn key_seq(reply: &Attrs) -> Option<[u8; 8]> {
    let seq = reply
        .get(ATTR_KEY_SEQ)
        .or_else(|| reply.nested(ATTR_KEY).get(KEY_SEQ))?;
    let mut rsc = [0u8; 8];
    let n = seq.len().min(8);
    rsc[..n].copy_from_slice(&seq[..n]);
    Some(rsc)
}

/// NL80211_CMD_PROBE_CLIENT: poll a station with a null data frame.
pub fn probe_client(ifindex: u32, mac: &[u8; 6]) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex).put(ATTR_MAC, mac);
    b.into_vec()
}

/// The cookie in a FRAME or PROBE_CLIENT reply.
pub fn cookie(reply: &Attrs) -> Option<u64> {
    reply.u64(ATTR_COOKIE)
}

fn mac_of(a: &Attrs) -> Option<[u8; 6]> {
    a.get(ATTR_MAC)?.get(..6)?.try_into().ok()
}

/// What a running AP hears from nl80211.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApEvent {
    /// A registered management frame (unicast to the registering socket).
    Frame {
        ifindex: u32,
        freq: Option<u32>,
        signal_dbm: Option<i32>,
        frame: Vec<u8>,
    },
    /// TX status of a frame sent with CMD_FRAME (multicast "mlme").
    TxStatus {
        ifindex: u32,
        cookie: u64,
        ack: bool,
    },
    /// An EAPOL (or other control port protocol) frame (unicast to the AP's owner socket).
    ControlPort {
        ifindex: u32,
        src: [u8; 6],
        ethertype: u16,
        frame: Vec<u8>,
        unencrypted: bool,
    },
    /// Class 3 frames from a station the kernel does not know (unicast to the registered socket).
    Unexpected {
        ifindex: u32,
        mac: [u8; 6],
    },
    /// Result of PROBE_CLIENT (multicast "mlme").
    ProbeClient {
        ifindex: u32,
        mac: [u8; 6],
        cookie: u64,
        ack: bool,
    },
    NewStation {
        ifindex: u32,
        mac: [u8; 6],
    },
    DelStation {
        ifindex: u32,
        mac: [u8; 6],
    },
    /// The kernel stopped the AP (multicast "mlme").
    StopAp {
        ifindex: u32,
    },
    /// Packets to a station went unacknowledged (CQM packet loss: mac80211's low-ACK report).
    LowAck {
        ifindex: u32,
        mac: [u8; 6],
        packets: u32,
    },
    ChannelSwitch {
        ifindex: u32,
        freq: Option<u32>,
    },
}

impl ApEvent {
    /// From a generic netlink message (command, attributes); None for other commands.
    pub fn parse(cmd: u8, attrs: &[u8]) -> Option<ApEvent> {
        let a = Attrs::parse(attrs);
        let ifindex = a.u32(ATTR_IFINDEX)?;
        Some(match cmd {
            CMD_FRAME => ApEvent::Frame {
                ifindex,
                freq: a.u32(ATTR_WIPHY_FREQ),
                signal_dbm: a.i32(ATTR_RX_SIGNAL_DBM),
                frame: a.get(ATTR_FRAME)?.to_vec(),
            },
            CMD_FRAME_TX_STATUS => ApEvent::TxStatus {
                ifindex,
                cookie: a.u64(ATTR_COOKIE)?,
                ack: a.has(ATTR_ACK),
            },
            CMD_CONTROL_PORT_FRAME => ApEvent::ControlPort {
                ifindex,
                src: mac_of(&a)?,
                ethertype: a.u16(ATTR_CONTROL_PORT_ETHERTYPE)?,
                frame: a.get(ATTR_FRAME)?.to_vec(),
                unencrypted: a.has(ATTR_CONTROL_PORT_NO_ENCRYPT),
            },
            CMD_UNEXPECTED_FRAME | CMD_UNEXPECTED_4ADDR_FRAME => ApEvent::Unexpected {
                ifindex,
                mac: mac_of(&a)?,
            },
            CMD_PROBE_CLIENT => ApEvent::ProbeClient {
                ifindex,
                mac: mac_of(&a)?,
                cookie: a.u64(ATTR_COOKIE)?,
                ack: a.has(ATTR_ACK),
            },
            CMD_NEW_STATION => ApEvent::NewStation {
                ifindex,
                mac: mac_of(&a)?,
            },
            CMD_DEL_STATION => ApEvent::DelStation {
                ifindex,
                mac: mac_of(&a)?,
            },
            CMD_STOP_AP => ApEvent::StopAp { ifindex },
            CMD_NOTIFY_CQM => ApEvent::LowAck {
                ifindex,
                mac: mac_of(&a)?,
                packets: a.nested(ATTR_CQM).u32(ATTR_CQM_PKT_LOSS_EVENT)?,
            },
            CMD_CH_SWITCH_NOTIFY => ApEvent::ChannelSwitch {
                ifindex,
                freq: a.u32(ATTR_WIPHY_FREQ),
            },
            _ => return None,
        })
    }

    pub fn ifindex(&self) -> u32 {
        match self {
            ApEvent::Frame { ifindex, .. }
            | ApEvent::TxStatus { ifindex, .. }
            | ApEvent::ControlPort { ifindex, .. }
            | ApEvent::Unexpected { ifindex, .. }
            | ApEvent::ProbeClient { ifindex, .. }
            | ApEvent::NewStation { ifindex, .. }
            | ApEvent::DelStation { ifindex, .. }
            | ApEvent::StopAp { ifindex }
            | ApEvent::LowAck { ifindex, .. }
            | ApEvent::ChannelSwitch { ifindex, .. } => *ifindex,
        }
    }
}

/// Frame control values (FRAME_TYPE) for the management frames an AP registers, as hostapd's
/// nl80211_mgmt_subscribe_ap: Authentication, (Re)Association Request, Disassociation,
/// Deauthentication, Probe Request; and Action (registered separately, all categories).
pub const AP_FRAME_TYPES: [u16; 6] = [0x00b0, 0x0000, 0x0020, 0x00a0, 0x00c0, 0x0040];
pub const FRAME_TYPE_ACTION: u16 = 0x00d0;

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [0x86, 0xd9, 0x87, 0xe8, 0x88, 0x80];

    fn settings() -> ApSettings {
        ApSettings {
            ifindex: 3,
            head: vec![0x80, 0, 0, 0],
            tail: vec![0x30, 0x14],
            probe_resp: Some(vec![0x50, 0]),
            beacon_interval: 100,
            dtim_period: 2,
            ssid: b"ardn5".to_vec(),
            chandef: Chandef::new(5180, 80, Some(5210), true),
            control_port_over_nl80211: true,
        }
    }

    #[test]
    fn start_ap_layout() {
        let v = start_ap(&settings());
        let a = Attrs::parse(&v);
        assert_eq!(a.u32(ATTR_IFINDEX), Some(3));
        assert_eq!(a.get(ATTR_BEACON_HEAD), Some(&[0x80, 0, 0, 0][..]));
        assert_eq!(a.get(ATTR_BEACON_TAIL), Some(&[0x30, 0x14][..]));
        assert_eq!(a.get(ATTR_PROBE_RESP), Some(&[0x50, 0][..]));
        assert_eq!(
            (a.u32(ATTR_BEACON_INTERVAL), a.u32(ATTR_DTIM_PERIOD)),
            (Some(100), Some(2))
        );
        assert_eq!(a.get(ATTR_SSID), Some(&b"ardn5"[..]));
        assert_eq!(a.u32(ATTR_HIDDEN_SSID), Some(0));
        assert!(a.has(ATTR_PRIVACY) && a.get(ATTR_PRIVACY) == Some(&[][..]));
        assert_eq!(a.u32(ATTR_AUTH_TYPE), Some(AUTHTYPE_OPEN_SYSTEM));
        assert_eq!(a.u32(ATTR_WPA_VERSIONS), Some(2));
        // AKM and pairwise suites are arrays of host-order u32
        assert_eq!(
            a.get(ATTR_AKM_SUITES),
            Some(&0x000f_ac02u32.to_ne_bytes()[..])
        );
        assert_eq!(
            a.get(ATTR_CIPHER_SUITES_PAIRWISE),
            Some(&0x000f_ac04u32.to_ne_bytes()[..])
        );
        assert_eq!(a.u32(ATTR_CIPHER_SUITE_GROUP), Some(0x000f_ac04));
        assert!(a.has(ATTR_SOCKET_OWNER) && a.has(ATTR_CONTROL_PORT_OVER_NL80211));
        assert_eq!(a.u32(ATTR_WIPHY_FREQ), Some(5180));
        assert_eq!(a.u32(ATTR_CHANNEL_WIDTH), Some(CHAN_WIDTH_80));
        assert_eq!(a.u32(ATTR_CENTER_FREQ1), Some(5210));
        // without offload and control port: neither attribute
        let v = start_ap(&ApSettings {
            probe_resp: None,
            control_port_over_nl80211: false,
            ..settings()
        });
        let a = Attrs::parse(&v);
        assert!(!a.has(ATTR_PROBE_RESP) && !a.has(ATTR_CONTROL_PORT_OVER_NL80211));
        assert!(a.has(ATTR_SOCKET_OWNER));
        assert_eq!(v.len() % 4, 0);
    }

    #[test]
    fn chandefs() {
        assert_eq!(
            Chandef::new(5180, 80, Some(5210), true),
            Chandef {
                freq: 5180,
                width: CHAN_WIDTH_80,
                center_freq1: 5210
            }
        );
        assert_eq!(
            Chandef::new(5200, 40, Some(5190), true).width,
            CHAN_WIDTH_40
        );
        assert_eq!(
            Chandef::new(2437, 20, None, true),
            Chandef {
                freq: 2437,
                width: CHAN_WIDTH_20,
                center_freq1: 2437
            }
        );
        assert_eq!(
            Chandef::new(2437, 20, None, false).width,
            CHAN_WIDTH_20_NOHT
        );
    }

    #[test]
    fn set_bss_layout() {
        let v = set_bss(&BssParams {
            ifindex: 4,
            cts_prot: false,
            short_preamble: false,
            short_slot_time: None,
            ht_opmode: Some(0),
            ap_isolate: true,
            basic_rates: vec![12, 24, 48],
        });
        let a = Attrs::parse(&v);
        assert_eq!(a.u8(ATTR_BSS_CTS_PROT), Some(0));
        assert_eq!(a.u8(ATTR_BSS_SHORT_PREAMBLE), Some(0));
        assert!(!a.has(ATTR_BSS_SHORT_SLOT_TIME));
        assert_eq!(a.u16(ATTR_BSS_HT_OPMODE), Some(0));
        assert_eq!(a.u8(ATTR_AP_ISOLATE), Some(1));
        assert_eq!(a.get(ATTR_BSS_BASIC_RATES), Some(&[12, 24, 48][..]));
    }

    #[test]
    fn frame_registration_and_tx() {
        let buf = register_frame(3, 0x00b0, &[]);
        let a = Attrs::parse(&buf);
        assert_eq!(a.u16(ATTR_FRAME_TYPE), Some(0x00b0));
        // the match attribute must be there even when empty (cfg80211 requires it)
        assert_eq!(a.get(ATTR_FRAME_MATCH), Some(&[][..]));
        let buf = register_frame(3, FRAME_TYPE_ACTION, &[0x0a]);
        let a = Attrs::parse(&buf);
        assert_eq!(a.get(ATTR_FRAME_MATCH), Some(&[0x0a][..]));
        let f = [0xb0u8; 30];
        let buf = frame(3, &f, false);
        let a = Attrs::parse(&buf);
        assert_eq!(a.get(ATTR_FRAME), Some(&f[..]));
        assert!(!a.has(ATTR_DONT_WAIT_FOR_ACK));
        assert!(Attrs::parse(&frame(3, &f, true)).has(ATTR_DONT_WAIT_FOR_ACK));
        let buf = control_port_frame(3, &MAC, ETH_P_PAE, &[2, 3, 0, 0]);
        let a = Attrs::parse(&buf);
        assert_eq!(a.get(ATTR_MAC), Some(&MAC[..]));
        assert_eq!(a.u16(ATTR_CONTROL_PORT_ETHERTYPE), Some(0x888e));
        assert_eq!(a.get(ATTR_FRAME), Some(&[2, 3, 0, 0][..]));
        assert!(a.has(ATTR_DONT_WAIT_FOR_ACK) && !a.has(ATTR_CONTROL_PORT_NO_ENCRYPT));
        assert_eq!(AP_FRAME_TYPES.len(), 6);
    }

    #[test]
    fn station_layouts() {
        let s = NewStation {
            ifindex: 3,
            mac: MAC,
            aid: 1,
            capability: 0x1431,
            listen_interval: 10,
            supported_rates: vec![0x8c, 0x12, 0x98],
            ht_cap: Some([0xef; 26]),
            vht_cap: Some([0xb2; 12]),
            wmm_qos_info: Some(0x0f | 0x20),
        };
        let v = new_station(&s);
        let a = Attrs::parse(&v);
        assert_eq!(a.get(ATTR_MAC), Some(&MAC[..]));
        assert_eq!(a.u16(ATTR_STA_AID), Some(1));
        assert_eq!(a.u16(ATTR_STA_LISTEN_INTERVAL), Some(10));
        assert_eq!(a.u16(ATTR_STA_CAPABILITY), Some(0x1431));
        assert_eq!(
            a.get(ATTR_STA_SUPPORTED_RATES),
            Some(&[0x8c, 0x12, 0x98][..])
        );
        assert_eq!(a.get(ATTR_HT_CAPABILITY).map(<[u8]>::len), Some(26));
        assert_eq!(a.get(ATTR_VHT_CAPABILITY).map(<[u8]>::len), Some(12));
        assert_eq!(a.u8(ATTR_STA_SUPPORT_P2P_PS), Some(0));
        let w = a.nested(ATTR_STA_WME);
        assert_eq!(
            (w.u8(STA_WME_UAPSD_QUEUES), w.u8(STA_WME_MAX_SP)),
            (Some(0x0f), Some(1))
        );
        let f = a.get(ATTR_STA_FLAGS2).unwrap();
        let mask = u32::from_ne_bytes(f[..4].try_into().unwrap());
        let set = u32::from_ne_bytes(f[4..].try_into().unwrap());
        assert_eq!(mask, (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4));
        assert_eq!(set, 1 << 3); // WME only: not authorized
        assert_eq!(mask & ((1 << 5) | (1 << 7)), 0); // auth/assoc left to the kernel
        // a station without WMM: no WME flag, no STA_WME
        let v = new_station(&NewStation {
            wmm_qos_info: None,
            ..s
        });
        let a = Attrs::parse(&v);
        assert!(!a.has(ATTR_STA_WME));
        assert_eq!(
            u32::from_ne_bytes(a.get(ATTR_STA_FLAGS2).unwrap()[4..].try_into().unwrap()),
            0
        );

        let buf = set_station_authorized(3, &MAC, true);

        let a = Attrs::parse(&buf);
        assert_eq!(a.get(ATTR_STA_FLAGS2), Some(&sta_flags2(2, 2)[..]));
        let buf = set_station_authorized(3, &MAC, false);
        let a = Attrs::parse(&buf);
        assert_eq!(a.get(ATTR_STA_FLAGS2), Some(&sta_flags2(2, 0)[..]));
        assert!(Attrs::parse(&del_station(3, Some(&MAC))).has(ATTR_MAC));
        assert!(!Attrs::parse(&del_station(3, None)).has(ATTR_MAC));
        assert_eq!(
            Attrs::parse(&probe_client(3, &MAC)).get(ATTR_MAC),
            Some(&MAC[..])
        );
    }

    #[test]
    fn key_layouts() {
        let tk = [0x9b; 16];
        let buf = new_key(3, Some(&MAC), 0, CIPHER_CCMP, &tk);
        let a = Attrs::parse(&buf);
        assert_eq!(a.get(ATTR_MAC), Some(&MAC[..]));
        let k = a.nested(ATTR_KEY);
        assert_eq!(k.get(KEY_DATA), Some(&tk[..]));
        assert_eq!(k.u32(KEY_CIPHER), Some(0x000f_ac04));
        assert_eq!(k.u8(KEY_IDX), Some(0));
        let buf = new_key(3, None, 1, CIPHER_CCMP, &tk);
        let a = Attrs::parse(&buf);
        assert!(!a.has(ATTR_MAC));
        assert_eq!(a.nested(ATTR_KEY).u8(KEY_IDX), Some(1));
        let buf = set_default_group_key(3, 2);
        let a = Attrs::parse(&buf);
        let k = a.nested(ATTR_KEY);
        assert_eq!(k.u8(KEY_IDX), Some(2));
        assert!(k.has(KEY_DEFAULT));
        assert_eq!(
            k.type_set(KEY_DEFAULT_TYPES),
            vec![KEY_DEFAULT_TYPE_MULTICAST]
        );
        assert_eq!(Attrs::parse(&get_key(3, 1)).u8(ATTR_KEY_IDX), Some(1));
        // GET_KEY replies: mac80211 gives a 6-octet CCMP PN, little-endian
        let mut r = Builder::new();
        r.put(ATTR_KEY_SEQ, &[5, 0, 0, 0, 0, 0]);
        assert_eq!(
            key_seq(&Attrs::parse(r.bytes())),
            Some([5, 0, 0, 0, 0, 0, 0, 0])
        );
        let mut r = Builder::new();
        r.nested(ATTR_KEY, |k| {
            k.put(KEY_SEQ, &[7, 1]);
        });
        assert_eq!(
            key_seq(&Attrs::parse(r.bytes())),
            Some([7, 1, 0, 0, 0, 0, 0, 0])
        );
        assert_eq!(key_seq(&Attrs::parse(&[])), None);
    }

    fn cookie_attr(b: &mut Builder, c: u64) {
        b.put(ATTR_COOKIE, &c.to_ne_bytes());
    }

    #[test]
    fn events() {
        let mut b = Builder::new();
        b.u32(ATTR_WIPHY, 0)
            .u32(ATTR_IFINDEX, 3)
            .u32(ATTR_WIPHY_FREQ, 5180)
            .u32(ATTR_RX_SIGNAL_DBM, (-57i32) as u32)
            .put(ATTR_FRAME, &[0xb0, 0]);
        assert_eq!(
            ApEvent::parse(CMD_FRAME, b.bytes()),
            Some(ApEvent::Frame {
                ifindex: 3,
                freq: Some(5180),
                signal_dbm: Some(-57),
                frame: vec![0xb0, 0]
            })
        );
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 3).put(ATTR_FRAME, &[0]);
        cookie_attr(&mut b, 0x1122_3344_5566);
        b.flag(ATTR_ACK);
        assert_eq!(
            ApEvent::parse(CMD_FRAME_TX_STATUS, b.bytes()),
            Some(ApEvent::TxStatus {
                ifindex: 3,
                cookie: 0x1122_3344_5566,
                ack: true
            })
        );
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 3)
            .put(ATTR_MAC, &MAC)
            .u16(ATTR_CONTROL_PORT_ETHERTYPE, ETH_P_PAE)
            .flag(ATTR_CONTROL_PORT_NO_ENCRYPT)
            .put(ATTR_FRAME, &[1, 3, 0, 5]);
        assert_eq!(
            ApEvent::parse(CMD_CONTROL_PORT_FRAME, b.bytes()),
            Some(ApEvent::ControlPort {
                ifindex: 3,
                src: MAC,
                ethertype: 0x888e,
                frame: vec![1, 3, 0, 5],
                unencrypted: true
            })
        );
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 3).put(ATTR_MAC, &MAC);
        assert_eq!(
            ApEvent::parse(CMD_UNEXPECTED_FRAME, b.bytes()),
            Some(ApEvent::Unexpected {
                ifindex: 3,
                mac: MAC
            })
        );
        assert!(matches!(
            ApEvent::parse(CMD_DEL_STATION, b.bytes()),
            Some(ApEvent::DelStation { .. })
        ));
        cookie_attr(&mut b, 9);
        assert_eq!(
            ApEvent::parse(CMD_PROBE_CLIENT, b.bytes()),
            Some(ApEvent::ProbeClient {
                ifindex: 3,
                mac: MAC,
                cookie: 9,
                ack: false
            })
        );
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 4).put(ATTR_MAC, &MAC);
        b.nested(ATTR_CQM, |c| {
            c.u32(ATTR_CQM_PKT_LOSS_EVENT, 50);
        });
        let e = ApEvent::parse(CMD_NOTIFY_CQM, b.bytes()).unwrap();
        assert_eq!(
            e,
            ApEvent::LowAck {
                ifindex: 4,
                mac: MAC,
                packets: 50
            }
        );
        assert_eq!(e.ifindex(), 4);
        // RSSI CQM events (no packet loss) are not low-ACK reports
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 4).put(ATTR_MAC, &MAC);
        b.nested(ATTR_CQM, |c| {
            c.u32(3, 1);
        });
        assert_eq!(ApEvent::parse(CMD_NOTIFY_CQM, b.bytes()), None);
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 4);
        assert_eq!(
            ApEvent::parse(CMD_STOP_AP, b.bytes()),
            Some(ApEvent::StopAp { ifindex: 4 })
        );
        assert_eq!(ApEvent::parse(CMD_GET_WIPHY, b.bytes()), None);
        // no interface index: not ours
        assert_eq!(ApEvent::parse(CMD_STOP_AP, &[]), None);
        // a reply cookie
        let mut r = Builder::new();
        cookie_attr(&mut r, 77);
        assert_eq!(cookie(&Attrs::parse(r.bytes())), Some(77));
    }

    #[test]
    fn ap_caps_from_a_split_dump() {
        let mut m1 = Builder::new();
        m1.u32(ATTR_WIPHY, 0)
            .u32(
                ATTR_FEATURE_FLAGS,
                FEATURE_FULL_AP_CLIENT_STATE | FEATURE_SK_TX_STATUS,
            )
            .u32(ATTR_PROBE_RESP_OFFLOAD, 0x7)
            .u32(ATTR_MAX_AP_ASSOC_STA, 32)
            .put(
                ATTR_CIPHER_SUITES,
                &suites(&[
                    0x000f_ac01,
                    0x000f_ac05,
                    0x000f_ac02,
                    CIPHER_CCMP,
                    0x000f_ac06,
                ]),
            )
            .flag(ATTR_SUPPORT_AP_UAPSD);
        m1.nested(ATTR_WIPHY_BANDS, |bands| {
            bands.nested(BAND_5GHZ, |b| {
                b.u16(BAND_ATTR_HT_CAPA, 0x19ef)
                    .put(BAND_ATTR_HT_MCS_SET, &[0xff; 16])
                    .u8(BAND_ATTR_HT_AMPDU_FACTOR, 3)
                    .u8(BAND_ATTR_HT_AMPDU_DENSITY, 6)
                    .u32(BAND_ATTR_VHT_CAPA, 0x338b_79b1)
                    .put(BAND_ATTR_VHT_MCS_SET, &[0xfe, 0xff, 0, 0, 0xfe, 0xff, 0, 0]);
                b.nested(BAND_ATTR_RATES, |r| {
                    for (i, rate) in [60u32, 90, 120].iter().enumerate() {
                        r.nested(i as u16, |x| {
                            x.u32(BITRATE_ATTR_RATE, *rate);
                        });
                    }
                });
            });
        });
        let mut m2 = Builder::new();
        // EXT_FEATURES: bits 26 (control port), 42, 48
        let mut ext = vec![0u8; 7];
        ext[3] |= 1 << 2;
        ext[5] |= 1 << 2;
        ext[6] |= 1;
        m2.u32(ATTR_WIPHY, 0).put(ATTR_EXT_FEATURES, &ext);
        let mut c = ApCaps::default();
        c.merge(&Attrs::parse(m1.bytes()));
        c.merge(&Attrs::parse(m2.bytes()));
        assert!(c.control_port_over_nl80211());
        assert!(c.ext_feature(EXT_FEATURE_CONTROL_PORT_NO_PREAUTH));
        assert!(c.ext_feature(EXT_FEATURE_CONTROL_PORT_OVER_NL80211_TX_STATUS));
        assert!(!c.ext_feature(25) && !c.ext_feature(200));
        assert_eq!(c.probe_resp_offload, Some(7));
        assert_eq!(c.max_ap_assoc_sta, Some(32));
        assert!(c.supports_cipher(CIPHER_CCMP) && !c.supports_cipher(0x000f_ac08));
        assert!(!c.device_ap_sme && c.ap_uapsd);
        assert_eq!(
            c.feature_flags & FEATURE_FULL_AP_CLIENT_STATE,
            FEATURE_FULL_AP_CLIENT_STATE
        );
        let b5 = &c.bands[&BAND_5GHZ];
        assert_eq!(b5.ht_cap, Some(0x19ef));
        assert_eq!((b5.ampdu_factor, b5.ampdu_density), (Some(3), Some(6)));
        assert_eq!(b5.vht_cap, Some(0x338b_79b1));
        assert_eq!(b5.vht_mcs.unwrap()[0], 0xfe);
        assert_eq!(b5.rates, vec![60, 90, 120]);
    }
}
