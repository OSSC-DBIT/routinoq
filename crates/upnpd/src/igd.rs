//! The IGD actions (WANIPConnection v1/v2, WANCommonInterfaceConfig, Layer3Forwarding) on top of
//! the mapping service. Pure: the requester, the WAN state and the clock come in a context.
//!
//! Error codes follow the IGD specs and miniupnpd: in secure mode a mapping to another host is
//! 718 ConflictInMappingEntry for v1 clients and 606 Action not authorized for v2 ones.

use crate::desc::{self, Identity, Svc};
use crate::mapping::{DelError, Proto, Refusal, Service, Source, Want};
use crate::soap::Request;
use std::net::Ipv4Addr;

/// IGD v2 says a lease of 0 means the maximum, 604800 s (one week); our cap applies after that.
pub const V2_MAX_LEASE: u32 = 604_800;

#[derive(Clone, Debug, Default)]
pub struct LinkInfo {
    pub up: bool,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub tx_packets: u64,
    pub rx_packets: u64,
    /// bit/s, for GetCommonLinkProperties
    pub up_bps: u32,
    pub down_bps: u32,
}

pub struct Ctx<'a> {
    pub client: Ipv4Addr,
    pub ext_ip: Option<Ipv4Addr>,
    pub now: u64,
    /// seconds the WAN has been up (GetStatusInfo NewUptime)
    pub uptime: u64,
    pub id: &'a Identity,
    pub link: LinkInfo,
}

pub type Out = Vec<(&'static str, String)>;

/// Run `req` on service `svc`; Err is a UPnP error code for a SOAP fault.
pub fn call(s: &mut Service, svc: Svc, req: &Request, c: &Ctx) -> Result<Out, u16> {
    let igd = c.id.igd;
    if !svc.accepts(&req.service, igd) || !desc::has_action(svc, igd, &req.action) {
        return Err(401);
    }
    match (svc, req.action.as_str()) {
        (Svc::IpConn, "AddPortMapping") => add(s, req, c, true),
        (Svc::IpConn, "AddAnyPortMapping") => add(s, req, c, false),
        (Svc::IpConn, "DeletePortMapping") => delete(s, req, c),
        (Svc::IpConn, "GetSpecificPortMappingEntry") => {
            let (proto, port) = key(req)?;
            if !wildcard(req.arg("NewRemoteHost")) {
                return Err(714);
            }
            let m = s.table.get(proto, port).ok_or(714u16)?;
            Ok(vec![
                ("NewInternalPort", m.int_port.to_string()),
                ("NewInternalClient", m.client.to_string()),
                ("NewEnabled", u8::from(m.enabled).to_string()),
                ("NewPortMappingDescription", m.description.clone()),
                ("NewLeaseDuration", m.expires.saturating_sub(c.now).to_string()),
            ])
        }
        (Svc::IpConn, "GetGenericPortMappingEntry") => {
            let i: usize = req.arg("NewPortMappingIndex").and_then(|v| v.parse().ok()).ok_or(402u16)?;
            let m = s.table.nth(i).ok_or(713u16)?;
            Ok(vec![
                ("NewRemoteHost", String::new()),
                ("NewExternalPort", m.ext_port.to_string()),
                ("NewProtocol", m.proto.name().into()),
                ("NewInternalPort", m.int_port.to_string()),
                ("NewInternalClient", m.client.to_string()),
                ("NewEnabled", u8::from(m.enabled).to_string()),
                ("NewPortMappingDescription", m.description.clone()),
                ("NewLeaseDuration", m.expires.saturating_sub(c.now).to_string()),
            ])
        }
        (Svc::IpConn, "GetExternalIPAddress") => Ok(vec![("NewExternalIPAddress", c.ext_ip.map(|i| i.to_string()).unwrap_or_default())]),
        (Svc::IpConn, "GetStatusInfo") => Ok(vec![
            ("NewConnectionStatus", if c.ext_ip.is_some() { "Connected" } else { "Disconnected" }.into()),
            ("NewLastConnectionError", "ERROR_NONE".into()),
            ("NewUptime", c.uptime.to_string()),
        ]),
        (Svc::IpConn, "GetConnectionTypeInfo") => Ok(vec![("NewConnectionType", "IP_Routed".into()), ("NewPossibleConnectionTypes", "IP_Routed".into())]),
        (Svc::IpConn, "GetNATRSIPStatus") => Ok(vec![("NewRSIPAvailable", "0".into()), ("NewNATEnabled", "1".into())]),
        (Svc::CommonIf, "GetCommonLinkProperties") => Ok(vec![
            ("NewWANAccessType", "Ethernet".into()),
            ("NewLayer1UpstreamMaxBitRate", c.link.up_bps.to_string()),
            ("NewLayer1DownstreamMaxBitRate", c.link.down_bps.to_string()),
            ("NewPhysicalLinkStatus", if c.link.up { "Up" } else { "Down" }.into()),
        ]),
        // ui4 counters wrap at 2^32, as the spec's data type does
        (Svc::CommonIf, "GetTotalBytesSent") => Ok(vec![("NewTotalBytesSent", (c.link.tx_bytes as u32).to_string())]),
        (Svc::CommonIf, "GetTotalBytesReceived") => Ok(vec![("NewTotalBytesReceived", (c.link.rx_bytes as u32).to_string())]),
        (Svc::CommonIf, "GetTotalPacketsSent") => Ok(vec![("NewTotalPacketsSent", (c.link.tx_packets as u32).to_string())]),
        (Svc::CommonIf, "GetTotalPacketsReceived") => Ok(vec![("NewTotalPacketsReceived", (c.link.rx_packets as u32).to_string())]),
        (Svc::L3F, "GetDefaultConnectionService") => Ok(vec![("NewDefaultConnectionService", c.id.default_connection_service())]),
        _ => Err(401),
    }
}

/// An empty remote host (or the usual spellings of "any") is the only one supported.
fn wildcard(v: Option<&str>) -> bool {
    matches!(v.map(str::trim), None | Some("" | "*" | "0.0.0.0"))
}

fn key(req: &Request) -> Result<(Proto, u16), u16> {
    let port: u16 = req.arg("NewExternalPort").and_then(|v| v.parse().ok()).ok_or(402u16)?;
    let proto = req.arg("NewProtocol").and_then(Proto::parse).ok_or(402u16)?;
    Ok((proto, port))
}

fn boolean(v: Option<&str>) -> Result<bool, u16> {
    match v.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        None | Some("1" | "true" | "yes") => Ok(true),
        Some("0" | "false" | "no") => Ok(false),
        _ => Err(402),
    }
}

fn add(s: &mut Service, req: &Request, c: &Ctx, exact: bool) -> Result<Out, u16> {
    let v2 = c.id.igd >= 2;
    if !wildcard(req.arg("NewRemoteHost")) {
        return Err(726);
    }
    let ext_port: u16 = req.arg("NewExternalPort").and_then(|v| v.parse().ok()).ok_or(402u16)?;
    if exact && ext_port == 0 {
        return Err(716);
    }
    let proto = req.arg("NewProtocol").and_then(Proto::parse).ok_or(402u16)?;
    let int_port: u16 = req.arg("NewInternalPort").and_then(|v| v.parse().ok()).ok_or(402u16)?;
    if int_port == 0 {
        return Err(if v2 { 732 } else { 402 });
    }
    // secure mode: only the requester itself (an empty client means the requester)
    let client = match req.arg("NewInternalClient").map(str::trim) {
        None | Some("") => c.client,
        Some(v) => v.parse::<Ipv4Addr>().map_err(|_| 402u16)?,
    };
    if client != c.client {
        return Err(if v2 { 606 } else { 718 });
    }
    let enabled = boolean(req.arg("NewEnabled"))?;
    let lease: u32 = match req.arg("NewLeaseDuration").map(str::trim) {
        None | Some("") => 0,
        Some(v) => v.parse().map_err(|_| 402u16)?,
    };
    // v1: 0 asks for a permanent mapping; v2: 0 means the maximum. Either way: our cap.
    let lease = if lease == 0 { if v2 { V2_MAX_LEASE } else { u32::MAX } } else { lease };
    let w = Want {
        client,
        proto,
        int_port,
        ext_port,
        exact,
        lease,
        description: req.arg("NewPortMappingDescription").unwrap_or("").to_string(),
        enabled,
        source: Source::Upnp,
        nonce: None,
        prefer_failure: false,
    };
    match s.add(c.now, &w) {
        Ok(_) if exact => Ok(Vec::new()),
        Ok(g) => Ok(vec![("NewReservedPort", g.ext_port.to_string())]),
        Err(Refusal::Conflict) => Err(718),
        Err(Refusal::NotAuthorized(_) | Refusal::NonceMismatch) => Err(if v2 { 606 } else { 718 }),
        Err(Refusal::NoResources(_)) => Err(if v2 { 728 } else { 501 }),
        Err(Refusal::Failure(_)) => Err(501),
    }
}

fn delete(s: &mut Service, req: &Request, c: &Ctx) -> Result<Out, u16> {
    let (proto, port) = key(req)?;
    if !wildcard(req.arg("NewRemoteHost")) {
        return Err(714);
    }
    match s.delete(proto, port, Some(c.client)) {
        Ok(_) => Ok(Vec::new()),
        Err(DelError::NotFound) => Err(714),
        Err(DelError::NotAuthorized) => Err(606),
        Err(DelError::Failure(_)) => Err(501),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::Limits;
    use crate::mapping::tests::{A, B, service};
    use crate::soap::{self, parse_request};

    fn id(igd: u8) -> Identity {
        Identity::new(igd, "seed", "OSSC Router", "http://10.42.0.1/")
    }

    fn ctx<'a>(id: &'a Identity, client: Ipv4Addr) -> Ctx<'a> {
        Ctx {
            client,
            ext_ip: Some(Ipv4Addr::new(10, 55, 0, 23)),
            now: 1000,
            uptime: 42,
            id,
            link: LinkInfo { up: true, tx_bytes: (1 << 32) + 5, rx_bytes: 7, tx_packets: 1, rx_packets: 2, up_bps: 250_000_000, down_bps: 85_000_000 },
        }
    }

    fn req(svc: &str, action: &str, args: &[(&str, &str)]) -> Request {
        Request { service: svc.into(), action: action.into(), args: args.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() }
    }

    const V1: &str = "urn:schemas-upnp-org:service:WANIPConnection:1";
    const V2: &str = "urn:schemas-upnp-org:service:WANIPConnection:2";

    fn add_args<'a>(ext: &'a str, int: &'a str, client: &'a str, lease: &'a str) -> Vec<(&'static str, &'a str)> {
        vec![
            ("NewRemoteHost", ""),
            ("NewExternalPort", ext),
            ("NewProtocol", "TCP"),
            ("NewInternalPort", int),
            ("NewInternalClient", client),
            ("NewEnabled", "1"),
            ("NewPortMappingDescription", "app"),
            ("NewLeaseDuration", lease),
        ]
    }

    #[test]
    fn every_action_end_to_end_v1() {
        let id = id(1);
        let (mut s, fw) = service(Limits::default());
        let c = ctx(&id, A);
        // the full path from a miniupnpc request body
        let body = soap::tests::miniupnpc_add(5000, 5000, "10.42.0.105", "TCP");
        let r = parse_request(Some(&format!("\"{V1}#AddPortMapping\"")), &body).unwrap();
        assert_eq!(call(&mut s, Svc::IpConn, &r, &c), Ok(vec![]));
        assert_eq!(fw.applied.borrow().last().unwrap(), &vec![(Proto::Tcp, 5000, A, 5000)]);
        assert_eq!(s.table.get(Proto::Tcp, 5000).unwrap().expires, 1000 + 3600, "lease 0 (permanent) capped at 1 h");
        let get = call(&mut s, Svc::IpConn, &req(V1, "GetSpecificPortMappingEntry", &[("NewRemoteHost", ""), ("NewExternalPort", "5000"), ("NewProtocol", "TCP")]), &c).unwrap();
        assert_eq!(get[1], ("NewInternalClient", "10.42.0.105".into()));
        assert_eq!(get[3], ("NewPortMappingDescription", "libminiupnpc".into()));
        assert_eq!(get[4], ("NewLeaseDuration", "3600".into()));
        let generic = call(&mut s, Svc::IpConn, &req(V1, "GetGenericPortMappingEntry", &[("NewPortMappingIndex", "0")]), &c).unwrap();
        assert_eq!((generic[1].1.as_str(), generic[2].1.as_str()), ("5000", "TCP"));
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "GetGenericPortMappingEntry", &[("NewPortMappingIndex", "1")]), &c), Err(713));
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "GetGenericPortMappingEntry", &[("NewPortMappingIndex", "x")]), &c), Err(402));
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "GetExternalIPAddress", &[]), &c).unwrap()[0].1, "10.55.0.23");
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "GetStatusInfo", &[]), &c).unwrap()[0].1, "Connected");
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "GetConnectionTypeInfo", &[]), &c).unwrap()[0].1, "IP_Routed");
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "GetNATRSIPStatus", &[]), &c).unwrap()[1].1, "1");
        let cif = "urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1";
        assert_eq!(call(&mut s, Svc::CommonIf, &req(cif, "GetCommonLinkProperties", &[]), &c).unwrap()[1].1, "250000000");
        assert_eq!(call(&mut s, Svc::CommonIf, &req(cif, "GetTotalBytesSent", &[]), &c).unwrap()[0].1, "5", "ui4 wraps");
        assert_eq!(call(&mut s, Svc::CommonIf, &req(cif, "GetTotalPacketsReceived", &[]), &c).unwrap()[0].1, "2");
        let l3f = "urn:schemas-upnp-org:service:Layer3Forwarding:1";
        assert!(call(&mut s, Svc::L3F, &req(l3f, "GetDefaultConnectionService", &[]), &c).unwrap()[0].1.contains("WANIPConn1"));
        // AddAnyPortMapping is v2 only; actions sent to the wrong control URL are refused
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "AddAnyPortMapping", &add_args("0", "6000", "", "60")), &c), Err(401));
        assert_eq!(call(&mut s, Svc::CommonIf, &req(V1, "GetExternalIPAddress", &[]), &c), Err(401));
        assert_eq!(call(&mut s, Svc::IpConn, &req(V2, "GetExternalIPAddress", &[]), &c), Err(401), "v2 request to a v1 device");
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "ForceTermination", &[]), &c), Err(401));
        // delete: someone else's is refused, then the owner's works, then it is gone
        let del = req(V1, "DeletePortMapping", &[("NewRemoteHost", ""), ("NewExternalPort", "5000"), ("NewProtocol", "TCP")]);
        assert_eq!(call(&mut s, Svc::IpConn, &del, &ctx(&id, B)), Err(606));
        assert_eq!(call(&mut s, Svc::IpConn, &del, &c), Ok(vec![]));
        assert_eq!(call(&mut s, Svc::IpConn, &del, &c), Err(714));
        assert!(fw.applied.borrow().last().unwrap().is_empty());
    }

    #[test]
    fn secure_mode_and_argument_errors() {
        let id1 = id(1);
        let id2 = id(2);
        let (mut s, _) = service(Limits { max_mappings: 1, ..Limits::default() });
        let c = ctx(&id1, A);
        let add = |ext, int, client, lease| req(V1, "AddPortMapping", &add_args(ext, int, client, lease));
        // mapping to another LAN host
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "5000", "10.42.0.106", "0"), &c), Err(718));
        assert_eq!(call(&mut s, Svc::IpConn, &req(V2, "AddPortMapping", &add_args("5000", "5000", "10.42.0.106", "0")), &ctx(&id2, A)), Err(606));
        assert_eq!(s.table.len(), 0);
        // the router's own services and low ports
        assert_eq!(call(&mut s, Svc::IpConn, &add("22", "5000", "", "0"), &c), Err(718));
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "80", "", "0"), &c), Err(718));
        // malformed values
        assert_eq!(call(&mut s, Svc::IpConn, &add("0", "5000", "", "0"), &c), Err(716));
        assert_eq!(call(&mut s, Svc::IpConn, &add("x", "5000", "", "0"), &c), Err(402));
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "0", "", "0"), &c), Err(402));
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "5000", "not-an-ip", "0"), &c), Err(402));
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "5000", "", "-1"), &c), Err(402));
        let mut r = add("5000", "5000", "", "0");
        r.args[0].1 = "203.0.113.5".into();
        assert_eq!(call(&mut s, Svc::IpConn, &r, &c), Err(726));
        let mut r = add("5000", "5000", "", "0");
        r.args[5].1 = "maybe".into();
        assert_eq!(call(&mut s, Svc::IpConn, &r, &c), Err(402));
        let mut r = add("5000", "5000", "", "0");
        r.args[2].1 = "ICMP".into();
        assert_eq!(call(&mut s, Svc::IpConn, &r, &c), Err(402));
        // an empty client means the requester; the limit is then reached
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "5000", "", "60"), &c), Ok(vec![]));
        assert_eq!(s.table.get(Proto::Tcp, 5000).unwrap().client, A);
        assert_eq!(s.table.get(Proto::Tcp, 5000).unwrap().expires, 1000 + 120, "60 s raised to the 120 s minimum");
        assert_eq!(call(&mut s, Svc::IpConn, &add("5001", "5001", "", "60"), &c), Err(501));
        // B cannot take A's external port
        assert_eq!(call(&mut s, Svc::IpConn, &add("5000", "5000", "", "60"), &ctx(&id1, B)), Err(718));
    }

    #[test]
    fn v2_add_any_and_leases() {
        let id = id(2);
        let (mut s, _) = service(Limits::default());
        let c = ctx(&id, A);
        let any = req(V2, "AddAnyPortMapping", &add_args("22", "6000", "10.42.0.105", "0"));
        let out = call(&mut s, Svc::IpConn, &any, &c).unwrap();
        assert_eq!(out, vec![("NewReservedPort", "6000".to_string())], "22 is reserved: the internal port instead");
        assert_eq!(s.table.get(Proto::Tcp, 6000).unwrap().expires, 1000 + 3600, "0 = a week in v2, capped");
        // v1 clients talking to a v2 device still work
        assert_eq!(call(&mut s, Svc::IpConn, &req(V1, "AddPortMapping", &add_args("7000", "7000", "", "100")), &c), Ok(vec![]));
        assert_eq!(call(&mut s, Svc::IpConn, &req(V2, "AddPortMapping", &add_args("7001", "0", "", "100")), &c), Err(732));
        let no_wan = Ctx { ext_ip: None, ..ctx(&id, A) };
        assert_eq!(call(&mut s, Svc::IpConn, &req(V2, "GetExternalIPAddress", &[]), &no_wan).unwrap()[0].1, "");
        assert_eq!(call(&mut s, Svc::IpConn, &req(V2, "GetStatusInfo", &[]), &no_wan).unwrap()[0].1, "Disconnected");
        let l3f = "urn:schemas-upnp-org:service:Layer3Forwarding:1";
        assert_eq!(call(&mut s, Svc::L3F, &req(l3f, "GetDefaultConnectionService", &[]), &c), Err(401), "no L3F in IGD v2");
    }

    #[test]
    fn the_scpds_and_the_dispatcher_agree() {
        // every declared action is dispatched (never 401), for both versions
        for igd in [1u8, 2] {
            let id = id(igd);
            let (mut s, _) = service(Limits::default());
            let c = ctx(&id, A);
            for svc in Svc::all().into_iter().filter(|x| x.present(igd)) {
                for a in desc::actions(svc).iter().filter(|a| desc::has_action(svc, igd, a.name)) {
                    let r = req(&svc.urn(igd), a.name, &[]);
                    assert_ne!(call(&mut s, svc, &r, &c), Err(401), "{svc:?} {} v{igd}", a.name);
                }
            }
        }
    }
}
