//! DHCPv4 server: the protocol decisions (pure, unit-tested) and the socket loop.
//!
//! routerd is authoritative for its LAN (it is the only DHCP server there): a REQUEST for an
//! address it cannot give is NAKed rather than ignored, so clients moving between networks
//! recover at once.

use super::leases::{LeaseDb, sanitize_hostname};
use super::wire::{self, BOOTREQUEST, HTYPE_ETHER, Packet, Reply, msg};
use crate::config::{Lan, fmt_mac};
use crate::log::RateLimit;
use crate::state::{Shared, unix_now};
use crate::{debug, info, limited, warn};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::Arc;
use tokio::net::UdpSocket;

#[derive(Debug, Clone)]
pub struct Params {
    pub server_ip: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub broadcast: Ipv4Addr,
    pub domain: String,
    pub lease_seconds: u32,
}

impl Params {
    pub fn from_lan(l: &Lan, domain: &str) -> Params {
        let n = l.net();
        Params {
            server_ip: l.ip,
            mask: n.mask,
            broadcast: n.broadcast,
            domain: domain.to_string(),
            lease_seconds: l.dhcp.lease_seconds,
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Dest {
    Broadcast,
    Unicast(Ipv4Addr),
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Reply(Reply, Dest),
    /// No reply; the reason is logged at debug level.
    Silent(&'static str),
}

fn nonzero(ip: Ipv4Addr) -> Option<Ipv4Addr> {
    (!ip.is_unspecified()).then_some(ip)
}

fn reply(p: &Params, pkt: &Packet, t: u8, yiaddr: Ipv4Addr, ciaddr: Ipv4Addr, lease: bool) -> Reply {
    Reply {
        msg_type: t,
        xid: pkt.xid,
        flags: pkt.flags,
        ciaddr,
        yiaddr,
        chaddr: pkt.chaddr,
        hlen: pkt.hlen,
        server_id: p.server_ip,
        lease_seconds: lease.then_some(p.lease_seconds),
        subnet_mask: Some(p.mask),
        router: Some(p.server_ip),
        dns: Some(p.server_ip),
        domain: Some(p.domain.clone()),
        broadcast: Some(p.broadcast),
        message: None,
    }
}

fn dest_for(pkt: &Packet) -> Dest {
    nonzero(pkt.ciaddr).map_or(Dest::Broadcast, Dest::Unicast)
}

fn nak(p: &Params, pkt: &Packet, why: &str) -> Outcome {
    let r = Reply {
        msg_type: msg::NAK,
        xid: pkt.xid,
        flags: pkt.flags,
        ciaddr: Ipv4Addr::UNSPECIFIED,
        yiaddr: Ipv4Addr::UNSPECIFIED,
        chaddr: pkt.chaddr,
        hlen: pkt.hlen,
        server_id: p.server_ip,
        lease_seconds: None,
        subnet_mask: None,
        router: None,
        dns: None,
        domain: None,
        broadcast: None,
        message: Some(why.to_string()),
    };
    // RFC 2131 4.3.2: a NAK is always broadcast.
    Outcome::Reply(r, Dest::Broadcast)
}

pub fn handle(p: &Params, db: &mut LeaseDb, pkt: &Packet, now: u64) -> Outcome {
    if pkt.op != BOOTREQUEST {
        return Outcome::Silent("not a BOOTREQUEST");
    }
    if pkt.htype != HTYPE_ETHER || pkt.hlen != 6 {
        return Outcome::Silent("not Ethernet");
    }
    if !pkt.giaddr.is_unspecified() {
        return Outcome::Silent("relayed packet (relays are not supported)");
    }
    let Some(t) = pkt.msg_type else {
        return Outcome::Silent("BOOTP without a DHCP message type");
    };
    let mac = pkt.mac();
    let hostname = pkt.hostname.as_deref().and_then(sanitize_hostname);
    let ours = |sid: Option<Ipv4Addr>| sid.is_none_or(|s| s == p.server_ip);

    match t {
        msg::DISCOVER => match db.allocate(&mac, pkt.requested_ip, now) {
            Some(ip) => {
                db.offer(mac, ip, now, hostname);
                Outcome::Reply(reply(p, pkt, msg::OFFER, ip, Ipv4Addr::UNSPECIFIED, true), dest_for(pkt))
            }
            None => Outcome::Silent("address pool exhausted"),
        },
        msg::REQUEST => {
            let ip = if let Some(sid) = pkt.server_id {
                // SELECTING: the client answers an OFFER.
                if sid != p.server_ip {
                    db.forget_offer(&mac);
                    return Outcome::Silent("client chose another server");
                }
                match pkt.requested_ip.or(nonzero(pkt.ciaddr)) {
                    Some(ip) => ip,
                    None => return nak(p, pkt, "no address requested"),
                }
            } else if let Some(ip) = pkt.requested_ip {
                // INIT-REBOOT: the client checks an address it remembers.
                if !db.in_subnet(ip) {
                    return nak(p, pkt, "wrong network");
                }
                ip
            } else if let Some(ip) = nonzero(pkt.ciaddr) {
                // RENEWING (unicast) or REBINDING (broadcast).
                ip
            } else {
                return Outcome::Silent("REQUEST without address");
            };
            if db.can_hold(&mac, ip, now) {
                db.bind(mac, ip, now, p.lease_seconds, hostname);
                Outcome::Reply(reply(p, pkt, msg::ACK, ip, pkt.ciaddr, true), dest_for(pkt))
            } else {
                nak(p, pkt, "address not available")
            }
        }
        msg::DECLINE => {
            if !ours(pkt.server_id) {
                return Outcome::Silent("DECLINE for another server");
            }
            match pkt.requested_ip {
                Some(ip) => {
                    db.decline(&mac, ip, now);
                    Outcome::Silent("address declined (in use by another host)")
                }
                None => Outcome::Silent("DECLINE without address"),
            }
        }
        msg::RELEASE => {
            if ours(pkt.server_id) && db.release(&mac, pkt.ciaddr, now) {
                Outcome::Silent("released")
            } else {
                Outcome::Silent("RELEASE for unknown lease")
            }
        }
        msg::INFORM => match nonzero(pkt.ciaddr) {
            Some(ip) if db.in_subnet(ip) => {
                Outcome::Reply(reply(p, pkt, msg::ACK, Ipv4Addr::UNSPECIFIED, ip, false), Dest::Unicast(ip))
            }
            _ => Outcome::Silent("INFORM from outside the LAN"),
        },
        _ => Outcome::Silent("unhandled message type"),
    }
}

static BAD_PACKET: RateLimit = RateLimit::new(10);
static EVENTS: RateLimit = RateLimit::new(120);
static SEND_FAIL: RateLimit = RateLimit::new(10);

/// The interface's current index, or None if it does not exist.
fn ifindex(name: &str) -> Option<u32> {
    std::fs::read_to_string(format!("/sys/class/net/{name}/ifindex")).ok()?.trim().parse().ok()
}

/// Keeps a DHCP server running on LAN `idx`: binds 0.0.0.0:67 to its interface, waits (polling
/// every 3 s) while the interface does not exist, and rebinds when it is removed or recreated
/// (SO_BINDTODEVICE follows the interface index). Never returns.
pub async fn supervise(shared: Arc<Shared>, idx: usize) {
    let lan = shared.lans[idx].lan.clone();
    let mut waiting_logged = false;
    loop {
        let index = ifindex(&lan.interface);
        let sock = match index {
            None => Err(std::io::Error::new(std::io::ErrorKind::NotFound, "interface not present")),
            Some(_) => crate::net::udp(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 67), Some(&lan.interface), true, false, true)
                .and_then(UdpSocket::from_std),
        };
        match sock {
            Ok(sock) => {
                waiting_logged = false;
                info!("dhcp lan {}: serving on {} ({})", lan.name, lan.interface, lan.address());
                if let Err(e) = run_on(shared.clone(), idx, sock, index).await {
                    warn!("dhcp lan {}: socket on {} failed: {e}; rebinding", lan.name, lan.interface);
                }
            }
            Err(e) => {
                if !waiting_logged {
                    waiting_logged = true;
                    warn!("dhcp lan {}: cannot serve on {} yet ({e}); retrying every 3 s", lan.name, lan.interface);
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    }
}

/// Receives on 0.0.0.0:67 (bound to LAN `idx`'s interface) and answers. Returns Ok when the
/// interface index changes (the caller rebinds), Err when the socket fails.
pub async fn run_on(shared: Arc<Shared>, idx: usize, sock: UdpSocket, index: Option<u32>) -> std::io::Result<()> {
    let lan_state = &shared.lans[idx];
    let lan = lan_state.lan.clone();
    let mut buf = vec![0u8; 1500];
    let mut first_ack_logged = false;
    let mut watch = tokio::time::interval(std::time::Duration::from_secs(5));
    watch.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let (n, src) = tokio::select! {
            r = sock.recv_from(&mut buf) => r?,
            _ = watch.tick() => {
                if index.is_some() && ifindex(&lan.interface) != index {
                    info!("dhcp lan {}: {} changed or disappeared", lan.name, lan.interface);
                    return Ok(());
                }
                continue;
            }
        };
        let pkt = match wire::parse(&buf[..n]) {
            Ok(p) => p,
            Err(e) => {
                limited!(BAD_PACKET, crate::log::DEBUG, "dhcp: dropped malformed packet from {src}: {e:?}");
                continue;
            }
        };
        let params = Params::from_lan(&lan, &shared.config().domain);
        let now = unix_now();
        let (out, changed) = {
            let mut db = lan_state.leases();
            let out = handle(&params, &mut db, &pkt, now);
            (out, db.take_dirty())
        };
        // The lease file is written by the persist task (fsync on eMMC can take milliseconds;
        // doing it here would stall every DNS query on this single-threaded runtime).
        if changed {
            shared.leases_changed.notify_one();
        }
        let mac = fmt_mac(&pkt.mac());
        match out {
            Outcome::Reply(r, dest) => {
                let to = match dest {
                    Dest::Broadcast => SocketAddrV4::new(Ipv4Addr::BROADCAST, 68),
                    Dest::Unicast(ip) => SocketAddrV4::new(ip, 68),
                };
                match sock.send_to(&wire::encode(&r), to).await {
                    Ok(_) => {
                        let host = pkt.hostname.as_deref().and_then(sanitize_hostname).unwrap_or_default();
                        if r.msg_type == msg::ACK && !first_ack_logged {
                            first_ack_logged = true;
                            info!("dhcp: first ACK {:.1} ms after start", shared.started.elapsed().as_secs_f64() * 1000.0);
                        }
                        if r.msg_type == msg::OFFER {
                            debug!("dhcp: OFFER {} to {mac} {host}", r.yiaddr);
                        } else {
                            limited!(EVENTS, crate::log::INFO, "dhcp{}: {} {} to {mac} {host}",
                                if idx == 0 { String::new() } else { format!(" lan {}", lan.name) },
                                msg::name(r.msg_type),
                                if r.msg_type == msg::NAK { r.message.as_deref().unwrap_or("") .to_string() } else { r.yiaddr.to_string() });
                        }
                    }
                    Err(e) => limited!(SEND_FAIL, crate::log::WARN, "dhcp: send to {to} failed: {e}"),
                }
            }
            Outcome::Silent(why) => debug!("dhcp: {} from {mac}: {why}", msg::name(pkt.msg_type.unwrap_or(0))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StaticLease;
    use crate::dhcp::leases::tests::db;
    use crate::dhcp::leases::{DECLINE_HOLD, OFFER_HOLD};

    const SERVER: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 1);
    const A: [u8; 6] = [2, 0, 0, 0, 0, 0xa];
    const B: [u8; 6] = [2, 0, 0, 0, 0, 0xb];
    const C: [u8; 6] = [2, 0, 0, 0, 0, 0xc];

    fn ip(n: u8) -> Ipv4Addr {
        Ipv4Addr::new(10, 42, 0, n)
    }

    fn params() -> Params {
        Params {
            server_ip: SERVER,
            mask: Ipv4Addr::new(255, 255, 255, 0),
            broadcast: ip(255),
            domain: "lan".into(),
            lease_seconds: 3600,
        }
    }

    fn pkt(t: u8, mac: [u8; 6], ciaddr: Ipv4Addr, req: Option<Ipv4Addr>, sid: Option<Ipv4Addr>) -> Packet {
        wire::parse(&wire::client_packet(t, 42, mac, ciaddr, req, sid, Some("host"))).unwrap()
    }

    fn zero() -> Ipv4Addr {
        Ipv4Addr::UNSPECIFIED
    }

    fn expect_reply(o: Outcome, t: u8) -> (Reply, Dest) {
        match o {
            Outcome::Reply(r, d) if r.msg_type == t => (r, d),
            other => panic!("expected {}, got {other:?}", msg::name(t)),
        }
    }

    /// DISCOVER -> OFFER, REQUEST -> ACK for `mac`; returns the address.
    fn dora(d: &mut LeaseDb, mac: [u8; 6], now: u64) -> Ipv4Addr {
        let p = params();
        let (offer, dest) = expect_reply(handle(&p, d, &pkt(msg::DISCOVER, mac, zero(), None, None), now), msg::OFFER);
        assert_eq!(dest, Dest::Broadcast);
        assert_eq!(offer.server_id, SERVER);
        assert_eq!(offer.lease_seconds, Some(3600));
        let (ack, _) = expect_reply(
            handle(&p, d, &pkt(msg::REQUEST, mac, zero(), Some(offer.yiaddr), Some(SERVER)), now),
            msg::ACK,
        );
        assert_eq!(ack.yiaddr, offer.yiaddr);
        ack.yiaddr
    }

    #[test]
    fn dora_gives_first_pool_address_and_persists() {
        let mut d = db((100, 110), vec![]);
        assert_eq!(dora(&mut d, A, 1000), ip(100));
        assert!(d.take_dirty());
        let l = d.get(&A).unwrap();
        assert!(l.bound);
        assert_eq!(l.expires, 1000 + 3600);
        assert_eq!(l.hostname.as_deref(), Some("host"));
        assert_eq!(dora(&mut d, B, 1001), ip(101));
        assert_eq!(d.name_to_ip("host", 1002), Some(ip(101)), "newest lease wins a shared name");
    }

    #[test]
    fn offer_holds_address_against_other_clients() {
        let mut d = db((100, 110), vec![]);
        let p = params();
        let (o1, _) = expect_reply(handle(&p, &mut d, &pkt(msg::DISCOVER, A, zero(), None, None), 1000), msg::OFFER);
        let (o2, _) = expect_reply(handle(&p, &mut d, &pkt(msg::DISCOVER, B, zero(), None, None), 1000), msg::OFFER);
        assert_ne!(o1.yiaddr, o2.yiaddr);
        // B may not take A's offered address while the offer is held...
        assert!(matches!(
            handle(&p, &mut d, &pkt(msg::REQUEST, B, zero(), Some(o1.yiaddr), Some(SERVER)), 1000),
            Outcome::Reply(Reply { msg_type: msg::NAK, .. }, Dest::Broadcast)
        ));
        // ...but may after it lapses.
        expect_reply(
            handle(&p, &mut d, &pkt(msg::REQUEST, B, zero(), Some(o1.yiaddr), Some(SERVER)), 1000 + OFFER_HOLD + 1),
            msg::ACK,
        );
    }

    #[test]
    fn renew_rebind_and_init_reboot() {
        let mut d = db((100, 110), vec![]);
        let p = params();
        let a = dora(&mut d, A, 1000);
        // RENEWING: unicast, ciaddr set
        let (r, dest) = expect_reply(handle(&p, &mut d, &pkt(msg::REQUEST, A, a, None, None), 2000), msg::ACK);
        assert_eq!(dest, Dest::Unicast(a));
        assert_eq!(r.ciaddr, a);
        assert_eq!(d.get(&A).unwrap().expires, 2000 + 3600);
        // INIT-REBOOT with the remembered address
        expect_reply(handle(&p, &mut d, &pkt(msg::REQUEST, A, zero(), Some(a), None), 3000), msg::ACK);
        // INIT-REBOOT from another network -> NAK
        let (n, dest) = expect_reply(
            handle(&p, &mut d, &pkt(msg::REQUEST, A, zero(), Some(Ipv4Addr::new(192, 168, 1, 5)), None), 3000),
            msg::NAK,
        );
        assert_eq!(dest, Dest::Broadcast);
        assert_eq!(n.message.as_deref(), Some("wrong network"));
        // B tries to renew A's address -> NAK
        expect_reply(handle(&p, &mut d, &pkt(msg::REQUEST, B, a, None, None), 3000), msg::NAK);
    }

    #[test]
    fn request_for_other_server_forgets_offer() {
        let mut d = db((100, 110), vec![]);
        let p = params();
        expect_reply(handle(&p, &mut d, &pkt(msg::DISCOVER, A, zero(), None, None), 1000), msg::OFFER);
        assert!(d.get(&A).is_some());
        let o = handle(&p, &mut d, &pkt(msg::REQUEST, A, zero(), Some(ip(100)), Some(ip(2))), 1000);
        assert_eq!(o, Outcome::Silent("client chose another server"));
        assert!(d.get(&A).is_none());
    }

    #[test]
    fn release_keeps_address_stable() {
        let mut d = db((100, 110), vec![]);
        let p = params();
        let a = dora(&mut d, A, 1000);
        assert_eq!(handle(&p, &mut d, &pkt(msg::RELEASE, A, a, None, Some(SERVER)), 1100), Outcome::Silent("released"));
        assert_eq!(d.name_to_ip("host", 1101), None, "a released lease no longer resolves");
        // The released address is not handed to a newcomer while free ones exist...
        assert_eq!(dora(&mut d, B, 1200), ip(101));
        // ...and A gets its old address back.
        assert_eq!(dora(&mut d, A, 1300), a);
    }

    #[test]
    fn decline_skips_address() {
        let mut d = db((100, 110), vec![]);
        let p = params();
        let a = dora(&mut d, A, 1000);
        let o = handle(&p, &mut d, &pkt(msg::DECLINE, A, zero(), Some(a), Some(SERVER)), 1000);
        assert_eq!(o, Outcome::Silent("address declined (in use by another host)"));
        assert_eq!(dora(&mut d, A, 1001), ip(101));
        assert_eq!(dora(&mut d, B, 1002), ip(102));
        // after the hold, the declined address is usable again
        assert_eq!(dora(&mut d, C, 1000 + DECLINE_HOLD + 1), ip(100));
    }

    #[test]
    fn pool_exhaustion_and_reclaim() {
        let mut d = db((100, 101), vec![]);
        let p = params();
        dora(&mut d, A, 1000);
        dora(&mut d, B, 1001);
        assert_eq!(
            handle(&p, &mut d, &pkt(msg::DISCOVER, C, zero(), None, None), 1001),
            Outcome::Silent("address pool exhausted")
        );
        // After both leases expire, C reclaims the one that expired first (A's).
        let after = 1001 + 3600 + 1;
        assert_eq!(dora(&mut d, C, after), ip(100));
        assert!(d.get(&A).is_none());
    }

    #[test]
    fn static_leases() {
        let s = StaticLease { mac: A, ip: ip(10), name: Some("nas".into()) };
        let mut d = db((100, 110), vec![s]);
        let p = params();
        assert_eq!(dora(&mut d, A, 1000), ip(10), "static address even outside the pool");
        assert_eq!(d.name_to_ip("nas", 1000), Some(ip(10)));
        assert_eq!(d.ip_to_name(ip(10), 1000).as_deref(), Some("nas"));
        // A asking for a pool address is refused
        expect_reply(handle(&p, &mut d, &pkt(msg::REQUEST, A, zero(), Some(ip(100)), None), 1000), msg::NAK);
        // B can never get the static address
        expect_reply(handle(&p, &mut d, &pkt(msg::REQUEST, B, zero(), Some(ip(10)), None), 1000), msg::NAK);
        let (o, _) = expect_reply(handle(&p, &mut d, &pkt(msg::DISCOVER, B, zero(), Some(ip(10)), None), 1000), msg::OFFER);
        assert_eq!(o.yiaddr, ip(100));
    }

    #[test]
    fn guest_lan_parameters() {
        let cfg = crate::config::Config::parse(
            "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\n\
             pool_end = \"10.42.0.199\"\n[[lan]]\nname = \"guest\"\n",
        )
        .unwrap();
        let g = &cfg.lans[1];
        let p = Params::from_lan(g, &cfg.domain);
        assert_eq!((p.server_ip, p.broadcast, p.lease_seconds), (Ipv4Addr::new(10, 43, 0, 1), Ipv4Addr::new(10, 43, 0, 255), 3600));
        let mut d = LeaseDb::new(&g.dhcp, g.net(), g.ip);
        let (o, _) = expect_reply(handle(&p, &mut d, &pkt(msg::DISCOVER, A, zero(), None, None), 1000), msg::OFFER);
        assert_eq!((o.yiaddr, o.server_id, o.router, o.dns), (Ipv4Addr::new(10, 43, 0, 100), p.server_ip, Some(p.server_ip), Some(p.server_ip)));
        // a lan address is refused on the guest LAN
        expect_reply(handle(&p, &mut d, &pkt(msg::REQUEST, A, zero(), Some(ip(100)), None), 1000), msg::NAK);
    }

    #[test]
    fn lease_file_names() {
        use crate::state::lease_file;
        let p = std::path::Path::new("/var/lib/routerd/leases");
        assert_eq!(lease_file(p, 0, "lan"), p);
        assert_eq!(lease_file(p, 1, "guest"), std::path::Path::new("/var/lib/routerd/leases.guest"));
    }

    #[test]
    fn inform_and_filters() {
        let mut d = db((100, 110), vec![]);
        let p = params();
        let (r, dest) = expect_reply(handle(&p, &mut d, &pkt(msg::INFORM, A, ip(50), None, None), 1000), msg::ACK);
        assert_eq!(dest, Dest::Unicast(ip(50)));
        assert_eq!(r.lease_seconds, None);
        assert_eq!(r.yiaddr, zero());
        let mut relayed = pkt(msg::DISCOVER, A, zero(), None, None);
        relayed.giaddr = ip(9);
        assert!(matches!(handle(&p, &mut d, &relayed, 1000), Outcome::Silent(_)));
        let mut bootp = pkt(msg::DISCOVER, A, zero(), None, None);
        bootp.msg_type = None;
        assert!(matches!(handle(&p, &mut d, &bootp, 1000), Outcome::Silent(_)));
        assert!(d.get(&A).is_none());
    }
}
