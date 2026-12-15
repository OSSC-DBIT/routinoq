//! WireGuard keys: 32 bytes, shown as standard base64 (44 characters with one `=`), exactly like
//! `wg genkey` / `wg pubkey` / `wg genpsk` and the WireGuard apps.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use boringtun::x25519::{PublicKey, StaticSecret};
use std::fmt;

pub const KEY_LEN: usize = 32;

/// A 32-byte key (private, public or preshared). `Debug` never prints the bytes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key(pub [u8; KEY_LEN]);

impl fmt::Debug for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Key(..)")
    }
}

impl Key {
    /// Parse a base64 key; surrounding whitespace (a trailing newline in a key file) is ignored.
    pub fn parse(s: &str) -> Result<Key, String> {
        let s = s.trim();
        if s.len() != 44 || !s.ends_with('=') {
            return Err("a WireGuard key is 44 base64 characters ending in '='".into());
        }
        let v = STANDARD
            .decode(s)
            .map_err(|_| "not valid base64".to_string())?;
        let arr: [u8; KEY_LEN] = v
            .try_into()
            .map_err(|_| "a key must decode to 32 bytes".to_string())?;
        Ok(Key(arr))
    }

    pub fn to_base64(self) -> String {
        STANDARD.encode(self.0)
    }

    /// A new private key from the OS random generator, clamped as X25519 requires (wg genkey).
    pub fn generate_private() -> std::io::Result<Key> {
        let mut k = random32()?;
        clamp(&mut k);
        Ok(Key(k))
    }

    /// A new preshared key: 32 random bytes, no clamping (wg genpsk).
    pub fn generate_psk() -> std::io::Result<Key> {
        Ok(Key(random32()?))
    }

    /// The public key of this private key (wg pubkey).
    pub fn public(&self) -> Key {
        Key(PublicKey::from(&self.secret()).to_bytes())
    }

    pub fn secret(&self) -> StaticSecret {
        StaticSecret::from(self.0)
    }
}

/// X25519 private-key clamping (RFC 7748 section 5): clear the 3 low bits, clear bit 255, set bit 254.
pub fn clamp(k: &mut [u8; KEY_LEN]) {
    k[0] &= 248;
    k[31] &= 127;
    k[31] |= 64;
}

fn random32() -> std::io::Result<[u8; KEY_LEN]> {
    let mut k = [0u8; KEY_LEN];
    getrandom::fill(&mut k).map_err(|e| std::io::Error::other(format!("OS random generator: {e}")))?;
    Ok(k)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (i, b) in out.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap();
        }
        out
    }

    #[test]
    fn rfc7748_public_key_vector() {
        // RFC 7748 section 6.1, Alice.
        let private = Key(hex(
            "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a",
        ));
        let public = Key(hex(
            "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a",
        ));
        assert_eq!(private.public(), public);
    }

    #[test]
    fn base64_round_trip_and_errors() {
        let k = Key([7u8; 32]);
        let s = k.to_base64();
        assert_eq!(s.len(), 44);
        assert_eq!(Key::parse(&format!("  {s}\n")).unwrap(), k);
        assert!(Key::parse("").is_err());
        assert!(Key::parse(&s[..43]).is_err());
        assert!(Key::parse("!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!=").is_err());
        // 33 bytes of base64 (wrong length)
        assert!(Key::parse(&STANDARD.encode([1u8; 33])).is_err());
    }

    #[test]
    fn generated_private_keys_are_clamped_and_distinct() {
        let a = Key::generate_private().unwrap();
        let b = Key::generate_private().unwrap();
        assert_ne!(a, b);
        for k in [a, b] {
            assert_eq!(k.0[0] & 7, 0);
            assert_eq!(k.0[31] & 128, 0);
            assert_eq!(k.0[31] & 64, 64);
            assert_eq!(Key::parse(&k.to_base64()).unwrap(), k);
        }
        let mut raw = [0xffu8; 32];
        clamp(&mut raw);
        assert_eq!(raw[0], 248);
        assert_eq!(raw[31], 127);
    }

    #[test]
    fn debug_hides_key_material() {
        assert_eq!(format!("{:?}", Key([9u8; 32])), "Key(..)");
    }
}
