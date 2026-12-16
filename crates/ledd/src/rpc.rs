//! A small blocking MessagePack-RPC client for the arduino-router's unix socket: one request,
//! one response, then the connection closes. Frames are delimited with `unoq_proto::frame_len`
//! (the router sends no length prefix); frames that are not the answer (notifications, other ids)
//! are skipped.

use std::fmt;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};
use unoq_proto::{FrameLimits, Message, frame_len, is_nil};

/// The sketch's methods (system/mcu-matrix/ossc_matrix): `led_level(int 0..7) -> int`, `led_get() -> int`.
pub const SET: &str = "led_level";
pub const GET: &str = "led_get";
/// Sketch v4: `led_mode(int 0..2) -> int` (0 boot, 1 idle, 2 calm), `led_event(int) -> int` (1 heart).
pub const MODE: &str = "led_mode";
pub const EVENT: &str = "led_event";
/// Sketch v5: `lcd_text(str, str) -> int` (the LCD's I2C address, 0 = no LCD, -1 = busy).
pub const LCD: &str = "lcd_text";
/// Sketch v6: play one animation (a demo from the admin page).
pub const PLAY: &str = "led_play";
/// Sketch v6: a move of the LCD's Tux.
pub const LCD_TUX: &str = "lcd_tux";

/// A request parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arg<'a> {
    Int(i64),
    Str(&'a str),
}
/// RPClite's FUNCTION_NOT_FOUND_ERR (an MCU that does not bind the name).
const MCU_NOT_FOUND: i64 = 0xFE;
/// The router's "method X not available" (no connection registered the name).
const ROUTER_NOT_AVAILABLE: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RpcError {
    /// The socket could not be reached or broke (no router running, no permission).
    Io(String),
    Timeout,
    /// Nobody provides the method: the MCU runs a sketch without it.
    NotProvided(String),
    /// An error answer: (code, message).
    Remote(i64, String),
    /// A response that is not what the method returns.
    Bad(String),
}

impl fmt::Display for RpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RpcError::Io(e) => write!(f, "router socket: {e}"),
            RpcError::Timeout => write!(f, "no answer from the MCU within the timeout"),
            RpcError::NotProvided(m) => write!(f, "the MCU sketch does not provide {m} (yet: right after boot the sketch is still starting; if this lasts, the MCU runs an older sketch: flash the current one, system/mcu-matrix)"),
            RpcError::Remote(c, m) => write!(f, "MCU error {c}: {m}"),
            RpcError::Bad(m) => write!(f, "unexpected answer: {m}"),
        }
    }
}

/// `[0, id, method, [params...]]` with the smallest integer encodings.
#[cfg(test)]
pub fn request(id: u32, method: &str, params: &[i64]) -> Vec<u8> {
    request_args(id, method, &params.iter().map(|p| Arg::Int(*p)).collect::<Vec<_>>())
}

pub fn request_args(id: u32, method: &str, params: &[Arg]) -> Vec<u8> {
    let mut v = Vec::with_capacity(16 + method.len());
    let n = u32::try_from(params.len()).unwrap_or(u32::MAX);
    unoq_proto::encode::request_header(&mut v, id, method, n).expect("writing to a Vec cannot fail");
    for p in params {
        match p {
            Arg::Int(i) => rmp::encode::write_sint(&mut v, *i).map(|_| ()).expect("writing to a Vec cannot fail"),
            Arg::Str(t) => rmp::encode::write_str(&mut v, t).expect("writing to a Vec cannot fail"),
        }
    }
    v
}

fn decode_error(raw: &[u8], method: &str) -> RpcError {
    let mut rd = raw;
    // [code, message] (router and RPClite both), or a bare string
    if let Ok(2) = rmp::decode::read_array_len(&mut rd) {
        let code = rmp::decode::read_int::<i64, _>(&mut rd).ok();
        let mut buf = vec![0u8; rd.len()];
        let msg = rmp::decode::read_str(&mut rd, &mut buf).map(str::to_string).unwrap_or_else(|_| "?".into());
        return match code {
            Some(c) if c == MCU_NOT_FOUND || (c == ROUTER_NOT_AVAILABLE && msg.contains("not available")) => RpcError::NotProvided(method.to_string()),
            Some(c) => RpcError::Remote(c, clip(&msg)),
            None => RpcError::Remote(-1, clip(&msg)),
        };
    }
    let mut rd = raw;
    let mut buf = vec![0u8; raw.len()];
    match rmp::decode::read_str(&mut rd, &mut buf) {
        Ok(s) => RpcError::Remote(-1, clip(s)),
        Err(_) => RpcError::Bad(format!("error value of {} bytes", raw.len())),
    }
}

fn clip(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(160).collect()
}

/// The answer to request `id` in one frame; None if the frame is something else (a notification,
/// another id, a request to us).
pub fn parse_reply(frame: &[u8], id: u32, method: &str) -> Option<Result<i64, RpcError>> {
    match Message::parse(frame) {
        Ok(Message::Response { id: got, error, result }) if got == id => Some(if !is_nil(error) {
            Err(decode_error(error, method))
        } else {
            let mut rd = result;
            rmp::decode::read_int::<i64, _>(&mut rd).map_err(|_| RpcError::Bad(format!("{method} returned no integer"))).and_then(|v| if rd.is_empty() { Ok(v) } else { Err(RpcError::Bad("trailing bytes".into())) })
        }),
        Ok(_) => None,
        Err(e) => Some(Err(RpcError::Bad(format!("malformed frame ({e:?})")))),
    }
}

/// One call over the socket at `path`.
pub fn call(path: &Path, method: &str, params: &[i64], timeout: Duration) -> Result<i64, RpcError> {
    call_args(path, method, &params.iter().map(|p| Arg::Int(*p)).collect::<Vec<_>>(), timeout)
}

/// One call with any parameters.
pub fn call_args(path: &Path, method: &str, params: &[Arg], timeout: Duration) -> Result<i64, RpcError> {
    let mut s = std::os::unix::net::UnixStream::connect(path).map_err(|e| RpcError::Io(format!("{}: {e}", path.display())))?;
    let deadline = Instant::now() + timeout;
    s.set_write_timeout(Some(timeout)).map_err(|e| RpcError::Io(e.to_string()))?;
    const ID: u32 = 1;
    s.write_all(&request_args(ID, method, params)).map_err(|e| RpcError::Io(e.to_string()))?;
    let mut buf: Vec<u8> = Vec::with_capacity(256);
    let mut chunk = [0u8; 512];
    loop {
        // every complete frame in the buffer first
        while let Some(n) = frame_len(&buf, FrameLimits { max_bytes: 64 * 1024, max_items: 1024 }).map_err(|e| RpcError::Bad(format!("{e:?}")))? {
            let frame: Vec<u8> = buf.drain(..n).collect();
            if let Some(r) = parse_reply(&frame, ID, method) {
                return r;
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(RpcError::Timeout);
        }
        s.set_read_timeout(Some(left)).map_err(|e| RpcError::Io(e.to_string()))?;
        match s.read(&mut chunk) {
            Ok(0) => return Err(RpcError::Io("the router closed the connection".into())),
            Ok(k) => buf.extend_from_slice(&chunk[..k]),
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err(RpcError::Timeout),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(RpcError::Io(e.to_string())),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;

    #[test]
    fn request_bytes() {
        // [0, 1, "led_level", [3]]
        assert_eq!(request(1, SET, &[3]), [&[0x94, 0x00, 0x01, 0xa9][..], b"led_level", &[0x91, 0x03]].concat());
        // [0, 7, "led_get", []]
        assert_eq!(request(7, GET, &[]), [&[0x94, 0x00, 0x07, 0xa7][..], b"led_get", &[0x90]].concat());
        // [0, 2, "lcd_text", ["ab", ""]]
        assert_eq!(request_args(2, LCD, &[Arg::Str("ab"), Arg::Str("")]), [&[0x94, 0x00, 0x02, 0xa8][..], b"lcd_text", &[0x92, 0xa2], b"ab", &[0xa0]].concat());
        let r = request(300, SET, &[0]);
        assert!(matches!(Message::parse(&r), Ok(Message::Request { id: 300, method: "led_level", .. })));
    }

    /// `[1, id, err, result]` from raw parts.
    pub(crate) fn response(id: u32, err: &[u8], result: &[u8]) -> Vec<u8> {
        let mut v = vec![0x94, 0x01];
        rmp::encode::write_uint(&mut v, u64::from(id)).unwrap();
        v.extend_from_slice(err);
        v.extend_from_slice(result);
        v
    }

    fn err_val(code: u64, msg: &str) -> Vec<u8> {
        let mut v = vec![0x92];
        rmp::encode::write_uint(&mut v, code).unwrap();
        rmp::encode::write_str(&mut v, msg).unwrap();
        v
    }

    #[test]
    fn replies() {
        assert_eq!(parse_reply(&response(1, &[0xc0], &[0x05]), 1, SET), Some(Ok(5)));
        assert_eq!(parse_reply(&response(2, &[0xc0], &[0x05]), 1, SET), None, "another id");
        assert_eq!(parse_reply(&response(1, &err_val(2, "method led_level not available"), &[0xc0]), 1, SET), Some(Err(RpcError::NotProvided("led_level".into()))));
        assert_eq!(parse_reply(&response(1, &err_val(0xFE, "Function not found"), &[0xc0]), 1, SET), Some(Err(RpcError::NotProvided("led_level".into()))));
        assert_eq!(parse_reply(&response(1, &err_val(0xFD, "led_level: level must be 0..7"), &[0xc0]), 1, SET), Some(Err(RpcError::Remote(0xFD, "led_level: level must be 0..7".into()))));
        assert_eq!(parse_reply(&response(1, &[0xa3, b'b', b'a', b'd'], &[0xc0]), 1, SET), Some(Err(RpcError::Remote(-1, "bad".into()))));
        assert!(matches!(parse_reply(&response(1, &[0xc0], &[0xa1, b'x']), 1, SET), Some(Err(RpcError::Bad(_)))), "not an integer");
        assert!(matches!(parse_reply(&[0x94, 0x01], 1, SET), Some(Err(RpcError::Bad(_)))), "garbage");
        // a notification is skipped
        assert_eq!(parse_reply(&[0x93, 0x02, 0xa1, b'x', 0x90], 1, SET), None);
        assert!(RpcError::NotProvided("led_level".into()).to_string().contains("flash"));
    }

    /// A stand-in for the router: answers each connection with `answer(request bytes)`, which may
    /// return several frames (sent in pieces) or nothing (a timeout).
    pub(crate) fn fake_router(name: &str, answer: fn(&[u8]) -> Vec<Vec<u8>>, conns: usize) -> (PathBuf, std::thread::JoinHandle<Vec<Vec<u8>>>) {
        let p = std::env::temp_dir().join(format!("ledd-{}-{name}.sock", std::process::id()));
        let _ = std::fs::remove_file(&p);
        let l = UnixListener::bind(&p).unwrap();
        let h = std::thread::spawn(move || {
            let mut got = Vec::new();
            for _ in 0..conns {
                let (mut c, _) = l.accept().unwrap();
                let mut buf = Vec::new();
                let mut b = [0u8; 256];
                loop {
                    let n = c.read(&mut b).unwrap();
                    buf.extend_from_slice(&b[..n]);
                    if n == 0 || frame_len(&buf, FrameLimits::LINUX).unwrap().is_some() {
                        break;
                    }
                }
                let frames = answer(&buf);
                if frames.is_empty() {
                    // hold the connection open: the client must time out, not see a close
                    std::thread::sleep(Duration::from_millis(800));
                }
                for f in frames {
                    for piece in f.chunks(3) {
                        let _ = c.write_all(piece);
                        c.flush().unwrap();
                    }
                }
                got.push(buf);
                std::thread::sleep(Duration::from_millis(50));
            }
            got
        });
        (p, h)
    }

    #[test]
    fn calls_through_a_fake_router() {
        // a notification first, then another id, then the answer, in 3-byte pieces
        let (p, h) = fake_router("ok", |req| {
            let lvl = *req.last().unwrap() as i64;
            vec![vec![0x93, 0x02, 0xa1, b'n', 0x90], response(9, &[0xc0], &[0x00]), response(1, &[0xc0], &[lvl as u8])]
        }, 1);
        assert_eq!(call(&p, SET, &[3], Duration::from_secs(2)), Ok(3));
        let got = h.join().unwrap();
        assert_eq!(got[0], request(1, SET, &[3]));
        // the router without the sketch's method
        let (p, h) = fake_router("missing", |_| vec![response(1, &err_val(2, "method led_level not available"), &[0xc0])], 1);
        assert_eq!(call(&p, SET, &[0], Duration::from_secs(2)), Err(RpcError::NotProvided("led_level".into())));
        h.join().unwrap();
        // no answer at all: a timeout, not a hang
        let (p, h) = fake_router("silent", |_| vec![], 1);
        let t = Instant::now();
        assert_eq!(call(&p, GET, &[], Duration::from_millis(300)), Err(RpcError::Timeout));
        assert!(t.elapsed() < Duration::from_secs(2));
        h.join().unwrap();
        // invalid MessagePack (0xc1 never appears)
        let (p, h) = fake_router("garbage", |_| vec![vec![0xc1, 0xc1]], 1);
        assert!(matches!(call(&p, GET, &[], Duration::from_secs(2)), Err(RpcError::Bad(_))));
        h.join().unwrap();
        // no socket
        assert!(matches!(call(Path::new("/nonexistent/router.sock"), GET, &[], Duration::from_secs(1)), Err(RpcError::Io(_))));
    }
}
