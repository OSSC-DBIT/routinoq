//! Linux-only parts: the TUN device and poll (sys.rs, the only unsafe code), the daemon loop and
//! the VPN client's run-time side (client.rs).

pub mod client;
pub mod daemon;
pub mod sys;
