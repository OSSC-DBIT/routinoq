//! Running an AP over nl80211 (Linux only): [`ApOwner`], the socket that registers for one
//! BSS's management frames, starts the AP as its owner and receives that BSS's frames and EAPOL;
//! and the station, key and frame commands (on the ordinary [`Nl80211`] socket).

use crate::ap::{self, ApCaps, ApSettings, BssParams, NewStation};
use crate::attr::{Attrs, Builder};
use crate::client::Nl80211;
use crate::consts::*;
use crate::model::Family;
use crate::msg;
use crate::socket::Socket;
use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};

/// The owner socket of one BSS. Frame registrations, the unexpected-frame registration and the
/// AP itself (SOCKET_OWNER) belong to this socket: when it is closed (dropped, or apd exits),
/// cfg80211 unregisters the frames and stops the AP. Unicast frames and control port frames for
/// the BSS arrive here; [`ApOwner::try_next`] returns them as (command, attributes).
pub struct ApOwner {
    sock: Socket,
    family: u16,
    queue: VecDeque<(u8, Vec<u8>)>,
}

impl ApOwner {
    pub fn open(family: &Family) -> io::Result<ApOwner> {
        let sock = Socket::open(NETLINK_GENERIC)?;
        let _ = sock.set_recv_buffer(1 << 20);
        Ok(ApOwner {
            sock,
            family: family.id,
            queue: VecDeque::new(),
        })
    }

    fn cmd(&mut self, cmd: u8, attrs: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        let mut keep = VecDeque::new();
        let r = self
            .sock
            .request_keep(self.family, 0, &msg::genl(cmd, 0, attrs), &mut keep);
        for (ty, payload) in keep {
            if ty == self.family && payload.len() >= msg::GENL_HDRLEN {
                self.queue
                    .push_back((payload[0], payload[msg::GENL_HDRLEN..].to_vec()));
            }
        }
        r
    }

    /// NL80211_CMD_REGISTER_FRAME (after the interface is an AP).
    pub fn register_frame(
        &mut self,
        ifindex: u32,
        frame_type: u16,
        pattern: &[u8],
    ) -> io::Result<()> {
        self.cmd(
            CMD_REGISTER_FRAME,
            &ap::register_frame(ifindex, frame_type, pattern),
        )
        .map(drop)
    }

    /// NL80211_CMD_UNEXPECTED_FRAME: report class 3 frames from unknown stations to this socket.
    pub fn register_unexpected(&mut self, ifindex: u32) -> io::Result<()> {
        self.cmd(CMD_UNEXPECTED_FRAME, &crate::req::ifindex(ifindex))
            .map(drop)
    }

    pub fn start_ap(&mut self, s: &ApSettings) -> io::Result<()> {
        self.cmd(CMD_START_AP, &ap::start_ap(s)).map(drop)
    }

    /// NL80211_CMD_STOP_AP; Ok if the AP was not running (ENOENT/ENOTCONN).
    pub fn stop_ap(&mut self, ifindex: u32) -> io::Result<()> {
        match self.cmd(CMD_STOP_AP, &crate::req::ifindex(ifindex)) {
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT) | Some(libc::ENOTCONN)) => {
                Ok(())
            }
            r => r.map(drop),
        }
    }

    /// The next frame or event for this socket, without blocking.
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
}

impl AsFd for ApOwner {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.sock.as_fd()
    }
}

fn first_attrs<T>(replies: &[Vec<u8>], f: impl Fn(&Attrs) -> Option<T>) -> Option<T> {
    replies.iter().find_map(|a| f(&Attrs::parse(a)))
}

/// Station, key, frame and BSS commands for a running AP.
impl Nl80211 {
    /// The AP-relevant capabilities of phy `wiphy` (a split GET_WIPHY dump).
    pub fn ap_caps(&mut self, wiphy: u32) -> io::Result<ApCaps> {
        let mut b = Builder::new();
        b.flag(ATTR_SPLIT_WIPHY_DUMP);
        let mut caps = ApCaps::default();
        let mut found = false;
        for a in self.cmd(CMD_GET_WIPHY, NLM_F_DUMP, b.bytes())? {
            let at = Attrs::parse(&a);
            if at.u32(ATTR_WIPHY) == Some(wiphy) {
                caps.merge(&at);
                found = true;
            }
        }
        if !found {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("phy index {wiphy} not found"),
            ));
        }
        Ok(caps)
    }

    /// NL80211_CMD_NEW_STATION; a stale entry for the same address (EEXIST) is deleted first.
    pub fn new_station(&mut self, s: &NewStation) -> io::Result<()> {
        match self.cmd(CMD_NEW_STATION, 0, &ap::new_station(s)) {
            Err(e) if e.raw_os_error() == Some(libc::EEXIST) => {
                self.del_station(s.ifindex, Some(&s.mac))?;
                self.cmd(CMD_NEW_STATION, 0, &ap::new_station(s)).map(drop)
            }
            r => r.map(drop),
        }
    }

    pub fn set_station_authorized(
        &mut self,
        ifindex: u32,
        mac: &[u8; 6],
        on: bool,
    ) -> io::Result<()> {
        self.cmd(
            CMD_SET_STATION,
            0,
            &ap::set_station_authorized(ifindex, mac, on),
        )
        .map(drop)
    }

    /// NL80211_CMD_DEL_STATION (all stations with `None`); Ok if there was none (ENOENT).
    pub fn del_station(&mut self, ifindex: u32, mac: Option<&[u8; 6]>) -> io::Result<()> {
        match self.cmd(CMD_DEL_STATION, 0, &ap::del_station(ifindex, mac)) {
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => Ok(()),
            r => r.map(drop),
        }
    }

    pub fn new_key(
        &mut self,
        ifindex: u32,
        mac: Option<&[u8; 6]>,
        idx: u8,
        cipher: u32,
        key: &[u8],
    ) -> io::Result<()> {
        self.cmd(CMD_NEW_KEY, 0, &ap::new_key(ifindex, mac, idx, cipher, key))
            .map(drop)
    }

    pub fn set_default_group_key(&mut self, ifindex: u32, idx: u8) -> io::Result<()> {
        self.cmd(CMD_SET_KEY, 0, &ap::set_default_group_key(ifindex, idx))
            .map(drop)
    }

    /// The TX sequence counter of group key `idx` as an RSC field (None if not reported).
    pub fn group_key_seq(&mut self, ifindex: u32, idx: u8) -> io::Result<Option<[u8; 8]>> {
        let r = self.cmd(CMD_GET_KEY, 0, &ap::get_key(ifindex, idx))?;
        Ok(first_attrs(&r, ap::key_seq))
    }

    /// NL80211_CMD_FRAME; the cookie of its TX status (None with `no_ack`).
    pub fn send_frame(
        &mut self,
        ifindex: u32,
        frame: &[u8],
        no_ack: bool,
    ) -> io::Result<Option<u64>> {
        let r = self.cmd(CMD_FRAME, 0, &ap::frame(ifindex, frame, no_ack))?;
        Ok(first_attrs(&r, ap::cookie))
    }

    pub fn control_port_tx(&mut self, ifindex: u32, dest: &[u8; 6], pdu: &[u8]) -> io::Result<()> {
        self.cmd(
            CMD_CONTROL_PORT_FRAME,
            0,
            &ap::control_port_frame(ifindex, dest, ETH_P_PAE, pdu),
        )
        .map(drop)
    }

    pub fn set_bss(&mut self, p: &BssParams) -> io::Result<()> {
        self.cmd(CMD_SET_BSS, 0, &ap::set_bss(p)).map(drop)
    }

    /// NL80211_CMD_PROBE_CLIENT; the cookie its result event will carry.
    pub fn probe_client(&mut self, ifindex: u32, mac: &[u8; 6]) -> io::Result<Option<u64>> {
        let r = self.cmd(CMD_PROBE_CLIENT, 0, &ap::probe_client(ifindex, mac))?;
        Ok(first_attrs(&r, ap::cookie))
    }
}
