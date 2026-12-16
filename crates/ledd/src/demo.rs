//! Demos from the admin page (rweb's LED page): a button there writes one request to
//! /run/rweb/led-demo, "<id> matrix <name>" or "<id> lcd <name>", and ledd plays it once.
//! The matrix plays any animation of the sketch (sketch v6 `led_play`; the list is generated from
//! tux.anim into anims.rs); the LCD shows one of its windows, a banner, or a move of its Tux (sketch
//! v6 `lcd_tux`). ledd lists both in its status, so the page offers what the board can do.
//! The request already there when ledd starts is not played; a new one is told apart by its id.

use crate::anims;
use crate::daemon::{Mcu, Status};
use crate::lcd::{Banner, Lcd, Page};
use crate::rpc::RpcError;
use serde::Serialize;

pub const DEMO_FILE: &str = "/run/rweb/led-demo";

/// The LCD's demos: (name, button label).
pub const LCD_DEMOS: &[(&str, &str)] = &[
    ("home", "Home screen"),
    ("wifi", "Wi-Fi window"),
    ("new_device", "New device!"),
    ("welcome_back", "Welcome back!"),
    ("tux_blink", "Tux blinks"),
    ("tux_look", "Tux looks around"),
    ("tux_wave", "Tux waves"),
    ("tux_waddle", "Tux waddles"),
    ("tux_hop", "Tux hops"),
];

/// The `demos` field of the status: what the LED page offers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Demos {
    pub matrix: Vec<(&'static str, &'static str)>,
    pub lcd: Vec<(&'static str, &'static str)>,
}

impl Default for Demos {
    fn default() -> Demos {
        Demos { matrix: anims::PLAYABLE.iter().map(|(n, _, l)| (*n, *l)).collect(), lcd: LCD_DEMOS.to_vec() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Req {
    /// The sketch's animation number, and its label.
    Matrix(u8, &'static str),
    /// The LCD demo's name and label.
    Lcd(&'static str, &'static str),
}

/// One request: its id and what to play (None: not one ledd knows).
pub fn parse(text: &str) -> Option<(String, Option<Req>)> {
    let mut w = text.split_whitespace();
    let (id, target, name) = (w.next()?, w.next()?, w.next()?);
    if w.next().is_some() || id.len() > 40 {
        return None;
    }
    let req = match target {
        "matrix" => anims::PLAYABLE.iter().find(|(n, ..)| *n == name).map(|(_, k, l)| Req::Matrix(*k, l)),
        "lcd" => LCD_DEMOS.iter().find(|(n, _)| *n == name).map(|(n, l)| Req::Lcd(n, l)),
        _ => None,
    };
    Some((id.to_string(), req))
}

#[derive(Debug, Default)]
pub struct Demo {
    /// The id of the request seen last (None: ledd has not looked yet).
    seen: Option<Option<String>>,
    last: Option<(String, i64)>,
}

impl Demo {
    /// A new request in the file's text (None: no file), once; the one there at the first look is skipped.
    pub fn poll(&mut self, text: Option<&str>) -> Option<Option<Req>> {
        let got = text.and_then(parse);
        let id = got.as_ref().map(|(i, _)| i.clone());
        let first = self.seen.is_none();
        let new = id.is_some() && self.seen.as_ref().is_none_or(|s| *s != id);
        if id.is_some() || first {
            self.seen = Some(id);
        }
        if first || !new {
            return None;
        }
        got.map(|(_, r)| r)
    }

    /// Play it; the outcome goes into the status.
    pub fn play(&mut self, req: Option<Req>, lcd: &mut Lcd, lcd_on: bool, mcu: &mut dyn Mcu, now: i64) -> String {
        let r = match req {
            None => "not a demo this ledd knows".to_string(),
            Some(Req::Matrix(k, label)) => format!(
                "matrix {label}: {}",
                match mcu.play(k) {
                    Ok(1) => "playing".to_string(),
                    Ok(_) => "not now (the router is starting, or the matrix is off)".to_string(),
                    Err(RpcError::NotProvided(_)) => "needs sketch v6 (flash the current one)".to_string(),
                    Err(e) => format!("error: {e}"),
                }
            ),
            Some(Req::Lcd(name, label)) if !lcd_on => format!("LCD {label}: the LCD is off ([lcd] enabled = false; {name})"),
            Some(Req::Lcd(name, label)) => {
                let how = match name {
                    "home" => {
                        lcd.show(Page::Home, now);
                        Ok(())
                    }
                    "wifi" => {
                        lcd.show(Page::Wifi, now);
                        Ok(())
                    }
                    "new_device" => {
                        lcd.banner(now, Banner::Heart);
                        Ok(())
                    }
                    "welcome_back" => {
                        lcd.banner(now, Banner::Hello);
                        Ok(())
                    }
                    tux => {
                        let m = match tux {
                            "tux_blink" => 1,
                            "tux_look" => 2,
                            "tux_wave" => 3,
                            "tux_waddle" => 4,
                            _ => 5,
                        };
                        lcd.show(Page::Home, now); // where Tux is
                        mcu.lcd_tux(m).map(|_| ())
                    }
                };
                format!(
                    "LCD {label}: {}",
                    match how {
                        Ok(()) => "showing".to_string(),
                        Err(RpcError::NotProvided(_)) => "needs sketch v6 (flash the current one)".to_string(),
                        Err(e) => format!("error: {e}"),
                    }
                )
            }
        };
        self.last = Some((r.clone(), now));
        r
    }

    pub fn fill(&self, st: &mut Status) {
        st.last_demo = self.last.as_ref().map(|(r, _)| r.clone());
        st.last_demo_at = self.last.as_ref().map(|(_, t)| *t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        v6: bool,
        level0: bool,
        calls: Vec<String>,
    }

    impl Mcu for Fake {
        fn set(&mut self, l: u8) -> Result<i64, RpcError> {
            Ok(i64::from(l))
        }
        fn get(&mut self) -> Result<i64, RpcError> {
            Ok(7)
        }
        fn mode(&mut self, m: u8) -> Result<i64, RpcError> {
            Ok(i64::from(m))
        }
        fn event(&mut self, _: u8) -> Result<i64, RpcError> {
            Ok(1)
        }
        fn play(&mut self, a: u8) -> Result<i64, RpcError> {
            self.calls.push(format!("play {a}"));
            if !self.v6 {
                return Err(RpcError::NotProvided("led_play".into()));
            }
            Ok(if self.level0 { 0 } else { 1 })
        }
        fn lcd_tux(&mut self, m: u8) -> Result<i64, RpcError> {
            self.calls.push(format!("tux {m}"));
            if !self.v6 {
                return Err(RpcError::NotProvided("lcd_tux".into()));
            }
            Ok(0x27)
        }
    }

    #[test]
    fn the_lists_come_from_the_animations() {
        let d = Demos::default();
        assert_eq!(d.matrix.len(), anims::PLAYABLE.len());
        assert!(d.matrix.contains(&("dance", "Dance")) && !d.matrix.iter().any(|(n, _)| *n == "rest"));
        assert!(anims::PLAYABLE.windows(2).all(|w| w[0].1 < w[1].1), "ids in order, each once");
        assert_eq!(d.lcd[0], ("home", "Home screen"));
        let j = serde_json::to_string(&d).unwrap();
        assert!(j.starts_with(r#"{"matrix":[["boot","Boot run"],"#), "{j}");
    }

    #[test]
    fn parses_requests() {
        assert_eq!(parse("1797381000123 matrix dance\n"), Some(("1797381000123".into(), Some(Req::Matrix(11, "Dance")))));
        assert_eq!(parse("7 lcd tux_wave"), Some(("7".into(), Some(Req::Lcd("tux_wave", "Tux waves")))));
        assert_eq!(parse("7 matrix rest"), Some(("7".into(), None)), "rest is not offered");
        assert_eq!(parse("7 matrix ../../etc"), Some(("7".into(), None)));
        assert_eq!(parse("7 radio dance"), Some(("7".into(), None)));
        assert_eq!(parse("7 matrix"), None);
        assert_eq!(parse("7 matrix dance more"), None);
        assert_eq!(parse(""), None);
    }

    #[test]
    fn each_request_plays_once_and_not_the_old_one() {
        let mut d = Demo::default();
        // ledd starts with a request already there: skipped
        assert_eq!(d.poll(Some("1 matrix dance")), None);
        assert_eq!(d.poll(Some("1 matrix dance")), None);
        assert_eq!(d.poll(Some("2 matrix wave")), Some(Some(Req::Matrix(8, "Wave"))));
        assert_eq!(d.poll(Some("2 matrix wave")), None);
        // rweb restarted (its /run directory is new): no file, then a new request
        assert_eq!(d.poll(None), None);
        assert_eq!(d.poll(Some("3 lcd home")), Some(Some(Req::Lcd("home", "Home screen"))));
        // pressed again: a new id
        assert_eq!(d.poll(Some("4 lcd home")), Some(Some(Req::Lcd("home", "Home screen"))));
        // unknown: answered as such
        assert_eq!(d.poll(Some("5 matrix nope")), Some(None));
        // no file at the start: the first request plays
        let mut d = Demo::default();
        assert_eq!(d.poll(None), None);
        assert_eq!(d.poll(Some("9 matrix hop")), Some(Some(Req::Matrix(21, "Hop"))));
    }

    #[test]
    fn plays_on_the_matrix_and_the_lcd() {
        let mut d = Demo::default();
        let mut lcd = Lcd::default();
        let mut m = Fake { v6: true, ..Fake::default() };
        assert_eq!(d.play(Some(Req::Matrix(11, "Dance")), &mut lcd, true, &mut m, 100), "matrix Dance: playing");
        assert_eq!(d.play(Some(Req::Lcd("tux_wave", "Tux waves")), &mut lcd, true, &mut m, 101), "LCD Tux waves: showing");
        assert_eq!(m.calls, ["play 11", "tux 3"]);
        assert_eq!(d.play(Some(Req::Lcd("wifi", "Wi-Fi window")), &mut lcd, false, &mut m, 102), "LCD Wi-Fi window: the LCD is off ([lcd] enabled = false; wifi)");
        m.level0 = true;
        assert!(d.play(Some(Req::Matrix(11, "Dance")), &mut lcd, true, &mut m, 103).ends_with("not now (the router is starting, or the matrix is off)"));
        let mut old = Fake::default();
        assert_eq!(d.play(Some(Req::Matrix(11, "Dance")), &mut lcd, true, &mut old, 104), "matrix Dance: needs sketch v6 (flash the current one)");
        assert_eq!(d.play(None, &mut lcd, true, &mut old, 105), "not a demo this ledd knows");
        let mut st = Status::empty();
        d.fill(&mut st);
        assert_eq!((st.last_demo.as_deref(), st.last_demo_at), (Some("not a demo this ledd knows"), Some(105)));
    }
}
