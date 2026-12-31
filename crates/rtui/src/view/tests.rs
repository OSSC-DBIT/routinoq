use super::*;
use crate::settings::{ENTRIES, Key, Settings};
use crate::demo::Demo;
use crate::sample::{Sampler, tests::view};
use crate::theme::THEMES;
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::layout::Position;

const SIZES: [(u16, u16); 14] = [(1, 1), (20, 5), (36, 9), (40, 10), (60, 15), (74, 40), (76, 20), (80, 24), (150, 41), (100, 30), (110, 22), (120, 40), (200, 60), (300, 12)];

fn app(g: Glyphs) -> App {
    let mut s = Settings::default();
    s.lend(Key::Icons, g as usize);
    App::new(s)
}

fn shot(app: &mut App, w: u16, h: u16) -> Vec<String> {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut out = Drawn::default();
    for _ in 0..2 {
        t.draw(|f| {
            out = draw(f, app);
            let under = f.buffer_mut().clone();
            strip(f.buffer_mut(), app, &out, &under);
        })
        .unwrap();
        app.stage.put(out.strip);
        app.stage.tick();
    }
    app.drawn = out;
    let b = t.backend().buffer();
    (0..h).map(|y| (0..w).map(|x| b[(x, y)].symbol()).collect::<String>()).collect()
}

/// An app that has watched the demo router for a while.
fn watched() -> App {
    let mut demo = Demo::new().unwrap();
    let mut s = Sampler::new(demo.paths());
    let mut a = app(Glyphs::Nerd);
    for t in 0..90 {
        demo.step(f64::from(t)).unwrap();
        s.tick(f64::from(t), 1_798_700_000.0 + f64::from(t));
        a.take(s.view());
    }
    a
}

#[test]
fn every_view_draws_at_every_size() {
    let mut a = watched();
    for (w, h) in SIZES {
        for tab in Tab::ALL {
            for (glyphs, table, help) in [(Glyphs::Nerd, false, false), (Glyphs::Unicode, true, false), (Glyphs::Ascii, false, true)] {
                for theme in 0..THEMES.len() {
                    (a.tab, a.table, a.help) = (tab, table, help);
                    a.set.lend(Key::Icons, glyphs as usize);
                    a.set.lend(Key::Theme, theme + 1);
                    a.mouse = Some(Position::new(w / 2, h / 3));
                    let s = shot(&mut a, w, h);
                    assert_eq!(s.len(), usize::from(h));
                    if glyphs == Glyphs::Ascii {
                        assert!(s.iter().all(|l| l.is_ascii()), "{w}x{h} {tab:?}: {s:#?}");
                    }
                }
            }
        }
    }
}

#[test]
fn every_view_draws_with_nothing_to_show() {
    let mut empty = view(1.0);
    (empty.wifi, empty.devices, empty.dns, empty.vpn, empty.sqm) = (None, None, None, None, None);
    (empty.cpu, empty.mem_used_mb, empty.mem_total_mb, empty.temp.c, empty.temp.limit_c) = (None, None, None, None, None);
    (empty.live, empty.minutes, empty.down, empty.up, empty.uptime_s) = (vec![], vec![], None, None, None);
    empty.net = crate::sample::Internet { state: NetState::Unknown, ping_ms: None, via: None };
    empty.alerts = crate::sample::alerts(&empty);
    let mut none = view(1.0);
    (none.wifi, none.devices) = (Some(vec![]), Some(vec![]));
    for v in [empty, none] {
        let mut a = app(Glyphs::Nerd);
        shot(&mut a, 80, 24); // before the first numbers
        a.take(v);
        for (w, h) in SIZES {
            for tab in Tab::ALL {
                a.tab = tab;
                shot(&mut a, w, h);
            }
        }
    }
}

#[test]
fn the_overview_says_what_matters() {
    let mut a = app(Glyphs::Unicode);
    a.take(view(100.0));
    for (w, h) in [(74, 40), (80, 24), (120, 40), (150, 41), (200, 60)] {
        let s = shot(&mut a, w, h).join("\n");
        for words in ["online", "3 ms", "1 h 1 min", "Internet", "Devices", "3 on the Wi-Fi", "Device 1", "12%", "42.5 °C", "85,523", "Strong", "guest", "2.00 Mbit/s"] {
            assert!(s.contains(words), "{w}x{h}: {words}\n{s}");
        }
        assert!(!s.contains("today"), "the total is since the start, not since midnight");
    }
    // the small ones still say how the line is
    for (w, h) in [(20, 5), (36, 9), (40, 10), (60, 15)] {
        let s = shot(&mut a, w, h).join("\n");
        assert!(s.contains("online") && s.contains("12.3 Mbit/s"), "{w}x{h}\n{s}");
    }
}

/// With real pictures the strip is there on the smallest usual screen, and the numbers still are too.
#[test]
fn tux_and_the_numbers_share_the_screen() {
    use crate::scene::paint::Pixels;
    let mut a = app(Glyphs::Unicode);
    a.stage.look.how = Pixels::Picture;
    a.take(view(100.0));
    for (w, h, rows) in [(74, 40, 8), (80, 24, 6), (120, 40, 10), (150, 41, 10), (168, 42, 10), (200, 60, 10)] {
        let s = shot(&mut a, w, h).join("\n");
        assert_eq!(a.drawn.strip.map(|r| (r.y, r.width, r.height)), Some((2, w, rows)));
        for words in ["online", "3 ms", "1 h 1 min", "Internet", "devices 3", "12%", "42.5 °C", "85,523"] {
            assert!(s.contains(words), "{w}x{h}: {words}\n{s}");
        }
    }
    a.tab = Tab::Tux;
    let s = shot(&mut a, 120, 40).join("\n");
    assert_eq!(a.drawn.strip.map(|r| r.height), Some(10), "as on the other pages\n{s}");
    for words in ["Tux plays", "Rocks", "Gear 5", "The Berserker", "The hundred", "Level up"] {
        assert!(s.contains(words), "{words}\n{s}");
    }
    // the last act of a list that is longer than the screen
    a.act = a.stage.list().count() - 1;
    let s = shot(&mut a, 60, 24).join("\n");
    assert!(s.contains("› It is back"), "{s}");
}

/// The help lies over the strip, and what Tux says stays readable where there is only ASCII.
#[test]
fn the_strip_stays_behind_the_help() {
    let mut a = app(Glyphs::Unicode);
    a.stage.look.how = crate::scene::paint::Pixels::Octants;
    a.take(view(1.0));
    a.help = true;
    let s = shot(&mut a, 100, 40).join("\n");
    assert!(s.contains(" Keys ") && s.contains("open the chosen device") && s.contains("Tux does something else") && s.contains("any key closes this"), "{s}");
    a.help = false;
    a.set.lend(Key::Icons, 2);
    let mut v = view(2.0);
    (v.net.state, v.wifi, v.devices, v.dns) = (NetState::Unknown, None, None, None);
    a.take(v);
    let s = shot(&mut a, 160, 50).join("\n");
    assert!(s.is_ascii() && s.contains(" Router? Hello? ... "), "{s}");
}

/// What must not be lost on any usual screen: that it is paused or invented, how to get help, and how to get out.
#[test]
fn pause_demo_help_and_quit_are_always_there() {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let mut a = app(Glyphs::Nerd);
    a.stage.look.how = crate::scene::paint::Pixels::Picture;
    a.demo = true;
    a.take(view(100.0));
    a.event(Event::Key(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE)));
    for (w, h) in [(60, 15), (74, 40), (80, 24), (150, 41), (200, 60)] {
        for strip in [true, false] {
            a.stage.on = strip;
            for tab in Tab::ALL {
                a.tab = tab;
                let s = shot(&mut a, w, h);
                assert!(s[0].contains("PAUSED") && s[0].contains("DEMO") && s.iter().take(3).any(|l| l.contains("online")), "{w}x{h} {tab:?}\n{s:#?}");
                let foot = &s[usize::from(h) - 1];
                assert!(foot.contains("p  go on") && foot.contains("?  help") && foot.contains("q  quit"), "{w}x{h} {tab:?}: {foot}");
            }
        }
    }
    // the smallest one with boxes: the state of the line goes before the name
    let s = shot(&mut a, 36, 9);
    assert!(s[0].contains("online") && s[0].contains("PAUSED"), "{}", s[0]);
}

#[test]
fn two_acts_of_one_name_are_two_acts() {
    let mut a = app(Glyphs::Unicode);
    a.take(view(1.0));
    a.tab = Tab::Tux;
    shot(&mut a, 150, 41);
    let twice: Vec<_> = a.stage.list().enumerate().filter(|(_, x)| x.title == "No internet").map(|(i, _)| i).collect();
    assert_eq!(twice.len(), 2);
    a.act = twice[1];
    a.stage.play(twice[1]);
    let s = shot(&mut a, 150, 41).join("\n");
    assert_eq!(s.matches("▶ No internet").count(), 1, "{s}");
    assert!(s.contains("No internet: The line is cut"), "what it is about\n{s}");
}

#[test]
fn arrows_move_between_the_columns_of_acts() {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let mut a = app(Glyphs::Unicode);
    a.take(view(1.0));
    a.tab = Tab::Tux;
    let press = |a: &mut App, k| {
        a.event(Event::Key(KeyEvent::new(k, KeyModifiers::NONE)));
        shot(a, 150, 41);
        a.stage.list().nth(a.act).unwrap().title
    };
    shot(&mut a, 150, 41);
    let way = [KeyCode::Down, KeyCode::Right, KeyCode::Right, KeyCode::Down, KeyCode::Left, KeyCode::Left, KeyCode::Left].map(|k| press(&mut a, k));
    assert_eq!(way, ["Rocks", "Thunder", "A wave of ads", "No internet", "Launcher", "Dances", "Dances"], "at the edge it stays");
    // a list that is longer than the screen: every act can be reached with one key
    a.act = 0;
    shot(&mut a, 40, 14);
    for i in 1..58 {
        a.event(Event::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE)));
        shot(&mut a, 40, 14);
        assert!(a.act == i && a.drawn.hits.iter().any(|h| h.1 == Hit::Act(i)), "act {i} is not on the screen");
    }
}

#[test]
fn headings_and_keys_can_be_clicked() {
    use crate::app::Sort;
    use ratatui::crossterm::event::{Event, KeyCode, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let mut a = app(Glyphs::Unicode);
    a.take(view(1.0));
    let click = |a: &mut App, what: Hit| {
        let s = shot(a, 120, 40).join("\n");
        let at = a.drawn.hits.iter().find(|h| h.1 == what).unwrap_or_else(|| panic!("{what:?}\n{s}")).0;
        a.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: at.x + 1, row: at.y, modifiers: KeyModifiers::NONE }));
        shot(a, 120, 40).join("\n")
    };
    let s = click(&mut a, Hit::Sort(Sort::Upload));
    assert!(a.set.sort() == Sort::Upload && s.contains("▼ Upload") && s.contains(" Devices by upload "), "{s}");
    let s = click(&mut a, Hit::Key(KeyCode::Char('?')));
    assert!(a.help && s.contains(" Keys "), "{s}");
    a.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 5, row: 1, modifiers: KeyModifiers::NONE }));
    assert!(!a.help && a.tab == Tab::Overview, "a click only closes the help");
    click(&mut a, Hit::Key(KeyCode::Char('q')));
    assert!(a.quit);
}

#[test]
fn trouble_is_seen_in_every_view() {
    let mut a = app(Glyphs::Nerd);
    let mut v = view(1.0);
    v.net.state = NetState::Offline;
    v.temp.hot = true;
    v.alerts = crate::sample::alerts(&v);
    a.take(v);
    for tab in Tab::ALL {
        a.tab = tab;
        let s = shot(&mut a, 80, 24).join("\n");
        assert!(s.contains("no internet") && s.contains("▲ No internet:"), "{tab:?}\n{s}");
        assert!(s.contains("▲ The router is hot"), "{tab:?}\n{s}");
    }
}

#[test]
fn a_click_opens_a_tab_or_a_device() {
    use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let mut a = app(Glyphs::Unicode);
    a.take(view(1.0));
    let s = shot(&mut a, 120, 40);
    let click = |a: &mut App, words: &str, s: &[String]| {
        let row = s.iter().position(|l| l.contains(words)).unwrap();
        let col = s[row].chars().take(s[row].find(words).map(|i| s[row][..i].chars().count()).unwrap()).count();
        a.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: col as u16, row: row as u16, modifiers: KeyModifiers::NONE }));
    };
    click(&mut a, "Services", &s);
    assert_eq!(a.tab, Tab::Services);
    a.tab = Tab::Overview;
    click(&mut a, "Device 3", &s);
    assert_eq!((a.tab, a.selected), (Tab::Devices, Some(3)));
    let s = shot(&mut a, 120, 40).join("\n");
    assert!(s.contains("Device 3 last 3 min") && s.contains("guest network"), "{s}");
}

#[test]
fn many_devices_scroll_with_the_chosen_one() {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    let mut v = view(1.0);
    let one = v.devices.as_ref().unwrap()[0].clone();
    v.devices = Some((1..=64).map(|n| crate::sample::DeviceRow { n, ..one.clone() }).collect());
    let mut a = app(Glyphs::Nerd);
    a.take(v);
    let s = shot(&mut a, 120, 40).join("\n");
    assert!(s.contains("more "), "the overview says there are more\n{s}");
    a.tab = Tab::Devices;
    shot(&mut a, 120, 40);
    a.event(Event::Key(KeyEvent::new(KeyCode::Home, KeyModifiers::NONE)));
    a.event(Event::Key(KeyEvent::new(KeyCode::End, KeyModifiers::NONE)));
    let s = shot(&mut a, 120, 40).join("\n");
    assert!(s.contains("Device 64") && !s.contains("Device 1 "), "{s}");
}

#[test]
fn no_addresses_on_the_screen() {
    let mut a = watched();
    for tab in Tab::ALL {
        a.tab = tab;
        let s = shot(&mut a, 200, 60).join("\n").to_lowercase();
        assert!(!s.contains("02:00:00"), "a MAC address in {tab:?}");
    }
    assert!(!crate::text::snapshot(a.data().view.as_ref().unwrap()).contains("02:00:00"));
}

#[test]
fn history_as_a_table() {
    let mut a = app(Glyphs::Unicode);
    a.tz = rtime::Tz::fixed("IST", 19_800);
    a.take(view(1800.0));
    (a.tab, a.table) = (Tab::History, true);
    let s = shot(&mut a, 100, 30).join("\n");
    assert!(s.contains("Top download") && s.contains("8.00 Mbit/s") && s.contains("500 kbit/s"), "{s}");
    assert_eq!(a.set.day(), 3600.0);
}

/// Keys, clicks, the wheel, other sizes and changing news of the router, all at random: nothing panics, the strip does
/// not break, and what the mouse can hit lies on the screen.
#[test]
fn nothing_breaks_in_random_hands() {
    use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    const KEYS: [KeyCode; 38] = [
        KeyCode::Char('1'), KeyCode::Char('2'), KeyCode::Char('3'), KeyCode::Char('4'), KeyCode::Char('5'), KeyCode::Char('5'), KeyCode::Tab, KeyCode::BackTab,
        KeyCode::Left, KeyCode::Right, KeyCode::Up, KeyCode::Down, KeyCode::Down, KeyCode::PageUp, KeyCode::PageDown, KeyCode::Home, KeyCode::End, KeyCode::Enter, KeyCode::Enter,
        KeyCode::Esc, KeyCode::Char(' '), KeyCode::Char('p'), KeyCode::Char('s'), KeyCode::Char('v'), KeyCode::Char('+'), KeyCode::Char('-'), KeyCode::Char('w'), KeyCode::Char('a'),
        KeyCode::Char('t'), KeyCode::Char('i'), KeyCode::Char('?'), KeyCode::Char('x'), KeyCode::F(1), KeyCode::Delete, KeyCode::Char('o'), KeyCode::Char('o'), KeyCode::Char('r'), KeyCode::Char('R'),
    ];
    const HOWS: [crate::scene::paint::Pixels; 3] = [crate::scene::paint::Pixels::Picture, crate::scene::paint::Pixels::Octants, crate::scene::paint::Pixels::Quadrants];
    let mut n = 20_261_231u64;
    let mut any = |most: usize| {
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        (n % most as u64) as usize
    };
    let mut a = watched();
    let (mut w, mut h) = (74, 40);
    for step in 0..1200 {
        let e = match any(20) {
            0 => {
                let sizes = [(74, 40), (150, 41), (80, 24)];
                (w, h) = if any(3) > 0 { sizes[any(3)] } else { (any(180) as u16 + 1, any(55) as u16 + 1) };
                a.stage.best = HOWS[any(3)];
                a.apply();
                Event::Resize(w, h)
            }
            1..=5 => {
                let kind = [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Moved, MouseEventKind::ScrollDown, MouseEventKind::ScrollUp][any(4)];
                Event::Mouse(MouseEvent { kind, column: any(usize::from(w)) as u16, row: any(usize::from(h)) as u16, modifiers: KeyModifiers::NONE })
            }
            6 => if any(2) == 0 { Event::FocusLost } else { Event::FocusGained },
            _ => Event::Key(KeyEvent::new(KEYS[any(KEYS.len())], KeyModifiers::NONE)),
        };
        a.event(e.clone());
        if any(4) == 0 {
            let mut v = view(200.0 + step as f64);
            v.net.state = [NetState::Online, NetState::Online, NetState::Slow, NetState::Offline, NetState::NoUplink, NetState::Unknown][any(6)];
            match any(6) {
                0 => v.devices = None,
                1 => v.devices = Some(vec![]),
                2 => v.dns = None,
                3 => (v.wifi, v.vpn, v.sqm) = (None, None, None),
                _ => {
                    if let Some(d) = &mut v.dns {
                        d.blocked += step as u64 * 3;
                        d.berserk_until = (any(3) == 0).then_some(4_102_444_800);
                    }
                }
            }
            v.alerts = crate::sample::alerts(&v);
            a.take(v);
        }
        shot(&mut a, w, h);
        assert!(!a.stage.broken(), "step {step}: {e:?} at {w}x{h} broke the strip");
        a.quit = false; // a click on the key in the bottom line
        for (r, what) in &a.drawn.hits {
            assert!(r.right() <= w && r.bottom() <= h, "step {step}: {what:?} at {r} is not on a screen of {w}x{h}");
        }
    }
}

/// Every page in every tiny window and in the usual ones, with and without the strip and the help: nothing panics, what
/// the mouse can hit lies on the screen, and on Tux's page the chosen act is there wherever the list has a line.
#[test]
fn every_page_fits_every_window() {
    let sizes: Vec<(u16, u16)> = (1..=30).chain([74, 80, 120, 150]).flat_map(|w| (1..=14).chain([24, 40, 41]).map(move |h| (w, h))).collect();
    // one thread for each page
    std::thread::scope(|s| {
        for tab in Tab::ALL {
            s.spawn({ let sizes = &sizes; move || fits(tab, sizes) });
        }
    });
}

fn fits(tab: Tab, sizes: &[(u16, u16)]) {
    let mut a = watched();
    a.tab = tab;
    let last = a.stage.list().count() - 1;
    for (strip, help, panel, act) in [(true, false, None, 0), (false, false, None, last), (true, true, None, last / 2), (true, false, Some(Key::Bell), 0)] {
        (a.stage.on, a.act, a.panel) = (strip, act, panel);
        let help = help || panel.is_some();
        for &(w, h) in sizes {
            a.help = help && panel.is_none();
            shot(&mut a, w, h);
            let hits = &a.drawn.hits;
            for (r, what) in hits {
                assert!(r.right() <= w && r.bottom() <= h, "page {tab:?}: {what:?} at {r} is not on a screen of {w}x{h}");
            }
            let acts = hits.iter().filter(|x| matches!(x.1, Hit::Act(_))).count();
            assert!(acts == 0 || help || hits.iter().any(|x| x.1 == Hit::Act(act)), "{w}x{h}: act {act} is chosen and not in the list");
        }
    }
}

/// Every setting is in the panel with its value and what it is about, on every usual screen, and he can still be seen.
#[test]
fn the_settings_show_every_one() {
    let mut a = app(Glyphs::Unicode);
    a.stage.look.how = crate::scene::paint::Pixels::Picture;
    a.stage.best = a.stage.look.how;
    a.apply();
    a.take(view(1.0));
    for (w, h) in [(36, 9), (60, 15), (74, 40), (80, 24), (150, 41)] {
        for e in &ENTRIES {
            a.panel = Some(e.key);
            let s = shot(&mut a, w, h).join("\n");
            assert!(s.contains(&format!("› {}", e.title)) && s.contains(" Settings "), "{w}x{h}\n{s}");
            if w >= 74 {
                assert!(s.contains(e.about) && s.contains(a.set.word(e.key)) && s.contains("esc close"), "{w}x{h} {}\n{s}", e.name);
            }
            // both arrows are there, and the row under them
            let of = |x: Hit| a.drawn.hits.iter().position(|h| h.1 == x);
            if w >= 60 {
                assert!(of(Hit::Turn(e.key, true)).max(of(Hit::Turn(e.key, false))) < of(Hit::Set(e.key)) && of(Hit::Turn(e.key, true)).is_some(), "{w}x{h} {}", e.name);
            }
            if (w, h) == (74, 40) {
                let (over, strip) = (a.drawn.over.unwrap(), a.drawn.strip.unwrap());
                assert!(over.intersection(strip).is_empty(), "the panel hides Tux");
            }
        }
    }
    // a click where the arrow is drawn turns it
    a.panel = Some(Key::Units);
    let s = shot(&mut a, 80, 24);
    let y = s.iter().position(|l| l.contains("› Speeds in")).unwrap();
    let x = s[y].chars().collect::<Vec<_>>().iter().rposition(|c| *c == '›').unwrap();
    use ratatui::crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    a.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x as u16, row: y as u16, modifiers: KeyModifiers::NONE }));
    assert_eq!(a.set.word(Key::Units), "bytes");
}

/// What the settings promise is what the pages do.
#[test]
fn settings_change_the_pages() {
    let mut a = app(Glyphs::Unicode);
    a.take(view(100.0));
    let mut with = |k: Key, word: &str, w: u16, h: u16| {
        let n = ENTRIES[k as usize].choices.iter().position(|c| *c == word).unwrap();
        a.set.lend(k, n);
        a.apply();
        let s = shot(&mut a, w, h).join("\n");
        a.set.lend(k, ENTRIES[k as usize].usual);
        a.apply();
        s
    };
    for (w, h) in [(74, 40), (80, 24), (120, 40), (150, 41), (60, 30)] {
        for (k, name, gone) in [(Key::Devices, " Devices ", "Device 1"), (Key::Router, " Router ", "42.5 °C"), (Key::Services, " Services ", "85,523")] {
            let (s, without) = (with(k, "show", w, h), with(k, "hide", w, h));
            assert!(s.contains(gone), "{w}x{h} {k:?}\n{s}");
            assert!(!without.contains(gone) && !without.lines().skip(2).any(|l| l.contains(name)), "{w}x{h} {k:?}\n{without}");
            assert!(without.contains(" Internet "));
        }
    }
    let s = with(Key::Units, "bytes", 120, 40);
    assert!(s.contains("1.54") && s.contains("MB/s") && !s.contains("bit/s"), "{s}");
    assert!(with(Key::Clock, "12 h", 120, 40).lines().next().unwrap().contains("m "));
    for (word, corner) in [("round", '╭'), ("square", '┌'), ("double", '╔'), ("thick", '┏')] {
        assert!(with(Key::Borders, word, 80, 24).contains(corner), "{word}");
    }
    let s = with(Key::Borders, "none", 80, 24);
    assert!(!s.contains(['╭', '│']) && s.contains(" Internet "), "{s}");
}

/// The mouse over the strip says what a click would do.
#[test]
fn the_strip_says_what_a_click_does() {
    use ratatui::crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
    let mut a = app(Glyphs::Unicode);
    a.stage.best = crate::scene::paint::Pixels::Octants;
    a.set.lend(Key::Size, 0);
    a.apply();
    a.take(view(1.0));
    shot(&mut a, 150, 41);
    let strip = a.drawn.strip.unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for y in strip.y..strip.bottom() {
        for x in (strip.x..strip.right()).step_by(2) {
            a.event(Event::Mouse(MouseEvent { kind: MouseEventKind::Moved, column: x, row: y, modifiers: KeyModifiers::NONE }));
            if let Some((_, words)) = a.hint() {
                if seen.insert(words.clone()) {
                    let s = shot(&mut a, 150, 41).join("\n");
                    assert!(s.contains(&words) || a.hint().is_none_or(|h| h.1 != words), "{words}\n{s}");
                }
            }
        }
    }
    for words in ["the router's services", "the last hours", "device 1", "device 3"] {
        assert!(seen.contains(words), "{words}: {seen:?}");
    }
}

/// Status files that are cut off, empty, nonsense, gone or no files at all, numbers beyond all reason, a name with a
/// terminal's commands in it, and a clock that jumps (the board has none of its own): nothing panics, nothing odd gets
/// to the terminal, and when the files are whole again so are the numbers.
#[test]
fn broken_files_and_jumping_clocks_do_no_harm() {
    std::thread::scope(|s| {
        for seed in 1..=4u64 {
            s.spawn(move || break_files(seed));
        }
    });
}

fn break_files(seed: u64) {
    use std::fs;
    let mut n = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    let mut any = |most: usize| {
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        (n % most as u64) as usize
    };
    const ODD: [&str; 16] = ["-1", "1e999", "-1e999", "18446744073709551615", "99999999999999999999999", "null", "\"\"", "[]", "{}", "true", "0.0000001", "-0", "\"\\u001b[2J\\u0007\\u202e\"", "[[[[[[[[", "\"é😀\"", "4e18"];
    let mut demo = Demo::new().unwrap();
    let p = demo.paths();
    let mut files = vec![p.apd.clone(), p.routerd.clone(), p.wand.clone(), p.wgd.clone(), p.alertd.clone(), p.sqmd.clone()];
    files.extend(["stat", "meminfo", "uptime"].map(|f| p.proc_root.join(f)));
    files.extend(["rx_bytes", "tx_bytes"].map(|f| p.sys_root.join("class/net/usb0/statistics").join(f)));
    let mut wire = crate::remote::tests::Wire::new(p.clone());
    let mut sampler = Sampler::new(p);
    let mut a = app([Glyphs::Nerd, Glyphs::Ascii][any(2)]);
    let mut wall = 1_798_700_000.0;
    let look = |a: &mut App, step: usize, any: &mut dyn FnMut(usize) -> usize| {
        let v = a.data().view.clone().unwrap();
        let words = crate::text::snapshot(&v);
        assert!(!words.contains(|c: char| c.is_control() && c != '\n'), "step {step}: {words:?}");
        a.tab = Tab::ALL[any(5)];
        a.table = any(2) == 0;
        let (w, h) = [(74, 40), (150, 41), (80, 24), (36, 9)][any(4)];
        let s = shot(a, w, h);
        assert!(s.iter().all(|l| !l.contains(char::is_control)), "step {step}: {s:#?}");
        assert!(!a.stage.broken(), "step {step}: the strip broke");
    };
    let mut t = 0.0;
    for step in 0..250 {
        // a folder in its place would keep the demo from writing
        files.iter().filter(|f| f.is_dir()).for_each(|f| fs::remove_dir(f).unwrap());
        demo.step(t).unwrap();
        for _ in 0..any(4) {
            let f = &files[any(files.len())];
            let Ok(old) = fs::read(f) else { continue };
            match any(7) {
                0 => fs::write(f, []).unwrap(),
                1 => fs::write(f, &old[..any(old.len() + 1)]).unwrap(),
                2 => fs::write(f, (0..any(300)).map(|_| any(256) as u8).collect::<Vec<u8>>()).unwrap(),
                3 => fs::remove_file(f).unwrap(),
                4 => {
                    fs::remove_file(f).unwrap();
                    fs::create_dir(f).unwrap();
                }
                // one of the values becomes an odd one
                _ => {
                    let text = String::from_utf8_lossy(&old).into_owned();
                    let at: Vec<usize> = text.char_indices().filter(|(_, c)| matches!(c, ':' | ' ')).map(|(i, _)| i + 1).collect();
                    let from = if at.is_empty() { 0 } else { at[any(at.len())] };
                    let to = text[from..].find([',', '}', ']', ' ', '\n']).map_or(text.len(), |e| from + e);
                    fs::write(f, format!("{}{}{}", &text[..from], ODD[any(ODD.len())], &text[to..])).unwrap();
                }
            }
        }
        if any(12) == 0 {
            wall = [0.0, -5.0, 4_102_444_800.0, 1_798_700_000.0, 1e18, f64::from(u32::MAX)][any(6)];
        }
        wall += 1.0;
        sampler.tick(t, wall);
        wire.step(t, wall);
        a.take(sampler.view());
        assert_eq!(crate::text::snapshot(&sampler.view()), crate::text::snapshot(&wire.far.view()), "seed {seed}, step {step}: over ssh it is another router");
        look(&mut a, step, &mut any);
        // now and then no time passes at all, or a lot (the board was suspended)
        t += [1.0, 1.0, 1.0, 0.0, 0.2, 90.0][any(6)];
    }
    files.iter().filter(|f| f.is_dir()).for_each(|f| fs::remove_dir(f).unwrap());
    for _ in 0..12 {
        t += 1.0;
        demo.step(t).unwrap();
        sampler.tick(t, 1_798_800_000.0 + t);
        a.take(sampler.view());
        look(&mut a, 999, &mut any);
    }
    let v = sampler.view();
    assert_eq!(v.net.state, NetState::Online);
    assert!(v.down.is_some() && v.cpu.is_some() && v.dns.is_some_and(|d| d.qps.is_some()) && v.devices.is_some_and(|d| d.len() > 3), "seed {seed}: not everything is back");
}
