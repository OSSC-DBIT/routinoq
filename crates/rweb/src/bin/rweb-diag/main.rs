//! rweb-diag: runs one diagnostic for the web page's Diagnostics page and exits. Started by
//! rweb-diag.socket (Accept=yes) with the connection as stdin and stdout, in its own unit:
//! a dynamic user, only CAP_NET_RAW (for ping), no access to rweb's files.
//!
//!   rweb-diag [--ping PATH] [--dns ADDR:PORT] [--resolv PATH] [--proc PATH]
//!             [--ip4 ADDR] [--ip6 ADDR] [--name NAME] [--http URL]
//!
//! It reads one request line (src/diag.rs), validates it again, and answers with text lines and a
//! final status line. No shell, no typed text on a command line: the host is resolved here and
//! `ping` gets fixed options and a numeric address. Fixed counts and timeouts, capped output.

#[path = "../../diag.rs"]
#[allow(dead_code)]
mod diag;
mod dns;
mod probe;

use diag::{END, Kind, Req};
use std::io::{BufRead, Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;

/// Where the fixed targets and programs are (the unit may override them; never the request).
#[derive(Debug, Clone)]
pub struct Opts {
    pub ping: PathBuf,
    /// The router's own DNS (routerd on the LAN address).
    pub dns: SocketAddr,
    /// The uplink's DNS servers (the system resolver's file).
    pub resolv: PathBuf,
    /// /proc (default routes: net/route, net/ipv6_route).
    pub proc_root: PathBuf,
    /// "check internet": addresses to ping, a name to resolve, a URL to fetch (http only).
    pub ip4: String,
    pub ip6: String,
    pub name: String,
    pub http: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            ping: PathBuf::from("/usr/bin/ping"),
            dns: "10.42.0.1:53".parse().expect("constant"),
            resolv: PathBuf::from("/etc/resolv.conf"),
            proc_root: PathBuf::from("/proc"),
            ip4: "1.1.1.1".into(),
            ip6: "2606:4700:4700::1111".into(),
            name: "example.com".into(),
            http: "http://connectivitycheck.gstatic.com/generate_204".into(),
        }
    }
}

const USAGE: &str = "usage: rweb-diag [--ping PATH] [--dns ADDR:PORT] [--resolv PATH] [--proc PATH] [--ip4 ADDR] [--ip6 ADDR] [--name NAME] [--http URL]
       (reads one request line on stdin: KIND FAMILY HOST, e.g. \"ping auto example.com\")";

fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut it = args.iter();
    while let Some(k) = it.next() {
        let v = it.next().ok_or_else(|| format!("{k} needs a value"))?;
        match k.as_str() {
            "--ping" => o.ping = PathBuf::from(v),
            "--dns" => o.dns = v.parse().map_err(|_| format!("--dns {v:?}: use ADDR:PORT"))?,
            "--resolv" => o.resolv = PathBuf::from(v),
            "--proc" => o.proc_root = PathBuf::from(v),
            "--ip4" => o.ip4 = v.parse::<std::net::Ipv4Addr>().map_err(|_| format!("--ip4 {v:?}"))?.to_string(),
            "--ip6" => o.ip6 = v.parse::<std::net::Ipv6Addr>().map_err(|_| format!("--ip6 {v:?}"))?.to_string(),
            "--name" => o.name = diag::host(v)?,
            "--http" => {
                probe::Url::parse(v)?;
                o.http = v.clone();
            }
            _ => return Err(format!("unknown option {k}")),
        }
    }
    if !o.ping.is_absolute() {
        return Err("--ping must be an absolute path".into());
    }
    Ok(o)
}

/// The answer: cleaned lines, capped; written (and flushed) as they come, so the page shows
/// progress.
pub struct Out<W: Write> {
    w: W,
    lines: usize,
    bytes: usize,
    cut: bool,
}

impl<W: Write> Out<W> {
    pub fn new(w: W) -> Self {
        Out { w, lines: 0, bytes: 0, cut: false }
    }

    pub fn line(&mut self, s: &str) {
        if self.cut {
            return;
        }
        let l = diag::clean(s);
        if self.lines >= diag::MAX_LINES || self.bytes + l.len() > diag::MAX_OUTPUT {
            self.cut = true;
            let _ = writeln!(self.w, "(output cut: at most {} lines)", diag::MAX_LINES);
            let _ = self.w.flush();
            return;
        }
        self.lines += 1;
        self.bytes += l.len() + 1;
        let _ = writeln!(self.w, "{l}");
        let _ = self.w.flush();
    }

    pub fn end(mut self, r: Result<(), String>) -> W {
        let _ = match r {
            Ok(()) => writeln!(self.w, "{END}ok"),
            Err(e) => writeln!(self.w, "{END}fail: {}", diag::clean(&e)),
        };
        let _ = self.w.flush();
        self.w
    }
}

/// Run one request with these options and this ping runner.
pub fn run<W: Write>(req: &Req, o: &Opts, r: &dyn probe::Runner, out: &mut Out<W>) -> Result<(), String> {
    match req.kind {
        Kind::Ping => probe::ping(req, o, r, out),
        Kind::Trace => probe::trace(req, o, r, out),
        Kind::Dns => dns::lookup(req, o, out),
        Kind::Check => probe::check(req.family, o, r, out),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("rweb-diag: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let mut line = String::new();
    let stdin = std::io::stdin();
    let n = stdin.lock().take(diag::MAX_REQUEST as u64 + 1).read_line(&mut line).unwrap_or(0);
    let stdout = std::io::stdout();
    let mut out = Out::new(stdout.lock());
    let req = if n == 0 { Err("empty request".to_string()) } else { Req::parse(&line) };
    let result = match &req {
        Ok(r) => {
            eprintln!("rweb-diag: {} {} {}", r.kind.key(), r.family.key(), r.host);
            run(r, &opts, &probe::Ping { path: opts.ping.clone() }, &mut out)
        }
        Err(e) => {
            eprintln!("rweb-diag: refused request: {e}");
            Err(format!("refused: {e}"))
        }
    };
    let failed = result.is_err();
    let _ = out.end(result);
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_and_output_caps() {
        let o = parse_args(&["--dns".into(), "127.0.0.1:5353".into(), "--name".into(), "Example.org".into()]).unwrap();
        assert_eq!((o.dns.port(), o.name.as_str()), (5353, "example.org"));
        for bad in [vec!["--ping", "ping"], vec!["--dns", "x"], vec!["--name", "-c"], vec!["--http", "ftp://x/"], vec!["--bogus", "1"], vec!["--ip4"]] {
            let a: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
            assert!(parse_args(&a).is_err(), "{bad:?}");
        }
        let mut out = Out::new(Vec::new());
        for i in 0..(diag::MAX_LINES + 50) {
            out.line(&format!("line {i}\u{1e}x"));
        }
        let text = String::from_utf8(out.end(Ok(()))).unwrap();
        assert_eq!(text.lines().count(), diag::MAX_LINES + 2, "the lines, the cut note, the end");
        assert!(text.contains("line 0?x\n") && text.contains("(output cut") && text.ends_with("\u{1e}ok\n"));
        assert_eq!(text.matches('\u{1e}').count(), 1, "the marker only on the last line");
        let fail = String::from_utf8(Out::new(Vec::new()).end(Err("no\nroute".into()))).unwrap();
        assert_eq!(fail, "\u{1e}fail: no?route\n");
    }
}
