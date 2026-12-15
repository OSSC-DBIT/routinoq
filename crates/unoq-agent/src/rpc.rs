//! Async MessagePack-RPC connection to `arduino-router` over its Unix socket.
//!
//! One reader task demultiplexes responses by msgid and, if a handler is installed, answers
//! requests the router forwards to methods this connection registered.

use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::oneshot;
use unoq_proto::{FrameLimits, Message, Params, encode, frame_len, is_nil};

/// Raw response parts (MessagePack-encoded).
#[derive(Debug)]
pub struct Reply {
    pub error: Vec<u8>,
    pub result: Vec<u8>,
}

#[derive(Debug)]
pub enum CallError {
    Io(io::Error),
    Timeout,
    Closed,
    /// The router or the remote method returned an error value.
    Remote(rmpv::Value),
    Encode,
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Io(e) => write!(f, "I/O error: {e}"),
            CallError::Timeout => write!(f, "timed out"),
            CallError::Closed => write!(f, "connection closed"),
            CallError::Remote(v) => write!(f, "remote error: {v}"),
            CallError::Encode => write!(f, "encode error"),
        }
    }
}

impl std::error::Error for CallError {}

impl From<io::Error> for CallError {
    fn from(e: io::Error) -> Self {
        CallError::Io(e)
    }
}

/// Answers a forwarded request: returns the MessagePack-encoded result, or an error message.
pub type Handler = Arc<dyn Fn(&str, Params<'_>) -> Result<Vec<u8>, String> + Send + Sync>;

pub struct Conn {
    writer: tokio::sync::Mutex<OwnedWriteHalf>,
    pending: Mutex<HashMap<u32, oneshot::Sender<Reply>>>,
    next_id: AtomicU32,
    handler: Option<Handler>,
}

impl Conn {
    pub async fn connect(path: &Path, handler: Option<Handler>) -> io::Result<Arc<Conn>> {
        let stream = UnixStream::connect(path).await?;
        let (rd, wr) = stream.into_split();
        let conn = Arc::new(Conn {
            writer: tokio::sync::Mutex::new(wr),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU32::new(1),
            handler,
        });
        let reader = Arc::clone(&conn);
        tokio::spawn(async move {
            if let Err(e) = reader.read_loop(rd).await {
                eprintln!("unoq-agent: connection reader stopped: {e}");
            }
            // Dropping the senders wakes every waiting caller with `Closed`.
            reader.pending.lock().unwrap_or_else(|p| p.into_inner()).clear();
        });
        Ok(conn)
    }

    async fn send(&self, bytes: &[u8]) -> io::Result<()> {
        self.writer.lock().await.write_all(bytes).await
    }

    /// Calls `method` with `n_params` already-encoded parameters.
    pub async fn call_raw(
        &self,
        method: &str,
        n_params: u32,
        params: &[u8],
        timeout: Duration,
    ) -> Result<Reply, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut frame = Vec::with_capacity(32 + method.len() + params.len());
        encode::request_header(&mut frame, id, method, n_params).map_err(|_| CallError::Encode)?;
        frame.extend_from_slice(params);

        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap_or_else(|p| p.into_inner()).insert(id, tx);
        if let Err(e) = self.send(&frame).await {
            self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
            return Err(e.into());
        }
        let reply = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => return Err(CallError::Closed),
            Err(_) => {
                self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                return Err(CallError::Timeout);
            }
        };
        if !is_nil(&reply.error) {
            return Err(CallError::Remote(decode_value(&reply.error)));
        }
        Ok(reply)
    }

    /// Calls `method` with `rmpv` values and decodes the result.
    pub async fn call(&self, method: &str, params: &[rmpv::Value], timeout: Duration) -> Result<rmpv::Value, CallError> {
        let mut encoded = Vec::new();
        for p in params {
            rmpv::encode::write_value(&mut encoded, p).map_err(|_| CallError::Encode)?;
        }
        let n = u32::try_from(params.len()).map_err(|_| CallError::Encode)?;
        let reply = self.call_raw(method, n, &encoded, timeout).await?;
        Ok(decode_value(&reply.result))
    }

    async fn read_loop(&self, mut rd: OwnedReadHalf) -> io::Result<()> {
        let mut buf: Vec<u8> = Vec::with_capacity(64 * 1024);
        loop {
            let mut start = 0;
            loop {
                match frame_len(&buf[start..], FrameLimits::LINUX) {
                    Ok(Some(n)) => {
                        let end = start + n;
                        self.dispatch(&buf[start..end]).await?;
                        start = end;
                    }
                    Ok(None) => break,
                    Err(e) => {
                        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("bad frame: {e:?}")));
                    }
                }
            }
            buf.drain(..start);
            if rd.read_buf(&mut buf).await? == 0 {
                return Ok(());
            }
        }
    }

    async fn dispatch(&self, frame: &[u8]) -> io::Result<()> {
        let msg = Message::parse(frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("bad message: {e:?}")))?;
        match msg {
            Message::Response { id, error, result } => {
                let waiter = self.pending.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
                if let Some(tx) = waiter {
                    let _ = tx.send(Reply { error: error.to_vec(), result: result.to_vec() });
                }
            }
            Message::Request { id, method, params } => {
                let mut out = Vec::new();
                let answer = match &self.handler {
                    Some(h) => h(method, params),
                    None => Err(format!("no handler for {method}")),
                };
                match answer {
                    Ok(result) => {
                        encode::response_ok_header(&mut out, id).map_err(|_| io::Error::other("encode"))?;
                        out.extend_from_slice(&result);
                    }
                    Err(msg) => {
                        encode::response_error(&mut out, id, 1, &msg).map_err(|_| io::Error::other("encode"))?;
                    }
                }
                self.send(&out).await?;
            }
            Message::Notification { .. } => {}
        }
        Ok(())
    }
}

pub fn decode_value(raw: &[u8]) -> rmpv::Value {
    let mut rd = raw;
    rmpv::decode::read_value(&mut rd).unwrap_or(rmpv::Value::Nil)
}
