//! rtnetlink requests (addresses, routes, link up/MTU, dumps) and the link/address event watcher,
//! on top of the nl80211 crate's netlink socket.

use crate::route::*;
use nl80211::consts::{NETLINK_ROUTE, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE};
use nl80211::socket::Socket;
use std::io;
use std::net::Ipv4Addr;
use std::sync::mpsc::Sender;

pub struct Rtnl {
    sock: Socket,
}

fn ok_if(r: io::Result<Vec<Vec<u8>>>, benign: &[i32]) -> io::Result<()> {
    match r {
        Err(e) if e.raw_os_error().is_some_and(|c| benign.contains(&c)) => Ok(()),
        r => r.map(drop),
    }
}

impl Rtnl {
    pub fn open() -> io::Result<Rtnl> {
        Ok(Rtnl {
            sock: Socket::open(NETLINK_ROUTE)?,
        })
    }

    pub fn links(&mut self) -> io::Result<Vec<LinkInfo>> {
        Ok(self
            .sock
            .request(RTM_GETLINK, NLM_F_DUMP, &link_dump())?
            .iter()
            .filter_map(|p| parse_link(p))
            .collect())
    }

    pub fn addrs(&mut self) -> io::Result<Vec<AddrInfo>> {
        Ok(self
            .sock
            .request(RTM_GETADDR, NLM_F_DUMP, &addr_dump())?
            .iter()
            .filter_map(|p| parse_addr(p))
            .collect())
    }

    pub fn routes(&mut self) -> io::Result<Vec<RouteInfo>> {
        Ok(self
            .sock
            .request(RTM_GETROUTE, NLM_F_DUMP, &route_dump())?
            .iter()
            .filter_map(|p| parse_route(p))
            .collect())
    }

    pub fn set_up(&mut self, ifindex: u32) -> io::Result<()> {
        self.sock
            .request(RTM_NEWLINK, 0, &nl80211::rtnl::link_payload(ifindex, true))
            .map(drop)
    }

    pub fn set_mtu(&mut self, ifindex: u32, mtu: u32) -> io::Result<()> {
        self.sock
            .request(RTM_NEWLINK, 0, &mtu_payload(ifindex, mtu))
            .map(drop)
    }

    /// Add (or refresh) an address; idempotent.
    pub fn add_addr(&mut self, ifindex: u32, ip: Ipv4Addr, prefix: u8) -> io::Result<()> {
        self.sock
            .request(
                RTM_NEWADDR,
                NLM_F_CREATE | NLM_F_REPLACE,
                &nl80211::rtnl::addr_payload(ifindex, ip, prefix),
            )
            .map(drop)
    }

    /// Remove an address; Ok if it is already gone.
    pub fn del_addr(&mut self, ifindex: u32, ip: Ipv4Addr, prefix: u8) -> io::Result<()> {
        ok_if(
            self.sock.request(
                RTM_DELADDR,
                0,
                &nl80211::rtnl::addr_payload(ifindex, ip, prefix),
            ),
            &[libc::EADDRNOTAVAIL, libc::ENOENT, libc::ENODEV],
        )
    }

    /// Add or replace a route (same table, destination and metric = the same route).
    pub fn replace_route(&mut self, r: &RouteSpec) -> io::Result<()> {
        self.sock
            .request(
                RTM_NEWROUTE,
                NLM_F_CREATE | NLM_F_REPLACE,
                &route_payload(r),
            )
            .map(drop)
    }

    /// Delete a route; Ok if it is already gone.
    pub fn del_route(&mut self, r: &RouteSpec) -> io::Result<()> {
        ok_if(
            self.sock.request(RTM_DELROUTE, 0, &route_payload(r)),
            &[libc::ESRCH, libc::ENOENT, libc::ENODEV],
        )
    }
}

/// What the watcher reports.
pub enum LinkEvent {
    New(LinkInfo),
    Gone {
        ifindex: u32,
    },
    AddrChanged,
    /// An IPv6 address or route changed (only with IPv6 enabled); the interface it concerns.
    V6 { ifindex: Option<u32> },
    /// Events were lost (socket overrun): dump everything again.
    Resync,
}

/// Watch link and IPv4 address changes (and with `v6` IPv6 addresses and routes) on a thread of
/// its own; each event goes to `tx` through `wrap`. The thread ends when the receiver is gone.
pub fn watch<E: Send + 'static>(tx: Sender<E>, wrap: fn(LinkEvent) -> E, v6: bool) -> io::Result<()> {
    let mut s = Socket::open(NETLINK_ROUTE)?;
    s.join_group(RTNLGRP_LINK)?;
    s.join_group(RTNLGRP_IPV4_IFADDR)?;
    if v6 {
        s.join_group(nl80211::rtnl6::RTNLGRP_IPV6_IFADDR)?;
        s.join_group(nl80211::rtnl6::RTNLGRP_IPV6_ROUTE)?;
    }
    s.set_read_timeout(None)?;
    std::thread::Builder::new()
        .name("wand-links".into())
        .spawn(move || {
            loop {
                let evs: Vec<LinkEvent> = match s.recv() {
                    Ok(data) => nl80211::msg::iter(data)
                        .filter_map(|m| match m.ty {
                            RTM_NEWLINK => parse_link(m.payload).map(LinkEvent::New),
                            RTM_DELLINK => parse_link(m.payload)
                                .map(|l| LinkEvent::Gone { ifindex: l.ifindex }),
                            RTM_NEWADDR | RTM_DELADDR if m.payload.first() == Some(&nl80211::rtnl6::AF_INET6) => {
                                nl80211::rtnl6::event_ifindex6(m.ty, m.payload).map(|ifindex| LinkEvent::V6 { ifindex })
                            }
                            RTM_NEWADDR | RTM_DELADDR => Some(LinkEvent::AddrChanged),
                            RTM_NEWROUTE | RTM_DELROUTE => {
                                nl80211::rtnl6::event_ifindex6(m.ty, m.payload).map(|ifindex| LinkEvent::V6 { ifindex })
                            }
                            _ => None,
                        })
                        .collect(),
                    Err(e) => {
                        if e.raw_os_error() != Some(libc::ENOBUFS) {
                            crate::warn!("link events: {e}; re-reading the interfaces");
                            std::thread::sleep(std::time::Duration::from_secs(1));
                        }
                        vec![LinkEvent::Resync]
                    }
                };
                for ev in evs {
                    if tx.send(wrap(ev)).is_err() {
                        return;
                    }
                }
            }
        })?;
    Ok(())
}
