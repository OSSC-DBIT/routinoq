//! The listening socket: only allowed addresses get a connection, at most `max` at a time, and one that
//! is silent for half a minute is closed. The page is open to every program on the server, so none of
//! them should be able to use up the router. Also counts the bytes moved (sample::Own).

use crate::config::Config;
use crate::sample::Own;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::task::{Context, Poll, ready};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::{Instant, Sleep};

const IDLE: Duration = Duration::from_secs(30);
/// Ethernet, IPv4 and TCP headers (with timestamps) of one frame, and the data it carries.
const FRAME: u64 = 14 + 20 + 32;
const SEGMENT: u64 = 1448;

#[derive(Debug, Default)]
pub struct Meter {
    rx: AtomicU64,
    tx: AtomicU64,
}

impl Meter {
    pub fn own(&self) -> Own {
        Own { rx: self.rx.load(Relaxed), tx: self.tx.load(Relaxed) }
    }

    /// `n` bytes of data one way, and about one acknowledgement back.
    fn add(&self, data: &AtomicU64, acks: &AtomicU64, n: usize) {
        let n = n as u64;
        if n > 0 {
            data.fetch_add(n + n.div_ceil(SEGMENT) * FRAME, Relaxed);
            acks.fetch_add(FRAME, Relaxed);
        }
    }
}

pub struct Gate {
    listener: TcpListener,
    cfg: Arc<Config>,
    slots: Arc<Semaphore>,
    meter: Arc<Meter>,
}

impl Gate {
    pub fn new(listener: TcpListener, cfg: Arc<Config>, meter: Arc<Meter>) -> Gate {
        let slots = Arc::new(Semaphore::new(cfg.max_connections));
        Gate { listener, cfg, slots, meter }
    }
}

impl axum::serve::Listener for Gate {
    type Io = Conn;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Conn, SocketAddr) {
        loop {
            match self.listener.accept().await {
                // not allowed, or no free slot: closed at once
                Ok((stream, peer)) => {
                    if !self.cfg.allowed(peer.ip()) {
                        continue;
                    }
                    let Ok(slot) = self.slots.clone().try_acquire_owned() else { continue };
                    return (Conn { stream, idle: Box::pin(tokio::time::sleep(IDLE)), meter: self.meter.clone(), _slot: slot }, peer);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused) => {}
                Err(e) => {
                    eprintln!("rdash: accept: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

pub struct Conn {
    stream: TcpStream,
    idle: Pin<Box<Sleep>>,
    meter: Arc<Meter>,
    _slot: OwnedSemaphorePermit,
}

impl Conn {
    fn progress(&mut self) {
        self.idle.as_mut().reset(Instant::now() + IDLE);
    }

    /// Pending, or an error once the connection has been silent for too long.
    fn wait<T>(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        ready!(self.idle.as_mut().poll(cx));
        Poll::Ready(Err(io::ErrorKind::TimedOut.into()))
    }
}

impl AsyncRead for Conn {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.stream).poll_read(cx, buf) {
            Poll::Ready(r) => {
                self.meter.add(&self.meter.rx, &self.meter.tx, buf.filled().len() - before);
                self.progress();
                Poll::Ready(r)
            }
            Poll::Pending => self.wait(cx),
        }
    }
}

impl AsyncWrite for Conn {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        match Pin::new(&mut self.stream).poll_write(cx, buf) {
            Poll::Ready(r) => {
                self.meter.add(&self.meter.tx, &self.meter.rx, *r.as_ref().unwrap_or(&0));
                self.progress();
                Poll::Ready(r)
            }
            Poll::Pending => self.wait(cx),
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}
