//! The WPA2-Personal key hierarchy (IEEE 802.11-2020 12.7.1): the PSK from the passphrase, the
//! PTK from the PSK and both nonces (PRF-SHA1), the EAPOL-Key MIC (HMAC-SHA1-128), AES key wrap
//! for the GTK (RFC 3394), and nonces/GTKs from the OS random source.
//!
//! Keys live in [`Secret`], which never prints its bytes and wipes them when dropped.

use hmac::{Hmac, KeyInit, Mac};
use sha1::Sha1;
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

type HmacSha1 = Hmac<Sha1>;

pub const PMK_LEN: usize = 32;
pub const NONCE_LEN: usize = 32;
/// CCMP-128 with AKM 00-0f-ac:2 (PSK): KCK, KEK and TK are 16 octets each (Table 12-8).
pub const KCK_LEN: usize = 16;
pub const KEK_LEN: usize = 16;
pub const TK_LEN: usize = 16;
pub const GTK_LEN: usize = 16;
/// HMAC-SHA1-128 (key descriptor version 2).
pub const MIC_LEN: usize = 16;

/// A fixed-size secret: `Debug` never shows it and it is zeroed on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret<const N: usize>([u8; N]);

impl<const N: usize> Secret<N> {
    pub fn new(bytes: [u8; N]) -> Self {
        Secret(bytes)
    }
    pub fn bytes(&self) -> &[u8; N] {
        &self.0
    }
    /// From the OS random source.
    #[cfg(test)]
    pub fn random() -> Result<Self, String> {
        let mut s = Secret([0u8; N]);
        random(&mut s.0)?;
        Ok(s)
    }
}

impl<const N: usize> Drop for Secret<N> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl<const N: usize> std::fmt::Debug for Secret<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secret<{N}>(<redacted>)")
    }
}

pub type Pmk = Secret<PMK_LEN>;
pub type Gtk = Secret<GTK_LEN>;

/// The pairwise transient key for CCMP-128 (PRF-384 output split as KCK | KEK | TK).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ptk {
    pub kck: Secret<KCK_LEN>,
    pub kek: Secret<KEK_LEN>,
    pub tk: Secret<TK_LEN>,
}

/// PSK = PBKDF2-HMAC-SHA1(passphrase, SSID, 4096 iterations, 256 bits) (IEEE 802.11-2020 J.4.1).
pub fn pmk_from_passphrase(passphrase: &[u8], ssid: &[u8]) -> Pmk {
    let mut out = [0u8; PMK_LEN];
    pbkdf2::pbkdf2_hmac::<Sha1>(passphrase, ssid, 4096, &mut out);
    let pmk = Secret(out);
    out.zeroize();
    pmk
}

/// A raw 256-bit PSK given as 64 hex digits.
pub fn pmk_from_hex(hex: &str) -> Option<Pmk> {
    let h = hex.as_bytes();
    if h.len() != 2 * PMK_LEN {
        return None;
    }
    let mut out = Secret([0u8; PMK_LEN]);
    for (i, pair) in h.chunks(2).enumerate() {
        let s = std::str::from_utf8(pair).ok()?;
        out.0[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

fn hmac_sha1(key: &[u8], parts: &[&[u8]]) -> [u8; 20] {
    // HMAC accepts keys of any length; new_from_slice cannot fail for it
    let mut m = <HmacSha1 as KeyInit>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

/// PRF-n(K, A, B) (IEEE 802.11-2020 12.7.1.2): the concatenation of
/// HMAC-SHA1(K, A || 0x00 || B || i) for i = 0, 1, ..., truncated to `out.len()` octets.
pub fn prf_sha1(key: &[u8], label: &[u8], data: &[u8], out: &mut [u8]) {
    let mut done = 0;
    let mut i: u8 = 0;
    while done < out.len() {
        let mut block = hmac_sha1(key, &[label, &[0], data, &[i]]);
        let n = (out.len() - done).min(block.len());
        out[done..done + n].copy_from_slice(&block[..n]);
        block.zeroize();
        done += n;
        i = i.wrapping_add(1);
    }
}

/// PTK = PRF-384(PMK, "Pairwise key expansion", Min(AA,SPA) || Max(AA,SPA) ||
/// Min(ANonce,SNonce) || Max(ANonce,SNonce)) (IEEE 802.11-2020 12.7.1.3).
pub fn derive_ptk(
    pmk: &Pmk,
    aa: &[u8; 6],
    spa: &[u8; 6],
    anonce: &[u8; NONCE_LEN],
    snonce: &[u8; NONCE_LEN],
) -> Ptk {
    let mut data = Vec::with_capacity(2 * 6 + 2 * NONCE_LEN);
    let (a1, a2) = if aa <= spa { (aa, spa) } else { (spa, aa) };
    let (n1, n2) = if anonce <= snonce {
        (anonce, snonce)
    } else {
        (snonce, anonce)
    };
    data.extend_from_slice(a1);
    data.extend_from_slice(a2);
    data.extend_from_slice(n1);
    data.extend_from_slice(n2);
    let mut out = [0u8; KCK_LEN + KEK_LEN + TK_LEN];
    prf_sha1(pmk.bytes(), b"Pairwise key expansion", &data, &mut out);
    let part = |r: std::ops::Range<usize>| {
        let mut k = [0u8; 16];
        k.copy_from_slice(&out[r]);
        Secret(k)
    };
    let ptk = Ptk {
        kck: part(0..16),
        kek: part(16..32),
        tk: part(32..48),
    };
    out.zeroize();
    ptk
}

/// The EAPOL-Key MIC for key descriptor version 2: HMAC-SHA1(KCK, frame) truncated to 128 bits,
/// over the whole EAPOL PDU with the MIC field zeroed.
pub fn eapol_mic(kck: &Secret<KCK_LEN>, frame: &[u8]) -> [u8; MIC_LEN] {
    let full = hmac_sha1(kck.bytes(), &[frame]);
    let mut mic = [0u8; MIC_LEN];
    mic.copy_from_slice(&full[..MIC_LEN]);
    mic
}

/// Constant-time equality (for MICs: no early exit on the first differing byte).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && bool::from(a.ct_eq(b))
}

/// AES-128 key wrap (RFC 3394) of `plain` (a multiple of 8 octets, at least 16) under `kek`.
pub fn aes_wrap(kek: &Secret<KEK_LEN>, plain: &[u8]) -> Option<Vec<u8>> {
    if plain.len() < 16 || plain.len() % 8 != 0 {
        return None;
    }
    let kw = aes_kw::KwAes128::new_from_slice(kek.bytes()).ok()?;
    let mut buf = vec![0u8; plain.len() + aes_kw::IV_LEN];
    let n = kw.wrap_key(plain, &mut buf).ok()?.len();
    buf.truncate(n);
    Some(buf)
}

/// AES-128 key unwrap (RFC 3394); None if the integrity check fails.
#[cfg(test)]
pub fn aes_unwrap(kek: &Secret<KEK_LEN>, wrapped: &[u8]) -> Option<Vec<u8>> {
    if wrapped.len() < 24 || wrapped.len() % 8 != 0 {
        return None;
    }
    let kw = aes_kw::KwAes128::new_from_slice(kek.bytes()).ok()?;
    let mut buf = vec![0u8; wrapped.len() - aes_kw::IV_LEN];
    let n = kw.unwrap_key(wrapped, &mut buf).ok()?.len();
    buf.truncate(n);
    Some(buf)
}

/// Fill `buf` from the OS random source (getrandom(2) on Linux).
pub fn random(buf: &mut [u8]) -> Result<(), String> {
    getrandom::fill(buf).map_err(|e| format!("random: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native::testutil::*;

    /// IEEE 802.11-2020 J.4.2 (the passphrase-to-PSK test vectors), as also used by
    /// wpa_supplicant's src/crypto/crypto_module_tests.c `passphrase_tests`.
    #[test]
    fn psk_from_passphrase_annex_j() {
        let cases = [
            (
                "password",
                "IEEE",
                "f42c6fc52df0ebef9ebb4b90b38a5f902e83fe1b135a70e23aed762e9710a12e",
            ),
            (
                "ThisIsAPassword",
                "ThisIsASSID",
                "0dc0d6eb90555ed6419756b9a15ec3e3209b63df707dd508d14581f8982721af",
            ),
            (
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "ZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZZ",
                "becb93866bb8c3832cb777c2f559807c8c59afcb6eae734885001300a981cc62",
            ),
        ];
        for (pass, ssid, psk) in cases {
            assert_eq!(
                pmk_from_passphrase(pass.as_bytes(), ssid.as_bytes()).bytes()[..],
                hex(psk)[..],
                "{pass}/{ssid}"
            );
        }
    }

    /// PBKDF2-HMAC-SHA1 itself: RFC 6070 test vectors (dkLen 20 and 25).
    #[test]
    fn pbkdf2_rfc6070() {
        let mut out = [0u8; 20];
        pbkdf2::pbkdf2_hmac::<Sha1>(b"password", b"salt", 4096, &mut out);
        assert_eq!(out[..], hex("4b007901b765489abead49d926f721d065a429c1")[..]);
        let mut out = [0u8; 25];
        pbkdf2::pbkdf2_hmac::<Sha1>(
            b"passwordPASSWORDpassword",
            b"saltSALTsaltSALTsaltSALTsaltSALTsalt",
            4096,
            &mut out,
        );
        assert_eq!(
            out[..],
            hex("3d2eec4fe41c849b80c8d83662c0e44a8b291a964cf2f07038")[..]
        );
    }

    /// The hashcat example hash for mode 22000 (PMKID variant, hashcat.net/wiki
    /// example_hashes): password "hashcat!", ESSID "hashcat-essid". PMKID =
    /// HMAC-SHA1-128(PMK, "PMK Name" || AA || SPA) checks PMK derivation and HMAC-SHA1 together.
    #[test]
    fn pmk_and_hmac_hashcat_pmkid() {
        let pmk = pmk_from_passphrase(b"hashcat!", b"hashcat-essid");
        let pmkid = hmac_sha1(
            pmk.bytes(),
            &[b"PMK Name", &hex("fc690c158264"), &hex("f4747f87f9f4")],
        );
        assert_eq!(pmkid[..16], hex("4d4fe7aac3a2cecab195321ceb99a7d0")[..]);
    }

    /// The IEEE 802.11 PRF-512 test vectors (prefix "prefix"; keys/data as RFC 2202 HMAC-SHA1
    /// cases 1, 2, 3), as carried by wpa_supplicant's src/crypto/crypto_module_tests.c
    /// (key0/prf0, key1/prf1, key2/prf2).
    #[test]
    fn prf_annex_j() {
        let mut out = [0u8; 64];
        prf_sha1(&[0x0b; 20], b"prefix", b"Hi There", &mut out);
        assert_eq!(
            out[..],
            hex(
                "bcd4c650b30b9684951829e0d75f9d54b862175ed9f00606e17d8da35402ffee
                 75df78c3d31e0f889f012120c0862beb67753e7439ae242edb8373698356cf5a"
            )[..]
        );
        prf_sha1(
            b"Jefe",
            b"prefix",
            b"what do ya want for nothing?",
            &mut out,
        );
        assert_eq!(
            out[..],
            hex(
                "51f4de5b33f249adf81aeb713a3c20f4fe631446fabdfa58244759ae58ef9009
                 a99abf4eac2ca5fa87e692c440eb40023e7babb206d61de7b92f41529092b8fc"
            )[..]
        );
        prf_sha1(&[0xaa; 20], b"prefix", &[0xdd; 50], &mut out);
        assert_eq!(
            out[..],
            hex(
                "e1ac546ec4cb636f9976487be5c86be17a0252ca5d8d8df12cfb0473525249ce
                 9dd8d177ead710bc9b590547239107aef7b4abd43d87f0a68f1cbd9e2b6f7607"
            )[..]
        );
        // a shorter output is a prefix of the longer one
        let mut short = [0u8; 20];
        prf_sha1(&[0xaa; 20], b"prefix", &[0xdd; 50], &mut short);
        assert_eq!(short[..], out[..20]);
    }

    #[test]
    fn ptk_and_mic_aircrack_harkonen() {
        let pmk = pmk_from_passphrase(b"12345678", b"Harkonen");
        assert_eq!(
            pmk.bytes()[..],
            hex("ee51883793a6f68e9615fe73c80a3aa6f2dd0ea537bce627b929183cc6e57925")[..]
        );
        let aa = arr::<6>(HARKONEN_AA);
        let spa = arr::<6>(HARKONEN_SPA);
        let ptk = derive_ptk(
            &pmk,
            &aa,
            &spa,
            &arr(HARKONEN_ANONCE),
            &arr(HARKONEN_SNONCE),
        );
        assert_eq!(
            ptk.kck.bytes()[..],
            hex("ea0e404633c802450302868ccaa749de")[..]
        );
        assert_eq!(
            ptk.kek.bytes()[..],
            hex("5cba5abcb267e2de1d5e21e57accd507")[..]
        );
        assert_eq!(
            ptk.tk.bytes()[..],
            hex("9b31e9ff220e132ae4f6ed9ef1acc885")[..]
        );
        // the PTK is symmetric in the order of addresses and nonces
        let swapped = derive_ptk(
            &pmk,
            &spa,
            &aa,
            &arr(HARKONEN_SNONCE),
            &arr(HARKONEN_ANONCE),
        );
        assert_eq!(swapped, ptk);
        let frame = harkonen_msg2_zero_mic();
        assert_eq!(frame.len(), 121);
        assert_eq!(eapol_mic(&ptk.kck, &frame)[..], hex(HARKONEN_MIC)[..]);
    }

    /// aircrack-ng test-calc-mic.c, second case: another PMK over the same message 2 gives a
    /// different PTK and the expected HMAC-SHA1 MIC (key version 2).
    #[test]
    fn mic_aircrack_second_pmk() {
        let pmk = Secret(arr(
            "6fe857c0b742dfc2da8a1fe8b1b4b4628d9fbbb060826b83cb43b64b13e103e8",
        ));
        let ptk = derive_ptk(
            &pmk,
            &arr("00146c7e4080"),
            &arr("001346fe320c"),
            &arr(HARKONEN_ANONCE),
            &arr(HARKONEN_SNONCE),
        );
        assert_eq!(
            ptk.kck.bytes()[..],
            hex("9a75ef0bde7c209ccae13f54b1b33ea3")[..]
        );
        assert_eq!(
            eapol_mic(&ptk.kck, &harkonen_msg2_zero_mic())[..],
            hex("6f0489cf7406acf0ae8fcb32bce57c37")[..]
        );
    }

    /// RFC 3394 section 4.1: 128 bits of key data with a 128-bit KEK (the case used for GTKs).
    #[test]
    fn key_wrap_rfc3394() {
        let kek = Secret(arr("000102030405060708090a0b0c0d0e0f"));
        let plain = hex("00112233445566778899aabbccddeeff");
        let wrapped = aes_wrap(&kek, &plain).unwrap();
        assert_eq!(
            wrapped,
            hex("1fa68b0a8112b447aef34bd8fb5a7b829d3e862371d2cfe5")
        );
        assert_eq!(aes_unwrap(&kek, &wrapped).unwrap(), plain);
        // a flipped bit fails the integrity check
        let mut bad = wrapped.clone();
        bad[5] ^= 1;
        assert!(aes_unwrap(&kek, &bad).is_none());
        // lengths the wrap cannot take
        assert!(aes_wrap(&kek, &[0; 8]).is_none());
        assert!(aes_wrap(&kek, &[0; 17]).is_none());
        // a GTK KDE padded to 32 octets wraps to 40
        assert_eq!(aes_wrap(&kek, &[7; 32]).unwrap().len(), 40);
    }

    #[test]
    fn helpers() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
        let h = "00".repeat(31) + "ff";
        assert_eq!(pmk_from_hex(&h).unwrap().bytes()[31], 0xff);
        assert!(pmk_from_hex("zz").is_none());
        assert!(pmk_from_hex(&"g".repeat(64)).is_none());
        assert_eq!(
            format!("{:?}", pmk_from_hex(&h).unwrap()),
            "Secret<32>(<redacted>)"
        );
        let a = Secret::<32>::random().unwrap();
        let b = Secret::<32>::random().unwrap();
        assert_ne!(a, b);
    }
}
