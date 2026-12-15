//! The MCU monitor proxy: `internal/monitorapi/monitor-api.go`.
//!
//! A TCP listener (default 127.0.0.1:7500; arduino-router-serial.service bridges /dev/ttyGS0 to it
//! with socat). Bytes from any monitor client go into one 1024-byte pipe that the sketch drains with
//! `mon/read`; a full pipe makes the clients wait (`nio.Pipe(buffer.New(1024))`). `mon/write` sends to
//! every client, with a 500 ms deadline per client when there is more than one.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::rc::Rc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::Notify;

use crate::api::Reply;
use crate::rpc::{self, val};
use crate::{error, info};

const PIPE: usize = 1024;

struct Client {
    writer: tokio::sync::Mutex<OwnedWriteHalf>,
    kill: Notify,
}

#[derive(Default)]
pub struct Monitor {
    clients: RefCell<HashMap<u64, Rc<Client>>>,
    next: Cell<u64>,
    pipe: RefCell<VecDeque<u8>>,
    space: Notify,
    addr: Cell<Option<SocketAddr>>,
}

impl Monitor {
    /// `monitorapi.Register`: open the listener first; on failure the API is not registered.
    pub async fn start(addr: &str) -> std::io::Result<Rc<Monitor>> {
        let listener = TcpListener::bind(addr).await?;
        let mon = Rc::new(Monitor::default());
        mon.addr.set(listener.local_addr().ok());
        let m = mon.clone();
        tokio::task::spawn_local(async move { m.accept_loop(listener).await });
        Ok(mon)
    }

    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.addr.get()
    }

    async fn accept_loop(self: Rc<Self>, listener: TcpListener) {
        loop {
            let (stream, from) = match listener.accept().await {
                Ok(x) => x,
                Err(e) => {
                    error!("Failed to accept monitor connection", "error" => e);
                    return;
                }
            };
            info!("Accepted monitor connection", "from" => from);
            let (mut rd, wr) = stream.into_split();
            let id = self.next.get() + 1;
            self.next.set(id);
            let client = Rc::new(Client { writer: tokio::sync::Mutex::new(wr), kill: Notify::new() });
            self.clients.borrow_mut().insert(id, client.clone());
            let me = self.clone();
            tokio::task::spawn_local(async move {
                let mut buf = [0u8; PIPE];
                'client: loop {
                    let n = tokio::select! {
                        r = rd.read(&mut buf) => match r { Ok(0) | Err(_) => break, Ok(n) => n },
                        _ = client.kill.notified() => break,
                    };
                    // write into the pipe, waiting for room like a blocking pipe write
                    let mut rest = &buf[..n];
                    while !rest.is_empty() {
                        let free = PIPE - me.pipe.borrow().len();
                        if free == 0 {
                            tokio::select! {
                                _ = me.space.notified() => continue,
                                _ = client.kill.notified() => break 'client,
                            }
                        }
                        let take = free.min(rest.len());
                        me.pipe.borrow_mut().extend(&rest[..take]);
                        rest = &rest[take..];
                    }
                }
                me.close(id);
            });
        }
    }

    /// `close(conn)`: forget the client and close its socket. The client's reader task ends on
    /// `kill` and drops both socket halves (the write half shuts down the connection when dropped).
    fn close(&self, id: u64) {
        let gone = self.clients.borrow_mut().remove(&id);
        if let Some(c) = gone {
            c.kill.notify_one();
        }
    }

    pub async fn call(&self, method: &str, p: &[&[u8]]) -> Reply {
        match method {
            "mon/connected" => {
                if !p.is_empty() {
                    return Err(val::error(1, "Invalid number of parameters, expected no parameters"));
                }
                Ok(val::boolean(!self.clients.borrow().is_empty()))
            }
            "mon/read" => {
                if p.len() != 1 {
                    return Err(val::error(1, "Invalid number of parameters, expected max bytes to read"));
                }
                let Some(max) = rpc::as_uint(p[0]) else {
                    return Err(val::error(1, "Invalid parameter type, expected positive int for max bytes to read"));
                };
                let out: Vec<u8> = {
                    let mut pipe = self.pipe.borrow_mut();
                    let n = pipe.len().min(usize::try_from(max).unwrap_or(usize::MAX));
                    pipe.drain(..n).collect()
                };
                if !out.is_empty() {
                    self.space.notify_waiters();
                }
                Ok(val::bin(&out))
            }
            "mon/write" => {
                if p.len() != 1 {
                    return Err(val::error(1, "Invalid number of parameters, expected data to write"));
                }
                let Some(data) = rpc::as_bytes(p[0]) else {
                    return Err(val::error(1, "Invalid parameter type, expected []byte or string for data to write"));
                };
                let clients: Vec<(u64, Rc<Client>)> = self.clients.borrow().iter().map(|(k, v)| (*k, v.clone())).collect();
                let many = clients.len() > 1;
                for (id, c) in clients {
                    let write = async {
                        let mut w = c.writer.lock().await;
                        w.write_all(&data).await
                    };
                    let r = if many {
                        tokio::time::timeout(Duration::from_millis(500), write)
                            .await
                            .unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()))
                    } else {
                        write.await
                    };
                    if let Err(e) = r {
                        error!("Monitor connection lost, closing connection", "error" => e);
                        self.close(id);
                    }
                }
                Ok(val::uint(data.len() as u64))
            }
            "mon/reset" => {
                if !p.is_empty() {
                    return Err(val::error(1, "Invalid number of parameters, expected no parameters"));
                }
                let ids: Vec<u64> = self.clients.borrow().keys().copied().collect();
                for id in ids {
                    self.close(id);
                }
                info!("Monitor connection reset");
                Ok(val::TRUE.to_vec())
            }
            m => Err(val::error(2, &format!("method {m} not available"))),
        }
    }
}
