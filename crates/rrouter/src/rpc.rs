//! MessagePack-RPC packets the way arduino-router's `msgpackrpc/connection.go` reads and writes them.
//!
//! Decoding (`decodeRpcPacket`): one complete MessagePack value (found with `unoq_proto::frame_len`)
//! must be an array of 3 or 4 elements; element 0 any integer type 0/1/2; requests and responses need
//! 4 elements, notifications 3; ids must be non-negative integers of any width (Go `ToUint`); method
//! names must be MessagePack strings; params must be an array, kept as raw element bytes
//! (`SetKeepParamsAndResponsesAsRaw(true)`); response error/result are kept raw. Anything else is an
//! "invalid RPC message": logged and skipped, the connection keeps going. Bytes that are not valid
//! MessagePack at all end the connection (the Go decoder stops there too).
//!
//! Encoding (`send`): `msgpack.Encoder` with `UseCompactInts(true)` encodes `[]any{...}`, i.e. the
//! smallest int/str/bin/array forms, which is what `rmp::encode` produces. Forwarded params and
//! response values are copied byte for byte, so float widths and maps survive untouched.

use rmp::Marker;
use unoq_proto::{FrameLimits, frame_len};

/// Limits for one value inside a frame we already know is complete.
const PART: FrameLimits = FrameLimits { max_bytes: usize::MAX, max_items: u32::MAX };

#[derive(Debug, PartialEq, Eq)]
pub enum Packet<'a> {
    Request { id: u64, method: String, params: Vec<&'a [u8]> },
    Response { id: u64, error: &'a [u8], result: &'a [u8] },
    Notification { method: String, params: Vec<&'a [u8]> },
}

/// Splits off the next complete value of `rest`.
fn take<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    match frame_len(rest, PART) {
        Ok(Some(n)) => {
            let (v, tail) = rest.split_at(n);
            *rest = tail;
            Some(v)
        }
        _ => None,
    }
}

fn array_len(raw: &[u8]) -> Option<(usize, &[u8])> {
    let mut rd = raw;
    match rmp::decode::read_marker(&mut rd).ok()? {
        Marker::FixArray(n) => Some((usize::from(n), rd)),
        Marker::Array16 | Marker::Array32 => {
            let mut rd2 = raw;
            let n = rmp::decode::read_array_len(&mut rd2).ok()?;
            Some((n as usize, rd2))
        }
        _ => None,
    }
}

/// Go `ToInt` on a decoded value: any MessagePack integer that fits an int64.
pub fn as_int(raw: &[u8]) -> Option<i64> {
    let mut rd = raw;
    let v: i64 = rmp::decode::read_int(&mut rd).ok()?;
    rd.is_empty().then_some(v)
}

/// Go `ToUint`: any non-negative MessagePack integer.
pub fn as_uint(raw: &[u8]) -> Option<u64> {
    let mut rd = raw;
    let v: u64 = rmp::decode::read_int(&mut rd).ok()?;
    rd.is_empty().then_some(v)
}

/// `params[i].(string)`: only MessagePack str decodes to a Go string (bin decodes to []byte).
pub fn as_str(raw: &[u8]) -> Option<String> {
    let mut rd = raw;
    let len = rmp::decode::read_str_len(&mut rd).ok()? as usize;
    let bytes = rd.get(..len)?;
    (rd.len() == len).then(|| String::from_utf8_lossy(bytes).into_owned())
}

/// `params[i].([]byte)` or, failing that, `.(string)` converted to bytes (monitor/network/hci writes).
pub fn as_bytes(raw: &[u8]) -> Option<Vec<u8>> {
    let mut rd = raw;
    if let Ok(len) = rmp::decode::read_bin_len(&mut rd) {
        let len = len as usize;
        return (rd.len() == len).then(|| rd.to_vec());
    }
    as_str(raw).map(String::into_bytes)
}

/// The Go type `vmihailenco/msgpack` decodes a value to, for "%T" in error messages
/// (e.g. `invalid params: expected string, got int8`).
pub fn go_type(raw: &[u8]) -> &'static str {
    match raw.first().copied().unwrap_or(0xc1) {
        0x00..=0x7f | 0xe0..=0xff | 0xd0 => "int8",
        0xd1 => "int16",
        0xd2 => "int32",
        0xd3 => "int64",
        0xcc => "uint8",
        0xcd => "uint16",
        0xce => "uint32",
        0xcf => "uint64",
        0xca => "float32",
        0xcb => "float64",
        0xc0 => "<nil>",
        0xc2 | 0xc3 => "bool",
        0xa0..=0xbf | 0xd9..=0xdb => "string",
        0xc4..=0xc6 => "[]uint8",
        0x90..=0x9f | 0xdc | 0xdd => "[]interface {}",
        0x80..=0x8f | 0xde | 0xdf => "map[string]interface {}",
        0xd4..=0xd8 | 0xc7..=0xc9 => "*msgpack.RawMessage",
        _ => "<invalid>",
    }
}

/// `decodeRpcPacket` on one complete value. `Err` carries the reason of an invalid RPC message
/// (to be logged and skipped).
pub fn decode(frame: &[u8]) -> Result<Packet<'_>, &'static str> {
    let (len, mut rest) = array_len(frame).ok_or("invalid packet, expected array")?;
    if !(3..=4).contains(&len) {
        return Err("invalid packet, expected array with 3 or 4 elements");
    }
    let kind = take(&mut rest).ok_or("invalid packet")?;
    let kind = as_int(kind).ok_or("invalid packet, expected int for message type")?;
    match (kind, len) {
        (0 | 1, 4) | (2, 3) => {}
        (0 | 1, _) => return Err("invalid packet, expected array with 4 elements for request or response"),
        (2, _) => return Err("invalid packet, expected array with 3 elements for notification"),
        _ => return Err("invalid packet, expected request, response or notification"),
    }
    let id = if kind == 2 {
        0
    } else {
        let raw = take(&mut rest).ok_or("invalid packet")?;
        as_uint(raw).ok_or("invalid packet, expected uint for message ID")?
    };
    if kind == 1 {
        let error = take(&mut rest).ok_or("invalid packet")?;
        let result = take(&mut rest).ok_or("invalid packet")?;
        return Ok(Packet::Response { id, error, result });
    }
    let method = take(&mut rest).ok_or("invalid packet")?;
    let method = as_str(method).ok_or("invalid packet, expected string for method name")?;
    let params_raw = take(&mut rest).ok_or("invalid packet")?;
    let (n, mut body) = array_len(params_raw).ok_or("invalid packet, expected array for parameters")?;
    let mut params = Vec::with_capacity(n.min(64));
    for _ in 0..n {
        params.push(take(&mut body).ok_or("invalid packet, bad parameter")?);
    }
    Ok(if kind == 0 { Packet::Request { id, method, params } } else { Packet::Notification { method, params } })
}

// ---------------------------------------------------------------------------------------- encoding

fn w_uint(out: &mut Vec<u8>, v: u64) {
    let _ = rmp::encode::write_uint(out, v);
}

pub fn w_str(out: &mut Vec<u8>, s: &str) {
    let _ = rmp::encode::write_str(out, s);
}

fn w_array(out: &mut Vec<u8>, n: usize) {
    let _ = rmp::encode::write_array_len(out, n as u32);
}

/// `[0, id, method, [params...]]`
pub fn request(id: u64, method: &str, params: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + method.len() + params.iter().map(|p| p.len()).sum::<usize>());
    w_array(&mut out, 4);
    w_uint(&mut out, 0);
    w_uint(&mut out, id);
    w_str(&mut out, method);
    w_array(&mut out, params.len());
    for p in params {
        out.extend_from_slice(p);
    }
    out
}

/// `[2, method, [params...]]`
pub fn notification(method: &str, params: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(16 + method.len() + params.iter().map(|p| p.len()).sum::<usize>());
    w_array(&mut out, 3);
    w_uint(&mut out, 2);
    w_str(&mut out, method);
    w_array(&mut out, params.len());
    for p in params {
        out.extend_from_slice(p);
    }
    out
}

/// `[1, id, error, result]` with both values already encoded.
pub fn response(id: u64, error: &[u8], result: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + error.len() + result.len());
    w_array(&mut out, 4);
    w_uint(&mut out, 1);
    w_uint(&mut out, id);
    out.extend_from_slice(error);
    out.extend_from_slice(result);
    out
}

/// Encoded single values for handler results.
pub mod val {
    pub const NIL: &[u8] = &[0xc0];
    pub const TRUE: &[u8] = &[0xc3];
    pub const FALSE: &[u8] = &[0xc2];

    pub fn boolean(b: bool) -> Vec<u8> {
        if b { TRUE.to_vec() } else { FALSE.to_vec() }
    }

    pub fn str(s: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(s.len() + 5);
        super::w_str(&mut out, s);
        out
    }

    pub fn uint(v: u64) -> Vec<u8> {
        let mut out = Vec::with_capacity(9);
        super::w_uint(&mut out, v);
        out
    }

    pub fn bin(b: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(b.len() + 5);
        let _ = rmp::encode::write_bin(&mut out, b);
        out
    }

    /// The router's error value `[]any{code, message}` (`errors.go` `routerError`, and the
    /// `[]any{1, "..."}` literals of the API packages).
    pub fn error(code: u64, message: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(message.len() + 8);
        super::w_array(&mut out, 2);
        super::w_uint(&mut out, code);
        super::w_str(&mut out, message);
        out
    }

    /// An array of already-encoded values.
    pub fn array(items: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        super::w_array(&mut out, items.len());
        for i in items {
            out.extend_from_slice(i);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(v: &rmpv::Value) -> Vec<u8> {
        let mut out = Vec::new();
        rmpv::encode::write_value(&mut out, v).unwrap();
        out
    }

    #[test]
    fn decodes_the_three_kinds() {
        use rmpv::Value as V;
        let req = enc(&V::Array(vec![V::from(0), V::from(7u64 << 40), V::from("m"), V::Array(vec![V::from(1), V::from("x")])]));
        match decode(&req).unwrap() {
            Packet::Request { id, method, params } => {
                assert_eq!((id, method.as_str(), params.len()), (7u64 << 40, "m", 2));
                assert_eq!(params[1], &[0xa1, b'x'][..]);
            }
            p => panic!("{p:?}"),
        }
        let resp = enc(&V::Array(vec![V::from(1), V::from(3), V::Nil, V::from(true)]));
        assert_eq!(decode(&resp).unwrap(), Packet::Response { id: 3, error: &[0xc0], result: &[0xc3] });
        let note = enc(&V::Array(vec![V::from(2), V::from("n"), V::Array(vec![])]));
        assert_eq!(decode(&note).unwrap(), Packet::Notification { method: "n".into(), params: vec![] });
    }

    #[test]
    fn invalid_packets_like_go() {
        use rmpv::Value as V;
        let cases: &[(V, &str)] = &[
            (V::from(1), "invalid packet, expected array"),
            (V::Array(vec![V::from(0), V::from(1)]), "invalid packet, expected array with 3 or 4 elements"),
            (V::Array(vec![V::from("x"), V::from(1), V::from(1)]), "invalid packet, expected int for message type"),
            (V::Array(vec![V::from(0), V::from(1), V::from("m")]), "invalid packet, expected array with 4 elements for request or response"),
            (V::Array(vec![V::from(2), V::from("m"), V::Array(vec![]), V::Nil]), "invalid packet, expected array with 3 elements for notification"),
            (V::Array(vec![V::from(5), V::from(1), V::from(1)]), "invalid packet, expected request, response or notification"),
            (V::Array(vec![V::from(0), V::from(-1), V::from("m"), V::Array(vec![])]), "invalid packet, expected uint for message ID"),
            (V::Array(vec![V::from(0), V::from(1), V::from(2), V::Array(vec![])]), "invalid packet, expected string for method name"),
            (V::Array(vec![V::from(0), V::from(1), V::from("m"), V::Nil]), "invalid packet, expected array for parameters"),
        ];
        for (v, want) in cases {
            assert_eq!(decode(&enc(v)).unwrap_err(), *want, "{v}");
        }
    }

    #[test]
    fn params_keep_float_width_and_maps() {
        // Go router_test.go TestRouterMaxMsgSize "complicatedObject": params forwarded byte for byte
        let obj: &[u8] = &[
            0x91, 0x87, 0xA3, 0x69, 0x6E, 0x74, 0x01, 0xA5, 0x66, 0x6C, 0x6F, 0x61, 0x74, 0xCB, 0x3F, 0xE0, 0, 0, 0, 0, 0,
            0, 0xA7, 0x62, 0x6F, 0x6F, 0x6C, 0x65, 0x61, 0x6E, 0xC3, 0xA4, 0x6E, 0x75, 0x6C, 0x6C, 0xC0, 0xA6, 0x73, 0x74,
            0x72, 0x69, 0x6E, 0x67, 0xA7, 0x66, 0x6F, 0x6F, 0x20, 0x62, 0x61, 0x72, 0xA5, 0x61, 0x72, 0x72, 0x61, 0x79,
            0x92, 0xA3, 0x66, 0x6F, 0x6F, 0xA3, 0x62, 0x61, 0x72, 0xA6, 0x6F, 0x62, 0x6A, 0x65, 0x63, 0x74, 0x82, 0xA3,
            0x66, 0x6F, 0x6F, 0x01, 0xA3, 0x62, 0x61, 0x7A, 0xCB, 0x3F, 0xE0, 0, 0, 0, 0, 0, 0,
        ];
        let mut frame = vec![0x93, 0x02, 0xa4, b't', b'e', b's', b't'];
        frame.extend_from_slice(obj);
        let Packet::Notification { method, params } = decode(&frame).unwrap() else { panic!() };
        assert_eq!(notification(&method, &params), frame);
    }

    #[test]
    fn go_type_names() {
        assert_eq!(go_type(&[0x01]), "int8");
        assert_eq!(go_type(&[0xcc, 200]), "uint8");
        assert_eq!(go_type(&[0xca, 0, 0, 0, 0]), "float32");
        assert_eq!(go_type(&[0xa1, b'a']), "string");
        assert_eq!(go_type(&[0xc4, 0]), "[]uint8");
    }

    #[test]
    fn helpers() {
        assert_eq!(as_uint(&[0xcd, 0x1f, 0x40]), Some(8000));
        assert_eq!(as_uint(&[0xff]), None);
        assert_eq!(as_int(&[0xff]), Some(-1));
        assert_eq!(as_int(&[0xcb, 0, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(as_str(&[0xc4, 1, b'a']), None);
        assert_eq!(as_bytes(&[0xc4, 1, b'a']), Some(b"a".to_vec()));
        assert_eq!(as_bytes(&[0xa1, b'a']), Some(b"a".to_vec()));
        assert_eq!(val::error(5, "route already exists: ping")[..3], [0x92, 0x05, 0xba]);
        assert_eq!(response(1, val::NIL, val::TRUE), vec![0x94, 0x01, 0x01, 0xc0, 0xc3]);
    }
}
