//! Netlink message framing (struct nlmsghdr) and the generic netlink header.

use crate::consts::{NLMSG_DONE, NLMSG_ERROR};

pub const NLMSG_HDRLEN: usize = 16;
pub const GENL_HDRLEN: usize = 4;

const fn align4(n: usize) -> usize {
    (n + 3) & !3
}

/// One netlink message inside a receive buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Msg<'a> {
    pub ty: u16,
    pub flags: u16,
    pub seq: u32,
    pub port: u32,
    pub payload: &'a [u8],
}

impl<'a> Msg<'a> {
    pub fn is_done(&self) -> bool {
        self.ty == NLMSG_DONE
    }
    /// For NLMSG_ERROR: the (negative) errno, 0 for an ACK.
    pub fn error(&self) -> Option<i32> {
        if self.ty != NLMSG_ERROR {
            return None;
        }
        Some(self.payload.get(..4).map_or(-libc_eproto(), |b| {
            i32::from_ne_bytes([b[0], b[1], b[2], b[3]])
        }))
    }
    /// Generic netlink: (command, attributes).
    pub fn genl(&self) -> Option<(u8, &'a [u8])> {
        let p = self.payload;
        if p.len() < GENL_HDRLEN {
            return None;
        }
        Some((p[0], &p[GENL_HDRLEN..]))
    }
}

/// EPROTO, reported when an error message is too short to carry its code.
const fn libc_eproto() -> i32 {
    71
}

/// Iterator over the messages in a receive buffer (bounds-checked; stops at the first bad header).
pub struct Iter<'a> {
    buf: &'a [u8],
}

impl<'a> Iterator for Iter<'a> {
    type Item = Msg<'a>;
    fn next(&mut self) -> Option<Msg<'a>> {
        let b = self.buf;
        if b.len() < NLMSG_HDRLEN {
            return None;
        }
        let len = u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as usize;
        if len < NLMSG_HDRLEN || len > b.len() {
            self.buf = &[];
            return None;
        }
        let m = Msg {
            ty: u16::from_ne_bytes([b[4], b[5]]),
            flags: u16::from_ne_bytes([b[6], b[7]]),
            seq: u32::from_ne_bytes([b[8], b[9], b[10], b[11]]),
            port: u32::from_ne_bytes([b[12], b[13], b[14], b[15]]),
            payload: &b[NLMSG_HDRLEN..len],
        };
        self.buf = &b[align4(len).min(b.len())..];
        Some(m)
    }
}

pub fn iter(buf: &[u8]) -> Iter<'_> {
    Iter { buf }
}

/// A complete netlink message.
pub fn build(ty: u16, flags: u16, seq: u32, payload: &[u8]) -> Vec<u8> {
    let len = NLMSG_HDRLEN + payload.len();
    let mut v = Vec::with_capacity(align4(len));
    v.extend_from_slice(&(len as u32).to_ne_bytes());
    v.extend_from_slice(&ty.to_ne_bytes());
    v.extend_from_slice(&flags.to_ne_bytes());
    v.extend_from_slice(&seq.to_ne_bytes());
    v.extend_from_slice(&0u32.to_ne_bytes()); // port: the kernel fills in ours
    v.extend_from_slice(payload);
    v.resize(align4(v.len()), 0);
    v
}

/// Generic netlink payload: genlmsghdr (cmd, version, reserved) + attributes.
pub fn genl(cmd: u8, version: u8, attrs: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(GENL_HDRLEN + attrs.len());
    v.extend_from_slice(&[cmd, version, 0, 0]);
    v.extend_from_slice(attrs);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::NLM_F_REQUEST;

    #[test]
    fn build_then_iterate() {
        let a = build(
            0x1c,
            NLM_F_REQUEST,
            7,
            &genl(3, 1, &[8, 0, 2, 0, b'n', b'l', 0, 0]),
        );
        let b = build(NLMSG_DONE, 0, 7, &[0, 0, 0, 0]);
        let mut buf = a.clone();
        buf.extend_from_slice(&b);
        let msgs: Vec<_> = iter(&buf).collect();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].ty, 0x1c);
        assert_eq!(msgs[0].seq, 7);
        assert_eq!(msgs[0].genl().map(|(c, _)| c), Some(3));
        assert!(msgs[1].is_done());
    }

    #[test]
    fn error_messages() {
        let mut p = (-1i32).to_ne_bytes().to_vec();
        p.extend_from_slice(&[0; 16]);
        let e = build(NLMSG_ERROR, 0, 1, &p);
        assert_eq!(iter(&e).next().and_then(|m| m.error()), Some(-1));
        let ack = build(NLMSG_ERROR, 0, 1, &0i32.to_ne_bytes());
        assert_eq!(iter(&ack).next().and_then(|m| m.error()), Some(0));
        let short = build(NLMSG_ERROR, 0, 1, &[1]);
        assert_eq!(iter(&short).next().and_then(|m| m.error()), Some(-71));
    }

    #[test]
    fn bad_headers_stop_iteration() {
        assert_eq!(iter(&[0; 8]).count(), 0);
        let mut m = build(5, 0, 1, &[1, 2, 3, 4]);
        m[0] = 200; // length past the buffer
        assert_eq!(iter(&m).count(), 0);
        let mut z = build(5, 0, 1, &[]);
        z[0] = 3; // length shorter than the header
        assert_eq!(iter(&z).count(), 0);
        let short_genl = Msg {
            ty: 30,
            flags: 0,
            seq: 0,
            port: 0,
            payload: &[1, 2],
        };
        assert_eq!(short_genl.genl(), None);
    }
}
