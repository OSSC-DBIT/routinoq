//! Which ports the router itself listens on, from /proc/self/net/{tcp,tcp6,udp,udp6}: a mapping
//! of such an external port would DNAT the router's own service away from WAN clients. Counted
//! are sockets bound to 0.0.0.0, ::, or the WAN address (what a WAN client can reach). If the
//! IPv4 tables cannot be read, nothing is mapped (fail closed).

use crate::mapping::{Listening, Proto};
use std::collections::BTreeSet;
use std::net::Ipv4Addr;
use std::path::PathBuf;

/// Parse one /proc/net/{tcp,udp}[6] table. `v6`: 32-hex-digit addresses.
pub fn parse(text: &str, proto: Proto, v6: bool, wan: Option<Ipv4Addr>, out: &mut BTreeSet<(Proto, u16)>) {
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(local), Some(remote), Some(state)) = (f.get(1), f.get(2), f.get(3)) else { continue };
        let Some((addr, port)) = local.split_once(':') else { continue };
        let Ok(port) = u16::from_str_radix(port, 16) else { continue };
        let listening = match proto {
            Proto::Tcp => *state == "0A",                      // TCP_LISTEN
            Proto::Udp => remote.ends_with(":0000") && remote.trim_start_matches('0').starts_with(':'), // unconnected
        };
        if !listening {
            continue;
        }
        let reachable = if v6 {
            // "::" (dual-stack any) or ::ffff:WAN
            let all_zero = addr.bytes().all(|b| b == b'0');
            let mapped = wan.is_some_and(|w| {
                // words are printed in host order; the last word holds the IPv4 address
                addr.len() == 32
                    && addr.is_ascii()
                    && addr[..16].bytes().all(|b| b == b'0')
                    && addr[16..24].eq_ignore_ascii_case("FFFF0000")
                    && u32::from_str_radix(&addr[24..32], 16).is_ok_and(|x| Ipv4Addr::from(x.to_ne_bytes()) == w)
            });
            all_zero || mapped
        } else {
            match u32::from_str_radix(addr, 16) {
                Ok(x) => {
                    let ip = Ipv4Addr::from(x.to_ne_bytes());
                    ip.is_unspecified() || Some(ip) == wan
                }
                Err(_) => false,
            }
        };
        if reachable {
            out.insert((proto, port));
        }
    }
}

pub struct Proc {
    pub root: PathBuf,
    pub wan: Option<Ipv4Addr>,
}

impl Listening for Proc {
    fn ports(&self) -> Result<BTreeSet<(Proto, u16)>, String> {
        let mut out = BTreeSet::new();
        for (file, proto, v6) in [("tcp", Proto::Tcp, false), ("udp", Proto::Udp, false), ("tcp6", Proto::Tcp, true), ("udp6", Proto::Udp, true)] {
            let p = self.root.join(file);
            match std::fs::read_to_string(&p) {
                Ok(t) => parse(&t, proto, v6, self.wan, &mut out),
                // without IPv6 the v6 tables do not exist
                Err(_) if v6 => {}
                Err(e) => return Err(format!("{}: {e}", p.display())),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_tables() {
        // little-endian hosts print the address word as stored: 127.0.0.1 = 0100007F
        if !cfg!(target_endian = "little") {
            return;
        }
        let tcp = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1 0 100 0 0 10 0
   1: 01002A0A:0035 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 2 1 0 100 0 0 10 0
   2: 1700370A:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 3 1 0 100 0 0 10 0
   3: 1700370A:9C40 0100370A:0050 01 00000000:00000000 00:00000000 00000000     0        0 4 1 0 100 0 0 10 0
   4: 0100007F:0BB8 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 5 1 0 100 0 0 10 0
";
        let udp = "   sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode ref pointer drops
  100: 00000000:CA6C 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 6 2 0 0
  101: 01002A0A:14EB 00000000:0000 07 00000000:00000000 00:00000000 00000000     0        0 7 2 0 0
  102: 1700370A:D431 0100370A:0035 01 00000000:00000000 00:00000000 00000000     0        0 8 2 0 0
";
        let tcp6 = "  sl  local_address                         remote_address                        st
   0: 00000000000000000000000000000000:0050 00000000000000000000000000000000:0000 0A
   1: 0000000000000000FFFF00001700370A:01BB 00000000000000000000000000000000:0000 0A
   2: 000080FE00000000FF0000000100000A:0035 00000000000000000000000000000000:0000 0A
";
        let wan = Some(Ipv4Addr::new(10, 55, 0, 23));
        let mut out = BTreeSet::new();
        parse(tcp, Proto::Tcp, false, wan, &mut out);
        parse(udp, Proto::Udp, false, wan, &mut out);
        parse(tcp6, Proto::Tcp, true, wan, &mut out);
        let want: BTreeSet<(Proto, u16)> = [
            (Proto::Tcp, 22),    // 0.0.0.0:22 (SSH)
            (Proto::Tcp, 8080),  // on the WAN address
            (Proto::Udp, 51820), // 0.0.0.0:51820 (wgd)
            (Proto::Tcp, 80),    // [::]:80
            (Proto::Tcp, 443),   // [::ffff:10.55.0.23]:443
        ]
        .into_iter()
        .collect();
        assert_eq!(out, want, "LAN-only (10.42.0.1), loopback, link-local and connected sockets do not count");
    }

    #[test]
    fn unreadable_tables_fail_closed() {
        let p = Proc { root: PathBuf::from("/nonexistent"), wan: None };
        assert!(p.ports().is_err());
        let dir = std::env::temp_dir().join(format!("upnpd-ports-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tcp"), "header\n").unwrap();
        std::fs::write(dir.join("udp"), "header\n").unwrap();
        assert_eq!(Proc { root: dir.clone(), wan: None }.ports(), Ok(BTreeSet::new()), "no v6 tables: fine");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
