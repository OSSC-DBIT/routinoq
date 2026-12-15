//! Fixed-capacity receive buffer for byte streams (UART/SPI on the MCU, or a socket).

use crate::frame::{FrameError, FrameLimits, frame_len};

/// `push` would exceed the buffer's capacity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overflow;

/// Accumulates incoming bytes and hands out complete frames.
///
/// Typical loop: `push` received bytes, then while `next_frame` returns `Some(frame)`, handle it
/// and `consume(frame.len())`. If `next_frame` errors, or the buffer is full without a complete
/// frame (`is_stuck`), call `clear` to resynchronise.
pub struct FrameBuf<const N: usize> {
    buf: heapless::Vec<u8, N>,
    limits: FrameLimits,
}

impl<const N: usize> FrameBuf<N> {
    /// `limits.max_bytes` is clamped to `N`: a frame can never be larger than the buffer.
    pub const fn new(limits: FrameLimits) -> Self {
        let max_bytes = if limits.max_bytes < N { limits.max_bytes } else { N };
        Self { buf: heapless::Vec::new(), limits: FrameLimits { max_bytes, max_items: limits.max_items } }
    }

    pub fn push(&mut self, bytes: &[u8]) -> Result<(), Overflow> {
        self.buf.extend_from_slice(bytes).map_err(|_| Overflow)
    }

    /// The first complete frame, if one has arrived.
    pub fn next_frame(&self) -> Result<Option<&[u8]>, FrameError> {
        Ok(frame_len(&self.buf, self.limits)?.map(|n| &self.buf[..n]))
    }

    /// Drops the first `n` bytes (a handled frame).
    pub fn consume(&mut self, n: usize) {
        let len = self.buf.len();
        let n = n.min(len);
        self.buf.copy_within(n.., 0);
        self.buf.truncate(len - n);
    }

    /// Full, and still no complete frame: the stream must be resynchronised.
    pub fn is_stuck(&self) -> bool {
        self.buf.len() == N && matches!(self.next_frame(), Ok(None))
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn free(&self) -> usize {
        N - self.buf.len()
    }
}
