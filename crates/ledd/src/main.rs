//! ledd: the LED matrix's brightness, night mode and Tux's animations for the UNO Q router. Talks
//! to the MCU sketch (system/mcu-matrix/ossc_matrix: `led_level`, `led_get`; v4 also `led_mode`,
//! `led_event`) through the arduino-router's unix socket with MessagePack-RPC.
//!
//!   ledd set N [--socket PATH]     one call: level 0 (off) .. 7 (full)
//!   ledd get [--socket PATH]       the level the MCU shows now
//!   ledd mode N [--socket PATH]    sketch v4: 0 boot run, 1 idle with animations, 2 calm
//!   ledd heart [--socket PATH]     sketch v4: play the new-device heart
//!   ledd hello [--socket PATH]     sketch v4: Tux waves hello
//!   ledd play NAME [--socket PATH] sketch v6: play one animation (the LED page's demos)
//!   ledd lcd L1 L2 [--socket PATH] sketch v5: two lines on the 16x2 LCD
//!   ledd run [--config PATH]       the daemon (ledd.service): night mode from /etc/rustino/led.toml
//!   ledd check-config PATH         validate led.toml, print what it would do now
//!   ledd example                   the default led.toml

mod config;
mod daemon;
mod effects;
mod anims;
mod demo;
mod lcd;
mod level;
mod log;
mod rpc;

use config::{Config, DEFAULT_PATH, DEFAULT_SOCKET};
use daemon::{Daemon, Did, Mcu};
use rpc::RpcError;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const USAGE: &str = "usage: ledd set N [--socket PATH]     set the matrix to level N (0 = off .. 7 = full)
       ledd get [--socket PATH]       the level the matrix shows now
       ledd mode N [--socket PATH]    sketch v4: 0 boot run, 1 idle with animations, 2 calm
       ledd heart [--socket PATH]     sketch v4: play the new-device heart
       ledd hello [--socket PATH]     sketch v4: Tux waves hello (a known device came back)
       ledd play NAME [--socket PATH] sketch v6: play one animation (dance, rock, pong, ...)
       ledd lcd LINE1 LINE2 [--socket PATH]  sketch v5: show two lines on the LCD (16 characters each)
       ledd run [--config PATH]       daemon: brightness, night mode, animations from /etc/rustino/led.toml
       ledd check-config PATH         validate a led.toml
       ledd example                   print the default led.toml
       ledd --version";

const TIMEOUT: Duration = Duration::from_secs(3);

struct Socket(PathBuf);

impl Mcu for Socket {
    fn set(&mut self, level: u8) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::SET, &[i64::from(level)], TIMEOUT)
    }
    fn get(&mut self) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::GET, &[], TIMEOUT)
    }
    fn mode(&mut self, m: u8) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::MODE, &[i64::from(m)], TIMEOUT)
    }
    fn event(&mut self, e: u8) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::EVENT, &[i64::from(e)], TIMEOUT)
    }
    fn lcd(&mut self, a: &str, b: &str) -> Result<i64, RpcError> {
        rpc::call_args(&self.0, rpc::LCD, &[rpc::Arg::Str(a), rpc::Arg::Str(b)], TIMEOUT)
    }
    fn play(&mut self, a: u8) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::PLAY, &[i64::from(a)], TIMEOUT)
    }
    fn lcd_tux(&mut self, m: u8) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::LCD_TUX, &[i64::from(m)], TIMEOUT)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let sock = |rest: &[&str]| -> Option<PathBuf> {
        match rest {
            [] => Some(PathBuf::from(std::env::var("ARDUINO_ROUTER_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into()))),
            ["--socket", p] => Some(PathBuf::from(p)),
            _ => None,
        }
    };
    match a.as_slice() {
        ["set", n, rest @ ..] => match (n.parse::<u8>().ok().filter(|l| *l <= config::MAX_LEVEL), sock(rest)) {
            (Some(l), Some(s)) => one(rpc::call(&s, rpc::SET, &[i64::from(l)], TIMEOUT)),
            (None, _) => {
                eprintln!("ledd: the level is 0 (off) to 7 (full)");
                ExitCode::from(2)
            }
            _ => usage(),
        },
        ["get", rest @ ..] => match sock(rest) {
            Some(s) => one(rpc::call(&s, rpc::GET, &[], TIMEOUT)),
            None => usage(),
        },
        ["mode", n, rest @ ..] => match (n.parse::<u8>().ok().filter(|m| *m <= 2), sock(rest)) {
            (Some(m), Some(s)) => answer("mode", rpc::call(&s, rpc::MODE, &[i64::from(m)], TIMEOUT)),
            (None, _) => {
                eprintln!("ledd: the mode is 0 (boot run), 1 (idle, animations) or 2 (calm)");
                ExitCode::from(2)
            }
            _ => usage(),
        },
        ["lcd", l1, l2, rest @ ..] => match sock(rest) {
            Some(s) => answer("lcd", rpc::call_args(&s, rpc::LCD, &[rpc::Arg::Str(l1), rpc::Arg::Str(l2)], TIMEOUT)),
            None => usage(),
        },
        ["play", name, rest @ ..] => match (anims::PLAYABLE.iter().find(|(n, ..)| n == name), sock(rest)) {
            (Some((_, k, _)), Some(s)) => answer("play", rpc::call(&s, rpc::PLAY, &[i64::from(*k)], TIMEOUT)),
            (None, _) => {
                eprintln!("ledd: play one of: {}", anims::PLAYABLE.iter().map(|(n, ..)| *n).collect::<Vec<_>>().join(" "));
                ExitCode::from(2)
            }
            _ => usage(),
        },
        ["hello", rest @ ..] => match sock(rest) {
            Some(s) => answer("hello", rpc::call(&s, rpc::EVENT, &[i64::from(effects::EVENT_HELLO)], TIMEOUT)),
            None => usage(),
        },
        ["heart", rest @ ..] => match sock(rest) {
            Some(s) => answer("heart", rpc::call(&s, rpc::EVENT, &[i64::from(effects::EVENT_HEART)], TIMEOUT)),
            None => usage(),
        },
        ["run"] => run(Path::new(DEFAULT_PATH)),
        ["run", "--config", p] => run(Path::new(p)),
        ["check-config", p] => match Config::load(Path::new(p)) {
            Ok(c) => {
                println!("ok: {}", c.summary());
                let tz = rtime::Tz::system();
                let now = rtime::now_unix();
                let w = level::wanted(&c, &tz, now);
                println!(
                    "now ({}): level {}{}; next change {}",
                    tz.name,
                    w.level,
                    if w.night { " (night)" } else { "" },
                    w.next_change.map_or("none within 8 days".to_string(), |t| tz.local(t).civil.ymd_hms())
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ledd: {e}");
                ExitCode::from(2)
            }
        },
        ["example"] => {
            print!("{}", config::EXAMPLE);
            ExitCode::SUCCESS
        }
        ["--version"] => {
            println!("ledd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn one(r: Result<i64, RpcError>) -> ExitCode {
    answer("level", r)
}

fn answer(what: &str, r: Result<i64, RpcError>) -> ExitCode {
    match r {
        Ok(l) => {
            println!("{what} {l}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ledd: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The first directory of a systemd directory variable (RUNTIME_DIRECTORY, STATE_DIRECTORY).
fn systemd_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).and_then(|d| d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()).map(PathBuf::from))
}

fn status_path() -> PathBuf {
    systemd_dir("RUNTIME_DIRECTORY").unwrap_or_else(|| PathBuf::from("/run/ledd")).join("status.json")
}

fn run(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => {
            error!("config: {e}");
            return ExitCode::from(2);
        }
    };
    let (term, hup) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    for (sig, flag) in [(signal_hook::consts::SIGTERM, &term), (signal_hook::consts::SIGINT, &term), (signal_hook::consts::SIGHUP, &hup)] {
        if let Err(e) = signal_hook::flag::register(sig, flag.clone()) {
            error!("signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }
    let status = status_path();
    info!("ledd {} starting: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let mut mcu = Socket(cfg.socket.clone());
    // without a state directory (an old unit) the known devices live in memory only
    let known_path = systemd_dir("STATE_DIRECTORY").map(|d| d.join(effects::KNOWN_FILE));
    let known = effects::Known::load(known_path.as_deref());
    info!("{} known devices{}", known.len(), if known_path.is_none() { " (no STATE_DIRECTORY: kept in memory only)" } else { "" });
    let mut fx = effects::Fx::new(known);
    let mut lcd = lcd::Lcd::default();
    let mut demo = demo::Demo::default();
    let read = |p: &str| std::fs::read_to_string(p).ok();
    let mut d = Daemon::new(cfg);
    let mut tz = rtime::Tz::system();
    let mut tz_checked = 0i64;
    let mut last_written: Option<(i64, daemon::Status)> = None;
    let mut last_error = String::new();
    while !term.load(Ordering::Relaxed) {
        let now = rtime::now_unix();
        if hup.swap(false, Ordering::Relaxed) {
            match Config::load(path) {
                Ok(c) => {
                    info!("SIGHUP: reloaded: {}", c.summary());
                    mcu = Socket(c.socket.clone());
                    d.reconfigure(c);
                    fx.reconfigure();
                }
                Err(e) => warn!("SIGHUP: not reloaded: {e}"),
            }
        }
        if now.abs_diff(tz_checked) >= 10 {
            tz_checked = now;
            let t = rtime::Tz::system();
            if t != tz {
                info!("time zone now {}", t.name);
                tz = t;
            }
        }
        match d.step(&mut mcu, &tz, now) {
            Did::Sent(l) => {
                info!("matrix level {l}{}", if d.want.night { " (night)" } else { "" });
                last_error.clear();
            }
            Did::Failed(e) if e != last_error => {
                warn!("{e}; retrying");
                last_error = e;
            }
            _ => {}
        }
        let apd_text = read(effects::APD_STATUS);
        let stations = apd_text.as_deref().and_then(effects::parse_apd);
        for n in fx.step(&d.cfg.effects, d.want.level, d.mcu.is_ok(), stations.as_ref(), &mut mcu, now) {
            match n {
                effects::Note::RouterUp => info!("router up (apd's status is fresh): Tux stops running"),
                effects::Note::Learnt(k) => info!("first run: {k} connected devices learnt without a heart"),
                effects::Note::NewDevices(k, true) => {
                    info!("{k} new device(s): heart");
                    lcd.banner(now, lcd::Banner::Heart);
                }
                effects::Note::NewDevices(k, false) => info!("{k} new device(s) learnt, no heart (off, night, guest or older sketch)"),
                effects::Note::Back(k, true) => {
                    info!("{k} known device(s) back: hello");
                    lcd.banner(now, lcd::Banner::Hello);
                }
                effects::Note::Back(k, false) => info!("{k} known device(s) back, no hello (off, night, guest, too soon or older sketch)"),
                effects::Note::Mode(m) => info!("sketch mode {m} ({})", if m == effects::MODE_IDLE { "animations" } else { "calm" }),
                effects::Note::Unsupported => info!("the sketch has no led_mode (older than v4): animations stay off; asking again every 5 min"),
            }
        }
        if fx.known.dirty {
            if let Some(p) = &known_path {
                if let Err(e) = fx.known.save(p) {
                    warn!("{}: {e}", p.display());
                    fx.known.dirty = false; // kept in memory; tried again with the next new device
                }
            } else {
                fx.known.dirty = false;
            }
        }
        let mut snap = lcd::Snap::parse(apd_text.as_deref(), read(lcd::WAND_STATE).as_deref(), read(lcd::ALERTD_STATUS).as_deref());
        snap.clock = lcd::clock(&tz, now);
        snap.day = lcd::day(&tz, now);
        if let Some(req) = demo.poll(read(demo::DEMO_FILE).as_deref()) {
            info!("demo from the LED page: {}", demo.play(req, &mut lcd, d.cfg.lcd.enabled, &mut mcu, now));
        }
        lcd.step(&d.cfg.lcd, &snap, d.mcu.is_ok(), &mut mcu, now);
        let mut st = d.status(now);
        fx.fill(&mut st);
        st.lcd = lcd.status(&d.cfg.lcd);
        demo.fill(&mut st);
        let key = |s: &daemon::Status| (s.level, s.wanted, s.mcu.clone(), s.router_up, s.effects.clone(), s.known_devices, s.hearts, s.hellos, s.lcd.clone(), s.last_demo_at);
        let changed = last_written.as_ref().is_none_or(|(t, s)| now - t >= 5 || key(s) != key(&st));
        if changed {
            if let Err(e) = daemon::write_atomic(&status, &daemon::render(&st)) {
                debug!("{}: {e}", status.display());
            }
            last_written = Some((now, st));
        }
        for _ in 0..5 {
            if term.load(Ordering::Relaxed) || hup.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let _ = std::fs::remove_file(&status);
    info!("stopped");
    ExitCode::SUCCESS
}
