//! Test peers: a fake MCU or client talking raw MessagePack-RPC to rrouter.
#![allow(dead_code)]

use std::time::Duration;

use rmpv::Value as V;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use unoq_proto::{FrameLimits, frame_len};

pub const T: Duration = Duration::from_secs(3);

pub struct Peer<R, W> {
    pub rd: R,
    pub wr: W,
    buf: Vec<u8>,
}

pub fn enc(v: &V) -> Vec<u8> {
    let mut out = Vec::new();
    rmpv::encode::write_value(&mut out, v).unwrap();
    out
}

pub fn dec(b: &[u8]) -> V {
    rmpv::decode::read_value(&mut &b[..]).unwrap()
}

pub fn req(id: u64, method: &str, params: Vec<V>) -> V {
    V::Array(vec![V::from(0), V::from(id), V::from(method), V::Array(params)])
}

pub fn resp(id: u64, err: V, res: V) -> V {
    V::Array(vec![V::from(1), V::from(id), err, res])
}

pub fn note(method: &str, params: Vec<V>) -> V {
    V::Array(vec![V::from(2), V::from(method), V::Array(params)])
}

pub fn rerr(code: i64, msg: &str) -> V {
    V::Array(vec![V::from(code), V::from(msg)])
}

impl<R: AsyncRead + Unpin, W: AsyncWrite + Unpin> Peer<R, W> {
    pub fn new(rd: R, wr: W) -> Self {
        Peer { rd, wr, buf: Vec::new() }
    }

    pub async fn send_raw(&mut self, b: &[u8]) {
        self.wr.write_all(b).await.unwrap();
        self.wr.flush().await.unwrap();
    }

    pub async fn send(&mut self, v: V) {
        self.send_raw(&enc(&v)).await;
    }

    /// Next whole frame as raw bytes, or None on EOF/timeout.
    pub async fn recv_raw_timeout(&mut self, t: Duration) -> Option<Vec<u8>> {
        let deadline = tokio::time::Instant::now() + t;
        loop {
            if let Ok(Some(n)) = frame_len(&self.buf, FrameLimits::LINUX) {
                return Some(self.buf.drain(..n).collect());
            }
            let mut chunk = [0u8; 4096];
            match tokio::time::timeout_at(deadline, self.rd.read(&mut chunk)).await {
                Ok(Ok(0)) | Ok(Err(_)) | Err(_) => return None,
                Ok(Ok(n)) => self.buf.extend_from_slice(&chunk[..n]),
            }
        }
    }

    pub async fn recv_raw(&mut self) -> Vec<u8> {
        self.recv_raw_timeout(T).await.expect("no frame within the timeout")
    }

    pub async fn recv(&mut self) -> V {
        dec(&self.recv_raw().await)
    }

    /// Request and wait for its response; returns (error, result).
    pub async fn call(&mut self, id: u64, method: &str, params: Vec<V>) -> (V, V) {
        self.send(req(id, method, params)).await;
        let r = self.recv().await;
        let a = r.as_array().expect("response array").clone();
        assert_eq!(a[0], V::from(1), "expected a response, got {r}");
        assert_eq!(a[1], V::from(id), "response id, got {r}");
        (a[2].clone(), a[3].clone())
    }

    /// True if the other side closed (EOF) within the timeout.
    pub async fn closed(&mut self) -> bool {
        let mut chunk = [0u8; 256];
        loop {
            match tokio::time::timeout(T, self.rd.read(&mut chunk)).await {
                Ok(Ok(0)) | Ok(Err(_)) => return true,
                Ok(Ok(_)) => continue,
                Err(_) => return false,
            }
        }
    }
}

pub fn ok(r: (V, V)) -> V {
    assert_eq!(r.0, V::Nil, "unexpected error {}", r.0);
    r.1
}
