//! Length of one complete MessagePack value at the start of a buffer.
//!
//! Iterative (no recursion, no allocation): it keeps a count of values still to be read, adding
//! the element count of every array/map it meets. This makes it safe on a small MCU stack and
//! against deeply nested input.

/// Limits that stop a hostile or corrupt stream from making a reader wait forever or overflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameLimits {
    /// Largest accepted frame in bytes. A frame that would be longer is an error, not "need more".
    pub max_bytes: usize,
    /// Largest number of values (all nesting levels) accepted in one frame.
    pub max_items: u32,
}

impl FrameLimits {
    /// Defaults for the Linux side: 1 MiB frames, 65 536 values.
    pub const LINUX: Self = Self { max_bytes: 1 << 20, max_items: 1 << 16 };
    /// Defaults for the MCU side: 1 KiB frames, 256 values.
    pub const MCU: Self = Self { max_bytes: 1024, max_items: 256 };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// Byte 0xC1 ("never used") at this offset.
    Invalid { offset: usize },
    /// The frame exceeds [`FrameLimits`].
    TooLarge,
}

/// Reads a big-endian length of `width` bytes at `*pos`, or `None` if those bytes have not
/// arrived yet.
fn read_len(buf: &[u8], pos: &mut usize, width: usize) -> Option<usize> {
    let bytes = buf.get(*pos..*pos + width)?;
    *pos += width;
    Some(bytes.iter().fold(0usize, |n, &b| (n << 8) | usize::from(b)))
}

/// Returns `Ok(Some(n))` when `buf[..n]` holds one complete MessagePack value, `Ok(None)` when
/// more bytes are needed, or an error when the data is invalid or exceeds `limits`.
pub fn frame_len(buf: &[u8], limits: FrameLimits) -> Result<Option<usize>, FrameError> {
    let mut pos: usize = 0;
    // Values still to read. u64 so that map lengths (2 * u32) cannot overflow.
    let mut pending: u64 = 1;
    let mut items: u64 = 0;

    // Read a length field, or report "need more bytes".
    macro_rules! len_field {
        ($width:expr) => {
            match read_len(buf, &mut pos, $width) {
                Some(n) => n,
                None => return Ok(None),
            }
        };
    }

    while pending > 0 {
        pending -= 1;
        items += 1;
        if items > u64::from(limits.max_items) {
            return Err(FrameError::TooLarge);
        }
        let Some(&marker) = buf.get(pos) else { return Ok(None) };
        let at = pos;
        pos += 1;

        // (bytes to skip after the marker and any length field, extra values to read)
        let (skip, more): (usize, u64) = match marker {
            0x00..=0x7f | 0xe0..=0xff | 0xc0 | 0xc2 | 0xc3 => (0, 0),
            0x80..=0x8f => (0, 2 * u64::from(marker & 0x0f)),
            0x90..=0x9f => (0, u64::from(marker & 0x0f)),
            0xa0..=0xbf => (usize::from(marker & 0x1f), 0),
            0xc1 => return Err(FrameError::Invalid { offset: at }),
            // bin 8/16/32, str 8/16/32
            0xc4 | 0xd9 => (len_field!(1), 0),
            0xc5 | 0xda => (len_field!(2), 0),
            0xc6 | 0xdb => (len_field!(4), 0),
            // ext 8/16/32: length, then 1 type byte, then data
            0xc7 => (len_field!(1).saturating_add(1), 0),
            0xc8 => (len_field!(2).saturating_add(1), 0),
            0xc9 => (len_field!(4).saturating_add(1), 0),
            0xca => (4, 0),
            0xcb => (8, 0),
            0xcc | 0xd0 => (1, 0),
            0xcd | 0xd1 => (2, 0),
            0xce | 0xd2 => (4, 0),
            0xcf | 0xd3 => (8, 0),
            // fixext 1/2/4/8/16: type byte + data
            0xd4 => (2, 0),
            0xd5 => (3, 0),
            0xd6 => (5, 0),
            0xd7 => (9, 0),
            0xd8 => (17, 0),
            0xdc => (0, len_field!(2) as u64),
            0xdd => (0, len_field!(4) as u64),
            0xde => (0, 2 * len_field!(2) as u64),
            0xdf => (0, 2 * len_field!(4) as u64),
        };

        pending += more;
        if pending > u64::from(limits.max_items) {
            return Err(FrameError::TooLarge);
        }
        let end = pos.checked_add(skip).ok_or(FrameError::TooLarge)?;
        if end > limits.max_bytes {
            return Err(FrameError::TooLarge);
        }
        if end > buf.len() {
            return Ok(None);
        }
        pos = end;
    }
    Ok(Some(pos))
}
