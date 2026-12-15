//! Header writers for MessagePack-RPC messages.
//!
//! Each function writes the fixed part of a message; the caller then writes the remaining values
//! (params, result or error) with `rmp::encode`. They work with any [`RmpWrite`]: `Vec<u8>` on
//! Linux, `&mut [u8]` on the MCU (see [`encode_into`]).

use rmp::encode::{RmpWrite, RmpWriteErr, ValueWriteError};

use crate::kind;

/// The output buffer is full (fixed buffers) or the writer failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncodeError;

impl<E: RmpWriteErr> From<ValueWriteError<E>> for EncodeError {
    fn from(_: ValueWriteError<E>) -> Self {
        EncodeError
    }
}

/// `[0, id, method, [` followed by `n_params` values the caller writes.
pub fn request_header<W: RmpWrite>(w: &mut W, id: u32, method: &str, n_params: u32) -> Result<(), EncodeError> {
    rmp::encode::write_array_len(w, 4)?;
    rmp::encode::write_uint(w, u64::from(kind::REQUEST))?;
    rmp::encode::write_uint(w, u64::from(id))?;
    rmp::encode::write_str(w, method)?;
    rmp::encode::write_array_len(w, n_params)?;
    Ok(())
}

/// `[2, method, [` followed by `n_params` values the caller writes.
pub fn notification_header<W: RmpWrite>(w: &mut W, method: &str, n_params: u32) -> Result<(), EncodeError> {
    rmp::encode::write_array_len(w, 3)?;
    rmp::encode::write_uint(w, u64::from(kind::NOTIFICATION))?;
    rmp::encode::write_str(w, method)?;
    rmp::encode::write_array_len(w, n_params)?;
    Ok(())
}

/// `[1, id, nil, ` followed by one result value the caller writes.
pub fn response_ok_header<W: RmpWrite>(w: &mut W, id: u32) -> Result<(), EncodeError> {
    rmp::encode::write_array_len(w, 4)?;
    rmp::encode::write_uint(w, u64::from(kind::RESPONSE))?;
    rmp::encode::write_uint(w, u64::from(id))?;
    rmp::encode::write_nil(w).map_err(|_| EncodeError)?;
    Ok(())
}

/// A complete error response `[1, id, [code, message], nil]`, the shape `arduino-router` uses.
pub fn response_error<W: RmpWrite>(w: &mut W, id: u32, code: u32, message: &str) -> Result<(), EncodeError> {
    rmp::encode::write_array_len(w, 4)?;
    rmp::encode::write_uint(w, u64::from(kind::RESPONSE))?;
    rmp::encode::write_uint(w, u64::from(id))?;
    rmp::encode::write_array_len(w, 2)?;
    rmp::encode::write_uint(w, u64::from(code))?;
    rmp::encode::write_str(w, message)?;
    rmp::encode::write_nil(w).map_err(|_| EncodeError)?;
    Ok(())
}

/// Runs `f` against a fixed buffer and returns how many bytes it wrote.
///
/// ```
/// let mut buf = [0u8; 64];
/// let n = unoq_proto::encode::encode_into(&mut buf, |w| {
///     unoq_proto::encode::request_header(w, 7, "$/version", 0)
/// }).unwrap();
/// assert!(n > 0);
/// ```
pub fn encode_into(
    buf: &mut [u8],
    f: impl FnOnce(&mut &mut [u8]) -> Result<(), EncodeError>,
) -> Result<usize, EncodeError> {
    let total = buf.len();
    let mut w: &mut [u8] = buf;
    f(&mut w)?;
    Ok(total - w.len())
}
