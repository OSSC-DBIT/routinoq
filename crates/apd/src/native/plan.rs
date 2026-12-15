//! Planning a BSS, OS-independent: can the phy do it, its PMK, the elements for a channel
//! choice with the phy's HT/VHT capabilities and the country's channels, and the START_AP
//! request that carries them (used by `linux`, tested here on any OS).

use crate::config::{Config, EapolTransport, Psk};
use crate::native::Mac;
use crate::native::crypto::{self, Pmk};
use crate::native::ie::{self, ApIes, ApParams, Band, HtHw, VhtHw};
use crate::select::Choice;
use nl80211::Wiphy;
use nl80211::ap::{ApCaps, ApSettings, Chandef};
use nl80211::consts::{BAND_2GHZ, BAND_5GHZ, CIPHER_CCMP, IFTYPE_AP};

pub const BEACON_INTERVAL: u32 = 100;
pub const DTIM_PERIOD: u32 = 2;

/// One BSS to bring up.
pub struct BssSpec<'a> {
    /// "ap" or "guest ap" (log lines).
    pub label: &'static str,
    /// "" or "guest " (client log lines, as with wpa_supplicant).
    pub client_prefix: &'static str,
    pub iface: &'a str,
    pub ifindex: u32,
    pub ssid: &'a [u8],
    pub psk: &'a Psk,
    pub isolate: bool,
}

/// Can this phy run the native backend? (AP mode, userspace MLME, CCMP.)
pub fn check_caps(caps: &ApCaps, wiphy: &Wiphy) -> Result<(), String> {
    if !wiphy.modes.contains(&IFTYPE_AP) {
        return Err("the phy has no AP mode".into());
    }
    if caps.device_ap_sme {
        return Err(
            "the driver has its own AP SME (needs hostapd-style offload, not supported)".into(),
        );
    }
    if !caps.supports_cipher(CIPHER_CCMP) {
        return Err("the phy does not list CCMP".into());
    }
    Ok(())
}

/// The PMK for a BSS: PBKDF2 of the passphrase with the SSID, or the raw 64-hex PSK.
pub fn pmk_for(psk: &Psk, ssid: &[u8]) -> Result<Pmk, String> {
    match psk {
        Psk::Passphrase(p) => Ok(crypto::pmk_from_passphrase(p.as_bytes(), ssid)),
        Psk::Hex(h) => crypto::pmk_from_hex(h).ok_or_else(|| "bad hex PSK".to_string()),
    }
}

/// The elements of a BSS on channel `ch` with the phy's HT/VHT capabilities and the country's
/// channel list.
pub fn ap_params(
    own: Mac,
    ssid: &[u8],
    ch: &Choice,
    country: &str,
    caps: &ApCaps,
    wiphy: &Wiphy,
) -> ApParams {
    let (band, band_id) = if ch.freq < 3000 {
        (Band::G2_4, BAND_2GHZ)
    } else {
        (Band::G5, BAND_5GHZ)
    };
    let bc = caps.bands.get(&band_id);
    let ht = bc.and_then(|b| {
        Some(HtHw {
            cap: b.ht_cap?,
            ampdu_factor: b.ampdu_factor.unwrap_or(0),
            ampdu_density: b.ampdu_density.unwrap_or(0),
            mcs: b.ht_mcs?,
        })
    });
    let vht = bc.filter(|_| band == Band::G5).and_then(|b| {
        Some(VhtHw {
            cap: b.vht_cap?,
            mcs: b.vht_mcs?,
        })
    });
    let mut channels: Vec<(u8, i32)> = wiphy
        .bands
        .get(&band_id)
        .map(|b| {
            b.channels
                .values()
                .filter(|c| !c.disabled)
                .filter_map(|c| {
                    let n = u8::try_from(c.number()?).ok()?;
                    let dbm = c.max_power_mbm.map_or(20, |m| (m / 100) as i32);
                    Some((n, dbm))
                })
                .collect()
        })
        .unwrap_or_default();
    channels.sort_unstable();
    let cc = country.as_bytes();
    let country = if cc.len() == 2 && cc.iter().all(u8::is_ascii_uppercase) {
        [cc[0], cc[1]]
    } else {
        *b"XX"
    };
    ApParams {
        own,
        ssid: ssid.to_vec(),
        band,
        channel: ch.channel as u8,
        freq: ch.freq,
        width: ch.width,
        ht40: ch.ht40,
        center_freq: ch.center_freq,
        country,
        channels,
        ht,
        vht,
        beacon_int: BEACON_INTERVAL as u16,
    }
}

/// START_AP for these elements.
pub fn ap_settings(
    ifindex: u32,
    ssid: &[u8],
    ch: &Choice,
    ies: &ApIes,
    caps: &ApCaps,
    over_nl80211: bool,
) -> ApSettings {
    ApSettings {
        ifindex,
        head: ies.head.clone(),
        tail: ies.tail.clone(),
        probe_resp: caps.probe_resp_offload.map(|_| ies.probe_resp.clone()),
        beacon_interval: BEACON_INTERVAL,
        dtim_period: DTIM_PERIOD,
        ssid: ssid.to_vec(),
        chandef: Chandef::new(ch.freq, ch.width, ch.center_freq, ies.ht),
        control_port_over_nl80211: over_nl80211,
    }
}

/// --dry-run: what the native backend would send for the first candidate.
pub fn describe(
    caps: &ApCaps,
    wiphy: &Wiphy,
    own: Mac,
    ssid: &[u8],
    ch: &Choice,
    country: &str,
    cfg: &Config,
) -> String {
    let ies = ap_params(own, ssid, ch, country, caps, wiphy).build();
    let transport = match (cfg.native.eapol_transport, caps.control_port_over_nl80211()) {
        (EapolTransport::Packet, _) | (EapolTransport::Auto, false) => "packet socket",
        (_, true) => "nl80211 control port",
        (EapolTransport::Nl80211, false) => "nl80211 control port (NOT supported by the driver)",
    };
    let s = ap_settings(0, ssid, ch, &ies, caps, false);
    let mut out = String::new();
    out.push_str(&format!(
        "native backend: {}\n  AP mode: {}, driver AP SME: {}, CCMP: {}, max stations: {}\n  EAPOL: {transport}; probe response offload: {}\n",
        match check_caps(caps, wiphy) {
            Ok(()) => "usable".to_string(),
            Err(e) => format!("NOT usable: {e}"),
        },
        wiphy.modes.contains(&IFTYPE_AP),
        caps.device_ap_sme,
        caps.supports_cipher(CIPHER_CCMP),
        caps.max_ap_assoc_sta.map_or("?".into(), |m| m.to_string()),
        caps.probe_resp_offload
            .map_or("no".to_string(), |p| format!("yes ({p:#x}), template sent")),
    ));
    out.push_str(&format!(
        "  START_AP: freq {} width {} center {} beacon interval {} DTIM {}; HT {} VHT {}\n",
        s.chandef.freq,
        s.chandef.width,
        s.chandef.center_freq1,
        BEACON_INTERVAL,
        DTIM_PERIOD,
        ies.ht,
        ies.vht
    ));
    out.push_str(&format!("  beacon head: {}\n", ie::Hex(&ies.head)));
    out.push_str(&format!("  beacon tail: {}\n", ie::Hex(&ies.tail)));
    out.push_str(&format!(
        "  probe response: {} bytes; association response elements: {}\n",
        ies.probe_resp.len(),
        ie::Hex(&ies.assoc_resp_ies)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BandPref;
    use nl80211::ap::{self, ApCaps, BandCaps};
    use nl80211::attr::Attrs;
    use nl80211::consts::*;
    use nl80211::{BandInfo, Channel};

    /// The board's phy as seen after `country IN`: 5 GHz 36-64 at 23 dBm (52-64 radar), 149-165
    /// at 30 dBm, 2.4 GHz 1-13; AP mode; HT/VHT on 5 GHz; CCMP; probe response offload.
    fn board() -> (ApCaps, Wiphy) {
        let mut w = Wiphy {
            modes: vec![IFTYPE_STATION, IFTYPE_AP],
            ..Default::default()
        };
        let mut b5 = BandInfo {
            id: BAND_5GHZ,
            ht: true,
            vht: true,
            ..Default::default()
        };
        for ch in [
            36u32, 40, 44, 48, 52, 56, 60, 64, 100, 149, 153, 157, 161, 165,
        ] {
            let f = 5000 + 5 * ch;
            b5.channels.insert(
                f,
                Channel {
                    freq: f,
                    disabled: ch == 100,
                    radar: (52..=64).contains(&ch),
                    max_power_mbm: Some(if ch < 100 { 2300 } else { 3000 }),
                    ..Default::default()
                },
            );
        }
        let mut b24 = BandInfo {
            id: BAND_2GHZ,
            ht: true,
            ..Default::default()
        };
        for ch in 1..=13u32 {
            let f = 2407 + 5 * ch;
            b24.channels.insert(
                f,
                Channel {
                    freq: f,
                    max_power_mbm: Some(2000),
                    ..Default::default()
                },
            );
        }
        w.bands.insert(BAND_5GHZ, b5);
        w.bands.insert(BAND_2GHZ, b24);
        let mut caps = ApCaps {
            ciphers: vec![0x000f_ac01, 0x000f_ac05, 0x000f_ac02, CIPHER_CCMP],
            probe_resp_offload: Some(7),
            max_ap_assoc_sta: Some(32),
            ..Default::default()
        };
        let mut mcs = [0u8; 16];
        mcs[0] = 0xff;
        caps.bands.insert(
            BAND_5GHZ,
            BandCaps {
                ht_cap: Some(0x19ef),
                ht_mcs: Some(mcs),
                ampdu_factor: Some(3),
                ampdu_density: Some(6),
                vht_cap: Some(0x338b_79b1),
                vht_mcs: Some([0xfe, 0xff, 0, 0, 0xfe, 0xff, 0, 0]),
                rates: vec![60, 90, 120, 180, 240, 360, 480, 540],
            },
        );
        caps.bands.insert(
            BAND_2GHZ,
            BandCaps {
                ht_cap: Some(0x19ef),
                ht_mcs: Some(mcs),
                ampdu_factor: Some(3),
                ampdu_density: Some(6),
                ..Default::default()
            },
        );
        (caps, w)
    }

    fn choice(channel: u32, width: u32, ht40: i8, center: Option<u32>) -> Choice {
        let band = if channel <= 14 {
            BandPref::G2_4
        } else {
            BandPref::G5
        };
        let freq = if channel <= 14 {
            2407 + 5 * channel
        } else {
            5000 + 5 * channel
        };
        Choice {
            band,
            channel,
            freq,
            width,
            ht40,
            center_freq: center,
            crowd: 0,
        }
    }

    const OWN: Mac = [0x14, 0xb5, 0xcd, 0xe4, 0x19, 0x0b];

    #[test]
    fn caps_checks() {
        let (caps, w) = board();
        assert_eq!(check_caps(&caps, &w), Ok(()));
        let mut sme = caps.clone();
        sme.device_ap_sme = true;
        assert!(check_caps(&sme, &w).is_err());
        let mut tkip_only = caps.clone();
        tkip_only.ciphers = vec![0x000f_ac02];
        assert!(check_caps(&tkip_only, &w).is_err());
        let sta_only = Wiphy {
            modes: vec![IFTYPE_STATION],
            ..w.clone()
        };
        assert!(check_caps(&caps, &sta_only).is_err());
    }

    #[test]
    fn start_ap_for_the_board_choice_80mhz() {
        let (caps, w) = board();
        let ch = choice(36, 80, 1, Some(5210));
        let p = ap_params(OWN, b"ardn5", &ch, "IN", &caps, &w);
        assert_eq!((p.channel, p.width, p.band), (36, 80, Band::G5));
        // the Country element lists the usable (not disabled) 5 GHz channels with their power;
        // DFS channels are listed (they are allowed, just not for this AP), 100 is not
        assert_eq!(p.channels.len(), 13);
        assert_eq!(p.channels[0], (36, 23));
        assert_eq!(p.channels[8], (149, 30));
        let ies = p.build();
        assert!(ies.ht && ies.vht);
        let s = ap_settings(7, b"ardn5", &ch, &ies, &caps, true);
        let v = ap::start_ap(&s);
        let a = Attrs::parse(&v);
        assert_eq!(a.u32(ATTR_IFINDEX), Some(7));
        assert_eq!(a.u32(ATTR_WIPHY_FREQ), Some(5180));
        assert_eq!(a.u32(ATTR_CHANNEL_WIDTH), Some(CHAN_WIDTH_80));
        assert_eq!(a.u32(ATTR_CENTER_FREQ1), Some(5210));
        assert_eq!(a.u32(ATTR_BEACON_INTERVAL), Some(100));
        assert_eq!(a.u32(ATTR_DTIM_PERIOD), Some(2));
        assert_eq!(a.get(ATTR_BEACON_HEAD), Some(&ies.head[..]));
        assert_eq!(a.get(ATTR_BEACON_TAIL), Some(&ies.tail[..]));
        // offload advertised: the template goes along
        assert_eq!(a.get(ATTR_PROBE_RESP), Some(&ies.probe_resp[..]));
        assert!(a.has(ATTR_CONTROL_PORT_OVER_NL80211) && a.has(ATTR_SOCKET_OWNER));
        let tail = ie::elements(&ies.tail)
            .find(|(id, _)| *id == ie::EID_COUNTRY)
            .unwrap()
            .1;
        assert_eq!(&tail[..3], b"IN ");
        // without offload: no template
        let mut no = caps.clone();
        no.probe_resp_offload = None;
        let a2 = ap::start_ap(&ap_settings(7, b"ardn5", &ch, &ies, &no, false));
        assert!(!Attrs::parse(&a2).has(ATTR_PROBE_RESP));
    }

    #[test]
    fn every_choice_shape_builds() {
        let (caps, w) = board();
        for (ch, width, center) in [
            (choice(36, 80, 1, Some(5210)), CHAN_WIDTH_80, 5210),
            (choice(40, 80, -1, Some(5210)), CHAN_WIDTH_80, 5210),
            (choice(36, 40, 1, Some(5190)), CHAN_WIDTH_40, 5190),
            (choice(153, 40, -1, Some(5755)), CHAN_WIDTH_40, 5755),
            (choice(165, 20, 0, None), CHAN_WIDTH_20, 5825),
            (choice(6, 20, 0, None), CHAN_WIDTH_20, 2437),
        ] {
            let p = ap_params(OWN, b"ardn5", &ch, "IN", &caps, &w);
            let ies = p.build();
            let s = ap_settings(3, b"ardn5", &ch, &ies, &caps, false);
            assert_eq!(
                (s.chandef.width, s.chandef.center_freq1),
                (width, center),
                "{ch:?}"
            );
            // element lists are well formed (cfg80211 rejects anything else)
            let n: usize = ie::elements(&ies.tail).map(|(_, b)| 2 + b.len()).sum();
            assert_eq!(n, ies.tail.len(), "{ch:?}");
            let n: usize = ie::elements(&ies.head[36..])
                .map(|(_, b)| 2 + b.len())
                .sum();
            assert_eq!(n, ies.head.len() - 36, "{ch:?}");
            assert_eq!(ies.vht, ch.freq > 3000, "{ch:?}");
        }
        // 2.4 GHz: Country with the 13 channels, ERP, no VHT
        let p = ap_params(OWN, b"ardn5", &choice(6, 20, 0, None), "IN", &caps, &w);
        assert_eq!(p.channels.len(), 13);
        assert_eq!(p.band, Band::G2_4);
        // a phy without HT: no HT elements, 20 MHz without HT in the chandef
        let mut legacy = caps.clone();
        legacy.bands.clear();
        let ch = choice(36, 20, 0, None);
        let ies = ap_params(OWN, b"ardn5", &ch, "IN", &legacy, &w).build();
        assert!(!ies.ht);
        assert_eq!(
            ap_settings(3, b"x", &ch, &ies, &legacy, false)
                .chandef
                .width,
            CHAN_WIDTH_20_NOHT
        );
        // a country code the kernel reports as "00" (world) is not advertised as such
        let p = ap_params(OWN, b"x", &ch, "00", &caps, &w);
        assert_eq!(&p.country, b"XX");
    }

    #[test]
    fn pmk_and_description() {
        let pmk = pmk_for(&Psk::Passphrase("password".into()), b"IEEE").unwrap();
        assert_eq!(pmk.bytes()[0], 0xf4);
        let hex = "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e";
        assert_eq!(pmk_for(&Psk::Hex(hex.into()), b"other").unwrap(), pmk);
        let (caps, w) = board();
        let cfg =
            Config::parse("country = \"IN\"\nssid = \"ardn5\"\nbackend = \"native\"\n").unwrap();
        let d = describe(
            &caps,
            &w,
            OWN,
            b"ardn5",
            &choice(36, 80, 1, Some(5210)),
            "IN",
            &cfg,
        );
        assert!(d.starts_with("native backend: usable"));
        assert!(d.contains("EAPOL: packet socket")); // this fixture has no control port bit
        assert!(d.contains("probe response offload: yes (0x7)"));
        assert!(d.contains("START_AP: freq 5180 width 3 center 5210"));
        assert!(d.contains("beacon head: 8000"));
    }
}
