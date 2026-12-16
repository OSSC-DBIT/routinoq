//! /etc/rustino/led.toml: the matrix's normal brightness and the night window.

use rtime::Window;
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/led.toml";
pub const DEFAULT_SOCKET: &str = "/var/run/arduino-router.sock";
pub const EXAMPLE: &str = include_str!("../led.toml.example");
/// The sketch's levels: 0 = off .. 7 = full.
pub const MAX_LEVEL: u8 = 7;

#[derive(Debug, Clone, PartialEq)]
pub struct Night {
    pub window: Window,
    /// 0 = off at night, 1..=7.
    pub brightness: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// 0..=7: the level outside the night window (0 = always off).
    pub brightness: u8,
    pub socket: PathBuf,
    /// None: no night mode (`[night] enabled = false` or no table).
    pub night: Option<Night>,
    pub effects: Effects,
    pub lcd: crate::lcd::LcdConfig,
}

/// `[effects]`: Tux's animations (sketch v4; an older sketch ignores them).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Effects {
    /// Random Tux animations when nothing happens (false: Tux stands and blinks).
    pub animations: bool,
    /// A heart when a device joins the Wi-Fi for the first time.
    pub new_device_heart: bool,
    /// Tux waves hello when a known device comes back after 5 min or more.
    pub hello_wave: bool,
    /// Also for devices on the guest network.
    pub guests: bool,
}

impl Default for Effects {
    fn default() -> Effects {
        Effects { animations: true, new_device_heart: true, hello_wave: true, guests: true }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default = "d_brightness")]
    brightness: i64,
    #[serde(default = "d_socket")]
    socket: PathBuf,
    night: Option<RawNight>,
    effects: Option<RawEffects>,
    lcd: Option<RawLcd>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLcd {
    enabled: Option<bool>,
    page_s: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEffects {
    animations: Option<bool>,
    new_device_heart: Option<bool>,
    hello_wave: Option<bool>,
    guests: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawNight {
    #[serde(default)]
    enabled: bool,
    #[serde(default = "d_days")]
    days: Vec<String>,
    #[serde(default = "d_from")]
    from: String,
    #[serde(default = "d_to")]
    to: String,
    #[serde(default)]
    brightness: i64,
}

fn d_brightness() -> i64 {
    7
}
fn d_socket() -> PathBuf {
    PathBuf::from(DEFAULT_SOCKET)
}
fn d_days() -> Vec<String> {
    vec!["all".into()]
}
fn d_from() -> String {
    "22:00".into()
}
fn d_to() -> String {
    "07:00".into()
}

fn level(what: &str, v: i64) -> Result<u8, String> {
    u8::try_from(v).ok().filter(|l| *l <= MAX_LEVEL).ok_or_else(|| format!("{what} {v}: must be 0 (off) to 7 (full)"))
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let r: Raw = toml::from_str(text).map_err(|e| e.message().to_string())?;
        let brightness = level("brightness", r.brightness)?;
        if !r.socket.is_absolute() {
            return Err(format!("socket {:?}: must be an absolute path", r.socket));
        }
        let night = match r.night {
            Some(n) => {
                // checked even while off, so the page cannot save something that fails later
                let window = Window::parse(&n.days, &n.from, &n.to).map_err(|e| format!("night: {e}"))?;
                let b = level("night.brightness", n.brightness)?;
                n.enabled.then_some(Night { window, brightness: b })
            }
            None => None,
        };
        let d = Effects::default();
        let effects = r.effects.map_or(d, |e| Effects {
            animations: e.animations.unwrap_or(d.animations),
            new_device_heart: e.new_device_heart.unwrap_or(d.new_device_heart),
            hello_wave: e.hello_wave.unwrap_or(d.hello_wave),
            guests: e.guests.unwrap_or(d.guests),
        });
        let dl = crate::lcd::LcdConfig::default();
        let lcd = match r.lcd {
            None => dl,
            Some(l) => crate::lcd::LcdConfig {
                enabled: l.enabled.unwrap_or(dl.enabled),
                page_s: match l.page_s {
                    None => dl.page_s,
                    Some(p) => u8::try_from(p).ok().filter(|p| (2..=60).contains(p)).ok_or_else(|| format!("lcd.page_s {p}: use 2 to 60 seconds"))?,
                },
            },
        };
        Ok(Config { brightness, socket: r.socket, night, effects, lcd })
    }

    /// A missing file is the defaults (full brightness, no night mode).
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => Config::parse(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::parse(""),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn summary(&self) -> String {
        let night = match &self.night {
            None => format!("brightness {}, night mode off", self.brightness),
            Some(n) => format!("brightness {}, night {} at {}", self.brightness, n.window.label(), n.brightness),
        };
        let e = self.effects;
        let on = |b: bool| if b { "on" } else { "off" };
        let main_only = if (e.new_device_heart || e.hello_wave) && !e.guests { " (main network only)" } else { "" };
        let lcd = if self.lcd.enabled { format!("LCD on ({} s pages)", self.lcd.page_s) } else { "LCD off".into() };
        format!("{night}, animations {}, new-device heart {}, hello wave {}{main_only}, {lcd}, socket {}", on(e.animations), on(e.new_device_heart), on(e.hello_wave), self.socket.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_and_defaults() {
        let c = Config::parse(EXAMPLE).unwrap();
        assert_eq!((c.brightness, c.socket.as_path(), c.night.is_none()), (7, Path::new(DEFAULT_SOCKET), true));
        assert_eq!(Config::parse("").unwrap(), c);
        let n = Config::parse("brightness = 5\n[night]\nenabled = true\n").unwrap();
        let night = n.night.unwrap();
        assert_eq!((night.window.from, night.window.to, night.brightness), (22 * 60, 7 * 60, 0));
        assert!(night.window.overnight());
        let d = Config::parse("[night]\nenabled = true\ndays = [\"fri\", \"sat\"]\nfrom = \"23:30\"\nto = \"24:00\"\nbrightness = 2\n").unwrap();
        assert_eq!(d.night.unwrap().window.label(), "Fri, Sat 23:30-24:00");
        assert_eq!(Config::parse("[night]\nenabled = true\n").unwrap().summary(), "brightness 7, night Every day 22:00-07:00 (next day) at 0, animations on, new-device heart on, hello wave on, LCD on (5 s pages), socket /var/run/arduino-router.sock");
    }

    #[test]
    fn effects_default_on_and_old_configs_load() {
        // a config written before [effects] existed (the LED page's) loads unchanged, effects on
        let old = Config::parse("brightness = 5\nsocket = \"/var/run/arduino-router.sock\"\n[night]\nenabled = true\ndays = [\"all\"]\nfrom = \"20:00\"\nto = \"07:00\"\nbrightness = 0\n").unwrap();
        assert_eq!((old.brightness, old.effects), (5, Effects::default()));
        let e = Config::parse("[effects]\nanimations = false\nguests = false\n").unwrap().effects;
        assert_eq!(e, Effects { animations: false, new_device_heart: true, hello_wave: true, guests: false });
        assert!(Config::parse("[effects]\nanimations = false\nguests = false\n").unwrap().summary().contains("animations off, new-device heart on, hello wave on (main network only)"));
        let l = Config::parse("[lcd]\npage_s = 8\n").unwrap().lcd;
        assert_eq!((l.enabled, l.page_s), (true, 8));
        assert_eq!(Config::parse("").unwrap().lcd, crate::lcd::LcdConfig::default());
        for (bad, msg) in [("[effects]\nhearts = true\n", "hearts"), ("[effects]\nanimations = 1\n", "expected a boolean"), ("[lcd]\npage_s = 1\n", "lcd.page_s 1"), ("[lcd]\ncolour = 1\n", "colour")] {
            let e = Config::parse(bad).unwrap_err();
            assert!(e.contains(msg), "{bad}: {e}");
        }
    }

    #[test]
    fn refuses_bad_values() {
        for (bad, msg) in [
            ("brightness = 8\n", "brightness 8"),
            ("brightness = -1\n", "brightness -1"),
            ("brightness = \"7\"\n", "expected i64"),
            ("socket = \"relative.sock\"\n", "absolute"),
            ("[night]\nbrightness = 9\n", "night.brightness"),
            ("[night]\nfrom = \"25:00\"\n", "not a time"),
            ("[night]\nfrom = \"07:00\"\nto = \"07:00\"\n", "empty"),
            ("[night]\ndays = [\"someday\"]\n", "not a weekday"),
            ("[night]\ndays = []\n", "no weekday"),
            ("colour = \"red\"\n", "colour"),
            ("[night]\nenabled = true\nlevel = 1\n", "level"),
        ] {
            let e = Config::parse(bad).unwrap_err();
            assert!(e.contains(msg), "{bad}: {e}");
        }
        // a broken [night] is refused even while it is off
        assert!(Config::parse("[night]\nenabled = false\nto = \"x\"\n").is_err());
    }

    #[test]
    fn missing_file_means_defaults() {
        let c = Config::load(Path::new("/nonexistent/led.toml")).unwrap();
        assert_eq!((c.brightness, c.night.is_none()), (7, true));
    }
}
