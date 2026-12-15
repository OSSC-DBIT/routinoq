//! Linux-only parts: sockets, rtnetlink, the clock, threads and the main loop.

pub mod clock;
pub mod daemon;
pub mod dhcp6_thread;
pub mod dhcp_thread;
pub mod dryrun;
pub mod rtnl;
pub mod sockets;
pub mod workers;
