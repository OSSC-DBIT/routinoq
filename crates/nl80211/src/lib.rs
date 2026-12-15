//! nl80211: a small client for generic netlink, nl80211 (Wi-Fi) and a little rtnetlink,
//! written for the UNO Q router (wifictl, apd). Parsing is pure and tested on any OS; the
//! sockets are Linux only, and all `unsafe` is in `socket.rs` and `packet.rs` (one syscall per
//! block). `ap` (pure) and `apsock` (Linux) are the AP-mode parts used by apd's native backend.
//!
//! Constants in `consts` are generated from the Linux uapi headers.

pub mod ap;
pub mod attr;
pub mod consts;
pub mod model;
pub mod msg;
pub mod req;
pub mod route;
pub mod rtnl;
pub mod rtnl6;

#[cfg(target_os = "linux")]
pub mod apsock;
#[cfg(target_os = "linux")]
pub mod client;
#[cfg(target_os = "linux")]
pub mod packet;
#[cfg(target_os = "linux")]
pub mod socket;

#[cfg(target_os = "linux")]
pub use client::{Events, Nl80211, ScanEnd};
pub use model::*;
