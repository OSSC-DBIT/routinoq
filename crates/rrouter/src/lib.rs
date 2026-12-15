//! rrouter: a drop-in Rust replacement for Arduino's Go `arduino-router` 0.11.0, the Linux side of
//! the UNO Q's MPU <-> MCU MessagePack-RPC link. The MCU firmware is untouched: rrouter speaks the
//! same protocol on the same serial port and serves the same Unix socket, flags and internal methods.
//!
//! Module map (Go source of github.com/arduino/arduino-router v0.11.0 in parentheses):
//! - [`cli`] — flags and help (main.go `main`)
//! - [`server`] — start-up and shutdown (main.go `startRouter`)
//! - [`router`] — routing, id remapping, size limits (internal/msgpackrouter/router.go, msgpackrpc/connection.go)
//! - [`rpc`] — packet decoding/encoding (msgpackrpc/connection.go `decodeRpcPacket`, `send`)
//! - [`api`] — internal methods table
//! - [`monitor`] — mon/* (internal/monitorapi/monitor-api.go)
//! - [`net`] — tcp/* and udp/* (internal/network-api/network-api.go)
//! - `hci` — hci/* on Linux (internal/hciapi/hci-api_linux.go)
//! - [`serial`] — the serial port and `$/serial/open|close` (main.go, go.bug.st/serial)

pub mod log;

pub mod api;
pub mod cli;
#[cfg(target_os = "linux")]
pub mod hci;
pub mod monitor;
pub mod net;
pub mod router;
pub mod rpc;
pub mod serial;
pub mod server;
#[cfg(feature = "tls")]
mod tls;

/// Shown by `rrouter version` (the Go router prints "Arduino Router <version>").
pub const VERSION_LINE: &str = concat!("Arduino Router ", "0.11.0", " (rrouter ", env!("CARGO_PKG_VERSION"), ")");
