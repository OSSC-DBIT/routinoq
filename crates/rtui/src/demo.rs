//! `--demo`: an invented router, to see the screen without the real one. It writes the same files the
//! daemons write (docs/status-files.md) into a folder of its own, so everything is read and worked out as on
//! the router. The tests use it too.

use crate::status::Paths;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// The running demo's folder, for a program that ends without going back through `run`.
static DIR: Mutex<Option<PathBuf>> = Mutex::new(None);
/// How many there were in this process: two can begin within one tick of the clock.
static COUNT: AtomicU32 = AtomicU32::new(0);

/// Take the demo's folder away, if there is one.
pub fn clean() {
    if let Some(d) = DIR.lock().ok().and_then(|mut d| d.take()) {
        let _ = std::fs::remove_dir_all(d);
    }
}

pub struct Demo {
    dir: PathBuf,
    seed: u64,
    mono: f64,
    /// The uplink's counters, and each device's: (down, up) in bytes.
    line: (f64, f64),
    devices: Vec<(f64, f64)>,
    asked: f64,
    blocked: f64,
    cpu: (f64, f64),
    pub berserk: bool,
}

/// (signal, on the guest network)
const DEVICES: [(i32, bool); 9] = [(-44, false), (-51, false), (-58, false), (-62, false), (-66, false), (-70, false), (-73, true), (-79, false), (-55, true)];

impl Demo {
    pub fn new() -> std::io::Result<Demo> {
        // a name nobody else has: `create_dir` fails if it is there already
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rtui-demo-{}-{nanos}-{}", std::process::id(), COUNT.fetch_add(1, Relaxed)));
        std::fs::create_dir(&dir)?;
        if let Ok(mut d) = DIR.lock() {
            *d = Some(dir.clone());
        }
        for d in ["apd", "routerd", "wand", "wgd", "alertd", "sqmd", "proc", "sys/class/net/usb0/statistics"] {
            std::fs::create_dir_all(dir.join(d))?;
        }
        std::fs::write(dir.join("sys/class/net/usb0/ifindex"), "4")?;
        Ok(Demo { dir, seed: 7, mono: 0.0, line: (0.0, 0.0), devices: vec![(0.0, 0.0); DEVICES.len()], asked: 61_000.0, blocked: 9_100.0, cpu: (0.0, 0.0), berserk: false })
    }

    pub fn paths(&self) -> Paths {
        Paths::under(&self.dir, &self.dir.join("proc"), &self.dir.join("sys"))
    }

    fn chance(&mut self) -> f64 {
        // xorshift: enough for a picture
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        (self.seed % 10_000) as f64 / 10_000.0
    }

    /// The router at `mono` seconds after it started.
    pub fn step(&mut self, mono: f64) -> std::io::Result<()> {
        self.write(mono, true)
    }

    /// The same, with nothing but the uplink written: enough for the hours before anybody looked.
    pub fn step_line(&mut self, mono: f64) -> std::io::Result<()> {
        self.write(mono, false)
    }

    fn write(&mut self, mono: f64, all: bool) -> std::io::Result<()> {
        let dt = (mono - self.mono).max(0.0);
        self.mono = mono;
        let wave = |every: f64, shift: f64| 0.5 + 0.5 * (mono / every * std::f64::consts::TAU + shift).sin();
        // busy evenings, films that load in pieces, now and then a big download or a backup going up
        let busy = 0.15 + 0.85 * wave(86_400.0 / 2.0, 1.0);
        let film = if mono % 11.0 < 4.0 { 38.0 } else { 3.0 };
        let big = if wave(610.0, 0.4) > 0.8 { 71.0 * wave(37.0, 0.0).max(0.6) } else { 0.0 };
        let backup = if wave(430.0, 2.0) > 0.86 { 22.0 } else { 0.0 };
        let (a, b) = (self.chance(), self.chance());
        // (down, up) in Mbit/s, by what each of them is busy with
        let mut does = [(0.0, 0.0); DEVICES.len()];
        does[0] = (film * wave(95.0, 0.0) * busy, 0.1);
        does[1] = (big, 0.02 * big);
        does[2] = (0.4 * a, backup * (0.8 + 0.2 * b));
        does[3] = if mono % 48.0 < 9.0 { (6.0 * wave(9.0, 0.0), 0.3) } else { (0.02, 0.01) };
        does[5] = (1.6 + 0.4 * a, 1.4 + 0.3 * b);
        does[6] = if wave(140.0, 1.0) > 0.55 { (4.0 * a, 0.2 * b) } else { (0.0, 0.0) };
        does[8] = (0.3 * b, 0.05);
        let sum = does.iter().fold((0.0, 0.0), |s, d| (s.0 + d.0, s.1 + d.1));
        // the lookups and whatever else belongs to nobody
        let (down, up) = ((sum.0 + 0.1) * 125_000.0, (sum.1 + 0.05 + 0.02 * sum.0) * 125_000.0);
        self.line.0 += down * dt;
        self.line.1 += up * dt;
        for (d, (get, send)) in self.devices.iter_mut().zip(does) {
            d.0 += get * 125_000.0 * dt;
            d.1 += send * 125_000.0 * dt;
        }
        let asked = (4.0 + 22.0 * a * a * busy) * dt;
        self.asked += asked;
        self.blocked += asked * 0.17 * (0.5 + b);
        let load = (9.0 + down / 125_000.0 * 0.5 + 9.0 * a).min(97.0);
        self.cpu.0 += dt * 400.0;
        self.cpu.1 += dt * 400.0 * (1.0 - load / 100.0);

        let run = |p: &str| self.dir.join(p);
        put(&run("wand/state.json"), &format!(r#"{{"version":1,"active":"server","wans":[{{"name":"server","interface":"usb0","state":"bound","healthy":true,"active":true,"probe_rtt_ms":{:.1}}}]}}"#, 3.0 + 9.0 * b * b))?;
        put(&run("sys/class/net/usb0/statistics/rx_bytes"), &(self.line.0 as u64).to_string())?;
        put(&run("sys/class/net/usb0/statistics/tx_bytes"), &(self.line.1 as u64).to_string())?;
        if !all {
            return Ok(());
        }
        let mut nets = [String::new(), String::new()];
        for (i, ((signal, guest), (d, u))) in DEVICES.iter().zip(&self.devices).enumerate() {
            let list = &mut nets[usize::from(*guest)];
            let comma = if list.is_empty() { "" } else { "," };
            let _ = write!(
                list,
                r#"{comma}{{"mac":"02:00:00:00:00:{i:02x}","signal_dbm":{},"connected_s":{},"rx_bitrate_mbps":{},"tx_bitrate_mbps":{},"rx_bytes":{},"tx_bytes":{}}}"#,
                signal + (3.0 * wave(23.0, i as f64)) as i32,
                mono as u64 + 400 * i as u64,
                390 - 40 * i,
                433 - 40 * i,
                *u as u64,
                *d as u64
            );
        }
        put(&run("apd/status.json"), &format!(
            r#"{{"version":1,"aps":[{{"role":"lan","ssid":"OSSC demo","band":"5","channel":36,"width":80,"clients":[{}]}},{{"role":"guest","ssid":"OSSC demo guest","band":"5","channel":36,"width":80,"clients":[{}]}}]}}"#,
            nets[0], nets[1]
        ))?;
        let strict = if self.berserk { r#","strict":{"until":4102444800,"domains":283560}"# } else { "" };
        put(&run("routerd/status.json"), &format!(
            r#"{{"version":1,"dns":{{"hits":{},"misses":{},"blocked":{},"blocklist_domains":120414,"adblock":true{strict}}}}}"#,
            (self.asked * 0.8) as u64, (self.asked * 0.2) as u64, self.blocked as u64
        ))?;
        put(&run("wgd/status.json"), &format!(r#"{{"version":1,"peers":[{{"last_handshake_s":{}}},{{"last_handshake_s":9000}},{{"last_handshake_s":null}}]}}"#, mono as u64 % 120))?;
        put(&run("alertd/status.json"), &format!(r#"{{"version":1,"temperature_c":{:.1},"threshold_c":85.0,"state":"ok"}}"#, 47.0 + load * 0.16 + 2.0 * wave(300.0, 0.0)))?;
        put(&run("sqmd/status.json"), r#"{"version":1,"state":"active","download_kbit":90000,"upload_kbit":40000}"#)?;
        put(&run("proc/stat"), &format!("cpu {} 0 0 {} 0 0 0 0 0 0\n", (self.cpu.0 - self.cpu.1) as u64, self.cpu.1 as u64))?;
        put(&run("proc/meminfo"), &format!("MemTotal: 3774873 kB\nMemAvailable: {} kB\n", 3_100_000 - (load * 4000.0) as u64))?;
        put(&run("proc/uptime"), &format!("{mono:.2} 0.00\n"))
    }
}

fn put(p: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(p, text)
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
