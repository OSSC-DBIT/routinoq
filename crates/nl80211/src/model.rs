//! nl80211 data, parsed from netlink attributes. Pure code: no sockets, so it is tested on any OS.

use crate::attr::{Attrs, u32_of};
use crate::consts::*;
use std::collections::BTreeMap;

/// Channel number for a frequency in MHz (2.4, 5 and 6 GHz bands).
pub fn freq_to_channel(freq: u32) -> Option<u32> {
    match freq {
        2412..=2472 => Some((freq - 2407) / 5),
        2484 => Some(14),
        4910..=5895 => Some((freq - 5000) / 5),
        5935 => Some(2),
        5955..=7115 => Some((freq - 5950) / 5),
        _ => None,
    }
}

/// Frequency in MHz of a channel number in the 2.4 GHz or 5 GHz band.
pub fn channel_to_freq(band: Band, ch: u32) -> Option<u32> {
    match band {
        Band::G2_4 if (1..=13).contains(&ch) => Some(2407 + 5 * ch),
        Band::G2_4 if ch == 14 => Some(2484),
        Band::G5 if (32..=177).contains(&ch) => Some(5000 + 5 * ch),
        _ => None,
    }
}

/// The bands this tool cares about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Band {
    G2_4,
    G5,
    G6,
    G60,
}

impl Band {
    pub fn from_nl(id: u16) -> Option<Band> {
        match id {
            BAND_2GHZ => Some(Band::G2_4),
            BAND_5GHZ => Some(Band::G5),
            BAND_6GHZ => Some(Band::G6),
            BAND_60GHZ => Some(Band::G60),
            _ => None,
        }
    }
    pub fn of_freq(freq: u32) -> Option<Band> {
        match freq {
            2400..=2500 => Some(Band::G2_4),
            4900..=5925 => Some(Band::G5),
            5926..=7125 => Some(Band::G6),
            57000..=71000 => Some(Band::G60),
            _ => None,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Band::G2_4 => "2.4 GHz",
            Band::G5 => "5 GHz",
            Band::G6 => "6 GHz",
            Band::G60 => "60 GHz",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Channel {
    pub freq: u32,
    pub disabled: bool,
    /// "No initiating radiation": the radio may not start transmitting here (no AP).
    pub no_ir: bool,
    pub radar: bool,
    pub indoor_only: bool,
    pub no_ht40_minus: bool,
    pub no_ht40_plus: bool,
    pub no_80mhz: bool,
    pub no_160mhz: bool,
    pub max_power_mbm: Option<u32>,
}

impl Channel {
    pub fn number(&self) -> Option<u32> {
        freq_to_channel(self.freq)
    }
    /// May an access point beacon on this channel (as a 20 MHz primary or as part of a wider one)?
    pub fn ap_ok(&self) -> bool {
        !self.disabled && !self.no_ir && !self.radar
    }
    fn parse(a: &Attrs) -> Option<Channel> {
        Some(Channel {
            freq: a.u32(FREQUENCY_ATTR_FREQ)?,
            disabled: a.has(FREQUENCY_ATTR_DISABLED),
            no_ir: a.has(FREQUENCY_ATTR_NO_IR),
            radar: a.has(FREQUENCY_ATTR_RADAR),
            indoor_only: a.has(FREQUENCY_ATTR_INDOOR_ONLY),
            no_ht40_minus: a.has(FREQUENCY_ATTR_NO_HT40_MINUS),
            no_ht40_plus: a.has(FREQUENCY_ATTR_NO_HT40_PLUS),
            no_80mhz: a.has(FREQUENCY_ATTR_NO_80MHZ),
            no_160mhz: a.has(FREQUENCY_ATTR_NO_160MHZ),
            max_power_mbm: a.u32(FREQUENCY_ATTR_MAX_TX_POWER),
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct BandInfo {
    pub id: u16,
    pub ht: bool,
    pub vht: bool,
    /// Keyed by frequency (split dumps deliver a band's channels in several messages).
    pub channels: BTreeMap<u32, Channel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limit {
    pub max: u32,
    pub types: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combination {
    pub limits: Vec<Limit>,
    pub max_interfaces: u32,
    pub num_channels: u32,
    pub beacon_interval_match: bool,
}

/// One radio (phy), merged from all messages of a split GET_WIPHY dump.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Wiphy {
    pub index: u32,
    pub name: String,
    pub modes: Vec<u32>,
    pub software_modes: Vec<u32>,
    pub antenna_tx: Option<u32>,
    pub antenna_rx: Option<u32>,
    pub combinations: Vec<Combination>,
    pub bands: BTreeMap<u16, BandInfo>,
}

impl Wiphy {
    /// Add the parts carried by one dump message (attributes of a NEW_WIPHY message).
    pub fn merge(&mut self, a: &Attrs) {
        if let Some(i) = a.u32(ATTR_WIPHY) {
            self.index = i;
        }
        if let Some(n) = a.string(ATTR_WIPHY_NAME) {
            self.name = n;
        }
        for (ty, set) in [
            (ATTR_SUPPORTED_IFTYPES, &mut self.modes),
            (ATTR_SOFTWARE_IFTYPES, &mut self.software_modes),
        ] {
            if a.has(ty) {
                set.extend(a.type_set(ty).into_iter().map(u32::from));
                set.sort_unstable();
                set.dedup();
            }
        }
        if let Some(v) = a.u32(ATTR_WIPHY_ANTENNA_AVAIL_TX) {
            self.antenna_tx = Some(v);
        }
        if let Some(v) = a.u32(ATTR_WIPHY_ANTENNA_AVAIL_RX) {
            self.antenna_rx = Some(v);
        }
        for c in a.array(ATTR_INTERFACE_COMBINATIONS) {
            let ca = Attrs::parse(c);
            let limits = ca
                .array(IFACE_COMB_LIMITS)
                .into_iter()
                .filter_map(|l| {
                    let la = Attrs::parse(l);
                    let mut types: Vec<u32> = la
                        .type_set(IFACE_LIMIT_TYPES)
                        .into_iter()
                        .map(u32::from)
                        .collect();
                    types.sort_unstable();
                    Some(Limit {
                        max: la.u32(IFACE_LIMIT_MAX)?,
                        types,
                    })
                })
                .collect();
            if let (Some(max_interfaces), Some(num_channels)) =
                (ca.u32(IFACE_COMB_MAXNUM), ca.u32(IFACE_COMB_NUM_CHANNELS))
            {
                self.combinations.push(Combination {
                    limits,
                    max_interfaces,
                    num_channels,
                    beacon_interval_match: ca.has(IFACE_COMB_STA_AP_BI_MATCH),
                });
            }
        }
        if let Some(bands) = a.get(ATTR_WIPHY_BANDS) {
            for (id, payload) in crate::attr::iter(bands) {
                let b = self.bands.entry(id).or_insert_with(|| BandInfo {
                    id,
                    ..Default::default()
                });
                let ba = Attrs::parse(payload);
                b.ht |= ba.has(BAND_ATTR_HT_CAPA);
                b.vht |= ba.has(BAND_ATTR_VHT_CAPA);
                for f in ba.array(BAND_ATTR_FREQS) {
                    if let Some(ch) = Channel::parse(&Attrs::parse(f)) {
                        b.channels.insert(ch.freq, ch);
                    }
                }
            }
        }
    }

    pub fn channel(&self, freq: u32) -> Option<&Channel> {
        self.bands.values().find_map(|b| b.channels.get(&freq))
    }

    pub fn band_of(&self, freq: u32) -> Option<&BandInfo> {
        self.bands.values().find(|b| b.channels.contains_key(&freq))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegRule {
    pub start_khz: u32,
    pub end_khz: u32,
    pub max_bw_khz: u32,
    pub max_eirp_mbm: u32,
    pub flags: u32,
}

impl RegRule {
    pub fn flag_names(&self) -> Vec<&'static str> {
        [
            (RRF_NO_OFDM, "NO-OFDM"),
            (RRF_NO_OUTDOOR, "NO-OUTDOOR"),
            (RRF_DFS, "DFS"),
            (RRF_PTP_ONLY, "PTP-ONLY"),
            (RRF_PTMP_ONLY, "PTMP-ONLY"),
            (RRF_NO_IR, "NO-IR"),
            (RRF_AUTO_BW, "AUTO-BW"),
            (RRF_NO_HT40MINUS, "NO-HT40MINUS"),
            (RRF_NO_HT40PLUS, "NO-HT40PLUS"),
            (RRF_NO_80MHZ, "NO-80MHZ"),
            (RRF_NO_160MHZ, "NO-160MHZ"),
        ]
        .into_iter()
        .filter(|(bit, _)| self.flags & bit != 0)
        .map(|(_, n)| n)
        .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegDomain {
    pub alpha2: String,
    /// Set for a phy's own (self-managed) domain; None for the global one.
    pub wiphy: Option<u32>,
    pub rules: Vec<RegRule>,
}

impl RegDomain {
    pub fn parse(a: &Attrs) -> Option<RegDomain> {
        let alpha2 = a.string(ATTR_REG_ALPHA2)?;
        let rules = a
            .array(ATTR_REG_RULES)
            .into_iter()
            .filter_map(|r| {
                let ra = Attrs::parse(r);
                Some(RegRule {
                    start_khz: ra.u32(ATTR_FREQ_RANGE_START)?,
                    end_khz: ra.u32(ATTR_FREQ_RANGE_END)?,
                    max_bw_khz: ra.u32(ATTR_FREQ_RANGE_MAX_BW).unwrap_or(0),
                    max_eirp_mbm: ra.u32(ATTR_POWER_RULE_MAX_EIRP).unwrap_or(0),
                    flags: ra.u32(ATTR_REG_RULE_FLAGS).unwrap_or(0),
                })
            })
            .collect();
        Some(RegDomain {
            alpha2,
            wiphy: a.u32(ATTR_WIPHY),
            rules,
        })
    }
}

/// One BSS from a scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bss {
    pub bssid: [u8; 6],
    pub freq: u32,
    pub signal_mbm: Option<i32>,
    pub ssid: Option<Vec<u8>>,
    pub seen_ms_ago: Option<u32>,
    pub associated: bool,
}

impl Bss {
    /// From the attributes of a NEW_SCAN_RESULTS dump message (the BSS is nested in ATTR_BSS).
    pub fn parse(msg: &Attrs) -> Option<Bss> {
        let b = msg.nested(ATTR_BSS);
        let bssid: [u8; 6] = b.get(BSS_BSSID)?.get(..6)?.try_into().ok()?;
        let ies = b
            .get(BSS_INFORMATION_ELEMENTS)
            .or_else(|| b.get(BSS_BEACON_IES));
        Some(Bss {
            bssid,
            freq: b.u32(BSS_FREQUENCY)?,
            signal_mbm: b.i32(BSS_SIGNAL_MBM),
            ssid: ies.and_then(ssid_from_ies),
            seen_ms_ago: b.u32(BSS_SEEN_MS_AGO),
            associated: b.u32(BSS_STATUS).is_some(),
        })
    }
    pub fn ssid_lossy(&self) -> String {
        match &self.ssid {
            None => "?".into(),
            Some(s) if s.is_empty() || s.iter().all(|&c| c == 0) => "(hidden)".into(),
            Some(s) => s
                .iter()
                .map(|&c| {
                    if (0x20..0x7f).contains(&c) {
                        c as char
                    } else {
                        '?'
                    }
                })
                .collect(),
        }
    }
}

/// SSID element (id 0) from 802.11 information elements.
pub fn ssid_from_ies(ies: &[u8]) -> Option<Vec<u8>> {
    let mut i = 0;
    while i + 2 <= ies.len() {
        let (id, len) = (ies[i], ies[i + 1] as usize);
        let body = ies.get(i + 2..i + 2 + len)?;
        if id == 0 {
            return Some(body.to_vec());
        }
        i += 2 + len;
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Interface {
    pub ifindex: u32,
    pub name: String,
    pub iftype: u32,
    pub wiphy: u32,
    pub mac: Option<[u8; 6]>,
    pub freq: Option<u32>,
    pub width: Option<u32>,
    pub center_freq1: Option<u32>,
    pub center_freq2: Option<u32>,
    pub txpower_mbm: Option<u32>,
    pub ssid: Option<Vec<u8>>,
}

impl Interface {
    pub fn parse(a: &Attrs) -> Option<Interface> {
        Some(Interface {
            ifindex: a.u32(ATTR_IFINDEX)?,
            name: a.string(ATTR_IFNAME).unwrap_or_default(),
            iftype: a.u32(ATTR_IFTYPE).unwrap_or(0),
            wiphy: a.u32(ATTR_WIPHY).unwrap_or(0),
            mac: a.get(ATTR_MAC).and_then(|m| m.get(..6)?.try_into().ok()),
            freq: a.u32(ATTR_WIPHY_FREQ),
            width: a.u32(ATTR_CHANNEL_WIDTH),
            center_freq1: a.u32(ATTR_CENTER_FREQ1),
            center_freq2: a.u32(ATTR_CENTER_FREQ2),
            txpower_mbm: a.u32(ATTR_WIPHY_TX_POWER_LEVEL),
            ssid: a.get(ATTR_SSID).map(<[u8]>::to_vec),
        })
    }
}

/// Channel width in MHz for an nl80211_chan_width value.
pub fn width_mhz(w: u32) -> Option<u32> {
    match w {
        CHAN_WIDTH_20_NOHT | CHAN_WIDTH_20 => Some(20),
        CHAN_WIDTH_40 => Some(40),
        CHAN_WIDTH_80 => Some(80),
        CHAN_WIDTH_80P80 | CHAN_WIDTH_160 => Some(160),
        CHAN_WIDTH_5 => Some(5),
        CHAN_WIDTH_10 => Some(10),
        _ => None,
    }
}

pub fn iftype_name(t: u32) -> &'static str {
    match t {
        IFTYPE_ADHOC => "IBSS",
        IFTYPE_STATION => "station",
        IFTYPE_AP => "AP",
        IFTYPE_AP_VLAN => "AP/VLAN",
        IFTYPE_WDS => "WDS",
        IFTYPE_MONITOR => "monitor",
        IFTYPE_MESH_POINT => "mesh",
        IFTYPE_P2P_CLIENT => "P2P-client",
        IFTYPE_P2P_GO => "P2P-GO",
        IFTYPE_P2P_DEVICE => "P2P-device",
        IFTYPE_OCB => "OCB",
        IFTYPE_NAN => "NAN",
        _ => "unknown",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Station {
    pub mac: [u8; 6],
    pub inactive_ms: Option<u32>,
    pub connected_s: Option<u32>,
    pub signal_dbm: Option<i8>,
    pub signal_avg_dbm: Option<i8>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    /// In units of 100 kbit/s.
    pub tx_bitrate: Option<u32>,
    pub rx_bitrate: Option<u32>,
}

impl Station {
    pub fn parse(a: &Attrs) -> Option<Station> {
        let mac: [u8; 6] = a.get(ATTR_MAC)?.get(..6)?.try_into().ok()?;
        let s = a.nested(ATTR_STA_INFO);
        let rate = |ty| rate_100kbps(&s.nested(ty));
        Some(Station {
            mac,
            inactive_ms: s.u32(STA_INFO_INACTIVE_TIME),
            connected_s: s.u32(STA_INFO_CONNECTED_TIME),
            signal_dbm: s.u8(STA_INFO_SIGNAL).map(|v| v as i8),
            signal_avg_dbm: s.u8(STA_INFO_SIGNAL_AVG).map(|v| v as i8),
            rx_bytes: s
                .u64(STA_INFO_RX_BYTES64)
                .or_else(|| s.u32(STA_INFO_RX_BYTES).map(u64::from)),
            tx_bytes: s
                .u64(STA_INFO_TX_BYTES64)
                .or_else(|| s.u32(STA_INFO_TX_BYTES).map(u64::from)),
            tx_bitrate: rate(STA_INFO_TX_BITRATE),
            rx_bitrate: rate(STA_INFO_RX_BITRATE),
        })
    }
}

/// A station's TX or RX rate (nested NL80211_RATE_INFO_*) in units of 100 kbit/s: the
/// kernel's BITRATE32/BITRATE when it sent one (> 0), else computed from the HT/VHT MCS fields
/// the same way cfg80211 does. None when neither is there (e.g. a driver without TX rate reports).
pub fn rate_100kbps(r: &Attrs) -> Option<u32> {
    if let Some(v) = r
        .u32(RATE_INFO_BITRATE32)
        .or_else(|| r.u16(RATE_INFO_BITRATE).map(u32::from))
        .filter(|v| *v > 0)
    {
        return Some(v);
    }
    let sgi = r.has(RATE_INFO_SHORT_GI);
    let bw = if r.has(RATE_INFO_160_MHZ_WIDTH) || r.has(RATE_INFO_80P80_MHZ_WIDTH) {
        160
    } else if r.has(RATE_INFO_80_MHZ_WIDTH) {
        80
    } else if r.has(RATE_INFO_40_MHZ_WIDTH) {
        40
    } else if r.has(RATE_INFO_10_MHZ_WIDTH) || r.has(RATE_INFO_5_MHZ_WIDTH) {
        return None; // cfg80211 computes no rate for 5/10 MHz either
    } else {
        20
    };
    if let Some(mcs) = r.u8(RATE_INFO_VHT_MCS) {
        return vht_bitrate(mcs, r.u8(RATE_INFO_VHT_NSS).unwrap_or(1), bw, sgi);
    }
    if let Some(mcs) = r.u8(RATE_INFO_MCS) {
        return ht_bitrate(mcs, bw == 40, sgi);
    }
    None
}

fn round_100k(bps: u64, sgi: bool) -> Option<u32> {
    let bps = if sgi { bps / 9 * 10 } else { bps };
    u32::try_from((bps + 50_000) / 100_000)
        .ok()
        .filter(|v| *v > 0)
}

/// 802.11n rate (cfg80211_calculate_bitrate_ht) in 100 kbit/s; MCS 0-31.
pub fn ht_bitrate(mcs: u8, bw40: bool, sgi: bool) -> Option<u32> {
    if mcs >= 32 {
        return None;
    }
    let modulation = u64::from(mcs & 7);
    let streams = u64::from(mcs >> 3) + 1;
    let base: u64 = if bw40 { 13_500_000 } else { 6_500_000 };
    let factor = match modulation {
        0..=3 => modulation + 1,
        4 => modulation + 2,
        _ => modulation + 3,
    };
    round_100k(base * factor * streams, sgi)
}

/// 802.11ac rate (cfg80211_calculate_bitrate_vht) in 100 kbit/s; MCS 0-11 (10/11 are vendor
/// extensions cfg80211 also accepts), NSS 1-8, width 20/40/80/160 MHz.
pub fn vht_bitrate(mcs: u8, nss: u8, bw: u32, sgi: bool) -> Option<u32> {
    const BASE: [[u64; 12]; 4] = [
        [
            6_500_000,
            13_000_000,
            19_500_000,
            26_000_000,
            39_000_000,
            52_000_000,
            58_500_000,
            65_000_000,
            78_000_000,
            86_700_000,
            97_500_000,
            108_300_000,
        ],
        [
            13_500_000,
            27_000_000,
            40_500_000,
            54_000_000,
            81_000_000,
            108_000_000,
            121_500_000,
            135_000_000,
            162_000_000,
            180_000_000,
            202_500_000,
            225_000_000,
        ],
        [
            29_300_000,
            58_500_000,
            87_800_000,
            117_000_000,
            175_500_000,
            234_000_000,
            263_300_000,
            292_500_000,
            351_000_000,
            390_000_000,
            438_800_000,
            487_500_000,
        ],
        [
            58_500_000,
            117_000_000,
            175_500_000,
            234_000_000,
            351_000_000,
            468_000_000,
            526_500_000,
            585_000_000,
            702_000_000,
            780_000_000,
            877_500_000,
            975_000_000,
        ],
    ];
    let row = match bw {
        20 => 0,
        40 => 1,
        80 => 2,
        160 => 3,
        _ => return None,
    };
    if mcs > 11 || !(1..=8).contains(&nss) {
        return None;
    }
    round_100k(BASE[row][usize::from(mcs)] * u64::from(nss), sgi)
}

/// A generic netlink family: its id and multicast groups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Family {
    pub id: u16,
    pub groups: Vec<(String, u32)>,
}

impl Family {
    pub fn parse(a: &Attrs) -> Option<Family> {
        let id = a.u16(CTRL_ATTR_FAMILY_ID)?;
        let groups = a
            .array(CTRL_ATTR_MCAST_GROUPS)
            .into_iter()
            .filter_map(|g| {
                let ga = Attrs::parse(g);
                Some((
                    ga.string(CTRL_ATTR_MCAST_GRP_NAME)?,
                    ga.get(CTRL_ATTR_MCAST_GRP_ID).and_then(u32_of)?,
                ))
            })
            .collect();
        Some(Family { id, groups })
    }
    pub fn group(&self, name: &str) -> Option<u32> {
        self.groups
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, id)| *id)
    }
}

pub fn mac_string(m: &[u8; 6]) -> String {
    m.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::Builder;

    fn chan(b: &mut Builder, idx: u16, freq: u32, flags: &[u16], pwr: u32) {
        b.nested(idx, |c| {
            c.u32(FREQUENCY_ATTR_FREQ, freq);
            for f in flags {
                c.flag(*f);
            }
            c.u32(FREQUENCY_ATTR_MAX_TX_POWER, pwr);
        });
    }

    /// Two messages of a split dump, as the kernel sends them: band 5 GHz split across both.
    fn split_dump() -> (Vec<u8>, Vec<u8>) {
        let mut m1 = Builder::new();
        m1.u32(ATTR_WIPHY, 0).string(ATTR_WIPHY_NAME, "phy0");
        m1.nested(ATTR_SUPPORTED_IFTYPES, |s| {
            s.flag(IFTYPE_STATION as u16)
                .flag(IFTYPE_AP as u16)
                .flag(IFTYPE_ADHOC as u16);
        });
        m1.u32(ATTR_WIPHY_ANTENNA_AVAIL_TX, 1)
            .u32(ATTR_WIPHY_ANTENNA_AVAIL_RX, 1);
        m1.nested(ATTR_WIPHY_BANDS, |bands| {
            bands.nested(BAND_2GHZ, |b| {
                b.put(BAND_ATTR_HT_CAPA, &[0, 0]);
                b.nested(BAND_ATTR_FREQS, |f| {
                    chan(f, 0, 2412, &[], 2000);
                    chan(f, 1, 2467, &[FREQUENCY_ATTR_NO_IR], 2000);
                });
            });
            bands.nested(BAND_5GHZ, |b| {
                b.put(BAND_ATTR_HT_CAPA, &[0, 0])
                    .put(BAND_ATTR_VHT_CAPA, &[0, 0, 0, 0]);
                b.nested(BAND_ATTR_FREQS, |f| chan(f, 0, 5180, &[], 3000));
            });
        });
        let mut m2 = Builder::new();
        m2.u32(ATTR_WIPHY, 0);
        m2.nested(ATTR_WIPHY_BANDS, |bands| {
            bands.nested(BAND_5GHZ, |b| {
                b.nested(BAND_ATTR_FREQS, |f| {
                    chan(f, 0, 5200, &[FREQUENCY_ATTR_NO_IR], 3000);
                    chan(
                        f,
                        1,
                        5260,
                        &[FREQUENCY_ATTR_NO_IR, FREQUENCY_ATTR_RADAR],
                        2400,
                    );
                });
            });
        });
        m2.nested(ATTR_INTERFACE_COMBINATIONS, |cs| {
            cs.nested(1, |c| {
                c.nested(IFACE_COMB_LIMITS, |ls| {
                    ls.nested(1, |l| {
                        l.u32(IFACE_LIMIT_MAX, 2).nested(IFACE_LIMIT_TYPES, |t| {
                            t.flag(IFTYPE_STATION as u16);
                        });
                    });
                    ls.nested(2, |l| {
                        l.u32(IFACE_LIMIT_MAX, 2).nested(IFACE_LIMIT_TYPES, |t| {
                            t.flag(IFTYPE_AP as u16).flag(IFTYPE_P2P_GO as u16);
                        });
                    });
                });
                c.u32(IFACE_COMB_MAXNUM, 4).u32(IFACE_COMB_NUM_CHANNELS, 1);
            });
        });
        (m1.into_vec(), m2.into_vec())
    }

    #[test]
    fn wiphy_split_dump_merges() {
        let (a, b) = split_dump();
        let mut w = Wiphy::default();
        w.merge(&Attrs::parse(&a));
        w.merge(&Attrs::parse(&b));
        assert_eq!(w.name, "phy0");
        assert_eq!(w.modes, vec![IFTYPE_ADHOC, IFTYPE_STATION, IFTYPE_AP]);
        assert_eq!(w.antenna_tx, Some(1));
        let b5 = &w.bands[&BAND_5GHZ];
        assert!(b5.ht && b5.vht);
        assert_eq!(
            b5.channels.keys().copied().collect::<Vec<_>>(),
            vec![5180, 5200, 5260]
        );
        assert!(w.channel(5180).unwrap().ap_ok());
        assert!(!w.channel(5200).unwrap().ap_ok());
        assert!(w.channel(5260).unwrap().radar);
        assert_eq!(w.channel(2412).unwrap().max_power_mbm, Some(2000));
        assert_eq!(w.combinations.len(), 1);
        let c = &w.combinations[0];
        assert_eq!((c.max_interfaces, c.num_channels), (4, 1));
        assert_eq!(
            c.limits[1],
            Limit {
                max: 2,
                types: vec![IFTYPE_AP, IFTYPE_P2P_GO]
            }
        );
    }

    #[test]
    fn regdomain_parses_rules() {
        let mut b = Builder::new();
        b.string(ATTR_REG_ALPHA2, "IN");
        b.nested(ATTR_REG_RULES, |rs| {
            rs.nested(0, |r| {
                r.u32(ATTR_REG_RULE_FLAGS, RRF_DFS | RRF_AUTO_BW)
                    .u32(ATTR_FREQ_RANGE_START, 5_250_000)
                    .u32(ATTR_FREQ_RANGE_END, 5_350_000)
                    .u32(ATTR_FREQ_RANGE_MAX_BW, 80_000)
                    .u32(ATTR_POWER_RULE_MAX_EIRP, 2400);
            });
        });
        let r = RegDomain::parse(&Attrs::parse(b.bytes())).unwrap();
        assert_eq!(r.alpha2, "IN");
        assert_eq!(r.wiphy, None);
        assert_eq!(r.rules[0].flag_names(), vec!["DFS", "AUTO-BW"]);
        assert!(RegDomain::parse(&Attrs::parse(&[])).is_none());
    }

    #[test]
    fn bss_and_ssid() {
        let mut b = Builder::new();
        b.nested(ATTR_BSS, |bss| {
            bss.put(BSS_BSSID, &[0x14, 0xb5, 0xcd, 1, 2, 3])
                .u32(BSS_FREQUENCY, 5745)
                .u32(BSS_SIGNAL_MBM, (-4500i32) as u32)
                .put(
                    BSS_INFORMATION_ELEMENTS,
                    &[1, 2, 0x82, 0x84, 0, 4, b'h', b'o', b'm', b'e'],
                );
        });
        let s = Bss::parse(&Attrs::parse(b.bytes())).unwrap();
        assert_eq!(s.freq, 5745);
        assert_eq!(s.signal_mbm, Some(-4500));
        assert_eq!(s.ssid.as_deref(), Some(&b"home"[..]));
        assert_eq!(s.ssid_lossy(), "home");
        assert_eq!(ssid_from_ies(&[0, 9, 1]), None); // truncated element
        assert_eq!(ssid_from_ies(&[0, 0]), Some(vec![]));
    }

    #[test]
    fn station_and_interface() {
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, 4)
            .string(ATTR_IFNAME, "wlan0")
            .u32(ATTR_IFTYPE, IFTYPE_AP);
        b.u32(ATTR_WIPHY_FREQ, 5180)
            .u32(ATTR_CHANNEL_WIDTH, CHAN_WIDTH_80)
            .u32(ATTR_CENTER_FREQ1, 5210);
        b.u32(ATTR_WIPHY_TX_POWER_LEVEL, 2300);
        let i = Interface::parse(&Attrs::parse(b.bytes())).unwrap();
        assert_eq!(
            (i.ifindex, i.iftype, i.freq, i.width.and_then(width_mhz)),
            (4, IFTYPE_AP, Some(5180), Some(80))
        );

        let mut s = Builder::new();
        s.put(ATTR_MAC, &[0x86, 0xd9, 0x87, 0xe8, 0x88, 0x80]);
        s.nested(ATTR_STA_INFO, |i| {
            i.u32(STA_INFO_INACTIVE_TIME, 120)
                .u8(STA_INFO_SIGNAL, (-42i8) as u8);
            i.nested(STA_INFO_TX_BITRATE, |r| {
                r.u16(RATE_INFO_BITRATE, 4333);
            });
        });
        let st = Station::parse(&Attrs::parse(s.bytes())).unwrap();
        assert_eq!(mac_string(&st.mac), "86:d9:87:e8:88:80");
        assert_eq!(
            (st.inactive_ms, st.signal_dbm, st.tx_bitrate),
            (Some(120), Some(-42), Some(4333))
        );
    }

    #[test]
    fn bitrates_from_mcs_match_cfg80211() {
        // what the board's phone link showed: VHT20 MCS9 short GI = 96.3 Mbit/s
        assert_eq!(vht_bitrate(9, 1, 20, true), Some(963));
        assert_eq!(vht_bitrate(8, 1, 20, true), Some(867));
        assert_eq!(vht_bitrate(9, 1, 80, true), Some(4333));
        assert_eq!(vht_bitrate(9, 2, 80, true), Some(8667));
        assert_eq!(vht_bitrate(0, 1, 20, false), Some(65));
        assert_eq!(vht_bitrate(12, 1, 20, false), None);
        assert_eq!(vht_bitrate(9, 0, 20, false), None);
        assert_eq!(vht_bitrate(9, 1, 10, false), None);
        assert_eq!(ht_bitrate(7, false, false), Some(650));
        assert_eq!(ht_bitrate(15, true, true), Some(3000));
        assert_eq!(ht_bitrate(0, false, false), Some(65));
        assert_eq!(ht_bitrate(32, false, false), None);
    }

    #[test]
    fn station_rate_fallbacks() {
        let sta = |f: &dyn Fn(&mut Builder)| {
            let mut s = Builder::new();
            s.put(ATTR_MAC, &[2, 0, 0, 0, 0, 1]);
            s.nested(ATTR_STA_INFO, |i| {
                i.nested(STA_INFO_TX_BITRATE, |r| f(r));
            });
            Station::parse(&Attrs::parse(s.bytes())).unwrap().tx_bitrate
        };
        // kernel bitrate wins
        assert_eq!(
            sta(&|r| {
                r.u32(RATE_INFO_BITRATE32, 963);
            }),
            Some(963)
        );
        // only MCS fields: computed
        assert_eq!(
            sta(&|r| {
                r.u8(RATE_INFO_VHT_MCS, 9)
                    .u8(RATE_INFO_VHT_NSS, 1)
                    .flag(RATE_INFO_SHORT_GI);
            }),
            Some(963)
        );
        assert_eq!(
            sta(&|r| {
                r.u8(RATE_INFO_MCS, 7).flag(RATE_INFO_40_MHZ_WIDTH);
            }),
            Some(1350)
        );
        // a zero legacy bitrate and nothing else: unknown, not 0
        assert_eq!(
            sta(&|r| {
                r.u16(RATE_INFO_BITRATE, 0);
            }),
            None
        );
        assert_eq!(sta(&|_| {}), None);
        // no TX_BITRATE at all
        let mut s = Builder::new();
        s.put(ATTR_MAC, &[2, 0, 0, 0, 0, 1]);
        s.nested(ATTR_STA_INFO, |i| {
            i.u32(STA_INFO_INACTIVE_TIME, 1);
        });
        assert_eq!(
            Station::parse(&Attrs::parse(s.bytes())).unwrap().tx_bitrate,
            None
        );
    }

    #[test]
    fn family_groups() {
        let mut b = Builder::new();
        b.u16(CTRL_ATTR_FAMILY_ID, 0x1c)
            .string(CTRL_ATTR_FAMILY_NAME, "nl80211");
        b.nested(CTRL_ATTR_MCAST_GROUPS, |gs| {
            gs.nested(1, |g| {
                g.string(CTRL_ATTR_MCAST_GRP_NAME, "scan")
                    .u32(CTRL_ATTR_MCAST_GRP_ID, 5);
            });
            gs.nested(2, |g| {
                g.string(CTRL_ATTR_MCAST_GRP_NAME, "regulatory")
                    .u32(CTRL_ATTR_MCAST_GRP_ID, 6);
            });
        });
        let f = Family::parse(&Attrs::parse(b.bytes())).unwrap();
        assert_eq!(f.id, 0x1c);
        assert_eq!(f.group("scan"), Some(5));
        assert_eq!(f.group("mlme"), None);
    }

    #[test]
    fn channel_numbers() {
        assert_eq!(freq_to_channel(2412), Some(1));
        assert_eq!(freq_to_channel(2484), Some(14));
        assert_eq!(freq_to_channel(5180), Some(36));
        assert_eq!(freq_to_channel(5745), Some(149));
        assert_eq!(channel_to_freq(Band::G5, 36), Some(5180));
        assert_eq!(channel_to_freq(Band::G2_4, 6), Some(2437));
        assert_eq!(channel_to_freq(Band::G2_4, 36), None);
        assert_eq!(Band::of_freq(5180), Some(Band::G5));
    }

    #[test]
    fn parsers_survive_garbage() {
        let mut x: u64 = 0xABCD_EF01_2345_6789;
        for _ in 0..3000 {
            let n = (x % 160) as usize;
            let mut buf = vec![0u8; n];
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let a = Attrs::parse(&buf);
            let mut w = Wiphy::default();
            w.merge(&a);
            let _ = (
                RegDomain::parse(&a),
                Bss::parse(&a),
                Interface::parse(&a),
                Station::parse(&a),
                Family::parse(&a),
            );
        }
    }
}
