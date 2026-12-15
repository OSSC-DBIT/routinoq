//! The UPnP device tree (InternetGatewayDevice -> WANDevice -> WANConnectionDevice), its
//! description document (rootDesc.xml), the service descriptions (SCPDs) generated from the same
//! action tables the dispatcher uses, and the SSDP notification types / USNs of every device and
//! service. IGD v1 (the default: the widest client support) or v2.
//!
//! No GENA eventing: every state variable is declared sendEvents="no" and eventSubURL is empty,
//! as UPnP Device Architecture 1.0 asks for services without evented variables.

use crate::xml::escape;

pub const DESC_PATH: &str = "/rootDesc.xml";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Svc {
    IpConn,
    CommonIf,
    L3F,
}

impl Svc {
    pub fn all() -> [Svc; 3] {
        [Svc::IpConn, Svc::CommonIf, Svc::L3F]
    }
    pub fn base(self) -> &'static str {
        match self {
            Svc::IpConn => "urn:schemas-upnp-org:service:WANIPConnection:",
            Svc::CommonIf => "urn:schemas-upnp-org:service:WANCommonInterfaceConfig:",
            Svc::L3F => "urn:schemas-upnp-org:service:Layer3Forwarding:",
        }
    }
    /// Our version of this service for IGD `igd`.
    pub fn version(self, igd: u8) -> u8 {
        match self {
            Svc::IpConn => igd,
            Svc::CommonIf | Svc::L3F => 1,
        }
    }
    /// Layer3Forwarding is part of IGD v1 only.
    pub fn present(self, igd: u8) -> bool {
        self != Svc::L3F || igd == 1
    }
    pub fn urn(self, igd: u8) -> String {
        format!("{}{}", self.base(), self.version(igd))
    }
    pub fn service_id(self) -> &'static str {
        match self {
            Svc::IpConn => "urn:upnp-org:serviceId:WANIPConn1",
            Svc::CommonIf => "urn:upnp-org:serviceId:WANCommonIFC1",
            Svc::L3F => "urn:upnp-org:serviceId:L3Forwarding1",
        }
    }
    pub fn scpd_path(self) -> &'static str {
        match self {
            Svc::IpConn => "/WANIPCn.xml",
            Svc::CommonIf => "/WANCfg.xml",
            Svc::L3F => "/L3F.xml",
        }
    }
    pub fn control_path(self) -> &'static str {
        match self {
            Svc::IpConn => "/ctl/IPConn",
            Svc::CommonIf => "/ctl/CmnIfCfg",
            Svc::L3F => "/ctl/L3F",
        }
    }
    pub fn by_control(path: &str) -> Option<Svc> {
        Svc::all().into_iter().find(|s| s.control_path() == path)
    }
    pub fn by_scpd(path: &str) -> Option<Svc> {
        Svc::all().into_iter().find(|s| s.scpd_path() == path)
    }
    /// Does a request for service type `urn` address this service? Versions up to ours.
    pub fn accepts(self, urn: &str, igd: u8) -> bool {
        urn.strip_prefix(self.base()).and_then(|v| v.parse::<u8>().ok()).is_some_and(|v| v >= 1 && v <= self.version(igd))
    }
}

/// (name, direction is "in", related state variable)
pub type Arg = (&'static str, bool, &'static str);

pub struct Action {
    pub name: &'static str,
    pub args: &'static [Arg],
    pub v2_only: bool,
}

const ADD_ARGS: &[Arg] = &[
    ("NewRemoteHost", true, "RemoteHost"),
    ("NewExternalPort", true, "ExternalPort"),
    ("NewProtocol", true, "PortMappingProtocol"),
    ("NewInternalPort", true, "InternalPort"),
    ("NewInternalClient", true, "InternalClient"),
    ("NewEnabled", true, "PortMappingEnabled"),
    ("NewPortMappingDescription", true, "PortMappingDescription"),
    ("NewLeaseDuration", true, "PortMappingLeaseDuration"),
];
const ADD_ANY_ARGS: &[Arg] = &[
    ("NewRemoteHost", true, "RemoteHost"),
    ("NewExternalPort", true, "ExternalPort"),
    ("NewProtocol", true, "PortMappingProtocol"),
    ("NewInternalPort", true, "InternalPort"),
    ("NewInternalClient", true, "InternalClient"),
    ("NewEnabled", true, "PortMappingEnabled"),
    ("NewPortMappingDescription", true, "PortMappingDescription"),
    ("NewLeaseDuration", true, "PortMappingLeaseDuration"),
    ("NewReservedPort", false, "ExternalPort"),
];

pub const IPCONN_ACTIONS: &[Action] = &[
    Action { name: "GetConnectionTypeInfo", args: &[("NewConnectionType", false, "ConnectionType"), ("NewPossibleConnectionTypes", false, "PossibleConnectionTypes")], v2_only: false },
    Action {
        name: "GetStatusInfo",
        args: &[("NewConnectionStatus", false, "ConnectionStatus"), ("NewLastConnectionError", false, "LastConnectionError"), ("NewUptime", false, "Uptime")],
        v2_only: false,
    },
    Action { name: "GetNATRSIPStatus", args: &[("NewRSIPAvailable", false, "RSIPAvailable"), ("NewNATEnabled", false, "NATEnabled")], v2_only: false },
    Action {
        name: "GetGenericPortMappingEntry",
        args: &[
            ("NewPortMappingIndex", true, "PortMappingNumberOfEntries"),
            ("NewRemoteHost", false, "RemoteHost"),
            ("NewExternalPort", false, "ExternalPort"),
            ("NewProtocol", false, "PortMappingProtocol"),
            ("NewInternalPort", false, "InternalPort"),
            ("NewInternalClient", false, "InternalClient"),
            ("NewEnabled", false, "PortMappingEnabled"),
            ("NewPortMappingDescription", false, "PortMappingDescription"),
            ("NewLeaseDuration", false, "PortMappingLeaseDuration"),
        ],
        v2_only: false,
    },
    Action {
        name: "GetSpecificPortMappingEntry",
        args: &[
            ("NewRemoteHost", true, "RemoteHost"),
            ("NewExternalPort", true, "ExternalPort"),
            ("NewProtocol", true, "PortMappingProtocol"),
            ("NewInternalPort", false, "InternalPort"),
            ("NewInternalClient", false, "InternalClient"),
            ("NewEnabled", false, "PortMappingEnabled"),
            ("NewPortMappingDescription", false, "PortMappingDescription"),
            ("NewLeaseDuration", false, "PortMappingLeaseDuration"),
        ],
        v2_only: false,
    },
    Action { name: "AddPortMapping", args: ADD_ARGS, v2_only: false },
    Action { name: "AddAnyPortMapping", args: ADD_ANY_ARGS, v2_only: true },
    Action {
        name: "DeletePortMapping",
        args: &[("NewRemoteHost", true, "RemoteHost"), ("NewExternalPort", true, "ExternalPort"), ("NewProtocol", true, "PortMappingProtocol")],
        v2_only: false,
    },
    Action { name: "GetExternalIPAddress", args: &[("NewExternalIPAddress", false, "ExternalIPAddress")], v2_only: false },
];

pub const COMMONIF_ACTIONS: &[Action] = &[
    Action {
        name: "GetCommonLinkProperties",
        args: &[
            ("NewWANAccessType", false, "WANAccessType"),
            ("NewLayer1UpstreamMaxBitRate", false, "Layer1UpstreamMaxBitRate"),
            ("NewLayer1DownstreamMaxBitRate", false, "Layer1DownstreamMaxBitRate"),
            ("NewPhysicalLinkStatus", false, "PhysicalLinkStatus"),
        ],
        v2_only: false,
    },
    Action { name: "GetTotalBytesSent", args: &[("NewTotalBytesSent", false, "TotalBytesSent")], v2_only: false },
    Action { name: "GetTotalBytesReceived", args: &[("NewTotalBytesReceived", false, "TotalBytesReceived")], v2_only: false },
    Action { name: "GetTotalPacketsSent", args: &[("NewTotalPacketsSent", false, "TotalPacketsSent")], v2_only: false },
    Action { name: "GetTotalPacketsReceived", args: &[("NewTotalPacketsReceived", false, "TotalPacketsReceived")], v2_only: false },
];

pub const L3F_ACTIONS: &[Action] =
    &[Action { name: "GetDefaultConnectionService", args: &[("NewDefaultConnectionService", false, "DefaultConnectionService")], v2_only: false }];

/// (state variable, data type, allowed values)
type Var = (&'static str, &'static str, &'static [&'static str]);

const IPCONN_VARS: &[Var] = &[
    ("ConnectionType", "string", &[]),
    ("PossibleConnectionTypes", "string", &["Unconfigured", "IP_Routed", "IP_Bridged"]),
    ("ConnectionStatus", "string", &["Unconfigured", "Connecting", "Connected", "PendingDisconnect", "Disconnecting", "Disconnected"]),
    ("Uptime", "ui4", &[]),
    ("LastConnectionError", "string", &["ERROR_NONE"]),
    ("RSIPAvailable", "boolean", &[]),
    ("NATEnabled", "boolean", &[]),
    ("ExternalIPAddress", "string", &[]),
    ("PortMappingNumberOfEntries", "ui2", &[]),
    ("PortMappingEnabled", "boolean", &[]),
    ("PortMappingLeaseDuration", "ui4", &[]),
    ("RemoteHost", "string", &[]),
    ("ExternalPort", "ui2", &[]),
    ("InternalPort", "ui2", &[]),
    ("PortMappingProtocol", "string", &["TCP", "UDP"]),
    ("InternalClient", "string", &[]),
    ("PortMappingDescription", "string", &[]),
];

const COMMONIF_VARS: &[Var] = &[
    ("WANAccessType", "string", &["DSL", "POTS", "Cable", "Ethernet"]),
    ("Layer1UpstreamMaxBitRate", "ui4", &[]),
    ("Layer1DownstreamMaxBitRate", "ui4", &[]),
    ("PhysicalLinkStatus", "string", &["Up", "Down"]),
    ("TotalBytesSent", "ui4", &[]),
    ("TotalBytesReceived", "ui4", &[]),
    ("TotalPacketsSent", "ui4", &[]),
    ("TotalPacketsReceived", "ui4", &[]),
];

const L3F_VARS: &[Var] = &[("DefaultConnectionService", "string", &[])];

pub fn actions(s: Svc) -> &'static [Action] {
    match s {
        Svc::IpConn => IPCONN_ACTIONS,
        Svc::CommonIf => COMMONIF_ACTIONS,
        Svc::L3F => L3F_ACTIONS,
    }
}

fn vars(s: Svc) -> &'static [Var] {
    match s {
        Svc::IpConn => IPCONN_VARS,
        Svc::CommonIf => COMMONIF_VARS,
        Svc::L3F => L3F_VARS,
    }
}

/// Is `action` part of service `s` in IGD version `igd`?
pub fn has_action(s: Svc, igd: u8, action: &str) -> bool {
    s.present(igd) && actions(s).iter().any(|a| a.name == action && (!a.v2_only || igd >= 2))
}

pub fn scpd(s: Svc, igd: u8) -> String {
    let mut x = String::from("<?xml version=\"1.0\"?>\r\n<scpd xmlns=\"urn:schemas-upnp-org:service-1-0\"><specVersion><major>1</major><minor>0</minor></specVersion><actionList>");
    for a in actions(s).iter().filter(|a| !a.v2_only || igd >= 2) {
        x.push_str(&format!("<action><name>{}</name><argumentList>", a.name));
        for (n, input, v) in a.args {
            x.push_str(&format!(
                "<argument><name>{n}</name><direction>{}</direction><relatedStateVariable>{v}</relatedStateVariable></argument>",
                if *input { "in" } else { "out" }
            ));
        }
        x.push_str("</argumentList></action>");
    }
    x.push_str("</actionList><serviceStateTable>");
    for (n, t, allowed) in vars(s) {
        x.push_str(&format!("<stateVariable sendEvents=\"no\"><name>{n}</name><dataType>{t}</dataType>"));
        if !allowed.is_empty() {
            x.push_str("<allowedValueList>");
            for v in *allowed {
                x.push_str(&format!("<allowedValue>{v}</allowedValue>"));
            }
            x.push_str("</allowedValueList>");
        }
        x.push_str("</stateVariable>");
    }
    x.push_str("</serviceStateTable></scpd>\r\n");
    x
}

/// The device's identity: its UUIDs (stable, derived from /etc/machine-id or the config) and names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub igd: u8,
    pub root_uuid: String,
    pub wan_uuid: String,
    pub conn_uuid: String,
    pub friendly_name: String,
    pub presentation_url: String,
}

/// A UUID-formatted string from 16 bytes.
fn uuid_of(b: &[u8; 16]) -> String {
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// FNV-1a 128-bit-ish expansion of `seed` into three stable, distinct UUIDs (version 5-like bits).
pub fn uuids(seed: &str) -> [String; 3] {
    let mut out = [String::new(), String::new(), String::new()];
    for (i, slot) in out.iter_mut().enumerate() {
        let mut b = [0u8; 16];
        for (half, chunk) in b.chunks_mut(8).enumerate() {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ ((i as u64) << 8 | half as u64);
            for byte in seed.bytes().chain("upnpd".bytes()) {
                h ^= u64::from(byte);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
            chunk.copy_from_slice(&h.to_be_bytes());
        }
        b[6] = (b[6] & 0x0f) | 0x50;
        b[8] = (b[8] & 0x3f) | 0x80;
        *slot = uuid_of(&b);
    }
    out
}

impl Identity {
    pub fn new(igd: u8, seed: &str, friendly_name: &str, presentation_url: &str) -> Identity {
        let [root_uuid, wan_uuid, conn_uuid] = uuids(seed);
        Identity { igd, root_uuid, wan_uuid, conn_uuid, friendly_name: friendly_name.into(), presentation_url: presentation_url.into() }
    }

    pub fn device_type(&self, which: usize) -> String {
        let name = ["InternetGatewayDevice", "WANDevice", "WANConnectionDevice"][which];
        format!("urn:schemas-upnp-org:device:{name}:{}", self.igd)
    }

    fn uuid(&self, which: usize) -> &str {
        [&self.root_uuid, &self.wan_uuid, &self.conn_uuid][which]
    }

    /// Every (NT, USN) pair announced over SSDP, root device first.
    pub fn notifications(&self) -> Vec<(String, String)> {
        let mut v = vec![("upnp:rootdevice".to_string(), format!("uuid:{}::upnp:rootdevice", self.root_uuid))];
        for d in 0..3 {
            let u = format!("uuid:{}", self.uuid(d));
            v.push((u.clone(), u.clone()));
            let t = self.device_type(d);
            v.push((t.clone(), format!("{u}::{t}")));
        }
        for s in Svc::all().into_iter().filter(|s| s.present(self.igd)) {
            let owner = match s {
                Svc::L3F => 0,
                Svc::CommonIf => 1,
                Svc::IpConn => 2,
            };
            let t = s.urn(self.igd);
            v.push((t.clone(), format!("uuid:{}::{t}", self.uuid(owner))));
        }
        v
    }

    /// The (ST, USN) answers to an M-SEARCH for `st`: an exact match, a lower version of one of
    /// our types (answered with the requested ST, as UPnP 1.1 asks), or everything for ssdp:all.
    pub fn search(&self, st: &str) -> Vec<(String, String)> {
        let all = self.notifications();
        if st == "ssdp:all" {
            return all;
        }
        for (nt, usn) in &all {
            if nt == st {
                return vec![(nt.clone(), usn.clone())];
            }
            // "urn:...:Type:2" also answers a search for "urn:...:Type:1"
            if let (Some((nb, nv)), Some((sb, sv))) = (nt.rsplit_once(':'), st.rsplit_once(':')) {
                if nt.starts_with("urn:") && nb == sb {
                    if let (Ok(nv), Ok(sv)) = (nv.parse::<u8>(), sv.parse::<u8>()) {
                        if sv >= 1 && sv <= nv {
                            let usn = usn.replace(nt.as_str(), st);
                            return vec![(st.to_string(), usn)];
                        }
                    }
                }
            }
        }
        Vec::new()
    }

    fn service_xml(&self, s: Svc) -> String {
        format!(
            "<service><serviceType>{}</serviceType><serviceId>{}</serviceId><SCPDURL>{}</SCPDURL><controlURL>{}</controlURL><eventSubURL></eventSubURL></service>",
            s.urn(self.igd),
            s.service_id(),
            s.scpd_path(),
            s.control_path()
        )
    }

    fn device_head(&self, which: usize, name: &str) -> String {
        format!(
            "<deviceType>{}</deviceType><friendlyName>{}</friendlyName><manufacturer>rustino</manufacturer>\
             <modelDescription>OSSC router (Rust userspace)</modelDescription>\
             <modelName>upnpd</modelName><modelNumber>{}</modelNumber><UDN>uuid:{}</UDN>",
            self.device_type(which),
            escape(name),
            env!("CARGO_PKG_VERSION"),
            self.uuid(which)
        )
    }

    /// rootDesc.xml
    pub fn description(&self) -> String {
        let mut x = String::from("<?xml version=\"1.0\"?>\r\n<root xmlns=\"urn:schemas-upnp-org:device-1-0\"><specVersion><major>1</major><minor>");
        x.push_str(if self.igd >= 2 { "1" } else { "0" });
        x.push_str("</minor></specVersion><device>");
        x.push_str(&self.device_head(0, &self.friendly_name));
        x.push_str("<serviceList>");
        if Svc::L3F.present(self.igd) {
            x.push_str(&self.service_xml(Svc::L3F));
        }
        x.push_str("</serviceList><deviceList><device>");
        x.push_str(&self.device_head(1, "WANDevice"));
        x.push_str("<serviceList>");
        x.push_str(&self.service_xml(Svc::CommonIf));
        x.push_str("</serviceList><deviceList><device>");
        x.push_str(&self.device_head(2, "WANConnectionDevice"));
        x.push_str("<serviceList>");
        x.push_str(&self.service_xml(Svc::IpConn));
        x.push_str("</serviceList></device></deviceList></device></deviceList>");
        x.push_str(&format!("<presentationURL>{}</presentationURL></device></root>\r\n", escape(&self.presentation_url)));
        x
    }

    /// Layer3Forwarding's answer: the WANIPConnection service of the connection device.
    pub fn default_connection_service(&self) -> String {
        format!("uuid:{}:{},{}", self.conn_uuid, self.device_type(2), Svc::IpConn.service_id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::{self, Element};

    fn find<'a>(e: &'a Element, local: &str, out: &mut Vec<&'a Element>) {
        for c in e.elements() {
            if c.local() == local {
                out.push(c);
            }
            find(c, local, out);
        }
    }

    fn texts(e: &Element, local: &str) -> Vec<String> {
        let mut v = Vec::new();
        find(e, local, &mut v);
        v.into_iter().map(Element::text).collect()
    }

    #[test]
    fn description_matches_ssdp_and_scpds() {
        for igd in [1u8, 2] {
            let id = Identity::new(igd, "0123456789abcdef", "OSSC Router <lab>", "http://10.42.0.1/");
            let d = xml::parse_limited(&id.description(), 64 * 1024, 4096).unwrap();
            let udns = texts(&d, "UDN");
            assert_eq!(udns, vec![format!("uuid:{}", id.root_uuid), format!("uuid:{}", id.wan_uuid), format!("uuid:{}", id.conn_uuid)]);
            assert_eq!(texts(&d, "friendlyName")[0], "OSSC Router <lab>", "escaped in the XML, intact after parsing");
            // every service type, device type and UDN in the description is announced, and nothing else
            let mut described: Vec<String> = texts(&d, "serviceType");
            described.extend(texts(&d, "deviceType"));
            described.extend(udns);
            described.push("upnp:rootdevice".into());
            let mut announced: Vec<String> = id.notifications().into_iter().map(|(nt, _)| nt).collect();
            described.sort();
            announced.sort();
            assert_eq!(described, announced, "IGD v{igd}");
            // every SCPD and control URL in the description is one the server serves
            for p in texts(&d, "SCPDURL") {
                assert!(Svc::by_scpd(&p).is_some(), "{p}");
            }
            for p in texts(&d, "controlURL") {
                assert!(Svc::by_control(&p).is_some(), "{p}");
            }
            assert!(texts(&d, "eventSubURL").iter().all(String::is_empty));
            assert_eq!(texts(&d, "serviceType").contains(&"urn:schemas-upnp-org:service:Layer3Forwarding:1".to_string()), igd == 1);
            // each SCPD declares exactly the actions the dispatcher accepts, with known variables
            for s in Svc::all().into_iter().filter(|s| s.present(igd)) {
                let sc = xml::parse_limited(&scpd(s, igd), 64 * 1024, 4096).unwrap();
                let names = texts(&sc, "name");
                let declared_actions: Vec<&str> = actions(s).iter().filter(|a| has_action(s, igd, a.name)).map(|a| a.name).collect();
                for a in &declared_actions {
                    assert!(names.contains(&a.to_string()));
                }
                assert_eq!(names.contains(&"AddAnyPortMapping".to_string()), igd >= 2 && s == Svc::IpConn);
                let vars_declared = texts(&sc, "relatedStateVariable");
                let mut sv = Vec::new();
                find(&sc, "stateVariable", &mut sv);
                let var_names: Vec<String> = sv.iter().map(|v| v.elements().next().unwrap().text()).collect();
                for v in vars_declared {
                    assert!(var_names.contains(&v), "{v} is declared in the state table of {s:?}");
                }
                assert!(sv.iter().all(|v| v.attr("sendEvents") == Some("no")));
            }
        }
    }

    #[test]
    fn ssdp_search_targets() {
        let id = Identity::new(2, "seed", "x", "http://10.42.0.1/");
        assert_eq!(id.search("ssdp:all").len(), 9, "rootdevice + 3 uuids + 3 device types + 2 services (no L3F in v2)");
        assert_eq!(id.search("upnp:rootdevice"), vec![("upnp:rootdevice".into(), format!("uuid:{}::upnp:rootdevice", id.root_uuid))]);
        let st1 = "urn:schemas-upnp-org:device:InternetGatewayDevice:1";
        assert_eq!(id.search(st1), vec![(st1.into(), format!("uuid:{}::{st1}", id.root_uuid))], "a v1 search finds the v2 device");
        let conn = "urn:schemas-upnp-org:service:WANIPConnection:2";
        assert_eq!(id.search(conn)[0].1, format!("uuid:{}::{conn}", id.conn_uuid));
        assert!(id.search("urn:schemas-upnp-org:service:WANIPConnection:3").is_empty());
        assert!(id.search("urn:schemas-upnp-org:device:MediaServer:1").is_empty());
        assert_eq!(id.search(&format!("uuid:{}", id.wan_uuid)).len(), 1);
        let v1 = Identity::new(1, "seed", "x", "");
        assert!(v1.search("urn:schemas-upnp-org:service:WANIPConnection:2").is_empty());
        assert_eq!(v1.search("ssdp:all").len(), 10);
        assert!(v1.default_connection_service().ends_with(":WANConnectionDevice:1,urn:upnp-org:serviceId:WANIPConn1"));
    }

    #[test]
    fn services_and_uuids() {
        assert!(Svc::IpConn.accepts("urn:schemas-upnp-org:service:WANIPConnection:1", 2));
        assert!(Svc::IpConn.accepts("urn:schemas-upnp-org:service:WANIPConnection:2", 2));
        assert!(!Svc::IpConn.accepts("urn:schemas-upnp-org:service:WANIPConnection:2", 1));
        assert!(!Svc::IpConn.accepts("urn:schemas-upnp-org:service:WANPPPConnection:1", 2));
        assert!(Svc::CommonIf.accepts("urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1", 2));
        let [a, b, c] = uuids("machine");
        assert!(a != b && b != c && a.len() == 36 && &a[14..15] == "5");
        assert_eq!(uuids("machine")[0], a, "stable");
        assert_ne!(uuids("other")[0], a);
        assert!(has_action(Svc::IpConn, 1, "AddPortMapping") && !has_action(Svc::IpConn, 1, "AddAnyPortMapping"));
        assert!(!has_action(Svc::L3F, 2, "GetDefaultConnectionService"));
    }
}
