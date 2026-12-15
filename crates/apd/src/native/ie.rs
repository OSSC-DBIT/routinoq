//! Information elements (IEEE 802.11-2020 9.4.2): parsing what stations send, and building the
//! AP's beacon, probe response and association response elements.
//!
//! The AP side mirrors hostapd's defaults for a WPA2-PSK/CCMP BSS: ESS + Privacy (+ Short Slot
//! Time on 2.4 GHz), OFDM basic rates 6/12/24 Mbit/s on 5 GHz and 1/2/5.5/11 on 2.4 GHz, a
//! Country element from the regulatory channel list, HT/VHT capabilities taken from the wiphy
//! and limited to the chosen width, the RSNE `30 14 01 00 00 0f ac 04 01 00 00 0f ac 04 01 00
//! 00 0f ac 02 0c 00` and the WMM Parameter element with the standard EDCA values (the ones
//! mac80211 also uses by default).

use std::fmt;

pub const EID_SSID: u8 = 0;
pub const EID_SUPP_RATES: u8 = 1;
pub const EID_DS_PARAMS: u8 = 3;
pub const EID_COUNTRY: u8 = 7;
pub const EID_ERP: u8 = 42;
pub const EID_HT_CAP: u8 = 45;
pub const EID_RSN: u8 = 48;
pub const EID_EXT_SUPP_RATES: u8 = 50;
pub const EID_HT_OP: u8 = 61;
pub const EID_EXT_CAP: u8 = 127;
pub const EID_VHT_CAP: u8 = 191;
pub const EID_VHT_OP: u8 = 192;
pub const EID_VENDOR: u8 = 221;

pub const HT_CAP_LEN: usize = 26;
pub const VHT_CAP_LEN: usize = 12;

/// Cipher and AKM suites as nl80211 numbers them (OUI << 8 | type).
pub const SUITE_CCMP: u32 = 0x000f_ac04;
pub const SUITE_AKM_8021X: u32 = 0x000f_ac01;
pub const SUITE_AKM_PSK: u32 = 0x000f_ac02;

// RSN capabilities
pub const RSN_CAP_MFPR: u16 = 1 << 6;

// Capability information (9.4.1.4)
pub const CAP_ESS: u16 = 1 << 0;
pub const CAP_PRIVACY: u16 = 1 << 4;
pub const CAP_SHORT_SLOT: u16 = 1 << 10;

// Status codes (Table 9-50)
pub const ST_SUCCESS: u16 = 0;
pub const ST_UNSPECIFIED: u16 = 1;
pub const ST_UNSUPPORTED_AUTH_ALG: u16 = 13;
pub const ST_UNKNOWN_AUTH_TRANSACTION: u16 = 14;
pub const ST_AP_FULL: u16 = 17;
pub const ST_RATES: u16 = 18;
pub const ST_MFP_POLICY: u16 = 31;
pub const ST_INVALID_IE: u16 = 40;
pub const ST_GROUP_CIPHER: u16 = 41;
pub const ST_PAIRWISE_CIPHER: u16 = 42;
pub const ST_AKMP: u16 = 43;
pub const ST_RSN_VERSION: u16 = 44;

/// The elements in `ies` as (id, body), stopping at the first truncated one.
pub fn elements(ies: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut rest = ies;
    std::iter::from_fn(move || {
        if rest.len() < 2 {
            return None;
        }
        let len = usize::from(rest[1]);
        let body = rest.get(2..2 + len)?;
        let id = rest[0];
        rest = &rest[2 + len..];
        Some((id, body))
    })
}

fn push(out: &mut Vec<u8>, id: u8, body: &[u8]) {
    out.push(id);
    out.push(body.len() as u8);
    out.extend_from_slice(body);
}

/// What a station's (re)association request or probe request says about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parsed {
    pub ssid: Option<Vec<u8>>,
    /// Supported and Extended Supported Rates, as sent (basic-rate bit included).
    pub rates: Vec<u8>,
    pub ds_channel: Option<u8>,
    /// The complete RSNE (id and length included), compared byte for byte with message 2's.
    pub rsne: Option<Vec<u8>>,
    /// A WPA (version 1) vendor element was present.
    pub wpa1: bool,
    /// QoS Info from the WMM Information/Parameter element (the station is WMM capable).
    pub wmm_qos_info: Option<u8>,
    pub ht_cap: Option<[u8; HT_CAP_LEN]>,
    pub vht_cap: Option<[u8; VHT_CAP_LEN]>,
    pub ext_cap: Option<Vec<u8>>,
}

pub fn parse(ies: &[u8]) -> Parsed {
    let mut p = Parsed::default();
    for (id, body) in elements(ies) {
        match id {
            EID_SSID if p.ssid.is_none() && body.len() <= 32 => p.ssid = Some(body.to_vec()),
            EID_SUPP_RATES | EID_EXT_SUPP_RATES => p.rates.extend_from_slice(body),
            EID_DS_PARAMS if body.len() == 1 => p.ds_channel = Some(body[0]),
            EID_RSN if p.rsne.is_none() => {
                let mut full = vec![id, body.len() as u8];
                full.extend_from_slice(body);
                p.rsne = Some(full);
            }
            EID_HT_CAP => p.ht_cap = body.get(..HT_CAP_LEN).and_then(|b| b.try_into().ok()),
            EID_VHT_CAP => p.vht_cap = body.get(..VHT_CAP_LEN).and_then(|b| b.try_into().ok()),
            EID_EXT_CAP => p.ext_cap = Some(body.to_vec()),
            EID_VENDOR if body.len() >= 4 && body[..3] == [0x00, 0x50, 0xf2] => match body[3] {
                1 => p.wpa1 = true,
                // WMM Information (subtype 0) or Parameter (1) element, version 1
                2 if body.len() >= 7 && body[4] <= 1 && body[5] == 1 => {
                    p.wmm_qos_info = Some(body[6]);
                }
                _ => {}
            },
            _ => {}
        }
    }
    p
}

/// A decoded RSNE body (9.4.2.24), with the standard's defaults for omitted trailing fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rsn {
    pub version: u16,
    pub group: u32,
    pub pairwise: Vec<u32>,
    pub akm: Vec<u32>,
    pub caps: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed;

fn suite(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

fn suites(body: &[u8], at: &mut usize) -> Result<Option<Vec<u32>>, Malformed> {
    if *at == body.len() {
        return Ok(None);
    }
    let n = body.get(*at..*at + 2).ok_or(Malformed)?;
    let n = usize::from(u16::from_le_bytes([n[0], n[1]]));
    *at += 2;
    let list = body.get(*at..*at + 4 * n).ok_or(Malformed)?;
    *at += 4 * n;
    Ok(Some(list.chunks(4).map(suite).collect()))
}

/// `rsne` is the complete element (id and length included).
pub fn parse_rsn(rsne: &[u8]) -> Result<Rsn, Malformed> {
    let body = rsne.get(2..).ok_or(Malformed)?;
    if rsne.first() != Some(&EID_RSN) || usize::from(rsne[1]) != body.len() || body.len() < 2 {
        return Err(Malformed);
    }
    let version = u16::from_le_bytes([body[0], body[1]]);
    let mut at = 2;
    let group = if at == body.len() {
        SUITE_CCMP
    } else {
        let g = body.get(at..at + 4).ok_or(Malformed)?;
        at += 4;
        suite(g)
    };
    let pairwise = suites(body, &mut at)?.unwrap_or_else(|| vec![SUITE_CCMP]);
    let akm = suites(body, &mut at)?.unwrap_or_else(|| vec![SUITE_AKM_8021X]);
    let caps = match body.get(at..at + 2) {
        Some(c) => u16::from_le_bytes([c[0], c[1]]),
        None if at == body.len() => 0,
        None => return Err(Malformed),
    };
    // PMKID list and group management cipher may follow; neither matters without PMF/PMKSA
    Ok(Rsn {
        version,
        group,
        pairwise,
        akm,
        caps,
    })
}

/// Can a station with this RSNE join a WPA2-PSK/CCMP BSS without PMF? The status code if not
/// (the same choices hostapd makes; MFPR from a station that requires PMF gets 31).
pub fn check_station_rsn(rsne: &[u8]) -> Result<(), u16> {
    let rsn = parse_rsn(rsne).map_err(|_| ST_INVALID_IE)?;
    if rsn.version != 1 {
        return Err(ST_RSN_VERSION);
    }
    if rsn.group != SUITE_CCMP {
        return Err(ST_GROUP_CIPHER);
    }
    if !rsn.pairwise.contains(&SUITE_CCMP) {
        return Err(ST_PAIRWISE_CIPHER);
    }
    if !rsn.akm.contains(&SUITE_AKM_PSK) {
        return Err(ST_AKMP);
    }
    if rsn.caps & RSN_CAP_MFPR != 0 {
        return Err(ST_MFP_POLICY);
    }
    Ok(())
}

/// The AP's RSNE: version 1, group CCMP, pairwise CCMP, AKM PSK, capabilities 0x000c (16 PTKSA
/// replay counters, as hostapd sets with WMM).
pub fn ap_rsne() -> Vec<u8> {
    let mut b = vec![0x01, 0x00];
    b.extend_from_slice(&SUITE_CCMP.to_be_bytes());
    b.extend_from_slice(&[0x01, 0x00]);
    b.extend_from_slice(&SUITE_CCMP.to_be_bytes());
    b.extend_from_slice(&[0x01, 0x00]);
    b.extend_from_slice(&SUITE_AKM_PSK.to_be_bytes());
    b.extend_from_slice(&[0x0c, 0x00]);
    let mut out = Vec::new();
    push(&mut out, EID_RSN, &b);
    out
}

/// The band of the BSS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Band {
    G2_4,
    G5,
}

/// HT capabilities of the radio for the band (from NL80211_BAND_ATTR_HT_*).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtHw {
    pub cap: u16,
    pub ampdu_factor: u8,
    pub ampdu_density: u8,
    pub mcs: [u8; 16],
}

/// VHT capabilities of the radio for the band (from NL80211_BAND_ATTR_VHT_*).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VhtHw {
    pub cap: u32,
    pub mcs: [u8; 8],
}

/// Everything the AP's elements are built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApParams {
    pub own: [u8; 6],
    pub ssid: Vec<u8>,
    pub band: Band,
    /// Primary channel number and frequency.
    pub channel: u8,
    pub freq: u32,
    /// 20, 40 or 80 MHz.
    pub width: u32,
    /// HT40 secondary channel: +1 above, -1 below, 0 none.
    pub ht40: i8,
    /// Centre frequency of the 40/80 MHz channel.
    pub center_freq: Option<u32>,
    /// Two-letter country code.
    pub country: [u8; 2],
    /// Usable channels of the band: (channel number, max power in dBm), ascending.
    pub channels: Vec<(u8, i32)>,
    pub ht: Option<HtHw>,
    /// Only used on 5 GHz.
    pub vht: Option<VhtHw>,
    pub beacon_int: u16,
}

/// The AP's frames and elements, built once per start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApIes {
    pub capab: u16,
    /// Beacon up to and including the DS Parameter Set (mac80211 inserts the TIM after it).
    pub head: Vec<u8>,
    /// Beacon elements after the TIM.
    pub tail: Vec<u8>,
    /// The probe response template (DA zero; the firmware or apd fills it in).
    pub probe_resp: Vec<u8>,
    /// Elements of a successful (re)association response, without WMM.
    pub assoc_resp_ies: Vec<u8>,
    /// The WMM Parameter element (added for WMM stations).
    pub wmm: Vec<u8>,
    pub rsne: Vec<u8>,
    /// Basic rates in 500 kbit/s units (NL80211_ATTR_BSS_BASIC_RATES).
    pub basic_rates: Vec<u8>,
    /// All rates as advertised (basic bit set on basic ones).
    pub rates: Vec<u8>,
    pub ht: bool,
    pub vht: bool,
}

/// 802.11a/g rates (500 kbit/s units) and which are basic, as hostapd's defaults.
fn rate_set(band: Band) -> (Vec<u8>, Vec<u8>) {
    match band {
        Band::G5 => (vec![12, 18, 24, 36, 48, 72, 96, 108], vec![12, 24, 48]),
        Band::G2_4 => (
            vec![2, 4, 11, 22, 12, 18, 24, 36, 48, 72, 96, 108],
            vec![2, 4, 11, 22],
        ),
    }
}

/// Country element: the code, environment " " (any), and (first channel, number of channels,
/// max power) triplets for runs of channels with the same power, as hostapd builds it; padded to
/// an even length.
pub fn country_element(country: [u8; 2], band: Band, channels: &[(u8, i32)]) -> Vec<u8> {
    let step: u8 = if band == Band::G5 { 4 } else { 1 };
    let mut body = vec![country[0], country[1], b' '];
    let mut run: Option<(u8, u8, i32)> = None; // (first, last, power)
    for &(ch, pwr) in channels {
        match run {
            Some((first, last, p)) if last.checked_add(step) == Some(ch) && p == pwr => {
                run = Some((first, ch, p));
            }
            _ => {
                if let Some((first, last, p)) = run {
                    body.extend_from_slice(&[
                        first,
                        (last - first) / step + 1,
                        p.clamp(0, 127) as u8,
                    ]);
                }
                run = Some((ch, ch, pwr));
            }
        }
    }
    if let Some((first, last, p)) = run {
        body.extend_from_slice(&[first, (last - first) / step + 1, p.clamp(0, 127) as u8]);
    }
    if body.len() % 2 == 1 {
        body.push(0);
    }
    let mut out = Vec::new();
    push(&mut out, EID_COUNTRY, &body);
    out
}

// HT Capabilities Information bits (9.4.2.56.2)
const HT_LDPC: u16 = 1 << 0;
const HT_CHWIDTH_40: u16 = 1 << 1;
const HT_SMPS_MASK: u16 = 0x000c;
const HT_SMPS_DISABLED: u16 = 0x000c;
const HT_SGI20: u16 = 1 << 5;
const HT_SGI40: u16 = 1 << 6;
const HT_TX_STBC: u16 = 1 << 7;
const HT_RX_STBC: u16 = 0x0300;
const HT_MAX_AMSDU: u16 = 1 << 11;

/// The HT Capabilities element body from the radio's, limited to what this BSS uses: no
/// greenfield, no delayed BA, no PSMP/L-SIG, SM power save "disabled" (hostapd's default), 40
/// MHz bits only when the BSS is 40/80 MHz wide.
pub fn ht_cap_body(hw: &HtHw, width: u32) -> [u8; HT_CAP_LEN] {
    let mut keep = HT_LDPC | HT_SGI20 | HT_TX_STBC | HT_RX_STBC | HT_MAX_AMSDU;
    if width >= 40 {
        keep |= HT_CHWIDTH_40 | HT_SGI40;
    }
    let cap = (hw.cap & keep & !HT_SMPS_MASK) | HT_SMPS_DISABLED;
    let mut b = [0u8; HT_CAP_LEN];
    b[0..2].copy_from_slice(&cap.to_le_bytes());
    b[2] = (hw.ampdu_factor & 0x03) | ((hw.ampdu_density & 0x07) << 2);
    b[3..19].copy_from_slice(&hw.mcs);
    // extended capabilities, TxBF and ASEL stay zero
    b
}

/// HT Operation: primary channel, secondary channel offset (1 above, 3 below) and the "any
/// width" bit for 40/80 MHz; protection mode 0 (no protection, HT-only greenfield unused).
pub fn ht_op_body(channel: u8, width: u32, ht40: i8) -> [u8; 22] {
    let mut b = [0u8; 22];
    b[0] = channel;
    if width >= 40 {
        b[1] = match ht40 {
            1 => 0x01 | 0x04,
            -1 => 0x03 | 0x04,
            _ => 0,
        };
    }
    b
}

// VHT Capabilities Information bits that do not apply below 160 MHz
const VHT_CHWIDTH_MASK: u32 = 0x0000_000c;
const VHT_SGI160: u32 = 1 << 6;
const VHT_EXT_NSS_BW: u32 = 0xc000_0000;

pub fn vht_cap_body(hw: &VhtHw) -> [u8; VHT_CAP_LEN] {
    let cap = hw.cap & !(VHT_CHWIDTH_MASK | VHT_SGI160 | VHT_EXT_NSS_BW);
    let mut b = [0u8; VHT_CAP_LEN];
    b[0..4].copy_from_slice(&cap.to_le_bytes());
    b[4..12].copy_from_slice(&hw.mcs);
    b
}

/// VHT Operation: width 1 (80 MHz) with the centre channel as segment 0, else 0 (20/40 MHz,
/// segment 0 the 40 MHz centre or the primary); basic VHT-MCS set 0xfffc (MCS 0-7 on one
/// stream), as hostapd.
pub fn vht_op_body(channel: u8, width: u32, center_freq: Option<u32>) -> [u8; 5] {
    let center = center_freq
        .filter(|_| width >= 40)
        .map_or(channel, |f| ((f.saturating_sub(5000)) / 5) as u8);
    let mut b = [0u8; 5];
    b[0] = u8::from(width == 80);
    b[1] = center;
    b[3..5].copy_from_slice(&0xfffcu16.to_le_bytes());
    b
}

/// WMM Parameter element (WMM spec 2.2.2), parameter set count 0, no U-APSD, the EDCA
/// parameters for stations: BE AIFSN 3 CWmin 15 CWmax 1023; BK 7, 15, 1023; VI 2, 7, 15, TXOP
/// 3.008 ms; VO 2, 3, 7, TXOP 1.504 ms.
pub fn wmm_param_element() -> Vec<u8> {
    let body = [
        0x00, 0x50, 0xf2, 0x02, 0x01, 0x01, 0x00,
        0x00, // OUI, type 2, subtype 1, v1, QoS info, rsvd
        0x03, 0xa4, 0x00, 0x00, // AC_BE
        0x27, 0xa4, 0x00, 0x00, // AC_BK
        0x42, 0x43, 0x5e, 0x00, // AC_VI
        0x62, 0x32, 0x2f, 0x00, // AC_VO
    ];
    let mut out = Vec::new();
    push(&mut out, EID_VENDOR, &body);
    out
}

/// The 24-octet management frame header (duration 0, sequence number filled in by mac80211).
pub fn mgmt_header(fc: u8, da: &[u8; 6], sa: &[u8; 6], bssid: &[u8; 6]) -> Vec<u8> {
    let mut v = Vec::with_capacity(64);
    v.extend_from_slice(&[fc, 0x00, 0x00, 0x00]);
    v.extend_from_slice(da);
    v.extend_from_slice(sa);
    v.extend_from_slice(bssid);
    v.extend_from_slice(&[0, 0]);
    v
}

impl ApParams {
    pub fn build(&self) -> ApIes {
        let (all, basic) = rate_set(self.band);
        let rates: Vec<u8> = all
            .iter()
            .map(|r| if basic.contains(r) { r | 0x80 } else { *r })
            .collect();
        let capab = CAP_ESS
            | CAP_PRIVACY
            | if self.band == Band::G2_4 {
                CAP_SHORT_SLOT
            } else {
                0
            };
        let rsne = ap_rsne();
        let wmm = wmm_param_element();

        // SSID, Supported Rates (first 8), DS Parameter Set
        let mut first = Vec::new();
        push(&mut first, EID_SSID, &self.ssid);
        push(&mut first, EID_SUPP_RATES, &rates[..rates.len().min(8)]);
        push(&mut first, EID_DS_PARAMS, &[self.channel]);

        let ht = self.ht.as_ref();
        let vht = self.vht.as_ref().filter(|_| self.band == Band::G5);
        // the rate and HT/VHT elements shared by beacons, probe and association responses
        let mut ext_rates = Vec::new();
        if rates.len() > 8 {
            push(&mut ext_rates, EID_EXT_SUPP_RATES, &rates[8..]);
        }
        let mut ht_vht = Vec::new();
        if let Some(h) = ht {
            push(&mut ht_vht, EID_HT_CAP, &ht_cap_body(h, self.width));
            push(
                &mut ht_vht,
                EID_HT_OP,
                &ht_op_body(self.channel, self.width, self.ht40),
            );
        }
        if let Some(v) = vht {
            // Extended Capabilities: bit 62, Operating Mode Notification
            push(&mut ht_vht, EID_EXT_CAP, &[0, 0, 0, 0, 0, 0, 0, 0x40]);
            push(&mut ht_vht, EID_VHT_CAP, &vht_cap_body(v));
            push(
                &mut ht_vht,
                EID_VHT_OP,
                &vht_op_body(self.channel, self.width, self.center_freq),
            );
        }

        // after the TIM: Country, ERP, Ext Rates, RSN, HT, Ext Cap, VHT, WMM (Table 9-27 order)
        let mut tail = country_element(self.country, self.band, &self.channels);
        if self.band == Band::G2_4 {
            push(&mut tail, EID_ERP, &[0]);
        }
        tail.extend_from_slice(&ext_rates);
        tail.extend_from_slice(&rsne);
        tail.extend_from_slice(&ht_vht);
        tail.extend_from_slice(&wmm);

        let fixed = |fc: u8, da: &[u8; 6]| {
            let mut f = mgmt_header(fc, da, &self.own, &self.own);
            f.extend_from_slice(&[0; 8]); // timestamp: set by the hardware
            f.extend_from_slice(&self.beacon_int.to_le_bytes());
            f.extend_from_slice(&capab.to_le_bytes());
            f
        };
        let mut head = fixed(crate::native::frame::FC_BEACON, &[0xff; 6]);
        head.extend_from_slice(&first);
        let mut probe_resp = fixed(crate::native::frame::FC_PROBE_RESP, &[0; 6]);
        probe_resp.extend_from_slice(&first);
        probe_resp.extend_from_slice(&tail);

        let mut assoc_resp_ies = Vec::new();
        push(
            &mut assoc_resp_ies,
            EID_SUPP_RATES,
            &rates[..rates.len().min(8)],
        );
        assoc_resp_ies.extend_from_slice(&ext_rates);
        assoc_resp_ies.extend_from_slice(&ht_vht);

        ApIes {
            capab,
            head,
            tail,
            probe_resp,
            assoc_resp_ies,
            wmm,
            rsne,
            basic_rates: basic,
            rates,
            ht: ht.is_some(),
            vht: vht.is_some(),
        }
    }
}

/// Hex for logs and --dry-run.
pub struct Hex<'a>(pub &'a [u8]);

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::testutil::*;

    /// A 1x1 radio like the board's (illustrative values in the shape nl80211 reports them):
    /// HT cap 0x19ef (incl. DSSS/CCK in 40 MHz, which the AP drops), A-MPDU factor 3, density
    /// 6, MCS 0-7; VHT cap 0x338b79b1, MCS 0-9 on one stream.
    fn board_ht() -> HtHw {
        let mut mcs = [0u8; 16];
        mcs[0] = 0xff;
        mcs[12] = 0x01; // TX MCS set defined
        HtHw {
            cap: 0x19ef,
            ampdu_factor: 3,
            ampdu_density: 6,
            mcs,
        }
    }

    fn board_vht() -> VhtHw {
        VhtHw {
            cap: 0x338b_79b1,
            mcs: [0xfe, 0xff, 0, 0, 0xfe, 0xff, 0, 0],
        }
    }

    fn params_5g() -> ApParams {
        ApParams {
            own: [0x14, 0xb5, 0xcd, 0xe4, 0x19, 0x0b],
            ssid: b"ardn5".to_vec(),
            band: Band::G5,
            channel: 36,
            freq: 5180,
            width: 80,
            ht40: 1,
            center_freq: Some(5210),
            country: *b"IN",
            channels: vec![
                (36, 23),
                (40, 23),
                (44, 23),
                (48, 23),
                (52, 23),
                (56, 23),
                (60, 23),
                (64, 23),
                (149, 30),
                (153, 30),
                (157, 30),
                (161, 30),
                (165, 30),
            ],
            ht: Some(board_ht()),
            vht: Some(board_vht()),
            beacon_int: 100,
        }
    }

    /// The expected beacon, written out field by field from IEEE 802.11-2020 9.3.3.2 and the
    /// element definitions (not produced by the builder).
    #[test]
    fn beacon_5ghz_80mhz_reference_bytes() {
        let ies = params_5g().build();
        let mut head = hex(concat!(
            "8000",
            "0000",
            "ffffffffffff",
            "14b5cde4190b",
            "14b5cde4190b",
            "0000", // header
            "0000000000000000",
            "6400",
            "1100", // timestamp, BI 100 TU, ESS|Privacy
            "0005",
            "617264",
            "6e35", // SSID "ardn5"
        ));
        head.extend_from_slice(&hex("01088c129824b048606c")); // rates, basic 6/12/24
        head.extend_from_slice(&hex("030124")); // DS: channel 36
        assert_eq!(ies.head, head);
        let tail = hex(concat!(
            // Country IN, any environment: 36-64 (8 ch) 23 dBm, 149-165 (5 ch) 30 dBm, pad
            "070a",
            "494e20",
            "240817",
            "95051e",
            "00",
            // RSN: v1, CCMP / CCMP / PSK, caps 0x000c
            "3014",
            "0100",
            "000fac04",
            "0100",
            "000fac04",
            "0100",
            "000fac02",
            "0c00",
            // HT Capabilities: 0x19ef masked to LDPC|40 MHz|SMPS off|SGI20/40|TX/RX STBC|AMSDU
            "2d1a",
            "ef09",
            "1b",
            "ff000000000000000000000001000000",
            "0000",
            "00000000",
            "00",
            // HT Operation: primary 36, secondary above + any width
            "3d16",
            "24",
            "05",
            "0000",
            "0000",
            "00000000000000000000000000000000",
            // Extended Capabilities: Operating Mode Notification
            "7f08",
            "0000000000000040",
            // VHT Capabilities: 0x338b79b1 with the 160 MHz bits clear, MCS 0-9 1SS
            "bf0c",
            "b1798b33",
            "feff0000feff0000",
            // VHT Operation: 80 MHz, centre channel 42, basic MCS 0xfffc
            "c005",
            "01",
            "2a",
            "00",
            "fcff",
            // WMM Parameter element
            "dd18",
            "0050f2020101",
            "0000",
            "03a40000",
            "27a40000",
            "42435e00",
            "62322f00",
        ));
        assert_eq!(Hex(&ies.tail).to_string(), Hex(&tail).to_string());
        assert_eq!(
            ies.rsne,
            hex("30140100000fac040100000fac040100000fac020c00")
        );
        assert_eq!(ies.basic_rates, vec![12, 24, 48]);
        assert!(ies.ht && ies.vht);
        // the probe response template: same fixed fields, DA zero, no TIM, all the elements
        assert_eq!(ies.probe_resp[0], 0x50);
        assert_eq!(ies.probe_resp[4..10], [0; 6]);
        assert_eq!(
            ies.probe_resp[24..],
            [&ies.head[24..], &ies.tail[..]].concat()[..]
        );
        // association response elements: rates, HT, ext cap, VHT (WMM added per station)
        assert_eq!(ies.assoc_resp_ies[..10], hex("01088c129824b048606c")[..]);
        assert!(elements(&ies.assoc_resp_ies).any(|(id, _)| id == EID_VHT_OP));
        assert!(!elements(&ies.assoc_resp_ies).any(|(id, _)| id == EID_RSN));
    }

    #[test]
    fn widths_and_bands() {
        // 40 MHz, secondary below (primary 40): HT 40 bits stay, VHT width 0 with centre 38
        let mut p = params_5g();
        p.channel = 40;
        p.freq = 5200;
        p.width = 40;
        p.ht40 = -1;
        p.center_freq = Some(5190);
        let ies = p.build();
        let find = |id| {
            elements(&ies.tail)
                .find(|(i, _)| *i == id)
                .map(|(_, b)| b.to_vec())
        };
        assert_eq!(find(EID_HT_OP).unwrap()[..2], [40, 0x07]);
        assert_eq!(find(EID_VHT_OP).unwrap(), vec![0, 38, 0, 0xfc, 0xff]);
        assert_eq!(find(EID_HT_CAP).unwrap()[0] & 0x42, 0x42);
        // 20 MHz: no 40 MHz bits, no secondary channel, VHT segment 0 = the primary
        p.width = 20;
        p.ht40 = 0;
        p.center_freq = None;
        let ies = p.build();
        let ht = elements(&ies.tail)
            .find(|(i, _)| *i == EID_HT_CAP)
            .unwrap()
            .1
            .to_vec();
        assert_eq!(ht[0] & 0x42, 0);
        assert_eq!(ht[0] & 0x0c, 0x0c); // SM power save disabled
        let op = elements(&ies.tail)
            .find(|(i, _)| *i == EID_HT_OP)
            .unwrap()
            .1
            .to_vec();
        assert_eq!(op[1], 0);
        assert_eq!(
            elements(&ies.tail)
                .find(|(i, _)| *i == EID_VHT_OP)
                .unwrap()
                .1,
            &[0, 40, 0, 0xfc, 0xff]
        );

        // 2.4 GHz: Short Slot, ERP, Extended Rates, no VHT even if the radio has it
        let p = ApParams {
            band: Band::G2_4,
            channel: 6,
            freq: 2437,
            width: 20,
            ht40: 0,
            center_freq: None,
            channels: (1..=13).map(|c| (c, 20)).collect(),
            ..params_5g()
        };
        let ies = p.build();
        assert_eq!(ies.capab, 0x0411);
        assert_eq!(ies.head[34..36], [0x11, 0x04]);
        assert!(ies.head.ends_with(&hex("010882848b960c121824030106")));
        assert!(ies.tail.starts_with(&hex("0706494e20010d14")));
        let ids: Vec<u8> = elements(&ies.tail).map(|(i, _)| i).collect();
        assert_eq!(
            ids,
            vec![
                EID_COUNTRY,
                EID_ERP,
                EID_EXT_SUPP_RATES,
                EID_RSN,
                EID_HT_CAP,
                EID_HT_OP,
                EID_VENDOR
            ]
        );
        assert!(ies.tail.windows(6).any(|w| w == hex("32043048606c")));
        assert_eq!(ies.basic_rates, vec![2, 4, 11, 22]);
        assert!(!ies.vht);
        // without HT (a legacy radio): no HT/VHT elements at all
        let legacy = ApParams {
            ht: None,
            vht: None,
            ..params_5g()
        }
        .build();
        assert!(!elements(&legacy.tail).any(|(i, _)| i == EID_HT_CAP || i == EID_VHT_CAP));
    }

    #[test]
    fn country_runs() {
        // equal power but not contiguous (gap 64 -> 149) starts a new run
        let e = country_element(
            *b"IN",
            Band::G5,
            &[(36, 20), (40, 20), (149, 20), (153, 20)],
        );
        assert_eq!(e, hex("070a494e20240214950214 00"));
        // power change splits a run; odd body length padded
        let e = country_element(*b"US", Band::G2_4, &[(1, 30), (2, 30), (3, 20)]);
        assert_eq!(
            e,
            hex("070a555320 01021e 030114 00".replace(' ', "").as_str())
        );
    }

    /// Elements of a captured (re)association request (after the fixed fields).
    fn ies_of(frame_hex: &str, fixed: usize) -> Vec<u8> {
        hex(frame_hex)[24 + fixed..].to_vec()
    }

    #[test]
    fn parses_captured_station_requests() {
        // 2.4 GHz HT station (test1.pcap)
        let p = parse(&ies_of(captured::ASSOC_REQ_SMILE, 4));
        assert_eq!(p.ssid.as_deref(), Some(&b"Smile)"[..]));
        assert_eq!(
            p.rates,
            hex("82848b960c12182430 48606c".replace(' ', "").as_str())
        );
        assert_eq!(
            p.rsne,
            Some(hex("30140100000fac040100000fac040100000fac020000"))
        );
        assert_eq!(check_station_rsn(p.rsne.as_ref().unwrap()), Ok(()));
        assert_eq!(p.ht_cap.unwrap()[..3], [0xad, 0x01, 0x1f]);
        assert_eq!(p.vht_cap, None);
        assert_eq!(p.wmm_qos_info, Some(0));
        assert!(!p.wpa1);
        // 5 GHz HT station (capture_wds-01.cap): power capability, supported channels and
        // operating classes are skipped
        let p = parse(&ies_of(captured::ASSOC_REQ_WDS_5G, 4));
        assert_eq!(p.ssid.as_deref(), Some(&b"test1"[..]));
        assert_eq!(p.rates, hex("0c1218243048606c"));
        assert_eq!(check_station_rsn(p.rsne.as_ref().unwrap()), Ok(()));
        assert!(p.ht_cap.is_some() && p.ext_cap.is_some());
        // 5 GHz VHT station that chose PSK-SHA256: refused with "AKMP not valid"
        let p = parse(&ies_of(captured::ASSOC_REQ_N02_PSK_SHA256, 4));
        assert_eq!(p.vht_cap.unwrap()[..4], [0x32, 0x50, 0x80, 0x0f]);
        assert_eq!(check_station_rsn(p.rsne.as_ref().unwrap()), Err(ST_AKMP));
        // WPA3-only station (SAE, MFP required): refused
        let p = parse(&ies_of(captured::ASSOC_REQ_WPA3, 4));
        assert_eq!(check_station_rsn(p.rsne.as_ref().unwrap()), Err(ST_AKMP));
        assert_eq!(
            parse_rsn(p.rsne.as_ref().unwrap()).unwrap().caps & RSN_CAP_MFPR,
            RSN_CAP_MFPR
        );
        // an 802.11b-only station: no OFDM rate at all
        let p = parse(&ies_of(captured::ASSOC_REQ_LINKSYS_11B, 4));
        assert_eq!(p.rates, hex("82840b16"));
        // truncated element lists stop cleanly
        let ies = ies_of(captured::ASSOC_REQ_SMILE, 4);
        let p = parse(&ies[..ies.len() - 3]);
        assert_eq!(p.wmm_qos_info, None);
        assert!(p.ht_cap.is_some());
    }

    #[test]
    fn rsn_checks_and_status_codes() {
        let ok = "30140100000fac040100000fac040100000fac020c00";
        assert_eq!(check_station_rsn(&hex(ok)), Ok(()));
        let cases = [
            // version 2
            (
                "30140200000fac040100000fac040100000fac020c00",
                ST_RSN_VERSION,
            ),
            // group TKIP
            (
                "30140100000fac020100000fac040100000fac020c00",
                ST_GROUP_CIPHER,
            ),
            // pairwise TKIP only
            (
                "30140100000fac040100000fac020100000fac020c00",
                ST_PAIRWISE_CIPHER,
            ),
            // AKM 802.1X
            ("30140100000fac040100000fac040100000fac010c00", ST_AKMP),
            // AKM SAE only (00-0f-ac:8)
            ("30140100000fac040100000fac040100000fac080c00", ST_AKMP),
            // MFP required (WPA3-only station)
            (
                "30140100000fac040100000fac040100000fac02c000",
                ST_MFP_POLICY,
            ),
            // length byte larger than the element
            (
                "30150100000fac040100000fac040100000fac020c00",
                ST_INVALID_IE,
            ),
            // pairwise count past the end
            ("300a0100000fac040500000fac", ST_INVALID_IE),
        ];
        for (rsne, st) in cases {
            assert_eq!(check_station_rsn(&hex(rsne)), Err(st), "{rsne}");
        }
        // MFP capable but not required is fine (PMF is simply not used)
        assert_eq!(
            check_station_rsn(&hex("30140100000fac040100000fac040100000fac028000")),
            Ok(())
        );
        // two AKMs (PSK + SAE, a transition-mode station) and a PMKID list after the caps
        assert_eq!(
            check_station_rsn(&hex(
                "301a0100000fac040100000fac040200000fac02000fac080c00 0000"
                    .replace(' ', "")
                    .as_str()
            )),
            Ok(())
        );
        // just a version: defaults are CCMP/CCMP/802.1X -> AKM refused
        assert_eq!(check_station_rsn(&hex("30020100")), Err(ST_AKMP));
        assert_eq!(
            parse_rsn(&hex("30020100")).unwrap(),
            Rsn {
                version: 1,
                group: SUITE_CCMP,
                pairwise: vec![SUITE_CCMP],
                akm: vec![SUITE_AKM_8021X],
                caps: 0
            }
        );
    }
}
