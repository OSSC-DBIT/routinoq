//! SOAP 1.1 for UPnP control: the request (SOAPAction header + envelope) and the response and
//! fault bodies. The header is required: browsers cannot send it cross-origin without a CORS
//! preflight (which this server never answers), so a web page cannot drive port mappings.

use crate::xml::{self, Element};

pub const ENV_NS: &str = "http://schemas.xmlsoap.org/soap/envelope/";
pub const MAX_ARGS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// "urn:schemas-upnp-org:service:WANIPConnection:1"
    pub service: String,
    pub action: String,
    pub args: Vec<(String, String)>,
}

impl Request {
    pub fn arg(&self, name: &str) -> Option<&str> {
        self.args.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bad {
    /// UPnP error code for the fault (401 Invalid Action, 402 Invalid Args)
    pub code: u16,
    pub why: String,
}

fn bad(code: u16, why: impl Into<String>) -> Bad {
    Bad { code, why: why.into() }
}

/// `"urn:...:WANIPConnection:1#AddPortMapping"` (quotes optional) -> (service, action).
pub fn parse_soap_action(h: &str) -> Option<(String, String)> {
    let h = h.trim();
    let h = h.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(h).trim();
    let (svc, action) = h.rsplit_once('#')?;
    let ok = |s: &str, max: usize| !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_graphic());
    (ok(svc, 128) && ok(action, 64)).then(|| (svc.to_string(), action.to_string()))
}

/// Resolve the namespace of `prefix` (None = the default namespace) at `path` (outermost first).
fn namespace<'a>(path: &[&'a Element], prefix: Option<&str>) -> Option<&'a str> {
    let key = match prefix {
        Some(p) => format!("xmlns:{p}"),
        None => "xmlns".into(),
    };
    path.iter().rev().find_map(|e| e.attr(&key))
}

pub fn parse_request(soap_action: Option<&str>, body: &str) -> Result<Request, Bad> {
    let (svc, action) = soap_action.and_then(parse_soap_action).ok_or_else(|| bad(401, "missing or malformed SOAPAction header"))?;
    let env = xml::parse(body).map_err(|e| bad(401, e.to_string()))?;
    if env.local() != "Envelope" || namespace(&[&env], env.prefix()) != Some(ENV_NS) {
        return Err(bad(401, "not a SOAP envelope"));
    }
    let body_el = env.elements().find(|e| e.local() == "Body").ok_or_else(|| bad(401, "no SOAP Body"))?;
    let call = body_el.elements().next().ok_or_else(|| bad(401, "empty SOAP Body"))?;
    if call.local() != action {
        return Err(bad(401, format!("SOAPAction says {action}, the body calls {}", call.local())));
    }
    match namespace(&[&env, body_el, call], call.prefix()) {
        Some(ns) if ns == svc => {}
        other => return Err(bad(401, format!("action namespace {other:?} does not match the SOAPAction service {svc}"))),
    }
    let mut args: Vec<(String, String)> = Vec::new();
    for a in call.elements() {
        if a.elements().next().is_some() {
            return Err(bad(402, format!("argument {} has child elements", a.local())));
        }
        if args.iter().any(|(n, _)| n == a.local()) {
            return Err(bad(402, format!("argument {} given twice", a.local())));
        }
        args.push((a.local().to_string(), a.text().trim().to_string()));
        if args.len() > MAX_ARGS {
            return Err(bad(402, "too many arguments"));
        }
    }
    Ok(Request { service: svc, action, args })
}

const HEAD: &str = "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body>";
const TAIL: &str = "</s:Body></s:Envelope>\r\n";

pub fn response(service: &str, action: &str, out: &[(&str, String)]) -> String {
    let mut s = String::from(HEAD);
    s.push_str(&format!("<u:{action}Response xmlns:u=\"{}\">", xml::escape(service)));
    for (n, v) in out {
        s.push_str(&format!("<{n}>{}</{n}>", xml::escape(v)));
    }
    s.push_str(&format!("</u:{action}Response>"));
    s.push_str(TAIL);
    s
}

/// The UPnP error description for a code (UPnP Device Architecture and IGD WANIPConnection).
pub fn error_text(code: u16) -> &'static str {
    match code {
        401 => "Invalid Action",
        402 => "Invalid Args",
        501 => "Action Failed",
        606 => "Action not authorized",
        713 => "SpecifiedArrayIndexInvalid",
        714 => "NoSuchEntryInArray",
        715 => "WildCardNotPermittedInSrcIP",
        716 => "WildCardNotPermittedInExtPort",
        718 => "ConflictInMappingEntry",
        724 => "SamePortValuesRequired",
        725 => "OnlyPermanentLeasesSupported",
        726 => "RemoteHostOnlySupportsWildcard",
        727 => "ExternalPortOnlySupportsWildcard",
        728 => "NoPortMapsAvailable",
        729 => "ConflictWithOtherMechanisms",
        732 => "WildCardNotPermittedInIntPort",
        _ => "Error",
    }
}

pub fn fault(code: u16) -> String {
    let mut s = String::from(HEAD);
    s.push_str(&format!(
        "<s:Fault><faultcode>s:Client</faultcode><faultstring>UPnPError</faultstring><detail>\
         <UPnPError xmlns=\"urn:schemas-upnp-org:control-1-0\"><errorCode>{code}</errorCode>\
         <errorDescription>{}</errorDescription></UPnPError></detail></s:Fault>",
        error_text(code)
    ));
    s.push_str(TAIL);
    s
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const SVC1: &str = "urn:schemas-upnp-org:service:WANIPConnection:1";

    /// What miniupnpc's simpleUPnPcommand() sends (minisoap.c / upnpcommands.c): a one-line
    /// envelope, prefix "s", the action in namespace "u", every argument present.
    pub fn miniupnpc_add(ext: u16, int: u16, client: &str, proto: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\
             <s:Body><u:AddPortMapping xmlns:u=\"{SVC1}\"><NewRemoteHost></NewRemoteHost><NewExternalPort>{ext}</NewExternalPort>\
             <NewProtocol>{proto}</NewProtocol><NewInternalPort>{int}</NewInternalPort><NewInternalClient>{client}</NewInternalClient>\
             <NewEnabled>1</NewEnabled><NewPortMappingDescription>libminiupnpc</NewPortMappingDescription><NewLeaseDuration>0</NewLeaseDuration>\
             </u:AddPortMapping></s:Body></s:Envelope>\r\n"
        )
    }

    // Synthetic, but in the shapes seen from Windows' NAT traversal (SOAP-ENV prefix, "m"
    // namespace, pretty-printed, self-closing empty arguments) and from console/libupnp-style
    // stacks (encoding declaration, xsi type attributes, a SOAP Header).
    const WINDOWS_STYLE: &str = "<?xml version=\"1.0\"?>\r\n<SOAP-ENV:Envelope xmlns:SOAP-ENV=\"http://schemas.xmlsoap.org/soap/envelope/\" SOAP-ENV:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\">\r\n\
        <SOAP-ENV:Body>\r\n  <m:GetSpecificPortMappingEntry xmlns:m=\"urn:schemas-upnp-org:service:WANIPConnection:1\">\r\n\
        \x20   <NewRemoteHost/>\r\n    <NewExternalPort>3074</NewExternalPort>\r\n    <NewProtocol>UDP</NewProtocol>\r\n\
        \x20 </m:GetSpecificPortMappingEntry>\r\n</SOAP-ENV:Body>\r\n</SOAP-ENV:Envelope>\r\n";
    const LIBUPNP_STYLE: &str = "<?xml version=\"1.0\" encoding=\"utf-8\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">\
        <s:Header/><s:Body><u:AddAnyPortMapping xmlns:u=\"urn:schemas-upnp-org:service:WANIPConnection:2\">\
        <NewRemoteHost xsi:type=\"string\"></NewRemoteHost><NewExternalPort xsi:type=\"ui2\"> 3478 </NewExternalPort>\
        <NewProtocol>udp</NewProtocol><NewInternalPort>3478</NewInternalPort><NewInternalClient>10.42.0.105</NewInternalClient>\
        <NewEnabled>true</NewEnabled><NewPortMappingDescription>Game &amp; Voice</NewPortMappingDescription><NewLeaseDuration>3600</NewLeaseDuration>\
        </u:AddAnyPortMapping></s:Body></s:Envelope>";

    #[test]
    fn real_world_request_shapes() {
        let r = parse_request(Some(&format!("\"{SVC1}#AddPortMapping\"")), &miniupnpc_add(5000, 5000, "10.42.0.105", "TCP")).unwrap();
        assert_eq!((r.service.as_str(), r.action.as_str()), (SVC1, "AddPortMapping"));
        assert_eq!(r.args.len(), 8);
        assert_eq!(r.arg("NewRemoteHost"), Some(""));
        assert_eq!(r.arg("NewPortMappingDescription"), Some("libminiupnpc"));
        let w = parse_request(Some(&format!("{SVC1}#GetSpecificPortMappingEntry")), WINDOWS_STYLE).unwrap();
        assert_eq!(w.args, vec![("NewRemoteHost".into(), String::new()), ("NewExternalPort".into(), "3074".into()), ("NewProtocol".into(), "UDP".into())]);
        let l = parse_request(Some("\"urn:schemas-upnp-org:service:WANIPConnection:2#AddAnyPortMapping\""), LIBUPNP_STYLE).unwrap();
        assert_eq!(l.arg("NewExternalPort"), Some("3478"), "trimmed");
        assert_eq!(l.arg("NewPortMappingDescription"), Some("Game & Voice"));
    }

    #[test]
    fn refuses_mismatches_and_missing_header() {
        let body = miniupnpc_add(5000, 5000, "10.42.0.105", "TCP");
        assert_eq!(parse_request(None, &body).unwrap_err().code, 401, "no SOAPAction: a browser form post");
        assert_eq!(parse_request(Some("garbage"), &body).unwrap_err().code, 401);
        assert!(parse_request(Some(&format!("{SVC1}#DeletePortMapping")), &body).unwrap_err().why.contains("body calls AddPortMapping"));
        let wrong_ns = body.replace(SVC1, "urn:evil");
        assert!(parse_request(Some(&format!("{SVC1}#AddPortMapping")), &wrong_ns).is_err());
        let not_soap = body.replace("http://schemas.xmlsoap.org/soap/envelope/", "urn:other");
        assert!(parse_request(Some(&format!("{SVC1}#AddPortMapping")), &not_soap).is_err());
        let twice = body.replace("<NewEnabled>1</NewEnabled>", "<NewEnabled>1</NewEnabled><NewEnabled>0</NewEnabled>");
        assert_eq!(parse_request(Some(&format!("{SVC1}#AddPortMapping")), &twice).unwrap_err().code, 402);
        let nested = body.replace("<NewEnabled>1</NewEnabled>", "<NewEnabled><x/></NewEnabled>");
        assert_eq!(parse_request(Some(&format!("{SVC1}#AddPortMapping")), &nested).unwrap_err().code, 402);
        let doctype = format!("<!DOCTYPE s [<!ENTITY x \"y\">]>{body}");
        assert_eq!(parse_request(Some(&format!("{SVC1}#AddPortMapping")), &doctype).unwrap_err().code, 401);
    }

    #[test]
    fn responses_and_faults_parse_back() {
        let r = response(SVC1, "GetExternalIPAddress", &[("NewExternalIPAddress", "10.55.0.23".into())]);
        let e = xml::parse(&r).unwrap();
        let body = e.elements().next().unwrap();
        let resp = body.elements().next().unwrap();
        assert_eq!(resp.name, "u:GetExternalIPAddressResponse");
        assert_eq!(resp.attr("xmlns:u"), Some(SVC1));
        assert_eq!(resp.elements().next().unwrap().text(), "10.55.0.23");
        let d = response(SVC1, "X", &[("NewPortMappingDescription", "<script>&".into())]);
        assert!(d.contains("&lt;script&gt;&amp;"));
        let f = fault(718);
        assert!(f.contains("<errorCode>718</errorCode><errorDescription>ConflictInMappingEntry</errorDescription>"));
        assert!(xml::parse(&f).is_ok());
        assert_eq!(parse_soap_action(" \"a:b#C\" "), Some(("a:b".into(), "C".into())));
        assert_eq!(parse_soap_action("a b#C"), None);
    }
}
