//! Bluetooth HCI passthrough for the sketch: `internal/hciapi/hci-api_linux.go` (Linux only; on other
//! systems the Go router registers none of these methods either).
//!
//! `unsafe` is confined to this module: an AF_BLUETOOTH raw socket, the HCIDEVDOWN ioctl, binding a
//! `sockaddr_hci` (HCI_CHANNEL_USER), SO_RCVTIMEO and poll(2). Neither std, socket2 nor rustix offer a
//! Bluetooth socket address, so these go through libc directly, each call with its own SAFETY note.

use std::cell::Cell;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use crate::api::Reply;
use crate::rpc::{self, val};
use crate::{debug, error, info};

const BTPROTO_HCI: libc::c_int = 1;
const HCI_CHANNEL_USER: u16 = 1;
/// `_IOW('H', 202, int)` from <bluetooth/hci.h>, as in the Go source.
const HCIDEVDOWN: libc::c_ulong = 0x400448CA;

#[repr(C)]
struct SockaddrHci {
    family: libc::sa_family_t,
    dev: u16,
    channel: u16,
}

#[derive(Default)]
pub struct Hci {
    sock: Cell<Option<OwnedFd>>,
}

fn last() -> io::Error {
    io::Error::last_os_error()
}

fn err(code: u64, msg: &str) -> Reply {
    Err(val::error(code, msg))
}

fn open_device(dev: u16) -> Result<OwnedFd, (&'static str, io::Error)> {
    // SAFETY: plain socket(2); the result is checked and owned immediately.
    let fd = unsafe { libc::socket(libc::AF_BLUETOOTH, libc::SOCK_RAW | libc::SOCK_CLOEXEC, BTPROTO_HCI) };
    if fd < 0 {
        return Err(("Failed to create HCI socket: ", last()));
    }
    // SAFETY: `fd` is a fresh, valid descriptor we own from here on.
    let owned = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: HCIDEVDOWN takes the device number as an int argument by value.
    if unsafe { libc::ioctl(owned.as_raw_fd(), HCIDEVDOWN as _, libc::c_int::from(dev)) } < 0 {
        return Err(("Failed to bring down HCI device: ", last()));
    }
    let addr = SockaddrHci { family: libc::AF_BLUETOOTH as libc::sa_family_t, dev, channel: HCI_CHANNEL_USER };
    // SAFETY: `addr` is a properly initialised sockaddr_hci and the length matches its size.
    let r = unsafe {
        libc::bind(
            owned.as_raw_fd(),
            (&addr as *const SockaddrHci).cast(),
            std::mem::size_of::<SockaddrHci>() as libc::socklen_t,
        )
    };
    if r < 0 {
        return Err(("Failed to bind to HCI device: ", last()));
    }
    Ok(owned)
}

impl Hci {
    fn with_fd<T>(&self, f: impl FnOnce(&OwnedFd) -> T) -> Option<T> {
        let fd = self.sock.take()?;
        let r = f(&fd);
        self.sock.set(Some(fd));
        Some(r)
    }

    pub fn call(&self, method: &str, p: &[&[u8]]) -> Reply {
        match method {
            "hci/open" => self.open(p),
            "hci/close" => {
                if !p.is_empty() {
                    return err(1, "Expected no parameters");
                }
                drop(self.sock.take());
                info!("Closed HCI device");
                Ok(val::TRUE.to_vec())
            }
            "hci/send" => self.send(p),
            "hci/recv" => self.recv(p),
            "hci/avail" => self.avail(p),
            m => err(2, &format!("method {m} not available")),
        }
    }

    fn open(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Expected one parameter: HCI device name (e.g., 'hci0')");
        }
        let Some(name) = rpc::as_str(p[0]) else {
            return err(1, "Invalid parameter type: expected string for device name");
        };
        if name.len() < 4 || !name.starts_with("hci") {
            return err(1, "Invalid device name format, expected 'hciX' where X is device number");
        }
        let dev = match name[3..].parse::<i64>() {
            Ok(n) if (0..=0xFFFF).contains(&n) => n as u16,
            _ => return err(1, "Invalid device number in device name"),
        };
        drop(self.sock.take()); // "Close any existing socket"
        match open_device(dev) {
            Ok(fd) => {
                info!("Brought down HCI device", "device" => name);
                info!("Opened HCI device", "device" => name, "fd" => fd.as_raw_fd());
                self.sock.set(Some(fd));
                Ok(val::TRUE.to_vec())
            }
            Err((what, e)) => err(3, &format!("{what}{e}")),
        }
    }

    fn send(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Expected one parameter: data to send");
        }
        let Some(data) = rpc::as_bytes(p[0]) else {
            return err(1, "Invalid parameter type, expected []byte or string");
        };
        let r = self.with_fd(|fd| {
            // SAFETY: writing from a valid buffer of `data.len()` bytes to an fd we own.
            let n = unsafe { libc::write(fd.as_raw_fd(), data.as_ptr().cast(), data.len()) };
            if n < 0 { Err(last()) } else { Ok(n as usize) }
        });
        match r {
            None => err(2, "No HCI device open"),
            Some(Ok(n)) => {
                debug!("Sent HCI packet", "bytes" => n);
                Ok(val::uint(n as u64))
            }
            Some(Err(e)) => {
                error!("Failed to send HCI packet", "err" => e);
                err(3, &format!("Failed to send HCI packet: {e}"))
            }
        }
    }

    fn recv(&self, p: &[&[u8]]) -> Reply {
        if p.len() != 1 {
            return err(1, "Expected one parameter: max bytes to receive");
        }
        let Some(size) = rpc::as_uint(p[0]) else {
            return err(1, "Invalid parameter type, expected uint for max bytes");
        };
        let mut buf = vec![0u8; usize::try_from(size).unwrap_or(1 << 16).min(1 << 16)];
        let r = self.with_fd(|fd| {
            // "Short timeout (1ms) for non-blocking behavior"
            let tv = libc::timeval { tv_sec: 0, tv_usec: 1000 };
            // SAFETY: SO_RCVTIMEO takes a timeval; pointer and size describe `tv`.
            let rc = unsafe {
                libc::setsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_RCVTIMEO,
                    (&tv as *const libc::timeval).cast(),
                    std::mem::size_of::<libc::timeval>() as libc::socklen_t,
                )
            };
            if rc < 0 {
                return Err(("Failed to set read timeout: ", last()));
            }
            // SAFETY: reading into a valid buffer of `buf.len()` bytes from an fd we own.
            let n = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 { Err(("Failed to receive HCI packet: ", last())) } else { Ok(n as usize) }
        });
        match r {
            None => err(2, "No HCI device open"),
            Some(Ok(n)) => Ok(val::bin(&buf[..n])),
            Some(Err((_, e))) if e.kind() == io::ErrorKind::WouldBlock => {
                debug!("HCI recv timeout - no data available");
                Ok(val::bin(&[]))
            }
            Some(Err((what, e))) => {
                error!("Failed to receive HCI packet", "err" => e);
                err(3, &format!("{what}{e}"))
            }
        }
    }

    fn avail(&self, p: &[&[u8]]) -> Reply {
        if !p.is_empty() {
            return err(1, "Expected no parameters");
        }
        let r = self.with_fd(|fd| {
            let mut pfd = libc::pollfd { fd: fd.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd, zero timeout.
            let n = unsafe { libc::poll(&mut pfd, 1, 0) };
            if n < 0 { Err(last()) } else { Ok(n > 0 && pfd.revents & libc::POLLIN != 0) }
        });
        match r {
            None => err(2, "No HCI device open"),
            Some(Ok(b)) => Ok(val::boolean(b)),
            Some(Err(e)) if e.kind() == io::ErrorKind::Interrupted => Ok(val::FALSE.to_vec()),
            Some(Err(e)) => {
                error!("Failed to poll HCI socket", "err" => e);
                err(3, &format!("Poll failed: {e}"))
            }
        }
    }
}
