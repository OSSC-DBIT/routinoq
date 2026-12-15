//! DHCPv4 client: wire codec and state machine (both pure), plus the raw IPv4/UDP framing used
//! before the interface has an address.

pub mod client;
pub mod ipudp;
pub mod wire;
