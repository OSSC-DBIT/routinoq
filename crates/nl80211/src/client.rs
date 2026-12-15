//! High-level nl80211 client (Linux only): phy capabilities, regulatory domain, scans,
//! interfaces and stations.

use crate::attr::{Attrs, Builder};
use crate::consts::*;
use crate::model::{Bss, Family, Interface, RegDomain, Station, Wiphy};
use crate::msg;
use crate::req;
use crate::socket::Socket;
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::time::{Duration, Instant};

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// Resolve a generic netlink family (id and multicast groups) by name.
pub fn resolve_family(sock: &mut Socket, name: &str) -> io::Result<Family> {
    let mut b = Builder::new();
    b.string(CTRL_ATTR_FAMILY_NAME, name);
    let replies = sock.request(
        GENL_ID_CTRL,
        0,
        &msg::genl(CTRL_CMD_GETFAMILY, 1, b.bytes()),
    )?;
    replies
        .iter()
        .filter_map(|p| p.get(msg::GENL_HDRLEN..))
        .find_map(|a| Family::parse(&Attrs::parse(a)))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("generic netlink family {name} not found"),
            )
        })
}

/// How a scan ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanEnd {
    /// NL80211_CMD_NEW_SCAN_RESULTS arrived for the interface.
    Completed,
    /// NL80211_CMD_SCAN_ABORTED arrived (results so far are still read).
    Aborted,
    /// No completion event before the timeout (results so far are still read).
    TimedOut,
}

pub struct Nl80211 {
    sock: Socket,
    family: Family,
}

impl Nl80211 {
    pub fn open() -> io::Result<Nl80211> {
        let mut sock = Socket::open(NETLINK_GENERIC)?;
        let family = resolve_family(&mut sock, "nl80211")?;
        Ok(Nl80211 { sock, family })
    }

    pub fn family(&self) -> &Family {
        &self.family
    }

    /// Send an nl80211 command; returns the attribute part of each reply.
    pub(crate) fn cmd(&mut self, cmd: u8, flags: u16, attrs: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let replies = self
            .sock
            .request(self.family.id, flags, &msg::genl(cmd, 0, attrs))?;
        Ok(replies
            .into_iter()
            .filter_map(|p| p.get(msg::GENL_HDRLEN..).map(<[u8]>::to_vec))
            .collect())
    }

    /// All phys, from a split dump (the only way to get every band and channel on big phys).
    pub fn wiphys(&mut self) -> io::Result<Vec<Wiphy>> {
        let mut b = Builder::new();
        b.flag(ATTR_SPLIT_WIPHY_DUMP);
        let mut map: BTreeMap<u32, Wiphy> = BTreeMap::new();
        for a in self.cmd(CMD_GET_WIPHY, NLM_F_DUMP, b.bytes())? {
            let at = Attrs::parse(&a);
            if let Some(i) = at.u32(ATTR_WIPHY) {
                map.entry(i).or_default().merge(&at);
            }
        }
        Ok(map.into_values().collect())
    }

    pub fn wiphy(&mut self, index: u32) -> io::Result<Wiphy> {
        self.wiphys()?
            .into_iter()
            .find(|w| w.index == index)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("phy index {index} not found"),
                )
            })
    }

    /// The global regulatory domain first, then any phy's own (self-managed) domains.
    pub fn regdomains(&mut self) -> io::Result<Vec<RegDomain>> {
        let replies = match self.cmd(CMD_GET_REG, NLM_F_DUMP, &[]) {
            Ok(r) => r,
            // kernels without the GET_REG dump: the plain request returns the global domain
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(libc::EOPNOTSUPP) | Some(libc::EINVAL)
                ) =>
            {
                self.cmd(CMD_GET_REG, 0, &[])?
            }
            Err(e) => return Err(e),
        };
        let mut out: Vec<RegDomain> = replies
            .iter()
            .filter_map(|a| RegDomain::parse(&Attrs::parse(a)))
            .collect();
        out.sort_by_key(|r| r.wiphy.is_some());
        Ok(out)
    }

    pub fn global_country(&mut self) -> io::Result<Option<String>> {
        Ok(self
            .regdomains()?
            .into_iter()
            .find(|r| r.wiphy.is_none())
            .map(|r| r.alpha2))
    }

    /// Ask for a country's rules (a user regulatory hint, like `iw reg set XX`). Needs CAP_NET_ADMIN.
    pub fn set_country(&mut self, alpha2: &str) -> io::Result<()> {
        if !valid_alpha2(alpha2) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "country must be two letters (or 00)",
            ));
        }
        let mut b = Builder::new();
        b.string(ATTR_REG_ALPHA2, alpha2);
        self.cmd(CMD_REQ_SET_REG, 0, b.bytes()).map(drop)
    }

    /// Poll until the global domain is `alpha2` (the kernel applies hints asynchronously).
    pub fn wait_country(&mut self, alpha2: &str, timeout: Duration) -> io::Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.global_country()?.as_deref() == Some(alpha2) {
                return Ok(true);
            }
            if Instant::now() >= deadline {
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn interfaces(&mut self) -> io::Result<Vec<Interface>> {
        Ok(self
            .cmd(CMD_GET_INTERFACE, NLM_F_DUMP, &[])?
            .iter()
            .filter_map(|a| Interface::parse(&Attrs::parse(a)))
            .collect())
    }

    pub fn interface(&mut self, ifindex: u32) -> io::Result<Interface> {
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, ifindex);
        self.cmd(CMD_GET_INTERFACE, 0, b.bytes())?
            .iter()
            .find_map(|a| Interface::parse(&Attrs::parse(a)))
            .ok_or_else(|| invalid("GET_INTERFACE reply without an interface"))
    }

    /// Change the interface type (the link must be down). Needs CAP_NET_ADMIN.
    pub fn set_iftype(&mut self, ifindex: u32, iftype: u32) -> io::Result<()> {
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, ifindex).u32(ATTR_IFTYPE, iftype);
        self.cmd(CMD_SET_INTERFACE, 0, b.bytes()).map(drop)
    }

    /// The scan results the kernel currently holds for the interface.
    pub fn scan_results(&mut self, ifindex: u32) -> io::Result<Vec<Bss>> {
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, ifindex);
        Ok(self
            .cmd(CMD_GET_SCAN, NLM_F_DUMP, b.bytes())?
            .iter()
            .filter_map(|a| Bss::parse(&Attrs::parse(a)))
            .collect())
    }

    /// Trigger a scan (all channels, or `freqs`), wait for it to finish, then read the results.
    /// Joins the "scan" multicast group before triggering, so the completion cannot be missed,
    /// and returns as soon as NEW_SCAN_RESULTS (or SCAN_ABORTED) arrives. On a timeout the scan
    /// is aborted (best effort, so it does not hold the radio) and the results so far are read.
    /// Needs CAP_NET_ADMIN and the interface up.
    pub fn scan(
        &mut self,
        ifindex: u32,
        freqs: &[u32],
        timeout: Duration,
    ) -> io::Result<(ScanEnd, Vec<Bss>)> {
        let mut events = Events::open(&self.family, &[MCGRP_SCAN])?;
        self.cmd(CMD_TRIGGER_SCAN, 0, &req::trigger_scan(ifindex, freqs))?;
        let deadline = Instant::now() + timeout;
        let end = loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break ScanEnd::TimedOut;
            }
            match events.next(left)? {
                None => break ScanEnd::TimedOut,
                Some((cmd, attrs)) => {
                    let a = Attrs::parse(&attrs);
                    if a.u32(ATTR_IFINDEX).is_some_and(|i| i != ifindex) {
                        continue;
                    }
                    match cmd {
                        CMD_NEW_SCAN_RESULTS => break ScanEnd::Completed,
                        CMD_SCAN_ABORTED => break ScanEnd::Aborted,
                        _ => {}
                    }
                }
            }
        };
        if end == ScanEnd::TimedOut {
            let _ = self.abort_scan(ifindex);
        }
        Ok((end, self.scan_results(ifindex)?))
    }

    /// Stop a running scan; Ok if none was running (ENOENT).
    pub fn abort_scan(&mut self, ifindex: u32) -> io::Result<()> {
        match self.cmd(CMD_ABORT_SCAN, 0, &req::ifindex(ifindex)) {
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
            r => r.map(drop),
        }
    }

    /// Create a virtual interface on phy `wiphy` (e.g. a second AP). Returns the new interface
    /// as the kernel reports it. Needs CAP_NET_ADMIN.
    pub fn new_interface(
        &mut self,
        wiphy: u32,
        name: &str,
        iftype: u32,
        mac: Option<[u8; 6]>,
    ) -> io::Result<Interface> {
        let replies = self.cmd(
            CMD_NEW_INTERFACE,
            0,
            &req::new_interface(wiphy, name, iftype, mac),
        )?;
        if let Some(i) = replies
            .iter()
            .find_map(|a| Interface::parse(&Attrs::parse(a)))
        {
            return Ok(i);
        }
        // older kernels may not echo the interface: look it up by name
        let idx = crate::rtnl::ifindex(name)?;
        self.interface(idx)
    }

    /// Delete a virtual interface. Needs CAP_NET_ADMIN.
    pub fn del_interface(&mut self, ifindex: u32) -> io::Result<()> {
        self.cmd(CMD_DEL_INTERFACE, 0, &req::ifindex(ifindex))
            .map(drop)
    }

    /// AP isolation inside the BSS (no station-to-station forwarding by mac80211/the driver).
    pub fn set_ap_isolate(&mut self, ifindex: u32, on: bool) -> io::Result<()> {
        self.cmd(CMD_SET_BSS, 0, &req::ap_isolate(ifindex, on))
            .map(drop)
    }

    pub fn stations(&mut self, ifindex: u32) -> io::Result<Vec<Station>> {
        let mut b = Builder::new();
        b.u32(ATTR_IFINDEX, ifindex);
        Ok(self
            .cmd(CMD_GET_STATION, NLM_F_DUMP, b.bytes())?
            .iter()
            .filter_map(|a| Station::parse(&Attrs::parse(a)))
            .collect())
    }
}

pub fn valid_alpha2(s: &str) -> bool {
    s == "00" || (s.len() == 2 && s.bytes().all(|c| c.is_ascii_uppercase()))
}

/// nl80211 multicast events.
pub struct Events {
    sock: Socket,
    family: u16,
    queue: VecDeque<(u8, Vec<u8>)>,
}

impl Events {
    pub fn open(family: &Family, groups: &[&str]) -> io::Result<Events> {
        let sock = Socket::open(NETLINK_GENERIC)?;
        for g in groups {
            let id = family.group(g).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("nl80211 multicast group {g} not found"),
                )
            })?;
            sock.join_group(id)?;
        }
        Ok(Events {
            sock,
            family: family.id,
            queue: VecDeque::new(),
        })
    }

    /// The next event (command, attributes), or `None` after `timeout`.
    pub fn next(&mut self, timeout: Duration) -> io::Result<Option<(u8, Vec<u8>)>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(e) = self.queue.pop_front() {
                return Ok(Some(e));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.sock.set_read_timeout(Some(left))?;
            let data = match self.sock.recv() {
                Ok(d) => d,
                Err(e) if e.kind() == io::ErrorKind::TimedOut => return Ok(None),
                Err(e) => return Err(e),
            };
            for m in msg::iter(data) {
                if m.ty == self.family {
                    if let Some((cmd, attrs)) = m.genl() {
                        self.queue.push_back((cmd, attrs.to_vec()));
                    }
                }
            }
        }
    }
}

impl Events {
    /// The next event without blocking (for a poll loop).
    pub fn try_next(&mut self) -> io::Result<Option<(u8, Vec<u8>)>> {
        if let Some(e) = self.queue.pop_front() {
            return Ok(Some(e));
        }
        let family = self.family;
        if let Some(data) = self.sock.try_recv()? {
            for m in msg::iter(data) {
                if m.ty == family {
                    if let Some((cmd, attrs)) = m.genl() {
                        self.queue.push_back((cmd, attrs.to_vec()));
                    }
                }
            }
        }
        Ok(self.queue.pop_front())
    }

    pub fn has_queued(&self) -> bool {
        !self.queue.is_empty()
    }

    /// A larger receive buffer (best effort), for a busy multicast group.
    pub fn set_recv_buffer(&self, bytes: usize) -> io::Result<()> {
        self.sock.set_recv_buffer(bytes)
    }
}

impl std::os::fd::AsFd for Events {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.sock.as_fd()
    }
}
