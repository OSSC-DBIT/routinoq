//! Linux-side Rust agent for the Arduino UNO Q.
//!
//! Talks to the stock `arduino-router` over `/var/run/arduino-router.sock` (Option A in the
//! migration plan). The router, App Lab and the MCU sketch are left untouched.

pub mod bench;
pub mod harness;
pub mod rpc;

/// Default socket path used by `arduino-router` on the UNO Q Debian image.
pub const DEFAULT_SOCKET: &str = "/var/run/arduino-router.sock";
