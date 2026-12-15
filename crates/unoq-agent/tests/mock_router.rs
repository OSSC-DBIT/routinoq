//! End-to-end test of the agent against a small in-process imitation of `arduino-router`:
//! `$/version`, `$/register`, `$/unregister`, and forwarding of calls to registered providers with
//! msgid remapping (as `internal/msgpackrouter/router.go` does).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use unoq_agent::bench::{self, BenchConfig};
use unoq_agent::rpc::Conn;
use unoq_proto::{FrameLimits, Message, encode, frame_len};

#[derive(Default)]
struct State {
    conns: HashMap<u32, mpsc::UnboundedSender<Vec<u8>>>,
    routes: HashMap<String, u32>,
    inflight: HashMap<u32, (u32, u32)>, // router id -> (caller conn, caller id)
    next_conn: u32,
    next_id: u32,
}

fn ok_true(id: u32) -> Vec<u8> {
    let mut out = Vec::new();
    encode::response_ok_header(&mut out, id).unwrap();
    rmp::encode::write_bool(&mut out, true).unwrap();
    out
}

async fn serve_conn(state: Arc<Mutex<State>>, stream: UnixStream) {
    let (mut rd, mut wr) = stream.into_split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let me = {
        let mut s = state.lock().unwrap();
        s.next_conn += 1;
        let id = s.next_conn;
        s.conns.insert(id, tx.clone());
        id
    };
    tokio::spawn(async move {
        while let Some(frame) = rx.recv().await {
            if wr.write_all(&frame).await.is_err() {
                break;
            }
        }
    });
    let mut buf = Vec::new();
    loop {
        let mut start = 0;
        while let Ok(Some(n)) = frame_len(&buf[start..], FrameLimits::LINUX) {
            let frame = &buf[start..start + n];
            let mut s = state.lock().unwrap();
            match Message::parse(frame).unwrap() {
                Message::Request { id, method, params } => match method {
                    "$/version" => {
                        let mut out = Vec::new();
                        encode::response_ok_header(&mut out, id).unwrap();
                        rmp::encode::write_str(&mut out, "mock-0.0.1").unwrap();
                        let _ = tx.send(out);
                    }
                    "$/register" | "$/unregister" => {
                        let raw = params.iter().next().unwrap();
                        let (name, _) = rmp::decode::read_str_from_slice(raw).unwrap();
                        if method == "$/register" {
                            s.routes.insert(name.to_owned(), me);
                        } else {
                            s.routes.remove(name);
                        }
                        let _ = tx.send(ok_true(id));
                    }
                    other => match s.routes.get(other).copied() {
                        Some(provider) => {
                            s.next_id += 1;
                            let rid = s.next_id;
                            s.inflight.insert(rid, (me, id));
                            let mut out = Vec::new();
                            rmp::encode::write_array_len(&mut out, 4).unwrap();
                            rmp::encode::write_uint(&mut out, 0).unwrap();
                            rmp::encode::write_uint(&mut out, u64::from(rid)).unwrap();
                            rmp::encode::write_str(&mut out, other).unwrap();
                            out.extend_from_slice(params.raw());
                            let _ = s.conns[&provider].send(out);
                        }
                        None => {
                            let mut out = Vec::new();
                            encode::response_error(&mut out, id, 2, "method not available").unwrap();
                            let _ = tx.send(out);
                        }
                    },
                },
                Message::Response { id, error, result } => {
                    if let Some((caller, cid)) = s.inflight.remove(&id) {
                        let mut out = Vec::new();
                        rmp::encode::write_array_len(&mut out, 4).unwrap();
                        rmp::encode::write_uint(&mut out, 1).unwrap();
                        rmp::encode::write_uint(&mut out, u64::from(cid)).unwrap();
                        out.extend_from_slice(error);
                        out.extend_from_slice(result);
                        if let Some(c) = s.conns.get(&caller) {
                            let _ = c.send(out);
                        }
                    }
                }
                Message::Notification { .. } => {}
            }
            start += n;
        }
        buf.drain(..start);
        match rd.read_buf(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
    // Like the real router: drop this connection's routes on disconnect.
    let mut s = state.lock().unwrap();
    s.conns.remove(&me);
    s.routes.retain(|_, c| *c != me);
}

fn start_mock() -> PathBuf {
    let path = std::env::temp_dir().join(format!("unoq-mock-{}-{:?}.sock", std::process::id(), std::thread::current().id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let state = Arc::new(Mutex::new(State::default()));
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve_conn(Arc::clone(&state), stream));
        }
    });
    path
}

#[tokio::test]
async fn version_and_unknown_method() {
    let path = start_mock();
    let conn = Conn::connect(Path::new(&path), None).await.unwrap();
    let v = conn.call("$/version", &[], Duration::from_secs(1)).await.unwrap();
    assert_eq!(v.as_str(), Some("mock-0.0.1"));
    let err = conn.call("nope", &[], Duration::from_secs(1)).await.unwrap_err();
    assert!(err.to_string().contains("method not available"), "{err}");
}

#[tokio::test]
async fn bench_runs_end_to_end() {
    let path = start_mock();
    let cfg = BenchConfig { warmup: 10, iters: 300, window: 8, sizes: vec![16, 4096, 70_000], ..Default::default() };
    let report = bench::run(&path, &cfg).await.unwrap();
    assert_eq!(report.router_version, "mock-0.0.1");
    assert_eq!(report.version_latency.n, 300);
    assert!(report.echo_registered.is_ok());
    assert_eq!(report.echo.len(), 3);
    for r in &report.echo {
        assert!(r.error.is_none(), "{r:?}");
        assert_eq!(r.mismatches, 0, "{r:?}");
        assert!(r.throughput.as_ref().unwrap().calls > 0);
    }
    bench::print(&report);
}

#[tokio::test]
async fn call_times_out_and_cleans_up() {
    // A socket that accepts but never answers.
    let path = std::env::temp_dir().join(format!("unoq-silent-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((s, _)) = listener.accept().await {
            held.push(s);
        }
    });
    let conn = Conn::connect(&path, None).await.unwrap();
    let err = conn.call("$/version", &[], Duration::from_millis(50)).await.unwrap_err();
    assert_eq!(err.to_string(), "timed out");
}
