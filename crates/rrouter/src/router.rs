//! The star router: every connection (the MCU's serial link, each Unix/TCP client) is a peer.
//! Mirrors `internal/msgpackrouter/router.go` (`Router.connectionLoop`, `registerMethod`,
//! `removeSingleMethodFromConnection`, `removeMethodsFromConnection`, `getConnectionForMethod`) and the
//! per-connection parts of `msgpackrpc/connection.go` (`Run`, `sendRequest`, `handleIncomingResponse`,
//! `SetMaxOutgoingMessageSize`).
//!
//! Single-threaded: everything runs on one tokio `LocalSet`, so state is `Rc`/`RefCell` and no borrow
//! is held across an `.await`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::rc::Rc;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc, oneshot};
use unoq_proto::{FrameError, FrameLimits, frame_len};

use crate::api::{Api, Reply};
use crate::rpc::{self, Packet, val};
use crate::{debug, error, info};

pub type ConnId = u64;

/// Frames waiting to be written to one peer. A full queue makes the sender wait, like the Go
/// router's synchronous writes (backpressure from a slow peer to whoever talks to it).
const OUT_QUEUE: usize = 64;

/// Largest single incoming message (the Go decoder has no limit; 1 MiB keeps memory bounded).
pub const LIMITS: FrameLimits = FrameLimits::LINUX;

const READ_CHUNK: usize = 8192;

pub enum SendError {
    /// `ErrBufferLimitExceeded`: the frame is larger than the peer's `$/setMaxMsgSize`.
    Limit(usize),
    Closed,
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::Limit(n) => write!(f, "buffer limit ({n} bytes) exceeded"),
            SendError::Closed => write!(f, "connection closed"),
        }
    }
}

/// A request we forwarded to this connection, waiting for its response (`outRequest`).
struct Pending {
    caller: ConnId,
    caller_id: u64,
    method: String,
}

pub struct Conn {
    pub id: ConnId,
    pub name: String,
    tx: mpsc::Sender<Vec<u8>>,
    /// `SetMaxOutgoingMessageSize` (none until the peer asks).
    max_out: Cell<Option<usize>>,
    /// `lastOutRequestsIndex`: ids of requests we send to this peer, 1, 2, ... (wrapping u32).
    next_out: Cell<u32>,
    pending: RefCell<HashMap<u64, Pending>>,
    kill: Notify,
    /// Hex-dump the traffic at debug level (`MsgpackDebugStream`, used for the serial port only).
    log_io: bool,
}

impl Conn {
    async fn send(&self, frame: Vec<u8>) -> Result<(), SendError> {
        if let Some(max) = self.max_out.get() {
            if frame.len() > max {
                return Err(SendError::Limit(max));
            }
        }
        self.tx.send(frame).await.map_err(|_| SendError::Closed)
    }

    fn next_id(&self) -> u64 {
        let n = self.next_out.get().wrapping_add(1);
        self.next_out.set(n);
        u64::from(n)
    }
}

pub struct Router {
    conns: RefCell<HashMap<ConnId, Rc<Conn>>>,
    /// Client-registered methods (`routes`).
    routes: RefCell<HashMap<String, ConnId>>,
    next_conn: Cell<ConnId>,
    /// Internal methods (`routesInternal`).
    api: Rc<Api>,
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

impl Router {
    pub fn new(api: Rc<Api>) -> Rc<Router> {
        Rc::new(Router { conns: RefCell::default(), routes: RefCell::default(), next_conn: Cell::new(0), api })
    }

    pub fn api(&self) -> &Rc<Api> {
        &self.api
    }

    /// `Router.Accept`: serve one peer; the receiver fires when the connection has ended and its
    /// routes are gone (`routerExit`).
    pub fn accept<R, W>(self: &Rc<Self>, rd: R, wr: W, name: impl Into<String>, log_io: bool) -> (ConnId, oneshot::Receiver<()>)
    where
        R: AsyncRead + Unpin + 'static,
        W: AsyncWrite + Unpin + 'static,
    {
        let id = self.next_conn.get() + 1;
        self.next_conn.set(id);
        let (tx, rx) = mpsc::channel(OUT_QUEUE);
        let conn = Rc::new(Conn {
            id,
            name: name.into(),
            tx,
            max_out: Cell::new(None),
            next_out: Cell::new(0),
            pending: RefCell::default(),
            kill: Notify::new(),
            log_io,
        });
        self.conns.borrow_mut().insert(id, conn.clone());
        let (done_tx, done_rx) = oneshot::channel();
        let me = self.clone();
        tokio::task::spawn_local(async move {
            me.connection_loop(conn, rd, wr, rx).await;
            let _ = done_tx.send(());
        });
        (id, done_rx)
    }

    /// Ask a connection to end (used by `$/serial/close`).
    pub fn kill(&self, id: ConnId) {
        if let Some(c) = self.conns.borrow().get(&id) {
            c.kill.notify_one();
        }
    }

    /// Who owns `method` (for tests and status).
    pub fn route_owner(&self, method: &str) -> Option<ConnId> {
        self.routes.borrow().get(method).copied()
    }

    pub fn connection_count(&self) -> usize {
        self.conns.borrow().len()
    }

    async fn connection_loop<R, W>(self: Rc<Self>, conn: Rc<Conn>, mut rd: R, wr: W, mut rx: mpsc::Receiver<Vec<u8>>)
    where
        R: AsyncRead + Unpin + 'static,
        W: AsyncWrite + Unpin + 'static,
    {
        let writer_failed = Rc::new(Notify::new());
        let wf = writer_failed.clone();
        let (name, log_io) = (conn.name.clone(), conn.log_io);
        let writer = tokio::task::spawn_local(async move {
            let mut wr = wr;
            while let Some(frame) = rx.recv().await {
                if log_io {
                    debug!(format!("Write to  {name}"), "data" => hex(&frame));
                }
                if let Err(e) = wr.write_all(&frame).await {
                    if log_io {
                        debug!(format!("Write error to {name}"), "err" => e);
                    }
                    wf.notify_one();
                    break;
                }
                if wr.flush().await.is_err() {
                    wf.notify_one();
                    break;
                }
            }
        });

        let mut buf: Vec<u8> = Vec::with_capacity(READ_CHUNK);
        let mut chunk = vec![0u8; READ_CHUNK];
        'conn: loop {
            // `Connection.Run`: handle every complete message already buffered
            loop {
                match frame_len(&buf, LIMITS) {
                    Ok(Some(n)) => {
                        let frame: Vec<u8> = buf.drain(..n).collect();
                        self.handle(&conn, &frame).await;
                    }
                    Ok(None) => break,
                    Err(FrameError::Invalid { offset }) => {
                        error!("Error in connection", "err" => format!("decoding packet: invalid MessagePack at byte {offset}"));
                        break 'conn;
                    }
                    Err(FrameError::TooLarge) => {
                        error!("Error in connection", "err" => format!("decoding packet: message larger than {} bytes", LIMITS.max_bytes));
                        break 'conn;
                    }
                }
            }
            tokio::select! {
                r = rd.read(&mut chunk) => match r {
                    Ok(0) => {
                        if conn.log_io {
                            debug!(format!("Read error from {}", conn.name), "err" => "EOF");
                        }
                        info!("Connection closed by peer");
                        break;
                    }
                    Ok(n) => {
                        if conn.log_io {
                            debug!(format!("Read from {}", conn.name), "data" => hex(&chunk[..n]));
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    Err(e) => {
                        error!("Error in connection", "err" => format!("decoding packet: can't read message: {e}"));
                        break;
                    }
                },
                _ = conn.kill.notified() => break,
                _ = writer_failed.notified() => break,
            }
        }

        // "Unregister the methods when the connection is terminated", then Close.
        self.routes.borrow_mut().retain(|_, owner| *owner != conn.id);
        self.conns.borrow_mut().remove(&conn.id);
        writer.abort();
    }

    async fn handle(self: &Rc<Self>, conn: &Rc<Conn>, frame: &[u8]) {
        match rpc::decode(frame) {
            Err(reason) => error!("Error in connection", "err" => format!("decoding packet: {reason}")),
            Ok(Packet::Request { id, method, params }) => self.on_request(conn, id, method, &params).await,
            Ok(Packet::Notification { method, params }) => self.on_notification(conn, method, &params).await,
            Ok(Packet::Response { id, error, result }) => self.on_response(conn, id, error, result).await,
        }
    }

    /// The request handler of `connectionLoop`.
    async fn on_request(self: &Rc<Self>, conn: &Rc<Conn>, id: u64, method: String, params: &[&[u8]]) {
        debug!("Received request", "method" => method, "params" => params.len());
        let n = params.len();
        let invalid_count = || val::error(1, &format!("invalid params: only one param is expected, got {n}"));
        match method.as_str() {
            "$/register" => {
                let r = if n != 1 {
                    Err(invalid_count())
                } else if let Some(m) = rpc::as_str(params[0]) {
                    self.register(&m, conn.id)
                } else {
                    Err(val::error(1, &format!("invalid params: expected string, got {}", rpc::go_type(params[0]))))
                };
                return self.reply(conn, id, &method, r).await;
            }
            "$/unregister" => {
                let r = if n != 1 {
                    Err(invalid_count())
                } else if let Some(m) = rpc::as_str(params[0]) {
                    if self.unregister(&m, conn.id) {
                        Ok(val::TRUE.to_vec())
                    } else {
                        Err(val::error(4, &format!("route not registered by this client: {m}")))
                    }
                } else {
                    Err(val::error(1, &format!("invalid params: expected string, got {}", rpc::go_type(params[0]))))
                };
                return self.reply(conn, id, &method, r).await;
            }
            "$/reset" => {
                let r = if n != 0 {
                    Err(val::error(1, "invalid params: no params are expected"))
                } else {
                    self.routes.borrow_mut().retain(|_, owner| *owner != conn.id);
                    Ok(val::TRUE.to_vec())
                };
                return self.reply(conn, id, &method, r).await;
            }
            "$/setMaxMsgSize" => {
                let r = match max_msg_size(params) {
                    Ok(size) => {
                        conn.max_out.set(Some(size));
                        Ok(val::TRUE.to_vec())
                    }
                    Err(msg) => Err(val::error(1, &msg)),
                };
                return self.reply(conn, id, &method, r).await;
            }
            _ => {}
        }

        if self.api.has(&method) {
            // Internal methods run as their own task: a blocking one (tcp/accept, udp/awaitPacket,
            // $/serial/close, ...) does not hold up the caller's other traffic. (In Go they run
            // inline in the caller's read loop.)
            let owned: Vec<Vec<u8>> = params.iter().map(|p| p.to_vec()).collect();
            let (me, conn, api) = (self.clone(), conn.clone(), self.api.clone());
            tokio::task::spawn_local(async move {
                let r = api.call(&method, &owned).await;
                me.reply(&conn, id, &method, r).await;
            });
            return;
        }

        let owner = self.owner_conn(&method);
        let Some(owner) = owner else {
            let r = Err(val::error(2, &format!("method {method} not available")));
            return self.reply(conn, id, &method, r).await;
        };
        // `SendRequestWithAsyncResult`: new id on the owner's side, remember who asked
        let rid = owner.next_id();
        owner.pending.borrow_mut().insert(rid, Pending { caller: conn.id, caller_id: id, method: method.clone() });
        match owner.send(rpc::request(rid, &method, params)).await {
            Ok(()) => {}
            Err(SendError::Limit(_)) => {
                owner.pending.borrow_mut().remove(&rid);
                error!("Request exceeded buffer limit", "method" => method);
                self.reply(conn, id, &method, Err(val::error(6, "message size exceeds the limit"))).await;
            }
            Err(e) => {
                owner.pending.borrow_mut().remove(&rid);
                error!("Failed to send request", "method" => method, "err" => e);
                self.reply(conn, id, &method, Err(val::error(3, &format!("failed to send request: sending request: {e}")))).await;
            }
        }
    }

    /// The notification handler of `connectionLoop`.
    async fn on_notification(self: &Rc<Self>, conn: &Rc<Conn>, method: String, params: &[&[u8]]) {
        debug!("Received notification", "method" => method, "params" => params.len());
        if method == "$/setMaxMsgSize" {
            match max_msg_size(params) {
                Ok(size) => conn.max_out.set(Some(size)),
                Err(msg) => error!(msg),
            }
            return;
        }
        if self.api.has(&method) {
            // "since it's a notification, discard the result"
            let owned: Vec<Vec<u8>> = params.iter().map(|p| p.to_vec()).collect();
            let api = self.api.clone();
            tokio::task::spawn_local(async move {
                let _ = api.call(&method, &owned).await;
            });
            return;
        }
        // "if the method is not registered, the notification is lost"
        let Some(owner) = self.owner_conn(&method) else { return };
        if let Err(e) = owner.send(rpc::notification(&method, params)).await {
            error!("Failed to send notification", "method" => method, "err" => format!("sending notification: {e}"));
        }
    }

    /// `handleIncomingResponse` + the forwarding `fwdRes` callback.
    async fn on_response(self: &Rc<Self>, conn: &Rc<Conn>, id: u64, error: &[u8], result: &[u8]) {
        let pending = conn.pending.borrow_mut().remove(&id);
        let Some(p) = pending else {
            error!("Error in connection", "err" => format!("invalid ID in request response '{id}': double answer or request not sent"));
            return;
        };
        debug!("Received response", "method" => p.method);
        let caller = self.conns.borrow().get(&p.caller).cloned();
        match caller {
            Some(c) => self.reply_raw(&c, p.caller_id, &p.method, error, result).await,
            None => error!("Error sending response", "err" => "the caller disconnected"),
        }
    }

    async fn reply(&self, conn: &Conn, id: u64, method: &str, r: Reply) {
        match r {
            Ok(result) => self.reply_raw(conn, id, method, val::NIL, &result).await,
            Err(err) => self.reply_raw(conn, id, method, &err, val::NIL).await,
        }
    }

    /// `fwdRes`: send `[1, id, error, result]`; if it is larger than the caller allows, send the
    /// "message size exceeds the limit" error instead.
    async fn reply_raw(&self, conn: &Conn, id: u64, method: &str, error: &[u8], result: &[u8]) {
        match conn.send(rpc::response(id, error, result)).await {
            Ok(()) => {}
            Err(SendError::Limit(_)) => {
                error!("Response exceeded buffer limit", "method" => method);
                let e = val::error(6, "message size exceeds the limit");
                if let Err(e) = conn.send(rpc::response(id, &e, val::NIL)).await {
                    error!("Error sending response", "err" => e);
                }
            }
            Err(e) => error!("Error sending response", "err" => e),
        }
    }

    fn owner_conn(&self, method: &str) -> Option<Rc<Conn>> {
        let owner = self.routes.borrow().get(method).copied()?;
        self.conns.borrow().get(&owner).cloned()
    }

    /// `registerMethod`: re-registering your own route is fine, anyone else's is not.
    fn register(&self, method: &str, conn: ConnId) -> Reply {
        let mut routes = self.routes.borrow_mut();
        match routes.get(method) {
            Some(owner) if *owner == conn => Ok(val::TRUE.to_vec()),
            Some(_) => Err(val::error(5, &format!("route already exists: {method}"))),
            None => {
                routes.insert(method.to_string(), conn);
                Ok(val::TRUE.to_vec())
            }
        }
    }

    /// `removeSingleMethodFromConnection`
    fn unregister(&self, method: &str, conn: ConnId) -> bool {
        let mut routes = self.routes.borrow_mut();
        if routes.get(method) == Some(&conn) {
            routes.remove(method);
            true
        } else {
            false
        }
    }
}

/// `$/setMaxMsgSize` parameter checks (same messages as Go).
fn max_msg_size(params: &[&[u8]]) -> Result<usize, String> {
    if params.len() != 1 {
        return Err(format!("invalid params: only one param is expected, got {}", params.len()));
    }
    let Some(size) = rpc::as_int(params[0]) else {
        return Err(format!("invalid params: expected int, got {}", rpc::go_type(params[0])));
    };
    if size <= 127 {
        return Err("invalid params: max buffer size must be greater than 127".into());
    }
    Ok(usize::try_from(size).unwrap_or(usize::MAX))
}
