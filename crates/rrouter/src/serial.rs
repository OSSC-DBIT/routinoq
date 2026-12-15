//! The MCU link: the serial port and `$/serial/open` / `$/serial/close` (main.go `startRouter`).
//!
//! Opening follows go.bug.st/serial v1.6.4 `nativeOpen` + `SetMode`: open O_RDWR|O_NOCTTY|O_NDELAY,
//! raw mode (`setRawMode`: CREAD|CLOCAL, no canonical/echo/signals, no XON/XOFF, no CR/NL mapping, no
//! OPOST, VMIN=1 VTIME=0), RTS/CTS flow control explicitly off, 8 data bits, no parity, 1 stop bit, the
//! requested baud rate (arbitrary rates through termios2 on Linux), modem bits left as the kernel set
//! them (InitialStatusBits is nil), then TIOCEXCL. All through rustix's safe termios API. The
//! descriptor stays non-blocking and is driven by tokio's reactor; registering it there is the one
//! `unsafe` call of this module (tokio made `AsyncFd` registration an unsafe fn; see `from_fd`).
//!
//! Reconnecting follows the serial goroutine: open; on failure wait for the device node to appear and
//! try again; when the connection fails or `$/serial/close` asks, close it and wait for the router to
//! drop it; `$/serial/close` answers only once the port is closed.

use std::cell::{Cell, RefCell};
use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::pin::Pin;
use std::rc::{Rc, Weak};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use rustix::fs::{Mode, OFlags};
use rustix::termios::{self, ControlModes, InputModes, LocalModes, OptionalActions, OutputModes, SpecialCodeIndex};
use tokio::io::unix::AsyncFd;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{Notify, oneshot};

use crate::api::Reply;
use crate::router::Router;
use crate::rpc::{self, val};
use crate::{debug, info};

/// An open serial port (or any tty, e.g. a pty in tests) driven by the reactor.
pub struct SerialPort {
    fd: AsyncFd<OwnedFd>,
}

fn configure(fd: &OwnedFd, baud: u32) -> io::Result<()> {
    let mut t = termios::tcgetattr(fd)?;
    // setRawMode
    t.control_modes |= ControlModes::CREAD | ControlModes::CLOCAL;
    t.local_modes &= !(LocalModes::ICANON
        | LocalModes::ECHO
        | LocalModes::ECHOE
        | LocalModes::ECHOK
        | LocalModes::ECHONL
        | LocalModes::ECHOCTL
        | LocalModes::ECHOPRT
        | LocalModes::ECHOKE
        | LocalModes::ISIG
        | LocalModes::IEXTEN);
    t.input_modes &= !(InputModes::IXON
        | InputModes::IXOFF
        | InputModes::IXANY
        | InputModes::INPCK
        | InputModes::IGNPAR
        | InputModes::PARMRK
        | InputModes::ISTRIP
        | InputModes::IGNBRK
        | InputModes::BRKINT
        | InputModes::INLCR
        | InputModes::IGNCR
        | InputModes::ICRNL);
    #[cfg(target_os = "linux")]
    {
        t.input_modes &= !InputModes::IUCLC;
    }
    t.output_modes &= !OutputModes::OPOST;
    t.special_codes[SpecialCodeIndex::VMIN] = 1;
    t.special_codes[SpecialCodeIndex::VTIME] = 0;
    // setTermSettingsCtsRts(false)
    t.control_modes &= !ControlModes::CRTSCTS;
    // NoParity, 8 data bits, OneStopBit
    t.control_modes &= !(ControlModes::PARENB | ControlModes::PARODD);
    #[cfg(target_os = "linux")]
    {
        t.control_modes &= !ControlModes::CMSPAR;
    }
    t.input_modes &= !InputModes::INPCK;
    t.control_modes = (t.control_modes & !ControlModes::CSIZE) | ControlModes::CS8;
    t.control_modes &= !ControlModes::CSTOPB;
    t.set_speed(baud)?;
    termios::tcsetattr(fd, OptionalActions::Now, &t)?;
    Ok(())
}

impl SerialPort {
    pub fn open(path: &str, baud: i64) -> io::Result<SerialPort> {
        let baud = u32::try_from(baud).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, format!("invalid baud rate {baud}")))?;
        let fd = rustix::fs::open(path, OFlags::RDWR | OFlags::NOCTTY | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty())?;
        configure(&fd, baud)?;
        // acquireExclusiveAccess (its error is ignored in Go too)
        let _ = termios::ioctl_tiocexcl(&fd);
        Self::from_fd(fd)
    }

    /// Wrap an already-open tty or pty descriptor (made non-blocking here).
    pub fn from_fd(fd: OwnedFd) -> io::Result<SerialPort> {
        let flags = rustix::fs::fcntl_getfl(&fd)?;
        rustix::fs::fcntl_setfl(&fd, flags | OFlags::NONBLOCK)?;
        // SAFETY: an `OwnedFd` is a valid, open descriptor that this `AsyncFd` owns for its whole
        // lifetime, and `as_raw_fd` always returns that same descriptor: exactly the contract of
        // `register` (the deprecated `AsyncFd::new` did the same without stating it).
        let fd = unsafe { AsyncFd::register(fd) }.map_err(io::Error::from)?;
        Ok(SerialPort { fd })
    }
}

/// go.bug.st/serial `(*unixPort).Close` calls releaseExclusiveAccess (TIOCNXCL) before closing the
/// descriptor. Without it, the exclusive flag from TIOCEXCL can outlive the descriptor (the tty stays
/// allocated while anything else holds it, e.g. a pty master), and every later open by a non-root
/// process fails with EBUSY, so `$/serial/open` after `$/serial/close` would never reopen the port.
impl Drop for SerialPort {
    fn drop(&mut self) {
        let _ = termios::ioctl_tiocnxcl(self.fd.get_ref());
    }
}

impl AsyncRead for SerialPort {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        loop {
            let mut guard = ready!(self.fd.poll_read_ready(cx))?;
            let unfilled = buf.initialize_unfilled();
            match guard.try_io(|inner| rustix::io::read(inner.get_ref(), &mut *unfilled).map_err(io::Error::from)) {
                Ok(Ok(n)) => {
                    buf.advance(n);
                    return Poll::Ready(Ok(()));
                }
                // EIO from a tty whose other side went away (hangup): treat as end of stream
                Ok(Err(e)) if e.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => return Poll::Ready(Ok(())),
                Ok(Err(e)) => return Poll::Ready(Err(e)),
                Err(_would_block) => continue,
            }
        }
    }
}

impl AsyncWrite for SerialPort {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<io::Result<usize>> {
        loop {
            let mut guard = ready!(self.fd.poll_write_ready(cx))?;
            match guard.try_io(|inner| rustix::io::write(inner.get_ref(), data).map_err(io::Error::from)) {
                Ok(r) => return Poll::Ready(r),
                Err(_would_block) => continue,
            }
        }
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// `$/serial/open|close` state and the reconnect loop.
pub struct SerialCtl {
    path: String,
    baud: i64,
    /// `serialCloseSignal != nil`
    want_open: Cell<bool>,
    changed: Notify,
    closed_waiters: RefCell<Vec<oneshot::Sender<()>>>,
    router: RefCell<Weak<Router>>,
    /// open attempts, for status and tests
    pub opens: Cell<u64>,
}

impl SerialCtl {
    pub fn new(path: &str, baud: i64) -> Rc<SerialCtl> {
        Rc::new(SerialCtl {
            path: path.to_string(),
            baud,
            want_open: Cell::new(true),
            changed: Notify::new(),
            closed_waiters: RefCell::default(),
            router: RefCell::new(Weak::new()),
            opens: Cell::new(0),
        })
    }

    pub fn attach(&self, router: &Rc<Router>) {
        *self.router.borrow_mut() = Rc::downgrade(router);
    }

    pub fn is_open_wanted(&self) -> bool {
        self.want_open.get()
    }

    /// The serial goroutine.
    pub async fn run(self: Rc<Self>) {
        loop {
            while !self.want_open.get() {
                // serialClosed.Broadcast()
                for w in self.closed_waiters.borrow_mut().drain(..) {
                    let _ = w.send(());
                }
                self.changed.notified().await;
            }
            debug!("Opening serial connection", "serial" => self.path);
            match SerialPort::open(&self.path, self.baud) {
                Err(e) => {
                    debug!("Failed to open serial port. Wait for it...", "serial" => self.path, "err" => e);
                    self.wait_for_port().await;
                }
                Ok(port) => {
                    self.opens.set(self.opens.get() + 1);
                    info!("Opened serial connection", "serial" => self.path);
                    let Some(router) = self.router.borrow().upgrade() else { return };
                    let (rd, wr) = tokio::io::split(port);
                    let (id, done) = router.accept(rd, wr, self.path.clone(), true);
                    tokio::pin!(done);
                    // wait for the close command from RPC or for a failure of the serial port
                    tokio::select! {
                        _ = &mut done => debug!("Serial port failed connection"),
                        _ = self.close_requested() => {
                            router.kill(id);
                            let _ = (&mut done).await; // in any case, wait for the router to drop it
                        }
                    }
                }
            }
        }
    }

    async fn close_requested(&self) {
        while self.want_open.get() {
            self.changed.notified().await;
        }
    }

    /// `waitForPort`: return once the device node exists (Go watches with fsnotify; polling every
    /// 250 ms here). If it already exists but cannot be opened (busy, permissions), Go retries at
    /// once in a tight loop; this waits 1 s between attempts.
    async fn wait_for_port(&self) {
        if Path::new(&self.path).symlink_metadata().is_ok() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = self.changed.notified() => {}
            }
            return;
        }
        while self.want_open.get() && Path::new(&self.path).symlink_metadata().is_err() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                _ = self.changed.notified() => {}
            }
        }
    }

    fn check_params(&self, p: &[&[u8]], verb: &str) -> Result<String, Vec<u8>> {
        if p.len() != 1 {
            return Err(val::error(1, "Invalid number of parameters"));
        }
        let Some(address) = rpc::as_str(p[0]) else { return Err(val::error(1, "Invalid parameter type")) };
        info!(format!("Request for {verb} serial port"), "serial" => address);
        if address != self.path {
            return Err(val::error(1, "Invalid serial port address"));
        }
        Ok(address)
    }

    pub async fn call(&self, method: &str, p: &[&[u8]]) -> Reply {
        match method {
            "$/serial/open" => {
                self.check_params(p, "opening")?;
                if !self.want_open.get() {
                    self.want_open.set(true);
                    self.changed.notify_one();
                }
                Ok(val::TRUE.to_vec())
            }
            "$/serial/close" => {
                self.check_params(p, "closing")?;
                if self.want_open.get() {
                    self.want_open.set(false);
                    let (tx, rx) = oneshot::channel();
                    self.closed_waiters.borrow_mut().push(tx);
                    self.changed.notify_one();
                    let _ = rx.await; // serialClosed.Wait()
                }
                Ok(val::TRUE.to_vec())
            }
            m => Err(val::error(2, &format!("method {m} not available"))),
        }
    }
}
