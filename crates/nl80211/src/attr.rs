//! Netlink attributes (struct nlattr: u16 len, u16 type, payload, padded to 4 bytes).
//!
//! Parsing never panics: a length that is too short or runs past the buffer ends the
//! iteration, and typed getters return `None` when the payload is too small.

use crate::consts::{NLA_F_NESTED, NLA_F_NET_BYTEORDER};

/// Attribute type bits (the kernel's NLA_TYPE_MASK).
pub const TYPE_MASK: u16 = !(NLA_F_NESTED | NLA_F_NET_BYTEORDER);

const fn align4(n: usize) -> usize {
    (n + 3) & !3
}

/// Iterator over `(type, payload)` of the attributes in `buf`.
#[derive(Clone)]
pub struct Iter<'a> {
    buf: &'a [u8],
}

impl<'a> Iterator for Iter<'a> {
    type Item = (u16, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        let b = self.buf;
        if b.len() < 4 {
            return None;
        }
        let len = u16::from_ne_bytes([b[0], b[1]]) as usize;
        let ty = u16::from_ne_bytes([b[2], b[3]]) & TYPE_MASK;
        if len < 4 || len > b.len() {
            self.buf = &[];
            return None;
        }
        let payload = &b[4..len];
        self.buf = &b[align4(len).min(b.len())..];
        Some((ty, payload))
    }
}

/// Iterate the attributes in `buf`.
pub fn iter(buf: &[u8]) -> Iter<'_> {
    Iter { buf }
}

/// The attributes of one message or nested attribute, looked up by type.
#[derive(Clone, Default)]
pub struct Attrs<'a> {
    list: Vec<(u16, &'a [u8])>,
}

impl<'a> Attrs<'a> {
    pub fn parse(buf: &'a [u8]) -> Self {
        Attrs {
            list: iter(buf).collect(),
        }
    }
    /// Payload of the first attribute of type `ty`.
    pub fn get(&self, ty: u16) -> Option<&'a [u8]> {
        self.list.iter().find(|(t, _)| *t == ty).map(|(_, p)| *p)
    }
    pub fn has(&self, ty: u16) -> bool {
        self.get(ty).is_some()
    }
    pub fn u8(&self, ty: u16) -> Option<u8> {
        self.get(ty).and_then(|p| p.first().copied())
    }
    pub fn u16(&self, ty: u16) -> Option<u16> {
        self.get(ty).and_then(u16_of)
    }
    pub fn u32(&self, ty: u16) -> Option<u32> {
        self.get(ty).and_then(u32_of)
    }
    pub fn i32(&self, ty: u16) -> Option<i32> {
        self.get(ty).and_then(u32_of).map(|v| v as i32)
    }
    pub fn u64(&self, ty: u16) -> Option<u64> {
        self.get(ty).and_then(u64_of)
    }
    /// A NUL-terminated (or not) string attribute, lossily decoded.
    pub fn string(&self, ty: u16) -> Option<String> {
        self.get(ty).map(|p| {
            let end = p.iter().position(|&c| c == 0).unwrap_or(p.len());
            String::from_utf8_lossy(&p[..end]).into_owned()
        })
    }
    /// The attributes nested inside attribute `ty` (empty if absent).
    pub fn nested(&self, ty: u16) -> Attrs<'a> {
        self.get(ty).map(Attrs::parse).unwrap_or_default()
    }
    /// Children of a nested attribute used as an array (types are indices): payloads in order.
    pub fn array(&self, ty: u16) -> Vec<&'a [u8]> {
        self.get(ty)
            .map(|p| iter(p).map(|(_, c)| c).collect())
            .unwrap_or_default()
    }
    /// The types present in a nested attribute used as a set of flags (e.g. iftypes).
    pub fn type_set(&self, ty: u16) -> Vec<u16> {
        self.get(ty)
            .map(|p| iter(p).map(|(t, _)| t).collect())
            .unwrap_or_default()
    }
    pub fn iter(&self) -> impl Iterator<Item = (u16, &'a [u8])> + '_ {
        self.list.iter().copied()
    }
}

pub fn u16_of(p: &[u8]) -> Option<u16> {
    Some(u16::from_ne_bytes(p.get(..2)?.try_into().ok()?))
}
pub fn u32_of(p: &[u8]) -> Option<u32> {
    Some(u32::from_ne_bytes(p.get(..4)?.try_into().ok()?))
}
pub fn u64_of(p: &[u8]) -> Option<u64> {
    Some(u64::from_ne_bytes(p.get(..8)?.try_into().ok()?))
}

/// Builder for an attribute sequence.
#[derive(Default, Clone)]
pub struct Builder {
    buf: Vec<u8>,
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn put(&mut self, ty: u16, payload: &[u8]) -> &mut Self {
        let len = 4 + payload.len();
        // Netlink attribute lengths are u16; callers only build small requests.
        let len16 = u16::try_from(len).unwrap_or(u16::MAX);
        self.buf.extend_from_slice(&len16.to_ne_bytes());
        self.buf.extend_from_slice(&ty.to_ne_bytes());
        self.buf.extend_from_slice(payload);
        self.buf.resize(align4(self.buf.len()), 0);
        self
    }
    pub fn flag(&mut self, ty: u16) -> &mut Self {
        self.put(ty, &[])
    }
    pub fn u8(&mut self, ty: u16, v: u8) -> &mut Self {
        self.put(ty, &[v])
    }
    pub fn u16(&mut self, ty: u16, v: u16) -> &mut Self {
        self.put(ty, &v.to_ne_bytes())
    }
    pub fn u32(&mut self, ty: u16, v: u32) -> &mut Self {
        self.put(ty, &v.to_ne_bytes())
    }
    /// A NUL-terminated string.
    pub fn string(&mut self, ty: u16, s: &str) -> &mut Self {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        self.put(ty, &v)
    }
    /// A nested attribute built by `f`.
    pub fn nested(&mut self, ty: u16, f: impl FnOnce(&mut Builder)) -> &mut Self {
        let mut inner = Builder::new();
        f(&mut inner);
        self.put(ty | NLA_F_NESTED, &inner.buf)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }
    pub fn into_vec(self) -> Vec<u8> {
        self.buf
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_padding_and_nesting() {
        let mut b = Builder::new();
        b.u32(1, 0xDEAD_BEEF)
            .string(2, "phy0")
            .u8(3, 7)
            .nested(4, |n| {
                n.flag(10).u16(11, 5180);
            });
        let a = Attrs::parse(b.bytes());
        assert_eq!(a.u32(1), Some(0xDEAD_BEEF));
        assert_eq!(a.string(2).as_deref(), Some("phy0"));
        assert_eq!(a.u8(3), Some(7));
        let n = a.nested(4);
        assert!(n.has(10));
        assert_eq!(n.u16(11), Some(5180));
        assert_eq!(a.type_set(4), vec![10, 11]);
        // every attribute starts on a 4-byte boundary
        assert_eq!(b.bytes().len() % 4, 0);
    }

    #[test]
    fn nested_flag_bit_is_masked() {
        let mut b = Builder::new();
        b.nested(22, |n| {
            n.u32(1, 5);
        });
        assert_eq!(iter(b.bytes()).next().map(|(t, _)| t), Some(22));
    }

    #[test]
    fn malformed_lengths_do_not_panic() {
        // len < 4
        assert_eq!(iter(&[2, 0, 1, 0, 9, 9, 9, 9]).count(), 0);
        // len past the end
        assert_eq!(iter(&[40, 0, 1, 0, 1, 2, 3, 4]).count(), 0);
        // truncated header
        assert_eq!(iter(&[8, 0]).count(), 0);
        // a good attribute followed by garbage
        let mut v = Builder::new();
        v.u32(5, 1);
        let mut bytes = v.into_vec();
        bytes.extend_from_slice(&[0xFF, 0xFF, 0, 0, 1]);
        assert_eq!(iter(&bytes).count(), 1);
        // last attribute without its padding is still accepted
        assert_eq!(iter(&[5, 0, 1, 0, 42]).next(), Some((1, &[42u8][..])));
    }

    #[test]
    fn short_payloads_give_none() {
        let a = Attrs::parse(&[6, 0, 1, 0, 1, 2, 0, 0]);
        assert_eq!(a.u16(1), Some(u16::from_ne_bytes([1, 2])));
        assert_eq!(a.u32(1), None);
        assert_eq!(a.u64(1), None);
        assert_eq!(a.u32(9), None);
    }

    #[test]
    fn random_bytes_never_panic() {
        let mut x: u64 = 0x1234_5678_9ABC_DEF0;
        for _ in 0..2000 {
            let mut buf = vec![0u8; (x % 97) as usize];
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let a = Attrs::parse(&buf);
            for (t, _) in a.iter() {
                let _ = (
                    a.u32(t),
                    a.string(t),
                    a.nested(t).iter().count(),
                    a.array(t).len(),
                );
            }
        }
    }
}
