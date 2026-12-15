//! nl80211 request bodies (attribute sets), built by pure functions so their layout is tested
//! on any OS. `client` sends them (Linux only).

use crate::attr::Builder;
use crate::consts::*;

/// Just an interface index (GET_INTERFACE, GET_STATION/GET_SCAN dumps, DEL_INTERFACE, ABORT_SCAN).
pub fn ifindex(ifindex: u32) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex);
    b.into_vec()
}

/// NL80211_CMD_NEW_INTERFACE: a virtual interface `name` of type `iftype` on phy `wiphy`, with
/// an optional MAC address (the kernel picks the phy's address otherwise).
pub fn new_interface(wiphy: u32, name: &str, iftype: u32, mac: Option<[u8; 6]>) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_WIPHY, wiphy)
        .string(ATTR_IFNAME, name)
        .u32(ATTR_IFTYPE, iftype);
    if let Some(m) = mac {
        b.put(ATTR_MAC, &m);
    }
    b.into_vec()
}

/// NL80211_CMD_SET_BSS with NL80211_ATTR_AP_ISOLATE (u8): stop (or allow) forwarding between
/// stations of one AP inside the driver/mac80211, the same call hostapd makes for `ap_isolate`.
pub fn ap_isolate(ifindex: u32, on: bool) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex)
        .u8(ATTR_AP_ISOLATE, u8::from(on));
    b.into_vec()
}

/// NL80211_CMD_TRIGGER_SCAN: one wildcard SSID (active probing where the channel allows it;
/// cfg80211/mac80211 listen passively on "no-IR" channels whatever is asked), limited to `freqs`
/// when not empty.
pub fn trigger_scan(ifindex: u32, freqs: &[u32]) -> Vec<u8> {
    let mut b = Builder::new();
    b.u32(ATTR_IFINDEX, ifindex);
    b.nested(ATTR_SCAN_SSIDS, |s| {
        s.put(1, &[]);
    });
    if !freqs.is_empty() {
        b.nested(ATTR_SCAN_FREQUENCIES, |f| {
            for (i, freq) in freqs.iter().enumerate() {
                // attribute types of an indexed list start at 1 (0 is "invalid" to some parsers)
                f.u32(u16::try_from(i + 1).unwrap_or(u16::MAX), *freq);
            }
        });
    }
    b.into_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::Attrs;

    #[test]
    fn new_interface_layout() {
        let mac = [0x16, 0xb5, 0xcd, 0xe4, 0x19, 0x0b];
        let v = new_interface(0, "wlan0g", IFTYPE_AP, Some(mac));
        let a = Attrs::parse(&v);
        assert_eq!(a.u32(ATTR_WIPHY), Some(0));
        assert_eq!(a.string(ATTR_IFNAME).as_deref(), Some("wlan0g"));
        assert_eq!(a.u32(ATTR_IFTYPE), Some(IFTYPE_AP));
        assert_eq!(a.get(ATTR_MAC), Some(&mac[..]));
        let v = new_interface(1, "x", IFTYPE_AP, None);
        assert!(!Attrs::parse(&v).has(ATTR_MAC));
    }

    #[test]
    fn isolate_and_ifindex_layout() {
        let a = ap_isolate(9, true);
        let p = Attrs::parse(&a);
        assert_eq!(
            (p.u32(ATTR_IFINDEX), p.u8(ATTR_AP_ISOLATE)),
            (Some(9), Some(1))
        );
        assert_eq!(
            Attrs::parse(&ap_isolate(9, false)).u8(ATTR_AP_ISOLATE),
            Some(0)
        );
        assert_eq!(Attrs::parse(&ifindex(3)).u32(ATTR_IFINDEX), Some(3));
    }

    #[test]
    fn scan_with_and_without_frequencies() {
        let v = trigger_scan(3, &[5180, 5200]);
        let a = Attrs::parse(&v);
        assert_eq!(a.u32(ATTR_IFINDEX), Some(3));
        assert_eq!(a.array(ATTR_SCAN_SSIDS).len(), 1);
        let freqs: Vec<u32> = a
            .array(ATTR_SCAN_FREQUENCIES)
            .iter()
            .filter_map(|p| crate::attr::u32_of(p))
            .collect();
        assert_eq!(freqs, vec![5180, 5200]);
        assert!(!Attrs::parse(&trigger_scan(3, &[])).has(ATTR_SCAN_FREQUENCIES));
    }
}
