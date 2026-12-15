//! Host tests. `rmpv` is the independent reference encoder/decoder.

use rmpv::Value;

use crate::encode::{self, EncodeError};
use crate::{FrameBuf, FrameError, FrameLimits, Message, ParseError, frame_len, is_nil};

fn enc(v: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    rmpv::encode::write_value(&mut out, v).unwrap();
    out
}

fn dec(bytes: &[u8]) -> Value {
    let mut rd = bytes;
    let v = rmpv::decode::read_value(&mut rd).unwrap();
    assert!(rd.is_empty(), "trailing bytes after reference decode");
    v
}

/// Values that cover every MessagePack marker family and length-field width.
fn corpus() -> Vec<Value> {
    let s = |n: usize| Value::String("x".repeat(n).into());
    let b = |n: usize| Value::Binary(vec![0xAB; n]);
    let arr = |n: usize| Value::Array((0..n).map(|i| Value::from(i as u64)).collect());
    let map = |n: usize| Value::Map((0..n).map(|i| (Value::from(i as u64), Value::Nil)).collect());
    let ext = |n: usize| Value::Ext(5, vec![0x11; n]);
    vec![
        Value::Nil,
        Value::Boolean(true),
        Value::Boolean(false),
        Value::from(0u64),
        Value::from(127u64),
        Value::from(128u64),
        Value::from(65_535u64),
        Value::from(65_536u64),
        Value::from(u64::MAX),
        Value::from(-1i64),
        Value::from(-33i64),
        Value::from(-129i64),
        Value::from(-40_000i64),
        Value::from(i64::MIN),
        Value::F32(1.5),
        Value::F64(-2.25),
        s(0),
        s(31),
        s(32),
        s(255),
        s(256),
        s(70_000),
        b(0),
        b(255),
        b(256),
        b(70_000),
        arr(0),
        arr(15),
        arr(16),
        arr(70_000),
        map(0),
        map(15),
        map(16),
        map(40_000),
        ext(1),
        ext(2),
        ext(4),
        ext(8),
        ext(16),
        ext(3),
        ext(300),
        ext(70_000),
        Value::Array(vec![
            Value::Map(vec![(Value::from("k"), Value::Array(vec![Value::Nil, Value::F64(0.0)]))]),
            Value::Binary(vec![1, 2, 3]),
        ]),
    ]
}

const BIG: FrameLimits = FrameLimits { max_bytes: 1 << 24, max_items: 1 << 20 };

#[test]
fn frame_len_matches_reference_encoder_for_every_marker() {
    for v in corpus() {
        let bytes = enc(&v);
        assert_eq!(frame_len(&bytes, BIG), Ok(Some(bytes.len())), "value {v:?}");
        // With trailing data the length is still the first value's.
        let mut two = bytes.clone();
        two.extend_from_slice(&enc(&Value::Nil));
        assert_eq!(frame_len(&two, BIG), Ok(Some(bytes.len())));
    }
}

#[test]
fn every_strict_prefix_needs_more_bytes() {
    for v in corpus() {
        let bytes = enc(&v);
        // Checking every prefix of the 70 000-byte values is slow; sample them.
        let step = (bytes.len() / 2000).max(1);
        for cut in (0..bytes.len()).step_by(step) {
            assert_eq!(frame_len(&bytes[..cut], BIG), Ok(None), "value {v:?} cut {cut}");
        }
    }
}

#[test]
fn invalid_marker_and_limits() {
    assert_eq!(frame_len(&[0xc1], BIG), Err(FrameError::Invalid { offset: 0 }));
    assert_eq!(frame_len(&[0x92, 0x01, 0xc1], BIG), Err(FrameError::Invalid { offset: 2 }));
    // str32 claiming 4 GiB: rejected at once, not "waiting for more".
    assert_eq!(frame_len(&[0xdb, 0xff, 0xff, 0xff, 0xff], FrameLimits::LINUX), Err(FrameError::TooLarge));
    // map32 claiming 2^32 entries.
    assert_eq!(frame_len(&[0xdf, 0xff, 0xff, 0xff, 0xff], FrameLimits::LINUX), Err(FrameError::TooLarge));
    // Larger than the MCU frame limit.
    let s = enc(&Value::String("y".repeat(2000).into()));
    assert_eq!(frame_len(&s, FrameLimits::MCU), Err(FrameError::TooLarge));
}

#[test]
fn deep_nesting_does_not_recurse() {
    // 100 000 nested single-element arrays, then nil: no stack growth.
    let depth = 100_000;
    let mut bytes = vec![0x91u8; depth];
    bytes.push(0xc0);
    let limits = FrameLimits { max_bytes: usize::MAX, max_items: u32::MAX };
    assert_eq!(frame_len(&bytes, limits), Ok(Some(depth + 1)));
    assert_eq!(frame_len(&bytes, FrameLimits::MCU), Err(FrameError::TooLarge));
}

#[test]
fn request_header_roundtrip() {
    let mut out = Vec::new();
    encode::request_header(&mut out, 42, "$/register", 1).unwrap();
    rmp::encode::write_str(&mut out, "rustino.echo").unwrap();
    assert_eq!(
        dec(&out),
        Value::Array(vec![
            Value::from(0u64),
            Value::from(42u64),
            Value::from("$/register"),
            Value::Array(vec![Value::from("rustino.echo")]),
        ])
    );
    match Message::parse(&out).unwrap() {
        Message::Request { id, method, params } => {
            assert_eq!((id, method, params.len()), (42, "$/register", 1));
            let first = params.iter().next().unwrap();
            assert_eq!(dec(first), Value::from("rustino.echo"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn responses_and_notifications() {
    let mut ok = Vec::new();
    encode::response_ok_header(&mut ok, 7).unwrap();
    rmp::encode::write_bin(&mut ok, &[1, 2, 3]).unwrap();
    match Message::parse(&ok).unwrap() {
        Message::Response { id, error, result } => {
            assert_eq!(id, 7);
            assert!(is_nil(error));
            assert_eq!(dec(result), Value::Binary(vec![1, 2, 3]));
        }
        other => panic!("{other:?}"),
    }

    let mut err = Vec::new();
    encode::response_error(&mut err, 8, 3, "method not available").unwrap();
    assert_eq!(
        dec(&err),
        Value::Array(vec![
            Value::from(1u64),
            Value::from(8u64),
            Value::Array(vec![Value::from(3u64), Value::from("method not available")]),
            Value::Nil,
        ])
    );

    let mut n = Vec::new();
    encode::notification_header(&mut n, "log", 2).unwrap();
    rmp::encode::write_str(&mut n, "a").unwrap();
    rmp::encode::write_uint(&mut n, 9).unwrap();
    match Message::parse(&n).unwrap() {
        Message::Notification { method, params } => {
            assert_eq!(method, "log");
            let items: Vec<Value> = params.iter().map(dec).collect();
            assert_eq!(items, vec![Value::from("a"), Value::from(9u64)]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn parses_frames_from_the_reference_encoder() {
    // Shapes another implementation might send: nil params, uint16 msgid, big error map.
    let req_nil_params = enc(&Value::Array(vec![0.into(), 300.into(), "m".into(), Value::Nil]));
    assert!(matches!(
        Message::parse(&req_nil_params),
        Ok(Message::Request { id: 300, method: "m", params }) if params.is_empty()
    ));
    let resp = enc(&Value::Array(vec![
        1.into(),
        u32::MAX.into(),
        Value::Map(vec![("code".into(), 1.into())]),
        Value::Nil,
    ]));
    assert!(matches!(Message::parse(&resp), Ok(Message::Response { id: u32::MAX, .. })));
}

#[test]
fn parse_errors() {
    let e = |v: Value| Message::parse(&enc(&v)).unwrap_err();
    assert_eq!(e(Value::from(1u64)), ParseError::NotAnArray);
    assert_eq!(e(Value::Array(vec![3.into(), 1.into(), "m".into(), Value::Nil])), ParseError::BadKind);
    assert_eq!(e(Value::Array(vec![0.into(), 1.into(), "m".into()])), ParseError::BadLength);
    assert_eq!(e(Value::Array(vec![0.into(), (-1).into(), "m".into(), Value::Nil])), ParseError::BadId);
    assert_eq!(e(Value::Array(vec![0.into(), 1.into(), 5.into(), Value::Nil])), ParseError::BadMethod);
    assert_eq!(e(Value::Array(vec![0.into(), 1.into(), "m".into(), 5.into()])), ParseError::BadParams);
    let mut trailing = enc(&Value::Array(vec![2.into(), "m".into(), Value::Array(vec![])]));
    trailing.push(0xc0);
    assert_eq!(Message::parse(&trailing).unwrap_err(), ParseError::Trailing);
    assert_eq!(Message::parse(&[0x94, 0x00]).unwrap_err(), ParseError::BadId);
}

#[test]
fn encode_into_fixed_buffer() {
    let mut buf = [0u8; 32];
    let n = encode::encode_into(&mut buf, |w| encode::request_header(w, 1, "$/version", 0)).unwrap();
    assert_eq!(dec(&buf[..n]), Value::Array(vec![0.into(), 1.into(), "$/version".into(), Value::Array(vec![])]));
    let mut tiny = [0u8; 8];
    assert_eq!(
        encode::encode_into(&mut tiny, |w| encode::request_header(w, 1, "$/version", 0)),
        Err(EncodeError)
    );
}

#[test]
fn framebuf_reassembles_byte_by_byte() {
    let frames: Vec<Vec<u8>> = vec![
        enc(&Value::Array(vec![0.into(), 1.into(), "$/version".into(), Value::Array(vec![])])),
        enc(&Value::Array(vec![1.into(), 1.into(), Value::Nil, "0.11.0".into()])),
        enc(&Value::Array(vec![2.into(), "tick".into(), Value::Array(vec![Value::Binary(vec![9; 100])])])),
    ];
    let stream: Vec<u8> = frames.concat();
    let mut fb: FrameBuf<256> = FrameBuf::new(FrameLimits::MCU);
    let mut got = Vec::new();
    for &byte in &stream {
        fb.push(&[byte]).unwrap();
        while let Some(frame) = fb.next_frame().unwrap() {
            let len = frame.len();
            got.push(frame.to_vec());
            fb.consume(len);
        }
    }
    assert_eq!(got, frames);
    assert!(fb.is_empty());
}

#[test]
fn framebuf_overflow_and_stuck() {
    let mut fb: FrameBuf<16> = FrameBuf::new(FrameLimits::MCU);
    // A 20-byte string can never fit: frame_len reports TooLarge (limit clamped to 16).
    let big = enc(&Value::String("z".repeat(20).into()));
    fb.push(&big[..16]).unwrap();
    assert_eq!(fb.next_frame(), Err(FrameError::TooLarge));
    assert_eq!(fb.push(&[0]), Err(Overflow));
    fb.clear();
    assert_eq!(fb.free(), 16);
}

use crate::Overflow;
