//! The whole server as systemd runs it: Unix socket, --after-ready, the monitor proxy, the network
//! API, the serial link (over a pty standing in for /dev/ttyHS1), and unoq-agent's client flows.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::*;
use rmpv::Value as V;
use rrouter::server::{Config, Server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::task::LocalSet;

type UnixPeer = Peer<OwnedReadHalf, OwnedWriteHalf>;

fn tmp(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("rr-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&p);
    p
}

fn cfg(sock: &Path) -> Config {
    Config { listen_unix: sock.display().to_string(), monitor: "127.0.0.1:0".into(), ..Config::default() }
}

async fn client(sock: &Path) -> UnixPeer {
    let s = UnixStream::connect(sock).await.unwrap();
    let (rd, wr) = s.into_split();
    Peer::new(rd, wr)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// `free_port` closes its probe socket before the router binds, so another test (or anything on
/// the CI runner) can take the port in between: retry on "address in use", nothing else.
async fn bind_free<F: Fn() -> u16>(
    s: &mut UnixPeer,
    id: u64,
    method: &str,
    pick: F,
) -> (V, u16) {
    for _ in 0..20 {
        let port = pick();
        let (e, r) = s.call(id, method, vec![V::from("127.0.0.1"), V::from(port)]).await;
        if e == V::Nil {
            return (r, port);
        }
        assert!(e.to_string().contains("in use"), "{method} failed: {e}");
    }
    panic!("{method}: no free port after 20 tries");
}

#[tokio::test]
async fn after_ready_runs_once_the_socket_listens() {
    LocalSet::new()
        .run_until(async {
            let sock = tmp("ready.sock");
            let marker = tmp("ready.marker");
            let mut c = cfg(&sock);
            // the command proves the socket already existed when it ran
            c.after_ready = format!("test -S {} && touch {}", sock.display(), marker.display());
            let srv = Server::start(&c).await.unwrap();
            let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o660, "socket mode {mode:o}");
            let mut ok_marker = false;
            for _ in 0..100 {
                if marker.exists() {
                    ok_marker = true;
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            assert!(ok_marker, "after-ready command did not run (or ran before the socket existed)");
            let mut p = client(&sock).await;
            assert_eq!(ok(p.call(1, "$/version", vec![]).await), V::from("0.11.0"));
            srv.shutdown();
            assert!(!sock.exists(), "socket file removed on shutdown");
            let _ = std::fs::remove_file(marker);
        })
        .await;
}

#[tokio::test]
async fn monitor_proxy() {
    LocalSet::new()
        .run_until(async {
            let sock = tmp("mon.sock");
            let srv = Server::start(&cfg(&sock)).await.unwrap();
            let mut mcu = client(&sock).await; // the sketch's Monitor calls arrive like this
            assert_eq!(ok(mcu.call(1, "mon/connected", vec![]).await), V::Boolean(false));
            let mut term = tokio::net::TcpStream::connect(srv.monitor_addr.unwrap()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(ok(mcu.call(2, "mon/connected", vec![]).await), V::Boolean(true));
            assert_eq!(ok(mcu.call(3, "mon/read", vec![V::from(64)]).await), V::Binary(vec![]));
            term.write_all(b"hello from the PC").await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(ok(mcu.call(4, "mon/read", vec![V::from(5)]).await), V::Binary(b"hello".to_vec()));
            assert_eq!(ok(mcu.call(5, "mon/read", vec![V::from(100)]).await), V::Binary(b" from the PC".to_vec()));
            assert_eq!(ok(mcu.call(6, "mon/write", vec![V::from("Serial.print")]).await), V::from(12));
            let mut got = [0u8; 12];
            term.read_exact(&mut got).await.unwrap();
            assert_eq!(&got, b"Serial.print");
            // binary data and the notification form (no answer) both work
            mcu.send(note("mon/write", vec![V::Binary(vec![1, 2, 3])])).await;
            let mut got = [0u8; 3];
            term.read_exact(&mut got).await.unwrap();
            assert_eq!(got, [1, 2, 3]);
            assert_eq!(mcu.call(7, "mon/read", vec![]).await.0, rerr(1, "Invalid number of parameters, expected max bytes to read"));
            assert_eq!(mcu.call(8, "mon/read", vec![V::from(-1)]).await.0, rerr(1, "Invalid parameter type, expected positive int for max bytes to read"));
            assert_eq!(mcu.call(9, "mon/write", vec![V::from(1)]).await.0, rerr(1, "Invalid parameter type, expected []byte or string for data to write"));
            assert_eq!(ok(mcu.call(10, "mon/reset", vec![]).await), V::Boolean(true));
            let mut b = [0u8; 8];
            let n = tokio::time::timeout(T, term.read(&mut b)).await.unwrap().unwrap_or(0);
            assert_eq!(n, 0, "monitor client closed by mon/reset");
            tokio::time::sleep(Duration::from_millis(50)).await;
            assert_eq!(ok(mcu.call(11, "mon/connected", vec![]).await), V::Boolean(false));
            srv.shutdown();
        })
        .await;
}

#[tokio::test]
async fn network_api_tcp_and_udp() {
    LocalSet::new()
        .run_until(async {
            let sock = tmp("net.sock");
            let srv = Server::start(&cfg(&sock)).await.unwrap();
            let mut s = client(&sock).await;
            let (lid, port) = bind_free(&mut s, 1, "tcp/listen", free_port).await;
            let cid = ok(s.call(2, "tcp/connect", vec![V::from("127.0.0.1"), V::from(port)]).await);
            let aid = ok(s.call(3, "tcp/accept", vec![lid.clone()]).await);
            assert_eq!(ok(s.call(4, "tcp/write", vec![cid.clone(), V::from("ping")]).await), V::from(4));
            assert_eq!(ok(s.call(5, "tcp/read", vec![aid.clone(), V::from(16), V::from(1000)]).await), V::Binary(b"ping".to_vec()));
            assert_eq!(ok(s.call(6, "tcp/read", vec![aid.clone(), V::from(16)]).await), V::Binary(vec![]), "1 ms deadline, nothing there");
            assert_eq!(ok(s.call(7, "tcp/write", vec![aid.clone(), V::Binary(vec![9; 3])]).await), V::from(3));
            assert_eq!(ok(s.call(8, "tcp/read", vec![cid.clone(), V::from(2), V::from(1000)]).await), V::Binary(vec![9; 2]));
            assert_eq!(ok(s.call(9, "tcp/read", vec![cid.clone(), V::from(2), V::from(1000)]).await), V::Binary(vec![9]));
            assert_eq!(ok(s.call(10, "tcp/close", vec![cid.clone()]).await), V::from(""));
            assert_eq!(s.call(11, "tcp/read", vec![aid.clone(), V::from(4), V::from(1000)]).await.0, rerr(3, "Failed to read from connection: EOF"));
            assert_eq!(s.call(12, "tcp/close", vec![cid.clone()]).await.0, rerr(2, &format!("Connection not found for ID: {cid}")));
            assert_eq!(s.call(13, "tcp/write", vec![V::from("x"), V::from("y")]).await.0, rerr(1, "Invalid parameter type, expected int for connection ID"));
            assert_eq!(s.call(14, "tcp/connect", vec![V::from("127.0.0.1")]).await.0, rerr(1, "Invalid number of parameters, expected server address and port"));
            assert_eq!(ok(s.call(15, "tcp/closeListener", vec![lid]).await), V::from(""));
            let refused = s.call(16, "tcp/connect", vec![V::from("127.0.0.1"), V::from(port)]).await.0;
            assert_eq!(refused.as_array().unwrap()[0], V::from(2), "{refused}");

            let (u1, p1) = bind_free(&mut s, 20, "udp/connect", free_udp_port).await;
            let (u2, p2) = bind_free(&mut s, 21, "udp/connect", free_udp_port).await;
            assert_eq!(s.call(22, "udp/endPacket", vec![u1.clone()]).await.0, rerr(3, &format!("No UDP packet begun for ID: {u1}")));
            assert_eq!(ok(s.call(23, "udp/beginPacket", vec![u1.clone(), V::from("127.0.0.1"), V::from(p2)]).await), V::Boolean(true));
            assert_eq!(ok(s.call(24, "udp/write", vec![u1.clone(), V::from("hel")]).await), V::from(3));
            assert_eq!(ok(s.call(25, "udp/write", vec![u1.clone(), V::Binary(b"lo".to_vec())]).await), V::from(2));
            assert_eq!(ok(s.call(26, "udp/endPacket", vec![u1.clone()]).await), V::from(5));
            let got = ok(s.call(27, "udp/awaitPacket", vec![u2.clone(), V::from(1000)]).await);
            assert_eq!(got, V::Array(vec![V::from(5), V::from("127.0.0.1"), V::from(p1)]));
            assert_eq!(ok(s.call(28, "udp/read", vec![u2.clone(), V::from(2)]).await), V::Binary(b"he".to_vec()));
            assert_eq!(ok(s.call(29, "udp/read", vec![u2.clone(), V::from(10)]).await), V::Binary(b"llo".to_vec()));
            assert_eq!(ok(s.call(30, "udp/read", vec![u2.clone(), V::from(10)]).await), V::Nil, "no packet: nil like Go's nil []byte");
            assert_eq!(s.call(31, "udp/awaitPacket", vec![u2.clone(), V::from(50)]).await.0, rerr(5, "Timeout"));
            assert_eq!(ok(s.call(32, "udp/dropPacket", vec![u2.clone()]).await), V::Boolean(true));
            assert_eq!(ok(s.call(33, "udp/close", vec![u1.clone()]).await), V::from(""));
            assert_eq!(s.call(34, "udp/close", vec![u1.clone()]).await.0, rerr(2, &format!("UDP connection not found for ID: {u1}")));
            assert_eq!(s.call(35, "tcp/connectSSL", vec![V::from("127.0.0.1")]).await.0.as_array().unwrap()[0], V::from(1), "one param: error, not a crash");
            srv.shutdown();
        })
        .await;
}

#[tokio::test]
async fn unoq_agent_client_and_bench() {
    LocalSet::new()
        .run_until(async {
            let sock = tmp("agent.sock");
            let srv = Server::start(&cfg(&sock)).await.unwrap();
            let conn = unoq_agent::rpc::Conn::connect(&sock, None).await.unwrap();
            let v = conn.call("$/version", &[], Duration::from_secs(2)).await.unwrap();
            assert_eq!(v.as_str(), Some("0.11.0"));
            let e = conn.call("nope", &[], Duration::from_secs(2)).await.unwrap_err();
            assert!(e.to_string().contains("method nope not available"), "{e}");
            let cfg = unoq_agent::bench::BenchConfig { warmup: 10, iters: 300, window: 8, sizes: vec![16, 4096, 70_000], ..Default::default() };
            let report = unoq_agent::bench::run(&sock, &cfg).await.unwrap();
            assert_eq!(report.router_version, "0.11.0");
            assert!(report.echo_registered.is_ok(), "{:?}", report.echo_registered);
            assert_eq!(report.echo.len(), 3);
            for r in &report.echo {
                assert!(r.error.is_none(), "{r:?}");
                assert_eq!(r.mismatches, 0, "{r:?}");
            }
            unoq_agent::bench::print(&report);
            srv.shutdown();
        })
        .await;
}

/// A pty pair: the router opens the slave path like /dev/ttyHS1; the test plays the MCU on the master.
fn pty() -> (rrouter::serial::SerialPort, String) {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&master).unwrap();
    unlockpt(&master).unwrap();
    let name = ptsname(&master, Vec::new()).unwrap().into_string().unwrap();
    (rrouter::serial::SerialPort::from_fd(master).unwrap(), name)
}

#[tokio::test]
async fn serial_link_over_a_pty() {
    LocalSet::new()
        .run_until(async {
            let (master, slave) = pty();
            let sock = tmp("serial.sock");
            let mut c = cfg(&sock);
            c.serial_port = slave.clone();
            let srv = Server::start(&c).await.unwrap();
            let (mrd, mwr) = tokio::io::split(master);
            let mut mcu = Peer::new(mrd, mwr);
            // wait until the router has the port open
            for _ in 0..100 {
                if srv.serial.as_ref().unwrap().opens.get() > 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(ok(mcu.call(1, "$/register", vec![V::from("mcu/ping")]).await), V::Boolean(true));
            assert_eq!(ok(mcu.call(2, "$/version", vec![]).await), V::from("0.11.0"));
            let mut app = client(&sock).await;
            app.send(req(10, "mcu/ping", vec![V::from(1)])).await;
            assert_eq!(mcu.recv().await, req(1, "mcu/ping", vec![V::from(1)]));
            mcu.send(resp(1, V::Nil, V::from("pong"))).await;
            assert_eq!(app.recv().await, resp(10, V::Nil, V::from("pong")));

            // $/serial/close: answered once the port is closed; the MCU's routes are gone
            assert_eq!(app.call(11, "$/serial/close", vec![V::from("/dev/other")]).await.0, rerr(1, "Invalid serial port address"));
            assert_eq!(app.call(12, "$/serial/close", vec![]).await.0, rerr(1, "Invalid number of parameters"));
            assert_eq!(ok(app.call(13, "$/serial/close", vec![V::from(slave.as_str())]).await), V::Boolean(true));
            assert_eq!(app.call(14, "mcu/ping", vec![]).await.0, rerr(2, "method mcu/ping not available"));
            assert_eq!(ok(app.call(15, "$/serial/close", vec![V::from(slave.as_str())]).await), V::Boolean(true), "already closed");
            // $/serial/open: the router reopens; the MCU registers again
            let before = srv.serial.as_ref().unwrap().opens.get();
            assert_eq!(ok(app.call(16, "$/serial/open", vec![V::from(slave.as_str())]).await), V::Boolean(true));
            for _ in 0..200 {
                if srv.serial.as_ref().unwrap().opens.get() > before {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(srv.serial.as_ref().unwrap().opens.get() > before, "reopened");
            assert_eq!(ok(mcu.call(3, "$/register", vec![V::from("mcu/ping")]).await), V::Boolean(true));
            app.send(req(17, "mcu/ping", vec![])).await;
            // a reopened port is a new connection: its request ids start at 1 again (Go makes a new
            // msgpackrpc.Connection per open too)
            assert_eq!(mcu.recv().await, req(1, "mcu/ping", vec![]));
            mcu.send(resp(1, V::Nil, V::from("again"))).await;
            assert_eq!(app.recv().await, resp(17, V::Nil, V::from("again")));
            srv.shutdown();
        })
        .await;
}

#[test]
fn binary_cli_and_sigterm() {
    let bin = env!("CARGO_BIN_EXE_rrouter");
    let out = std::process::Command::new(bin).arg("version").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("Arduino Router 0.11.0"));
    let out = std::process::Command::new(bin).arg("--help").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), rrouter::cli::HELP);
    let out = std::process::Command::new(bin).arg("--bogus").output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("Error: unknown flag: --bogus"));

    let sock = tmp("sigterm.sock");
    let mut child = std::process::Command::new(bin)
        .args(["-u", sock.to_str().unwrap(), "-m", "127.0.0.1:0", "-v"])
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    for _ in 0..200 {
        if sock.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(sock.exists(), "socket created");
    std::process::Command::new("kill").args(["-TERM", &child.id().to_string()]).status().unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "exit status {status}");
    assert!(!sock.exists(), "socket removed on SIGTERM");
    let mut log = String::new();
    std::io::Read::read_to_string(child.stderr.as_mut().unwrap(), &mut log).unwrap();
    assert!(log.contains("INFO Listening on Unix socket"), "{log}");
    assert!(log.contains("INFO Registered internal method method=$/version"), "{log}");
    assert!(log.contains("INFO Closing listener"), "{log}");
}

#[tokio::test]
async fn serial_waits_for_the_device_and_survives_a_hangup() {
    LocalSet::new()
        .run_until(async {
            let link = tmp("ttyLINK");
            let sock = tmp("wait.sock");
            let mut c = cfg(&sock);
            c.serial_port = link.display().to_string();
            let srv = Server::start(&c).await.unwrap();
            let ctl = srv.serial.clone().unwrap();
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(ctl.opens.get(), 0, "no device yet");
            // the device node appears (like /dev/ttyHS1 after the driver probes)
            let (master, slave) = pty();
            std::os::unix::fs::symlink(&slave, &link).unwrap();
            for _ in 0..200 {
                if ctl.opens.get() == 1 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(ctl.opens.get(), 1, "opened once the node existed");
            let (mrd, mwr) = tokio::io::split(master);
            let mut mcu = Peer::new(mrd, mwr);
            assert_eq!(ok(mcu.call(1, "$/register", vec![V::from("mcu/x")]).await), V::Boolean(true));
            let mut app = client(&sock).await;
            app.send(req(1, "mcu/x", vec![])).await;
            assert_eq!(mcu.recv().await, req(1, "mcu/x", vec![]));
            mcu.send(resp(1, V::Nil, V::from(7))).await;
            assert_eq!(app.recv().await, resp(1, V::Nil, V::from(7)));
            drop(mcu); // hang up: the router sees EOF/EIO, drops the routes and opens again
            let _ = std::fs::remove_file(&link);
            for _ in 0..200 {
                if srv.router.route_owner("mcu/x").is_none() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert!(srv.router.route_owner("mcu/x").is_none(), "MCU routes dropped on hangup");
            assert_eq!(app.call(2, "mcu/x", vec![]).await.0, rerr(2, "method mcu/x not available"));
            srv.shutdown();
        })
        .await;
}
