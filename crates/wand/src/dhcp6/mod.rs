//! DHCPv6 client (RFC 8415) for prefix delegation and DNS: wire codec and state machine (both
//! pure); the socket thread is in `linux::dhcp6_thread`.

pub mod client;
pub mod wire;
