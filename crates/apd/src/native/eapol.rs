//! EAPOL-Key frames: the IEEE 802.1X-2010 11.3 EAPOL header around an IEEE 802.11-2020 12.7.2
//! key descriptor (type 2, RSN), for AKM 00-0f-ac:2 (PSK) with CCMP: key descriptor version 2
//! (HMAC-SHA1-128 MIC, AES key wrap for the key data), 16-octet MIC.
//!
//! ```text
//!  0  version  1  type (3 = Key)  2..4 body length (BE)
//!  4  descriptor type (2)   5..7 key information   7..9 key length   9..17 replay counter
//! 17..49 nonce   49..65 IV   65..73 RSC   73..81 reserved   81..97 MIC   97..99 key data length
//! 99..   key data
//! ```

use crate::native::crypto::{self, KCK_LEN, MIC_LEN, NONCE_LEN, Secret};

/// The EAPOL protocol version apd sends (802.1X-2004, as hostapd's default eapol_version=2).
pub const VERSION: u8 = 2;
pub const TYPE_START: u8 = 1;
pub const TYPE_KEY: u8 = 3;
/// IEEE 802.11 (RSN) key descriptor.
pub const DESC_RSN: u8 = 2;

// Key Information bits (IEEE 802.11-2020 Figure 12-33)
pub const KI_VERSION_MASK: u16 = 0x0007;
/// HMAC-SHA1-128 MIC, NIST AES key wrap.
pub const KI_VERSION_2: u16 = 2;
pub const KI_PAIRWISE: u16 = 1 << 3;
pub const KI_INSTALL: u16 = 1 << 6;
pub const KI_ACK: u16 = 1 << 7;
pub const KI_MIC: u16 = 1 << 8;
pub const KI_SECURE: u16 = 1 << 9;
pub const KI_REQUEST: u16 = 1 << 11;
pub const KI_ENCRYPTED: u16 = 1 << 12;

pub const HEADER_LEN: usize = 4;
pub const MIC_OFFSET: usize = 81;
pub const KEY_DATA_OFFSET: usize = 99;

/// KDE type of the GTK KDE (IEEE 802.11-2020 Table 12-10), OUI 00-0f-ac.
pub const KDE_GTK: u8 = 1;
const OUI_IEEE: [u8; 3] = [0x00, 0x0f, 0xac];

/// One EAPOL-Key frame, decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyFrame {
    /// EAPOL protocol version of the received frame (1, 2 or 3).
    pub version: u8,
    pub key_info: u16,
    pub key_len: u16,
    pub replay: u64,
    pub nonce: [u8; NONCE_LEN],
    pub iv: [u8; 16],
    pub rsc: [u8; 8],
    pub mic: [u8; MIC_LEN],
    pub data: Vec<u8>,
}

/// Why an EAPOL frame was not accepted as an EAPOL-Key frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    Short,
    NotKey(u8),
    Descriptor(u8),
    BadLength,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParseError::Short => f.write_str("frame too short"),
            ParseError::NotKey(t) => write!(f, "EAPOL packet type {t}, not Key"),
            ParseError::Descriptor(d) => write!(f, "key descriptor type {d}, not RSN"),
            ParseError::BadLength => f.write_str("length fields do not match the frame"),
        }
    }
}

/// The EAPOL packet type of a PDU (None if shorter than the header).
pub fn packet_type(pdu: &[u8]) -> Option<u8> {
    pdu.get(1).copied()
}

/// The PDU without trailing padding: the header's body length decides (hostapd does the same);
/// None if the body length runs past the frame.
pub fn trim(pdu: &[u8]) -> Option<&[u8]> {
    if pdu.len() < HEADER_LEN {
        return None;
    }
    let body = usize::from(u16::from_be_bytes([pdu[2], pdu[3]]));
    pdu.get(..HEADER_LEN + body)
}

impl KeyFrame {
    /// A frame to send, everything zero but the key information and replay counter.
    pub fn new(key_info: u16, replay: u64) -> KeyFrame {
        KeyFrame {
            version: VERSION,
            key_info,
            key_len: 0,
            replay,
            nonce: [0; NONCE_LEN],
            iv: [0; 16],
            rsc: [0; 8],
            mic: [0; MIC_LEN],
            data: Vec::new(),
        }
    }

    pub fn parse(pdu: &[u8]) -> Result<KeyFrame, ParseError> {
        let pdu = trim(pdu).ok_or(ParseError::Short)?;
        if pdu[1] != TYPE_KEY {
            return Err(ParseError::NotKey(pdu[1]));
        }
        if pdu.len() < KEY_DATA_OFFSET {
            return Err(ParseError::Short);
        }
        if pdu[4] != DESC_RSN {
            return Err(ParseError::Descriptor(pdu[4]));
        }
        let be16 = |i: usize| u16::from_be_bytes([pdu[i], pdu[i + 1]]);
        let data_len = usize::from(be16(97));
        let data = pdu
            .get(KEY_DATA_OFFSET..KEY_DATA_OFFSET + data_len)
            .ok_or(ParseError::BadLength)?;
        let take = |r: std::ops::Range<usize>| &pdu[r];
        Ok(KeyFrame {
            version: pdu[0],
            key_info: be16(5),
            key_len: be16(7),
            replay: u64::from_be_bytes(take(9..17).try_into().map_err(|_| ParseError::Short)?),
            nonce: take(17..49).try_into().map_err(|_| ParseError::Short)?,
            iv: take(49..65).try_into().map_err(|_| ParseError::Short)?,
            rsc: take(65..73).try_into().map_err(|_| ParseError::Short)?,
            mic: take(81..97).try_into().map_err(|_| ParseError::Short)?,
            data: data.to_vec(),
        })
    }

    /// The PDU, with the MIC field as it is in `self`.
    pub fn encode(&self) -> Vec<u8> {
        let body = 95 + self.data.len();
        let mut v = Vec::with_capacity(HEADER_LEN + body);
        v.push(self.version);
        v.push(TYPE_KEY);
        v.extend_from_slice(&(body as u16).to_be_bytes());
        v.push(DESC_RSN);
        v.extend_from_slice(&self.key_info.to_be_bytes());
        v.extend_from_slice(&self.key_len.to_be_bytes());
        v.extend_from_slice(&self.replay.to_be_bytes());
        v.extend_from_slice(&self.nonce);
        v.extend_from_slice(&self.iv);
        v.extend_from_slice(&self.rsc);
        v.extend_from_slice(&[0; 8]);
        v.extend_from_slice(&self.mic);
        v.extend_from_slice(&(self.data.len() as u16).to_be_bytes());
        v.extend_from_slice(&self.data);
        v
    }

    /// The PDU with its MIC computed under `kck` (the MIC bit must be set by the caller).
    pub fn encode_signed(&self, kck: &Secret<KCK_LEN>) -> Vec<u8> {
        let mut v = KeyFrame {
            mic: [0; MIC_LEN],
            ..self.clone()
        }
        .encode();
        let mic = crypto::eapol_mic(kck, &v);
        v[MIC_OFFSET..MIC_OFFSET + MIC_LEN].copy_from_slice(&mic);
        v
    }

    pub fn has(&self, bits: u16) -> bool {
        self.key_info & bits == bits
    }

    pub fn descriptor_version(&self) -> u16 {
        self.key_info & KI_VERSION_MASK
    }
}

/// Check the MIC of a received PDU (trailing padding ignored) in constant time.
pub fn verify_mic(pdu: &[u8], kck: &Secret<KCK_LEN>) -> bool {
    let Some(pdu) = trim(pdu) else {
        return false;
    };
    if pdu.len() < KEY_DATA_OFFSET {
        return false;
    }
    let mut copy = pdu.to_vec();
    let got: [u8; MIC_LEN] = match copy[MIC_OFFSET..MIC_OFFSET + MIC_LEN].try_into() {
        Ok(m) => m,
        Err(_) => return false,
    };
    copy[MIC_OFFSET..MIC_OFFSET + MIC_LEN].fill(0);
    crypto::ct_eq(&crypto::eapol_mic(kck, &copy), &got)
}

/// GTK KDE: dd | len | 00-0f-ac | 1 | key id (bits 0-1) | reserved | GTK.
pub fn gtk_kde(key_id: u8, gtk: &[u8]) -> Vec<u8> {
    let mut v = vec![0xdd, (6 + gtk.len()) as u8];
    v.extend_from_slice(&OUI_IEEE);
    v.push(KDE_GTK);
    v.push(key_id & 0x03);
    v.push(0);
    v.extend_from_slice(gtk);
    v
}

/// Key data padding before AES key wrap (IEEE 802.11-2020 12.7.2 j): when shorter than 16
/// octets or not a multiple of 8, append 0xdd then zeros.
pub fn pad(data: &mut Vec<u8>) {
    if data.len() >= 16 && data.len() % 8 == 0 {
        return;
    }
    data.push(0xdd);
    while data.len() < 16 || data.len() % 8 != 0 {
        data.push(0);
    }
}

/// The first element with id `id` in key data (or an IE list), as its complete bytes.
pub fn find_element(data: &[u8], id: u8) -> Option<&[u8]> {
    let mut i = 0;
    while i + 2 <= data.len() {
        let len = usize::from(data[i + 1]);
        let end = i + 2 + len;
        if end > data.len() {
            return None;
        }
        if data[i] == id {
            return Some(&data[i..end]);
        }
        i = end;
    }
    None
}

/// The GTK KDE in (decrypted) key data: (key id, GTK).
#[cfg(test)]
pub fn find_gtk(data: &[u8]) -> Option<(u8, Vec<u8>)> {
    let mut i = 0;
    while i + 2 <= data.len() {
        let len = usize::from(data[i + 1]);
        if data[i] == 0xdd && len == 0 {
            return None; // padding
        }
        let body = data.get(i + 2..i + 2 + len)?;
        if data[i] == 0xdd && body.len() >= 6 && body[..3] == OUI_IEEE && body[3] == KDE_GTK {
            return Some((body[4] & 0x03, body[6..].to_vec()));
        }
        i += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::crypto::{derive_ptk, pmk_from_passphrase};
    use crate::native::testutil::*;

    #[test]
    fn parses_a_captured_message_2() {
        let pdu = harkonen_msg2();
        let k = KeyFrame::parse(&pdu).unwrap();
        assert_eq!(k.version, 1);
        assert_eq!(k.key_info, 0x010a);
        assert!(k.has(KI_PAIRWISE | KI_MIC) && !k.has(KI_ACK) && !k.has(KI_SECURE));
        assert_eq!(k.descriptor_version(), KI_VERSION_2);
        assert_eq!(k.key_len, 16); // this station sends 16 in message 2; it must not matter
        assert_eq!(k.replay, 1);
        assert_eq!(k.nonce[..], hex(HARKONEN_SNONCE)[..]);
        assert_eq!(k.mic[..], hex(HARKONEN_MIC)[..]);
        assert_eq!(k.data, hex(HARKONEN_RSNE));
        assert_eq!(find_element(&k.data, 48), Some(&hex(HARKONEN_RSNE)[..]));
        // re-encoding gives the captured bytes back
        assert_eq!(k.encode(), pdu);
        // and its MIC verifies under the PTK from the capture's passphrase
        let pmk = pmk_from_passphrase(b"12345678", b"Harkonen");
        let ptk = derive_ptk(
            &pmk,
            &arr(HARKONEN_AA),
            &arr(HARKONEN_SPA),
            &arr(HARKONEN_ANONCE),
            &arr(HARKONEN_SNONCE),
        );
        assert!(verify_mic(&pdu, &ptk.kck));
        // signing the decoded frame reproduces the captured MIC
        assert_eq!(k.encode_signed(&ptk.kck), pdu);
        // a wrong passphrase, a flipped bit anywhere, a flipped MIC bit: all rejected
        let wrong = derive_ptk(
            &pmk_from_passphrase(b"12345679", b"Harkonen"),
            &arr(HARKONEN_AA),
            &arr(HARKONEN_SPA),
            &arr(HARKONEN_ANONCE),
            &arr(HARKONEN_SNONCE),
        );
        assert!(!verify_mic(&pdu, &wrong.kck));
        for i in [0, 6, 20, 100, 120] {
            let mut bad = pdu.clone();
            bad[i] ^= 0x01;
            assert!(!verify_mic(&bad, &ptk.kck), "byte {i}");
        }
        let mut bad = pdu.clone();
        bad[90] ^= 0x80;
        assert!(!verify_mic(&bad, &ptk.kck));
        // Ethernet-style trailing padding is ignored for parsing and the MIC
        let mut padded = pdu.clone();
        padded.extend_from_slice(&[0; 7]);
        assert!(verify_mic(&padded, &ptk.kck));
        assert_eq!(KeyFrame::parse(&padded).unwrap(), k);
    }

    #[test]
    fn rejects_malformed_frames() {
        let pdu = harkonen_msg2();
        assert_eq!(KeyFrame::parse(&pdu[..3]), Err(ParseError::Short));
        // body length past the frame
        assert_eq!(KeyFrame::parse(&pdu[..100]), Err(ParseError::Short));
        let mut t = pdu.clone();
        t[1] = TYPE_START;
        assert_eq!(KeyFrame::parse(&t), Err(ParseError::NotKey(1)));
        let mut d = pdu.clone();
        d[4] = 254; // WPA1 descriptor
        assert_eq!(KeyFrame::parse(&d), Err(ParseError::Descriptor(254)));
        let mut l = pdu.clone();
        l[98] = 40; // key data length past the body
        assert_eq!(KeyFrame::parse(&l), Err(ParseError::BadLength));
        // a key frame whose header claims less than the fixed part
        let mut s = pdu.clone();
        s[3] = 10;
        assert_eq!(KeyFrame::parse(&s), Err(ParseError::Short));
        assert!(!verify_mic(&s, &pmk_like()));
        // random bytes never panic
        let mut x: u32 = 0x9e37_79b9;
        for n in 0..300 {
            let mut buf = vec![0u8; n % 160];
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *b = x as u8;
            }
            if buf.len() > 4 {
                buf[1] = TYPE_KEY;
                buf[4] = DESC_RSN;
            }
            let _ = KeyFrame::parse(&buf);
            let _ = verify_mic(&buf, &pmk_like());
            let _ = find_gtk(&buf);
            let _ = find_element(&buf, 48);
        }
    }

    fn pmk_like() -> Secret<16> {
        Secret::new([1; 16])
    }

    #[test]
    fn kde_and_padding() {
        let gtk = [0x11u8; 16];
        let kde = gtk_kde(1, &gtk);
        assert_eq!(kde[..8], [0xdd, 22, 0x00, 0x0f, 0xac, 0x01, 0x01, 0x00]);
        assert_eq!(kde.len(), 24);
        // RSNE (22) + GTK KDE (24) = 46 -> padded to 48 with dd 00
        let mut data = hex(HARKONEN_RSNE);
        data.extend_from_slice(&kde);
        pad(&mut data);
        assert_eq!(data.len(), 48);
        assert_eq!(data[46..], [0xdd, 0x00]);
        assert_eq!(find_gtk(&data), Some((1, gtk.to_vec())));
        // already aligned: unchanged; short: padded up to 16
        let mut a = vec![1u8; 24];
        pad(&mut a);
        assert_eq!(a.len(), 24);
        let mut s = vec![1u8; 3];
        pad(&mut s);
        assert_eq!(s, [1, 1, 1, 0xdd, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(find_gtk(&[0xdd, 0]), None);
    }
}
