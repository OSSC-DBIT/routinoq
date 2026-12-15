//! IEEE 802.11 management frames (9.3.3): the 24-octet header, Authentication, (Re)Association
//! Request/Response, Deauthentication/Disassociation, Probe Request/Response and returned
//! Action frames.

use crate::native::Mac;
use crate::native::ie;

// Frame Control octet 0 for management subtypes (type 0, version 0)
pub const FC_ASSOC_REQ: u8 = 0x00;
pub const FC_ASSOC_RESP: u8 = 0x10;
pub const FC_REASSOC_REQ: u8 = 0x20;
pub const FC_REASSOC_RESP: u8 = 0x30;
pub const FC_PROBE_REQ: u8 = 0x40;
pub const FC_PROBE_RESP: u8 = 0x50;
pub const FC_BEACON: u8 = 0x80;
pub const FC_DISASSOC: u8 = 0xa0;
pub const FC_AUTH: u8 = 0xb0;
pub const FC_DEAUTH: u8 = 0xc0;
pub const FC_ACTION: u8 = 0xd0;

pub const HEADER_LEN: usize = 24;
pub const BROADCAST: Mac = [0xff; 6];

pub const AUTH_OPEN: u16 = 0;

// Reason codes (Table 9-49)
pub const REASON_UNSPECIFIED: u16 = 1;
pub const REASON_LEAVING: u16 = 3;
pub const REASON_INACTIVITY: u16 = 4;
pub const REASON_CLASS2_FROM_NONAUTH: u16 = 6;
pub const REASON_CLASS3_FROM_NONASSOC: u16 = 7;
pub const REASON_4WAY_TIMEOUT: u16 = 15;
pub const REASON_GROUP_TIMEOUT: u16 = 16;
pub const REASON_IE_IN_4WAY_DIFFERS: u16 = 17;
pub const REASON_LOW_ACK: u16 = 34;

/// The management frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// Frame Control octet 0 (subtype and type).
    pub fc: u8,
    pub da: Mac,
    pub sa: Mac,
    pub bssid: Mac,
}

/// The header and body of a management frame; None for other frame types or short frames.
pub fn split(frame: &[u8]) -> Option<(Header, &[u8])> {
    if frame.len() < HEADER_LEN || frame[0] & 0x0c != 0 || frame[0] & 0x03 != 0 {
        return None;
    }
    let mac = |i: usize| -> Mac { frame[i..i + 6].try_into().unwrap_or([0; 6]) };
    // a mgmt frame with +HTC (Order bit) carries 4 more header octets
    let hdr = if frame[1] & 0x80 != 0 {
        HEADER_LEN + 4
    } else {
        HEADER_LEN
    };
    Some((
        Header {
            fc: frame[0] & 0xf0,
            da: mac(4),
            sa: mac(10),
            bssid: mac(16),
        },
        frame.get(hdr..)?,
    ))
}

pub fn is_multicast(m: &Mac) -> bool {
    m[0] & 0x01 != 0
}

fn le16(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Auth {
    pub alg: u16,
    pub seq: u16,
    pub status: u16,
}

pub fn parse_auth(body: &[u8]) -> Option<Auth> {
    Some(Auth {
        alg: le16(body, 0)?,
        seq: le16(body, 2)?,
        status: le16(body, 4)?,
    })
}

pub fn auth(own: &Mac, sta: &Mac, alg: u16, seq: u16, status: u16) -> Vec<u8> {
    let mut f = ie::mgmt_header(FC_AUTH, sta, own, own);
    f.extend_from_slice(&alg.to_le_bytes());
    f.extend_from_slice(&seq.to_le_bytes());
    f.extend_from_slice(&status.to_le_bytes());
    f
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssocReq<'a> {
    pub reassoc: bool,
    pub capab: u16,
    pub listen_interval: u16,
    /// Reassociation: the AP the station was associated with.
    pub current_ap: Option<Mac>,
    pub ies: &'a [u8],
}

pub fn parse_assoc_req(body: &[u8], reassoc: bool) -> Option<AssocReq<'_>> {
    let capab = le16(body, 0)?;
    let listen_interval = le16(body, 2)?;
    let (current_ap, ies) = if reassoc {
        (Some(body.get(4..10)?.try_into().ok()?), body.get(10..)?)
    } else {
        (None, body.get(4..)?)
    };
    Some(AssocReq {
        reassoc,
        capab,
        listen_interval,
        current_ap,
        ies,
    })
}

/// (Re)Association Response: capability, status, AID (with bits 14-15 set), elements.
pub fn assoc_resp(
    own: &Mac,
    sta: &Mac,
    reassoc: bool,
    capab: u16,
    status: u16,
    aid: u16,
    ies: &[u8],
) -> Vec<u8> {
    let fc = if reassoc {
        FC_REASSOC_RESP
    } else {
        FC_ASSOC_RESP
    };
    let mut f = ie::mgmt_header(fc, sta, own, own);
    f.extend_from_slice(&capab.to_le_bytes());
    f.extend_from_slice(&status.to_le_bytes());
    let aid_field = if aid == 0 { 0 } else { aid | 0xc000 };
    f.extend_from_slice(&aid_field.to_le_bytes());
    f.extend_from_slice(ies);
    f
}

/// Deauthentication (or Disassociation with `disassoc`) to `da` with `reason`.
pub fn deauth(own: &Mac, da: &Mac, reason: u16, disassoc: bool) -> Vec<u8> {
    let fc = if disassoc { FC_DISASSOC } else { FC_DEAUTH };
    let mut f = ie::mgmt_header(fc, da, own, own);
    f.extend_from_slice(&reason.to_le_bytes());
    f
}

/// The reason code of a received Deauthentication or Disassociation body.
pub fn reason(body: &[u8]) -> Option<u16> {
    le16(body, 0)
}

/// Does a probe request ask for this BSS? A wildcard or matching SSID, and no DS Parameter Set
/// naming another channel (hostapd's rule).
pub fn probe_wants(ies: &[u8], ssid: &[u8], channel: u8) -> bool {
    let p = ie::parse(ies);
    let ssid_ok = p.ssid.as_deref().is_some_and(|s| s.is_empty() || s == ssid);
    ssid_ok && p.ds_channel.is_none_or(|c| c == channel)
}

/// A probe response to `da` from the template (whose DA is zero).
pub fn probe_resp(template: &[u8], da: &Mac) -> Vec<u8> {
    let mut f = template.to_vec();
    if f.len() >= 10 {
        f[4..10].copy_from_slice(da);
    }
    f
}

/// An Action frame nobody here handles, returned to its sender with the category's high bit
/// set (IEEE 802.11-2020 11.20.1, as hostapd does); None for group-addressed frames, frames
/// already returned, and frames not addressed to us.
pub fn return_action(frame: &[u8], own: &Mac) -> Option<Vec<u8>> {
    let (h, body) = split(frame)?;
    if h.fc != FC_ACTION || h.da != *own || body.is_empty() || body[0] & 0x80 != 0 {
        return None;
    }
    let mut f = ie::mgmt_header(FC_ACTION, &h.sa, own, own);
    f.push(body[0] | 0x80);
    f.extend_from_slice(&body[1..]);
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::testutil::*;

    const AP: Mac = [0x14, 0xb5, 0xcd, 0xe4, 0x19, 0x0b];
    const STA: Mac = [0x86, 0xd9, 0x87, 0xe8, 0x88, 0x80];

    #[test]
    fn authentication() {
        // captured (wpa2-psk-linksys.cap): station 00:13:ce:55:98:ef to AP 00:0b:86:c2:a4:85
        let req = hex(captured::AUTH_REQ_LINKSYS);
        let (h, body) = split(&req).unwrap();
        let ap = [0x00, 0x0b, 0x86, 0xc2, 0xa4, 0x85];
        let sta = [0x00, 0x13, 0xce, 0x55, 0x98, 0xef];
        assert_eq!((h.fc, h.da, h.sa, h.bssid), (FC_AUTH, ap, sta, ap));
        assert_eq!(
            parse_auth(body),
            Some(Auth {
                alg: AUTH_OPEN,
                seq: 1,
                status: 0
            })
        );
        assert_eq!(
            auth(&AP, &STA, 0, 2, 0),
            hex("b0000000 86d987e88880 14b5cde4190b 14b5cde4190b 0000 0000 0200 0000")
        );
        assert_eq!(parse_auth(&body[..5]), None);
        // control/data frames and short frames are not management frames
        assert!(split(&hex("08020000")).is_none());
        let mut data = req.clone();
        data[0] = 0x08;
        assert!(split(&data).is_none());
        assert!(split(&req[..20]).is_none());
    }

    #[test]
    fn association_request_and_response() {
        // captured (test1.pcap): capability 0x1431, listen interval 1
        let f = hex(captured::ASSOC_REQ_SMILE);
        let (h, body) = split(&f).unwrap();
        assert_eq!(h.fc, FC_ASSOC_REQ);
        assert_eq!(h.sa, [0x7c, 0x64, 0x56, 0x8a, 0xd6, 0x7c]);
        let a = parse_assoc_req(body, false).unwrap();
        assert_eq!(
            (a.capab, a.listen_interval, a.current_ap),
            (0x1431, 1, None)
        );
        assert_eq!(a.ies, &f[28..]);
        assert_eq!(a.ies[..8], hex("0006536d696c6529")[..]);
        // captured (n-02.cap) reassociation: the current AP address comes first
        let r = hex(captured::REASSOC_REQ_N02);
        let (h, body) = split(&r).unwrap();
        assert_eq!(h.fc, FC_REASSOC_REQ);
        let a = parse_assoc_req(body, true).unwrap();
        assert_eq!((a.capab, a.listen_interval), (0x0111, 20));
        assert_eq!(a.current_ap, Some([0xb0, 0xb9, 0x8a, 0x56, 0x8d, 0xeb]));
        assert_eq!(a.ies[..2], [0x00, 0x05]);
        assert!(parse_assoc_req(&body[..8], true).is_none());

        let resp = assoc_resp(&AP, &STA, false, 0x0011, 0, 1, &hex("01088c129824b048606c"));
        assert_eq!(
            resp,
            hex(
                "10000000 86d987e88880 14b5cde4190b 14b5cde4190b 0000 1100 0000 01c0 01088c129824b048606c"
            )
        );
        let refused = assoc_resp(&AP, &STA, true, 0x0011, 43, 0, &[]);
        assert_eq!(refused[0], FC_REASSOC_RESP);
        assert_eq!(refused[24..], hex("1100 2b00 0000")[..]);
    }

    #[test]
    fn deauthentication_and_reasons() {
        let d = deauth(&AP, &STA, REASON_4WAY_TIMEOUT, false);
        assert_eq!(
            d,
            hex("c0000000 86d987e88880 14b5cde4190b 14b5cde4190b 0000 0f00")
        );
        let x = deauth(&AP, &BROADCAST, REASON_LEAVING, true);
        assert_eq!(x[0], FC_DISASSOC);
        assert_eq!(x[4..10], BROADCAST);
        let (_, body) = split(&x).unwrap();
        assert_eq!(reason(body), Some(3));
        assert_eq!(reason(&[1]), None);
        assert!(is_multicast(&BROADCAST) && !is_multicast(&STA));
        assert_eq!(
            [
                REASON_UNSPECIFIED,
                REASON_INACTIVITY,
                REASON_CLASS2_FROM_NONAUTH,
                REASON_CLASS3_FROM_NONASSOC,
                REASON_GROUP_TIMEOUT,
                REASON_IE_IN_4WAY_DIFFERS,
                REASON_LOW_ACK
            ],
            [1, 4, 6, 7, 16, 17, 34]
        );
    }

    #[test]
    fn probe_requests() {
        // wildcard SSID, rates, DS 36
        let wild = hex("0000 01088c129824b048606c 030124");
        assert!(probe_wants(&wild, b"ardn5", 36));
        assert!(!probe_wants(&wild, b"ardn5", 40)); // heard on an adjacent channel
        let named = hex("0005617264 6e35 01088c129824b048606c");
        assert!(probe_wants(&named, b"ardn5", 36));
        assert!(!probe_wants(&named, b"other", 36));
        assert!(!probe_wants(&hex("01088c129824b048606c"), b"ardn5", 36)); // no SSID element
        let t = vec![0x50, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 2];
        assert_eq!(probe_resp(&t, &STA)[4..10], STA);
    }

    #[test]
    fn action_frames_are_returned_once() {
        // a WNM BSS Transition Management Query from the station
        let q = hex("d0003a01 14b5cde4190b 86d987e88880 14b5cde4190b 4015 0a06 01 00");
        let r = return_action(&q, &AP).unwrap();
        assert_eq!(
            r,
            hex("d0000000 86d987e88880 14b5cde4190b 14b5cde4190b 0000 8a06 01 00")
        );
        // already returned, group-addressed, or for another BSS: not returned
        assert!(return_action(&r, &STA).is_none());
        let mut bc = q.clone();
        bc[4..10].copy_from_slice(&BROADCAST);
        assert!(return_action(&bc, &AP).is_none());
        assert!(return_action(&q, &STA).is_none());
    }
}
