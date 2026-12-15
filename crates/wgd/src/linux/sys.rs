//! The only `unsafe` in wgd: creating the TUN interface (TUNSETIFF ioctl) and waiting on two file
//! descriptors with poll(2). std has no safe API for either. Each block is one syscall on a
//! stack value of the exact type the kernel expects.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::time::Duration;

// c_char is u8 on aarch64 but i8 on x86_64: the casts below are needed for portability.
#[allow(clippy::unnecessary_cast)]
/// Open /dev/net/tun and attach it to a layer-3 TUN interface named `name` (created if missing),
/// without the 4-byte packet-info header. Non-blocking, close-on-exec. Returns the file and the
/// interface name the kernel actually used.
pub fn tun_open(name: &str) -> io::Result<(File, String)> {
    if name.is_empty() || name.len() >= libc::IFNAMSIZ {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad interface name"));
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open("/dev/net/tun")?;
    // SAFETY: ifreq is a plain C struct (char array + union of integers and arrays); all-zero
    // bytes are a valid value for every field.
    let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
    for (dst, src) in req.ifr_name.iter_mut().zip(name.bytes()) {
        *dst = src as libc::c_char;
    }
    req.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as libc::c_short;
    // SAFETY: the fd is open for the lifetime of `file`; TUNSETIFF reads and writes exactly one
    // struct ifreq, and `req` is a live, properly aligned ifreq on our stack.
    let r = unsafe { libc::ioctl(file.as_raw_fd(), libc::TUNSETIFF, &mut req) };
    if r < 0 {
        return Err(io::Error::last_os_error());
    }
    let actual: Vec<u8> = req
        .ifr_name
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    Ok((file, String::from_utf8_lossy(&actual).into_owned()))
}

/// Wait until any of `fds` is readable or `timeout` passes; returns one flag per fd.
pub fn poll_readable<const N: usize>(fds: [RawFd; N], timeout: Duration) -> io::Result<[bool; N]> {
    let mut p: [libc::pollfd; N] = fds.map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
    let ms = timeout.as_millis().min(i32::MAX as u128) as libc::c_int;
    // SAFETY: `p` is a live array of N pollfd structs and N is passed as its length.
    let r = unsafe { libc::poll(p.as_mut_ptr(), N as libc::nfds_t, ms) };
    if r < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok([false; N]);
        }
        return Err(e);
    }
    Ok(p.map(|x| x.revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0))
}
