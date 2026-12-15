//! MessagePack-RPC framing for the Arduino UNO Q.
//!
//! The stock `arduino-router` speaks plain MessagePack-RPC with no length prefix:
//!
//! - request:      `[0, msgid, method, params]`
//! - response:     `[1, msgid, error, result]`
//! - notification: `[2, method, params]`
//!
//! This crate is `no_std` and allocation-free so the same code can run in the Linux agent and,
//! later, in the STM32U585 firmware. It provides:
//!
//! - [`frame_len`]: find where one complete MessagePack value ends in a byte stream, with limits,
//!   so a reader knows when a frame is complete without a length prefix;
//! - [`Message::parse`]: zero-copy parse of one frame into borrowed parts;
//! - [`encode`]: header writers generic over [`rmp::encode::RmpWrite`];
//! - [`FrameBuf`]: a fixed-capacity receive buffer (for UART/SPI byte streams on the MCU).
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod encode;
mod frame;
mod framebuf;
mod message;
pub mod methods;

pub use frame::{FrameError, FrameLimits, frame_len};
pub use framebuf::{FrameBuf, Overflow};
pub use message::{Message, ParseError, Params, is_nil};

/// MessagePack-RPC message type tags.
pub mod kind {
    pub const REQUEST: u8 = 0;
    pub const RESPONSE: u8 = 1;
    pub const NOTIFICATION: u8 = 2;
}

#[cfg(test)]
mod tests;
