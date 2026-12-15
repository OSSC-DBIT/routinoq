//! The only `unsafe` in mdnsd: waiting on several sockets at once with poll(2), which std does
//! not offer. One block, one syscall, on a Vec of the exact struct the kernel expects.

use std::io;
use std::os::fd::RawFd;
use std::time::Duration;

/// Wait until any of `fds` is readable (or has an error) or `timeout` passes; one flag per fd.
/// The timeout is rounded up to whole milliseconds, so a deadline is never woken for early.
pub fn poll_readable(fds: &[RawFd], timeout: Duration) -> io::Result<Vec<bool>> {
    let mut p: Vec<libc::pollfd> = fds.iter().map(|&fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 }).collect();
    let ms = timeout.as_micros().div_ceil(1000).min(i32::MAX as u128) as libc::c_int;
    // SAFETY: `p` is a live, initialised Vec of p.len() pollfd structs and p.len() is passed as
    // nfds, so the kernel reads and writes (revents) only inside it; nothing else aliases it.
    let r = unsafe { libc::poll(p.as_mut_ptr(), p.len() as libc::nfds_t, ms) };
    if r < 0 {
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::Interrupted {
            return Ok(vec![false; fds.len()]);
        }
        return Err(e);
    }
    Ok(p.iter().map(|x| x.revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0).collect())
}
