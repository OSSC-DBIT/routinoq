//! Start-up and shutdown in the order of main.go `startRouter`: TCP listener (optional), Unix socket
//! (mode 0660, group `arduino-router` if it exists), internal methods (network, HCI, `$/version`,
//! monitor), serial port, accept loops, then the `--after-ready` command. SIGINT/SIGTERM close the
//! listeners and end the process.

use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::rc::Rc;

use tokio::net::{TcpListener, UnixListener};
use tokio::task::JoinHandle;

use crate::api::Api;
use crate::monitor::Monitor;
use crate::router::Router;
use crate::serial::SerialCtl;
use crate::{error, info, warn};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `--listen-port/-l` (TCP, off when empty)
    pub listen_tcp: String,
    /// `--unix-port/-u`
    pub listen_unix: String,
    /// `--after-ready`
    pub after_ready: String,
    /// `--serial-port/-p` (no MCU link when empty)
    pub serial_port: String,
    /// `--serial-baudrate/-b`
    pub baud: i64,
    /// `--monitor-port/-m`
    pub monitor: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen_tcp: String::new(),
            listen_unix: "/var/run/arduino-router.sock".into(),
            after_ready: String::new(),
            serial_port: String::new(),
            baud: 115_200,
            monitor: "127.0.0.1:7500".into(),
        }
    }
}

pub struct Server {
    pub router: Rc<Router>,
    pub tcp_addr: Option<SocketAddr>,
    pub monitor_addr: Option<SocketAddr>,
    pub serial: Option<Rc<SerialCtl>>,
    unix_path: Option<PathBuf>,
    listeners: Vec<(String, JoinHandle<()>)>,
}

/// `user.LookupGroup("arduino-router")` from /etc/group.
fn group_gid(name: &str) -> Option<u32> {
    let text = std::fs::read_to_string("/etc/group").ok()?;
    text.lines().find_map(|l| {
        let mut f = l.split(':');
        (f.next()? == name).then(|| f.nth(1)?.parse().ok())?
    })
}

impl Server {
    pub async fn start(cfg: &Config) -> Result<Server, String> {
        let mut listeners: Vec<(String, JoinHandle<()>)> = Vec::new();
        let mut tcp = None;
        let mut unix = None;

        if !cfg.listen_tcp.is_empty() {
            let l = TcpListener::bind(&cfg.listen_tcp)
                .await
                .map_err(|e| format!("failed to listen on TCP port {}: {e}", cfg.listen_tcp))?;
            info!("Listening on TCP socket", "listen_addr" => cfg.listen_tcp);
            tcp = Some(l);
        }
        let mut unix_path = None;
        if !cfg.listen_unix.is_empty() {
            let path = PathBuf::from(&cfg.listen_unix);
            let _ = std::fs::remove_file(&path); // "Remove the socket file if it exists"
            let l = UnixListener::bind(&path).map_err(|e| format!("failed to listen on UNIX socket {}: {e}", cfg.listen_unix))?;
            info!("Listening on Unix socket", "listen_addr" => cfg.listen_unix);
            // "Allow members of the `arduino-router` group to access a socket file owned by `root`"
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660)).map_err(|e| format!("chmod {}: {e}", cfg.listen_unix))?;
            match group_gid("arduino-router") {
                None => warn!(
                    "Group arduino-router not found, unix socket group ownership not changed",
                    "err" => "group: unknown group arduino-router"
                ),
                Some(gid) => std::os::unix::fs::chown(&path, None, Some(gid))
                    .map_err(|e| format!("failed to change group of unix socket {}: {e}", cfg.listen_unix))?,
            }
            unix = Some(l);
            unix_path = Some(path);
        }

        let monitor = match Monitor::start(&cfg.monitor).await {
            Ok(m) => Some(m),
            Err(e) => {
                error!("Failed to register monitor API", "err" => format!("failed to start listener: {e}"));
                None
            }
        };
        let serial = (!cfg.serial_port.is_empty()).then(|| SerialCtl::new(&cfg.serial_port, cfg.baud));
        let monitor_addr = monitor.as_ref().and_then(|m| m.local_addr());
        let api = Api::new(monitor, serial.clone());
        let router = Router::new(api);
        if let Some(s) = &serial {
            s.attach(&router);
            tokio::task::spawn_local(s.clone().run());
        }

        let mut tcp_addr = None;
        if let Some(l) = tcp {
            tcp_addr = l.local_addr().ok();
            let r = router.clone();
            let name = cfg.listen_tcp.clone();
            listeners.push((
                name,
                tokio::task::spawn_local(async move {
                    loop {
                        match l.accept().await {
                            Ok((s, addr)) => {
                                info!("Accepted connection", "addr" => addr);
                                let (rd, wr) = s.into_split();
                                r.accept(rd, wr, addr.to_string(), false);
                            }
                            Err(e) => {
                                error!("Failed to accept connection", "err" => e);
                                break;
                            }
                        }
                    }
                }),
            ));
        }
        if let Some(l) = unix {
            let r = router.clone();
            listeners.push((
                cfg.listen_unix.clone(),
                tokio::task::spawn_local(async move {
                    loop {
                        match l.accept().await {
                            Ok((s, _)) => {
                                info!("Accepted connection", "addr" => "@");
                                let (rd, wr) = s.into_split();
                                r.accept(rd, wr, "unix", false);
                            }
                            Err(e) => {
                                error!("Failed to accept connection", "err" => e);
                                break;
                            }
                        }
                    }
                }),
            ));
        }

        if !cfg.after_ready.is_empty() {
            let cmd = cfg.after_ready.clone();
            tokio::task::spawn_local(async move {
                let status = tokio::process::Command::new("sh")
                    .arg("-c")
                    .arg(&cmd)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .await;
                match status {
                    Ok(s) if s.success() => info!("Executed after-ready command successfully", "command" => cmd),
                    Ok(s) => error!("Failed to start after-ready command", "command" => cmd, "err" => s),
                    Err(e) => error!("Failed to create process for after-ready command", "command" => cmd, "err" => e),
                }
            });
        }

        Ok(Server { router, tcp_addr, monitor_addr, serial, unix_path, listeners })
    }

    /// "Perform graceful shutdown": close the listeners (Go's Unix listener unlinks its socket file).
    pub fn shutdown(self) {
        for (addr, task) in self.listeners {
            info!("Closing listener", "addr" => addr);
            task.abort();
        }
        if let Some(p) = self.unix_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Run until SIGINT or SIGTERM.
pub async fn run(cfg: Config) -> Result<(), String> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut int = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
    let server = Server::start(&cfg).await?;
    tokio::select! {
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    server.shutdown();
    Ok(())
}
