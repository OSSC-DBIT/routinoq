//! upnpd's own nftables table, `table ip rustino_upnp`: a prerouting DNAT chain on the active WAN
//! interface and one verdict map per protocol (external port -> LAN address . port). rfw's tables
//! are never touched. Every change rewrites this table in one nft transaction (create, delete,
//! define), so a refused ruleset leaves the previous one in place.
//!
//! Why the nft binary and not nf_tables netlink: a ruleset is a batch of NFT_MSG_NEWTABLE/
//! NEWCHAIN/NEWSET/NEWSETELEM/NEWRULE messages whose rules are register-machine expression lists
//! (meta iifname + cmp, payload load, lookup into the map, nat with two registers); getting those
//! byte-exact without a kernel to test against is far riskier than generating the text nft
//! itself parses and checks. rfw uses the same binary the same way, mappings change a few times an
//! hour at most, and the text is built only from typed values (Ipv4Addr, u16, a validated
//! interface name): no description or other client string ever reaches it. No shell: the text
//! goes to `nft -f -` on stdin.
//!
//! The chain has priority -90 (dstnat + 10): rfw's own port forwards (priority dstnat) set up
//! their NAT first and win on a clash; the kernel skips later NAT chains once a connection is NATed.

use crate::mapping::{Firewall, Mapping, Proto};
use std::io::Write;
use std::process::{Command, Stdio};

pub const TABLE: &str = "rustino_upnp";
pub const NFT: &str = "/usr/sbin/nft";

/// The full transaction for `active` mappings on WAN interface `wan` (None: remove the table).
pub fn ruleset(wan: Option<&str>, active: &[Mapping]) -> String {
    let mut s = format!("# upnpd: generated; mappings come and go with their leases\ntable ip {TABLE}\ndelete table ip {TABLE}\n");
    let Some(wan) = wan else { return s };
    debug_assert!(crate::config::valid_ifname(wan));
    s.push_str(&format!("table ip {TABLE} {{\n"));
    for proto in [Proto::Tcp, Proto::Udp] {
        let p = proto.name().to_ascii_lowercase();
        s.push_str(&format!("\tmap {p}_fwd {{\n\t\ttype inet_service : ipv4_addr . inet_service\n"));
        let elems: Vec<String> = active.iter().filter(|m| m.proto == proto && m.enabled).map(|m| format!("{} : {} . {}", m.ext_port, m.client, m.int_port)).collect();
        if !elems.is_empty() {
            s.push_str(&format!("\t\telements = {{ {} }}\n", elems.join(", ")));
        }
        s.push_str("\t}\n\n");
    }
    s.push_str("\tchain prerouting {\n\t\ttype nat hook prerouting priority -90; policy accept;\n");
    for proto in ["tcp", "udp"] {
        s.push_str(&format!("\t\tiifname \"{wan}\" dnat ip to {proto} dport map @{proto}_fwd\n"));
    }
    s.push_str("\t}\n}\n");
    s
}

/// Only removes the table (stop, disabled).
pub fn remove_text() -> String {
    ruleset(None, &[])
}

pub fn run(nft: &str, text: &str) -> Result<(), String> {
    let mut child = Command::new(nft)
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {nft}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // a write error shows up as nft's own failure below
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| format!("{nft}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let e = String::from_utf8_lossy(&out.stderr);
        Err(format!("nft: {}", e.trim().lines().take(3).collect::<Vec<_>>().join(" | ")))
    }
}

/// The real firewall: nft with the current WAN interface. Keeps the last text it applied (written
/// to /run/upnpd/upnp.nft for debugging by the daemon).
pub struct Nft {
    pub nft: String,
    pub wan: Option<String>,
    pub last: String,
}

impl Firewall for Nft {
    fn apply(&mut self, active: &[Mapping]) -> Result<(), String> {
        let text = ruleset(self.wan.as_deref(), active);
        run(&self.nft, &text)?;
        self.last = text;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::Source;
    use std::net::Ipv4Addr;

    fn m(proto: Proto, ext: u16, client: [u8; 4], int: u16, enabled: bool) -> Mapping {
        Mapping {
            proto,
            ext_port: ext,
            client: Ipv4Addr::from(client),
            int_port: int,
            description: "x\"; flush ruleset; \"".into(),
            enabled,
            expires: 0,
            source: Source::Upnp,
            nonce: None,
        }
    }

    #[test]
    fn golden_ruleset() {
        let active = [m(Proto::Tcp, 8080, [10, 42, 0, 105], 80, true), m(Proto::Tcp, 5000, [10, 42, 0, 106], 5000, true), m(Proto::Udp, 9000, [10, 42, 0, 105], 9001, true), m(Proto::Udp, 9100, [10, 42, 0, 7], 9100, false)];
        let want = "# upnpd: generated; mappings come and go with their leases
table ip rustino_upnp
delete table ip rustino_upnp
table ip rustino_upnp {
\tmap tcp_fwd {
\t\ttype inet_service : ipv4_addr . inet_service
\t\telements = { 8080 : 10.42.0.105 . 80, 5000 : 10.42.0.106 . 5000 }
\t}

\tmap udp_fwd {
\t\ttype inet_service : ipv4_addr . inet_service
\t\telements = { 9000 : 10.42.0.105 . 9001 }
\t}

\tchain prerouting {
\t\ttype nat hook prerouting priority -90; policy accept;
\t\tiifname \"usb0\" dnat ip to tcp dport map @tcp_fwd
\t\tiifname \"usb0\" dnat ip to udp dport map @udp_fwd
\t}
}
";
        assert_eq!(ruleset(Some("usb0"), &active), want);
        let t = ruleset(Some("usb0"), &active);
        assert!(!t.contains("flush") && !t.contains("x\""), "client text never reaches nft");
        assert!(!t.contains("rustino {") && !t.contains("inet rustino"), "rfw's tables are not touched");
    }

    #[test]
    fn empty_and_removal() {
        let t = ruleset(Some("enx00e04c680001"), &[]);
        assert!(!t.contains("elements"), "nft refuses an empty element list");
        assert!(t.contains("iifname \"enx00e04c680001\" dnat ip to tcp dport map @tcp_fwd"));
        assert_eq!(remove_text(), "# upnpd: generated; mappings come and go with their leases\ntable ip rustino_upnp\ndelete table ip rustino_upnp\n");
    }

    #[test]
    fn a_missing_binary_is_an_error() {
        let mut f = Nft { nft: "/nonexistent/nft".into(), wan: Some("usb0".into()), last: String::new() };
        assert!(f.apply(&[]).unwrap_err().contains("cannot run"));
        assert!(f.last.is_empty());
    }
}
