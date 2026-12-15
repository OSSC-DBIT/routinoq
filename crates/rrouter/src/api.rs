//! The router's internal methods (`routesInternal`), registered in the order `main.go` registers them:
//! the network API (`networkapi.Register`), the HCI API (`hciapi.Register`, Linux only), `$/version`,
//! the monitor API (only if its TCP port could be opened), and `$/serial/open|close` (only with
//! `--serial-port`).

use std::collections::HashSet;
use std::rc::Rc;

use crate::info;
use crate::monitor::Monitor;
use crate::net::NetApi;
use crate::rpc::val;
use crate::serial::SerialCtl;

/// Encoded result (`Ok`) or encoded error value (`Err`), i.e. the `res(result, err)` callback.
pub type Reply = Result<Vec<u8>, Vec<u8>>;

/// What `$/version` reports. The Go router answers with its build version; rrouter stands in for
/// arduino-router 0.11.0 (the version on the board), so clients that check it see no change.
pub const COMPAT_VERSION: &str = "0.11.0";

pub const NETWORK_METHODS: &[&str] = &[
    "tcp/connect",
    "tcp/listen",
    "tcp/closeListener",
    "tcp/accept",
    "tcp/read",
    "tcp/write",
    "tcp/close",
    "tcp/connectSSL",
    "udp/connect",
    "udp/beginPacket",
    "udp/write",
    "udp/endPacket",
    "udp/awaitPacket",
    "udp/read",
    "udp/dropPacket",
    "udp/close",
];
pub const HCI_METHODS: &[&str] = &["hci/open", "hci/send", "hci/recv", "hci/avail", "hci/close"];
pub const MONITOR_METHODS: &[&str] = &["mon/connected", "mon/read", "mon/write", "mon/reset"];
pub const SERIAL_METHODS: &[&str] = &["$/serial/open", "$/serial/close"];

pub struct Api {
    methods: HashSet<&'static str>,
    pub net: Rc<NetApi>,
    #[cfg(target_os = "linux")]
    pub hci: Rc<crate::hci::Hci>,
    pub monitor: Option<Rc<Monitor>>,
    pub serial: Option<Rc<SerialCtl>>,
}

fn register(set: &mut HashSet<&'static str>, names: &[&'static str]) {
    for n in names {
        set.insert(n);
        info!("Registered internal method", "method" => n);
    }
}

impl Api {
    pub fn new(monitor: Option<Rc<Monitor>>, serial: Option<Rc<SerialCtl>>) -> Rc<Api> {
        let mut methods = HashSet::new();
        register(&mut methods, NETWORK_METHODS);
        #[cfg(target_os = "linux")]
        register(&mut methods, HCI_METHODS);
        register(&mut methods, &["$/version"]);
        if monitor.is_some() {
            register(&mut methods, MONITOR_METHODS);
        }
        if serial.is_some() {
            register(&mut methods, SERIAL_METHODS);
        }
        Rc::new(Api {
            methods,
            net: Rc::new(NetApi::default()),
            #[cfg(target_os = "linux")]
            hci: Rc::new(crate::hci::Hci::default()),
            monitor,
            serial,
        })
    }

    pub fn has(&self, method: &str) -> bool {
        self.methods.contains(method)
    }

    pub async fn call(&self, method: &str, params: &[Vec<u8>]) -> Reply {
        let p: Vec<&[u8]> = params.iter().map(Vec::as_slice).collect();
        match method {
            "$/version" => Ok(val::str(COMPAT_VERSION)),
            m if m.starts_with("tcp/") || m.starts_with("udp/") => self.net.call(m, &p).await,
            m if m.starts_with("mon/") => match &self.monitor {
                Some(mon) => mon.call(m, &p).await,
                None => Err(val::error(2, &format!("method {m} not available"))),
            },
            #[cfg(target_os = "linux")]
            m if m.starts_with("hci/") => self.hci.call(m, &p),
            "$/serial/open" | "$/serial/close" => match &self.serial {
                Some(s) => s.call(method, &p).await,
                None => Err(val::error(2, &format!("method {method} not available"))),
            },
            m => Err(val::error(2, &format!("method {m} not available"))),
        }
    }
}
