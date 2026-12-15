//! Zero-copy parsing of one complete MessagePack-RPC frame.

use crate::frame::{FrameLimits, frame_len};
use crate::kind;

/// Limits used when splitting an already-received frame into its parts. The caller has already
/// bounded the frame with its own [`FrameLimits`]; these only have to be at least as large.
const PART_LIMITS: FrameLimits = FrameLimits { max_bytes: usize::MAX, max_items: u32::MAX };

/// One MessagePack-RPC message, borrowing from the frame it was parsed from.
///
/// `error`, `result` and parameter elements are left as raw MessagePack so the caller decides how
/// (and whether) to decode them: `rmpv` on Linux, `rmp::decode` on the MCU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message<'a> {
    Request { id: u32, method: &'a str, params: Params<'a> },
    Response { id: u32, error: &'a [u8], result: &'a [u8] },
    Notification { method: &'a str, params: Params<'a> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The frame is truncated or a part is not valid MessagePack.
    Malformed,
    /// The outer value is not an array.
    NotAnArray,
    /// Array length does not match the message type.
    BadLength,
    /// Type tag is not 0, 1 or 2.
    BadKind,
    /// msgid is missing or does not fit in a u32.
    BadId,
    /// Method name is not a UTF-8 string.
    BadMethod,
    /// Params are neither an array nor nil.
    BadParams,
    /// Bytes left over after the message.
    Trailing,
}

/// `true` when `raw` is MessagePack `nil` (an absent error, for example).
pub fn is_nil(raw: &[u8]) -> bool {
    raw == [0xc0]
}

/// Takes one raw MessagePack value from the front of `rest`.
fn take_value<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], ParseError> {
    match frame_len(rest, PART_LIMITS) {
        Ok(Some(n)) => {
            let (value, tail) = rest.split_at(n);
            *rest = tail;
            Ok(value)
        }
        _ => Err(ParseError::Malformed),
    }
}

/// The params array of a request or notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Params<'a> {
    raw: &'a [u8],
    len: u32,
    body: &'a [u8],
}

impl<'a> Params<'a> {
    fn parse(raw: &'a [u8]) -> Result<Self, ParseError> {
        if is_nil(raw) {
            // Some clients send nil instead of an empty array; treat it as no params.
            return Ok(Self { raw, len: 0, body: &[] });
        }
        let mut body = raw;
        let len = rmp::decode::read_array_len(&mut body).map_err(|_| ParseError::BadParams)?;
        Ok(Self { raw, len, body })
    }

    /// Number of parameters.
    pub fn len(&self) -> u32 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The whole params value as received (an array, or nil).
    pub fn raw(&self) -> &'a [u8] {
        self.raw
    }

    /// Iterates over the raw MessagePack encoding of each parameter.
    pub fn iter(&self) -> ParamsIter<'a> {
        ParamsIter { rest: self.body, remaining: self.len }
    }
}

pub struct ParamsIter<'a> {
    rest: &'a [u8],
    remaining: u32,
}

impl<'a> Iterator for ParamsIter<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        take_value(&mut self.rest).ok()
    }
}

fn read_id(rd: &mut &[u8]) -> Result<u32, ParseError> {
    rmp::decode::read_int::<u32, _>(rd).map_err(|_| ParseError::BadId)
}

fn read_method<'a>(rd: &mut &'a [u8]) -> Result<&'a str, ParseError> {
    let (method, rest) = rmp::decode::read_str_from_slice(*rd).map_err(|_| ParseError::BadMethod)?;
    *rd = rest;
    Ok(method)
}

impl<'a> Message<'a> {
    /// Parses exactly one frame (as delimited by [`crate::frame_len`]).
    pub fn parse(frame: &'a [u8]) -> Result<Self, ParseError> {
        let mut rd: &'a [u8] = frame;
        let len = rmp::decode::read_array_len(&mut rd).map_err(|_| ParseError::NotAnArray)?;
        let tag = rmp::decode::read_int::<u8, _>(&mut rd).map_err(|_| ParseError::BadKind)?;

        let msg = match (tag, len) {
            (kind::REQUEST, 4) => {
                let id = read_id(&mut rd)?;
                let method = read_method(&mut rd)?;
                let params = Params::parse(take_value(&mut rd)?)?;
                Message::Request { id, method, params }
            }
            (kind::RESPONSE, 4) => {
                let id = read_id(&mut rd)?;
                let error = take_value(&mut rd)?;
                let result = take_value(&mut rd)?;
                Message::Response { id, error, result }
            }
            (kind::NOTIFICATION, 3) => {
                let method = read_method(&mut rd)?;
                let params = Params::parse(take_value(&mut rd)?)?;
                Message::Notification { method, params }
            }
            (kind::REQUEST | kind::RESPONSE | kind::NOTIFICATION, _) => {
                return Err(ParseError::BadLength);
            }
            _ => return Err(ParseError::BadKind),
        };
        if rd.is_empty() { Ok(msg) } else { Err(ParseError::Trailing) }
    }
}
