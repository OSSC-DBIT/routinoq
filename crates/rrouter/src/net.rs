//! The sketch's network bridge: `internal/network-api/network-api.go`. Same methods, parameters,
//! error codes and messages; the OS error texts after "...: " are Rust's rather than Go's.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf, ReadHalf, WriteHalf};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

use crate::api::Reply;
use crate::rpc::{self, val};

/// Largest single tcp/read the router will allocate (Go allocates whatever the caller asks for).
const MAX_READ: usize = 1 << 20;

fn err(code: u64, msg: &str) -> Reply {
    Err(val::error(code, msg))
}
const INVALID_SERVER_ADDRESS: &str = "Invalid parameter type, expected string for server address";
const INVALID_SERVER_PORT: &str = "Invalid parameter type, expected uint16 for server port";
const INVALID_UDP_CONN_ID: &str = "Invalid parameter type, expected int for UDP connection ID";
const INVALID_CONN_ID: &str = "Invalid parameter type, expected int for connection ID";
const INVALID_UDP_UINT_ID: &str = "Invalid parameter type, expected uint for UDP connection ID";

/// A TCP connection, plain or TLS (tcp/connectSSL).
pub enum Stream {
    Tcp(TcpStream),
    #[cfg(feature = "tls")]
    Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for Stream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(feature = "tls")]
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Stream::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(feature = "tls")]
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Tcp(s) => Pin::new(s).poll_flush(cx),
            #[cfg(feature = "tls")]
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Stream::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(feature = "tls")]
            Stream::Tls(s) => Pin::new(s.as_mut()).poll_shutdown(cx),
        }
    }
}

struct TcpConn {
    rd: tokio::sync::Mutex<ReadHalf<Stream>>,
    wr: tokio::sync::Mutex<WriteHalf<Stream>>,
}

impl TcpConn {
    fn new(s: Stream) -> Rc<TcpConn> {
        let (rd, wr) = tokio::io::split(s);
        Rc::new(TcpConn { rd: tokio::sync::Mutex::new(rd), wr: tokio::sync::Mutex::new(wr) })
    }
}

#[derive(Default)]
pub struct NetApi {
    /// `nextConnectionID` (shared by TCP connections, listeners and UDP sockets)
    next_id: Cell<u32>,
    tcp: RefCell<HashMap<u64, Rc<TcpConn>>>,
    listeners: RefCell<HashMap<u64, Rc<TcpListener>>>,
    udp: RefCell<HashMap<u64, Rc<UdpSocket>>>,
    udp_read: RefCell<HashMap<u64, Vec<u8>>>,
    udp_target: RefCell<HashMap<u64, SocketAddr>>,
    udp_write: RefCell<HashMap<u64, Vec<u8>>>,
}

/// `net.JoinHostPort` + resolution; an empty host means "all addresses" like Go's ":port".
async fn resolve(host: &str, port: u64) -> io::Result<Vec<SocketAddr>> {
    let port = u16::try_from(port).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid port {port}")))?;
    if host.is_empty() {
        return Ok(vec![SocketAddr::from(([0u16; 8], port)), SocketAddr::from(([0u8; 4], port))]);
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port)).await?.collect();
    if addrs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no address for {host}")));
    }
    Ok(addrs)
}

impl NetApi {
    /// `takeLockAndGenerateNextID`: next id not used by a TCP connection or listener.
    fn new_id(&self) -> u64 {
        loop {
            let n = self.next_id.get().wrapping_add(1);
            self.next_id.set(n);
            let id = u64::from(n);
            if !self.tcp.borrow().contains_key(&id) && !self.listeners.borrow().contains_key(&id) {
                return id;
            }
        }
    }

    fn conn(&self, id: u64) -> Option<Rc<TcpConn>> {
        self.tcp.borrow().get(&id).cloned()
    }

    pub async fn call(&self, method: &str, p: &[&[u8]]) -> Reply {
        match method {
            "tcp/connect" => self.tcp_connect(p).await,
            "tcp/listen" => self.tcp_listen(p).await,
            "tcp/closeListener" => self.tcp_close_listener(p),
            "tcp/accept" => self.tcp_accept(p).await,
            "tcp/read" => self.tcp_read(p).await,
            "tcp/write" => self.tcp_write(p).await,
            "tcp/close" => self.tcp_close(p).await,
            "tcp/connectSSL" => self.tcp_connect_ssl(p).await,
            "udp/connect" => self.udp_connect(p).await,
            "udp/beginPacket" => self.udp_begin(p).await,
            "udp/write" => self.udp_write(p),
            "udp/endPacket" => self.udp_end(p).await,
            "udp/awaitPacket" => self.udp_await(p).await,
            "udp/read" => self.udp_read(p),
            "udp/dropPacket" => self.udp_drop(p),
            "udp/close" => self.udp_close(p),
            m => err(2, &format!("method {m} not available")),
        }
    }

    // ------------------------------------------------------------------------------------- TCP

    async fn tcp_connect(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 {
            return err(1, "Invalid number of parameters, expected server address and port");
        }
        let Some(host) = rpc::as_str(p[0]) else { return err(1, INVALID_SERVER_ADDRESS) };
        let Some(port) = rpc::as_uint(p[1]) else { return err(1, INVALID_SERVER_PORT) };
        let stream = match resolve(&host, port).await {
            Ok(addrs) => TcpStream::connect(&addrs[..]).await,
            Err(e) => Err(e),
        };
        match stream {
            Ok(s) => {
                let id = self.new_id();
                self.tcp.borrow_mut().insert(id, TcpConn::new(Stream::Tcp(s)));
                Ok(val::uint(id))
            }
            Err(e) => err(2, &format!("Failed to connect to server: {e}")),
        }
    }

    async fn tcp_listen(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 {
            return err(1, "Invalid number of parameters, expected listen address and port");
        }
        let Some(host) = rpc::as_str(p[0]) else {
            return err(1, "Invalid parameter type, expected string for listen address");
        };
        let Some(port) = rpc::as_uint(p[1]) else {
            return err(1, "Invalid parameter type, expected uint16 for listen port");
        };
        let listener = match resolve(&host, port).await {
            Ok(addrs) => TcpListener::bind(&addrs[..]).await,
            Err(e) => Err(e),
        };
        match listener {
            Ok(l) => {
                let id = self.new_id();
                self.listeners.borrow_mut().insert(id, Rc::new(l));
                Ok(val::uint(id))
            }
            Err(e) => err(2, &format!("Failed to start listening on address: {e}")),
        }
    }

    async fn tcp_accept(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Invalid number of parameters, expected listener ID");
        }
        let Some(id) = rpc::as_uint(p[0]) else {
            return err(1, "Invalid parameter type, expected int for listener ID");
        };
        let Some(l) = self.listeners.borrow().get(&id).cloned() else {
            return err(2, &format!("Listener not found for ID: {id}"));
        };
        match l.accept().await {
            Ok((s, _)) => {
                let cid = self.new_id();
                self.tcp.borrow_mut().insert(cid, TcpConn::new(Stream::Tcp(s)));
                Ok(val::uint(cid))
            }
            Err(e) => err(3, &format!("Failed to accept connection: {e}")),
        }
    }

    async fn tcp_close(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Invalid number of parameters, expected connection ID");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_CONN_ID) };
        let Some(c) = self.tcp.borrow_mut().remove(&id) else {
            return err(2, &format!("Connection not found for ID: {id}"));
        };
        // "We do not return an error to the caller if the close operation fails"
        let r = c.wr.lock().await.shutdown().await;
        Ok(val::str(&r.err().map(|e| e.to_string()).unwrap_or_default()))
    }

    fn tcp_close_listener(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Invalid number of parameters, expected listener ID");
        }
        let Some(id) = rpc::as_uint(p[0]) else {
            return err(1, "Invalid parameter type, expected int for listener ID");
        };
        if self.listeners.borrow_mut().remove(&id).is_none() {
            return err(2, &format!("Listener not found for ID: {id}"));
        }
        Ok(val::str(""))
    }

    async fn tcp_read(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 && p.len() != 3 {
            return err(1, "Invalid number of parameters, expected (connection ID, max bytes to read[, optional timeout in ms])");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_CONN_ID) };
        let Some(c) = self.conn(id) else { return err(2, &format!("Connection not found for ID: {id}")) };
        let Some(max) = rpc::as_uint(p[1]) else {
            return err(1, "Invalid parameter type, expected int for max bytes to read");
        };
        // two params: a 1 ms deadline ("no way to set a 0 ms timeout"); a third param > 0: that
        // many ms; <= 0: no deadline
        let deadline = if p.len() == 2 {
            Some(Duration::from_millis(1))
        } else {
            match rpc::as_int(p[2]) {
                None => return err(1, "Invalid parameter type, expected int for timeout in ms"),
                Some(ms) if ms > 0 => Some(Duration::from_millis(ms as u64)),
                Some(_) => None,
            }
        };
        let mut buf = vec![0u8; usize::try_from(max).unwrap_or(MAX_READ).min(MAX_READ)];
        let mut rd = c.rd.lock().await;
        let r = match deadline {
            Some(d) => match tokio::time::timeout(d, rd.read(&mut buf)).await {
                Ok(r) => r,
                Err(_) => Ok(usize::MAX), // timeout: empty read
            },
            None => rd.read(&mut buf).await,
        };
        match r {
            Ok(usize::MAX) => Ok(val::bin(&[])),
            Ok(0) if !buf.is_empty() => err(3, "Failed to read from connection: EOF"),
            Ok(n) => Ok(val::bin(&buf[..n])),
            Err(e) => err(3, &format!("Failed to read from connection: {e}")),
        }
    }

    async fn tcp_write(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 {
            return err(1, "Invalid number of parameters, expected (connection ID, data to write)");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_CONN_ID) };
        let Some(c) = self.conn(id) else { return err(2, &format!("Connection not found for ID: {id}")) };
        let Some(data) = rpc::as_bytes(p[1]) else {
            return err(1, "Invalid parameter type, expected []byte or string for data to write");
        };
        let mut wr = c.wr.lock().await;
        match async { wr.write_all(&data).await?; wr.flush().await }.await {
            Ok(()) => Ok(val::uint(data.len() as u64)),
            Err(e) => err(3, &format!("Failed to write to connection: {e}")),
        }
    }

    async fn tcp_connect_ssl(&self, p: &[&[u8]]) -> Reply {
        // Go accepts 1..=3 params and then reads params[1], which panics (and crashes the router)
        // with one param; here that case gets the parameter-count error instead.
        if p.len() < 2 || p.len() > 3 {
            return err(1, "Invalid number of parameters, expected server address, port and optional TLS cert");
        }
        let Some(host) = rpc::as_str(p[0]) else { return err(1, INVALID_SERVER_ADDRESS) };
        let Some(port) = rpc::as_uint(p[1]) else { return err(1, INVALID_SERVER_PORT) };
        let cert = if p.len() == 3 {
            match rpc::as_str(p[2]) {
                Some(c) => c,
                None => return err(1, "Invalid parameter type, expected string for TLS cert"),
            }
        } else {
            String::new()
        };
        #[cfg(feature = "tls")]
        {
            match crate::tls::connect(&host, port, &cert).await {
                Ok(s) => {
                    let id = self.new_id();
                    self.tcp.borrow_mut().insert(id, TcpConn::new(Stream::Tls(Box::new(s))));
                    Ok(val::uint(id))
                }
                Err(crate::tls::Error::BadCert) => err(1, "Failed to parse TLS certificate"),
                Err(crate::tls::Error::Io(e)) => err(2, &format!("Failed to connect to server: {e}")),
            }
        }
        #[cfg(not(feature = "tls"))]
        {
            let _ = (host, port, cert);
            err(2, "Failed to connect to server: TLS support not built into rrouter")
        }
    }

    // ------------------------------------------------------------------------------------- UDP

    async fn udp_connect(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 {
            return err(1, "Invalid number of parameters, expected server address and port");
        }
        let Some(host) = rpc::as_str(p[0]) else { return err(1, INVALID_SERVER_ADDRESS) };
        let Some(port) = rpc::as_uint(p[1]) else { return err(1, INVALID_SERVER_PORT) };
        // `net.ListenUDP("udp", addr)`: despite the name this binds a local UDP socket
        let addrs = match resolve(&host, port).await {
            Ok(a) => a,
            Err(e) => return err(2, &format!("Failed to resolve UDP address: {e}")),
        };
        match UdpSocket::bind(&addrs[..]).await {
            Ok(s) => {
                let id = self.new_id();
                self.udp.borrow_mut().insert(id, Rc::new(s));
                Ok(val::uint(id))
            }
            Err(e) => err(2, &format!("Failed to connect to server: {e}")),
        }
    }

    async fn udp_begin(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 3 {
            return err(1, "Invalid number of parameters, expected udpConnId, dest address, dest port");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_CONN_ID) };
        let Some(host) = rpc::as_str(p[1]) else { return err(1, INVALID_SERVER_ADDRESS) };
        let Some(port) = rpc::as_uint(p[2]) else { return err(1, INVALID_SERVER_PORT) };
        if !self.udp.borrow().contains_key(&id) {
            return err(2, &format!("UDP connection not found for ID: {id}"));
        }
        let target = match resolve(&host, port).await {
            Ok(a) => a[0],
            Err(e) => return err(3, &format!("Failed to resolve target address: {e}")),
        };
        self.udp_target.borrow_mut().insert(id, target);
        self.udp_write.borrow_mut().insert(id, Vec::new());
        Ok(val::TRUE.to_vec())
    }

    fn udp_write(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 {
            return err(1, "Invalid number of parameters, expected udpConnId, payload");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_CONN_ID) };
        let Some(data) = rpc::as_bytes(p[1]) else {
            return err(1, "Invalid parameter type, expected []byte or string for data to write");
        };
        match self.udp_write.borrow_mut().get_mut(&id) {
            Some(buf) => {
                buf.extend_from_slice(&data);
                Ok(val::uint(data.len() as u64))
            }
            None => err(2, &format!("UDP connection not found for ID: {id}")),
        }
    }

    async fn udp_end(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Invalid number of parameters, expected expected udpConnId");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_CONN_ID) };
        let Some(sock) = self.udp.borrow().get(&id).cloned() else {
            return err(2, &format!("UDP connection not found for ID: {id}"));
        };
        let buf = self.udp_write.borrow_mut().remove(&id);
        let target = self.udp_target.borrow_mut().remove(&id);
        let (Some(buf), Some(target)) = (buf, target) else {
            return err(3, &format!("No UDP packet begun for ID: {id}"));
        };
        match sock.send_to(&buf, target).await {
            Ok(n) => Ok(val::uint(n as u64)),
            Err(e) => err(4, &format!("Failed to write to UDP connection: {e}")),
        }
    }

    async fn udp_await(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 && p.len() != 2 {
            return err(1, "Invalid number of parameters, expected (UDP connection ID[, optional timeout in ms])");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_UINT_ID) };
        let mut deadline = None;
        if p.len() == 2 {
            match rpc::as_int(p[1]) {
                None => return err(1, "Invalid parameter type, expected int for timeout in ms"),
                Some(ms) if ms > 0 => deadline = Some(Duration::from_millis(ms as u64)),
                Some(_) => {}
            }
        }
        let Some(sock) = self.udp.borrow().get(&id).cloned() else {
            return err(2, &format!("UDP connection not found for ID: {id}"));
        };
        let mut buf = vec![0u8; 64 * 1024];
        let r = match deadline {
            Some(d) => match tokio::time::timeout(d, sock.recv_from(&mut buf)).await {
                Ok(r) => r,
                Err(_) => return err(5, "Timeout"),
            },
            None => sock.recv_from(&mut buf).await,
        };
        match r {
            Ok((n, from)) => {
                buf.truncate(n);
                self.udp_read.borrow_mut().insert(id, buf);
                Ok(val::array(&[val::uint(n as u64), val::str(&from.ip().to_string()), val::uint(u64::from(from.port()))]))
            }
            Err(e) => err(3, &format!("Failed to read from UDP connection: {e}")),
        }
    }

    fn udp_drop(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 && p.len() != 2 {
            return err(1, "Invalid number of parameters, expected (UDP connection ID[, optional timeout in ms])");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_UINT_ID) };
        self.udp_read.borrow_mut().remove(&id);
        Ok(val::TRUE.to_vec())
    }

    fn udp_read(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 2 && p.len() != 3 {
            return err(1, "Invalid number of parameters, expected (UDP connection ID, max bytes to read)");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_UINT_ID) };
        let Some(max) = rpc::as_uint(p[1]) else {
            return err(1, "Invalid parameter type, expected uint for max bytes to read");
        };
        let mut bufs = self.udp_read.borrow_mut();
        let Some(buf) = bufs.get_mut(&id) else {
            return Ok(val::NIL.to_vec()); // Go: a nil []byte encodes as nil
        };
        let max = usize::try_from(max).unwrap_or(usize::MAX);
        if buf.len() > max {
            // "keep the remainder of the buffer for the next read"
            let out: Vec<u8> = buf.drain(..max).collect();
            Ok(val::bin(&out))
        } else {
            let out = bufs.remove(&id).unwrap_or_default();
            Ok(val::bin(&out))
        }
    }

    fn udp_close(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Invalid number of parameters, expected UDP connection ID");
        }
        let Some(id) = rpc::as_uint(p[0]) else { return err(1, INVALID_UDP_UINT_ID) };
        let sock = self.udp.borrow_mut().remove(&id);
        self.udp_read.borrow_mut().remove(&id);
        if sock.is_none() {
            return err(2, &format!("UDP connection not found for ID: {id}"));
        }
        Ok(val::str(""))
    }
}
