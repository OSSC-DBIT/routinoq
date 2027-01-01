use super::acts::groups;
use super::*;
use crate::sample::tests::view;
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

fn strip(wide: usize) -> Strip {
    let mut s = Strip::new(wide, 6);
    s.feed(&view(0.0), true);
    s
}

/// Plays one act to its end and hands every frame to `each`; how many there were.
fn whole(s: &mut Strip, act: &Act, mut each: impl FnMut(&Strip)) -> usize {
    s.play(act);
    for n in 0..12 * 180 {
        if n % 12 == 0 {
            s.feed(&view(f64::from(n) / 12.0), true);
        }
        s.tick();
        if !s.showing() {
            return n as usize;
        }
        each(s);
    }
    panic!("{} never ends", act.title);
}

fn look(s: &Strip) -> u64 {
    let mut h = DefaultHasher::new();
    s.picture().1.hash(&mut h);
    h.finish()
}

/// Every act of a group, at a narrow, a usual and a wide size: no mistake in it, no hole in the picture, and it ends.
fn plays(group: usize) {
    std::thread::scope(|threads| {
        for wide in [*WIDTH.start(), 340, *WIDTH.end()] {
            threads.spawn(move || {
                let mut s = strip(wide);
                for act in &groups()[group].acts {
                    let mut seen = HashSet::new();
                    let n = whole(&mut s, act, |s| {
                        let (w, px) = s.picture();
                        assert_eq!((w, px.len()), (wide, wide * HEIGHT));
                        assert!(px.iter().all(|p| p[3] == 255), "{}: a hole in the picture", act.title);
                        seen.insert(look(s));
                    });
                    assert!(n >= 8 && seen.len() >= 5, "{} at {wide}: {n} frames, {} pictures", act.title, seen.len());
                }
            });
        }
    });
}

#[test]
fn tux_plays() {
    plays(0);
}
#[test]
fn tux_fights() {
    plays(1);
}
#[test]
fn tux_minds_the_router() {
    plays(2);
}
#[test]
fn the_berserker_lives() {
    plays(3);
}
#[test]
fn the_berserker_fights() {
    plays(4);
}

/// Hours of it with everything that can happen on the router, and nothing breaks.
#[test]
fn a_long_day() {
    std::thread::scope(|threads| {
        for seed in 1..=6u64 {
            threads.spawn(move || {
                let mut s = Strip::new(300 + 40 * seed as usize, seed);
                let (mut v, dice, mut seen) = (view(0.0), World::new(280, seed + 100), HashSet::new());
                for t in 0..2700 {
                    let ads = match dice.below(60) {
                        0..=3 => dice.below(6) as u64,
                        4 => dice.below(90) as u64,
                        5 if t % 1000 > 900 => 700,
                        _ => 0,
                    };
                    v.dns.iter_mut().for_each(|d| d.blocked += ads);
                    match dice.below(700) {
                        0 => v.net.state = NetState::Offline,
                        1 => v.net.state = NetState::NoUplink,
                        2 => v.net.state = NetState::Unknown,
                        3 => v.temp.hot = !v.temp.hot,
                        4 => v.dns.iter_mut().for_each(|d| d.berserk_until = if t % 2 == 0 { Some(1) } else { None }),
                        5 => v.down = Some(dice.below(300_000_000) as u64),
                        6 => v.devices.as_mut().unwrap().truncate(1),
                        7 => v.devices = view(0.0).devices,
                        8 => s.click(),
                        9 => s.resize(280 + dice.below(600) as usize),
                        10 => s.lost(true),
                        11 => s.hour(dice.below(24) as i32),
                        12 => v.dns = None,
                        13..=16 => {
                            v.dns = view(0.0).dns;
                            s.score(1e7 + t as f64 * 1e5, "9 Mbit/s");
                        }
                        17..=50 => {
                            v.net.state = NetState::Online;
                            s.lost(false);
                        }
                        _ => {}
                    }
                    s.feed(&v, true);
                    for _ in 0..12 {
                        s.tick();
                    }
                    seen.insert(look(&s));
                }
                assert!(seen.len() > 1000, "{}", seen.len());
            });
        }
    });
}

#[test]
fn it_follows_the_router() {
    let mut s = strip(340);
    let run = |s: &mut Strip, v: &View, seconds: usize| {
        let mut said = Vec::new();
        for _ in 0..seconds {
            s.feed(v, true);
            for _ in 0..12 {
                s.tick();
                said.extend(s.says().map(|b| b.words));
            }
        }
        said.dedup();
        said.join("|")
    };
    let mut v = view(0.0);
    run(&mut s, &v, 20);
    v.net.state = NetState::NoUplink;
    let said = run(&mut s, &v, 3);
    assert!(said.contains("Who pulled the plug?!"), "{said}");
    v.net.state = NetState::Online;
    let said = run(&mut s, &v, 3);
    assert!(said.contains("The internet is back!"), "{said}");
    v.dns.as_mut().unwrap().berserk_until = Some(1);
    let said = run(&mut s, &v, 14);
    assert!(said.contains("BERSERK.") && s.s.suit.get(), "{said}");
    v.dns.as_mut().unwrap().berserk_until = None;
    let said = run(&mut s, &v, 14);
    assert!(said.contains("The hour is over.") && !s.s.suit.get(), "{said}");
    s.lost(true);
    let before = {
        s.tick();
        look(&s)
    };
    (0..40).for_each(|_| s.tick());
    assert_eq!((look(&s), s.says().map(|b| b.words)), (before, Some("Router? Hello? ...".into())), "without numbers nothing moves");
}

/// An act by hand makes up what it needs, and takes it back.
#[test]
fn made_up_news_ends_with_the_act() {
    let mut s = strip(340);
    let all = groups();
    let act = all.iter().flat_map(|g| &g.acts).find(|a| a.play == Play::Net(NetState::Offline, 14)).unwrap();
    s.play(act);
    (0..24).for_each(|_| s.tick());
    assert!(s.s.broken());
    s.stop();
    assert!(!s.showing() && s.s.online());
    let act = &all[3].acts[1];
    assert!(act.dark);
    s.play(act);
    (0..12 * 14).for_each(|_| s.tick());
    assert!(s.s.suit.get() && s.showing());
    s.click();
    assert!(!s.showing() && !s.s.armed());
}

/// For looking at them: `RTUI_FRAMES=DIR cargo test -p rtui -- --ignored pictures` writes some frames of every act.
#[test]
#[ignore = "writes pictures, for people to look at"]
fn pictures() {
    let Ok(dir) = std::env::var("RTUI_FRAMES") else { return };
    std::thread::scope(|threads| {
        for (g, group) in groups().into_iter().enumerate() {
            let dir = &dir;
            threads.spawn(move || {
                let mut s = strip(340);
                for (i, act) in group.acts.iter().enumerate() {
                    let mut frames: Vec<(Vec<u8>, String)> = Vec::new();
                    whole(&mut s, act, |s| {
                        let rgb = s.picture().1.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
                        frames.push((rgb, s.says().map_or(String::new(), |b| b.words)));
                    });
                    let n = frames.len();
                    for k in 0..8 {
                        let (rgb, words) = &frames[((k * 2 + 1) * n / 16).min(n - 1)];
                        let name = format!("{dir}/{g}-{i:02}-{k}");
                        std::fs::write(format!("{name}.ppm"), [b"P6\n340 64\n255\n".as_slice(), rgb].concat()).unwrap();
                        std::fs::write(format!("{name}.txt"), format!("{}: {words}", act.title)).unwrap();
                    }
                }
            });
        }
    });
}

/// The calm way: whatever hits whom, the street stays where it is, and no frame is a wall of light. The other way does
/// both, or this would not notice.
#[test]
fn hits_do_not_shake_the_street() {
    /// How much lighter a frame was than the one before, at most; and how many frames had the devices' numbers, under
    /// the ground where nothing walks, somewhere else than they belong.
    fn worst(act: &Act, how: Effects) -> (f64, usize) {
        let mut s = strip(420);
        s.effects(how);
        s.tick();
        let (from, top) = (s.s.router() as i64 + 40, GROUND as i64 + 2);
        // what is bright there
        let ink = |s: &Strip| -> Vec<(i64, i64)> {
            let (wide, px) = s.picture();
            let all = || (top..HEIGHT as i64).flat_map(|y| (from..wide as i64).map(move |x| (x, y)));
            let blue = |(x, y): (i64, i64)| px[y as usize * wide + x as usize][2];
            let most = all().map(blue).max().unwrap_or(0);
            all().filter(|p| most > 24 && u16::from(blue(*p)) * 2 > u16::from(most)).collect()
        };
        let still = ink(&s);
        assert!(still.len() > 20);
        let (mut before, mut most, mut moved) = (s.canvas.light(), 0.0_f64, 0);
        whole(&mut s, act, |s| {
            let now = s.canvas.light();
            most = most.max(now - before);
            before = now;
            let ink: HashSet<_> = ink(s).into_iter().collect();
            let fits = |dx: i64, dy: i64| still.iter().filter(|(x, y)| ink.contains(&(x + dx, y + dy))).count();
            let here = fits(0, 0);
            moved += usize::from(here < still.len() && (-4..=4).any(|dy| (-1..=1).any(|dx| fits(dx, dy) > here)));
        });
        (most, moved)
    }
    let all = groups();
    let acts: Vec<&Act> = all.iter().flat_map(|g| &g.acts).collect();
    let found = std::thread::scope(|threads| {
        let work: Vec<_> = acts.chunks(acts.len().div_ceil(6)).map(|part| threads.spawn(move || part.iter().map(|a| (a.title, worst(a, Effects::Calm), worst(a, Effects::Web))).collect::<Vec<_>>())).collect();
        work.into_iter().flat_map(|w| w.join().unwrap()).collect::<Vec<_>>()
    });
    for (title, calm, _) in &found {
        assert!(calm.0 < 19.0 && calm.1 == 0, "{title}: {calm:?}");
    }
    let (flashes, shakes) = (found.iter().filter(|f| f.2.0 > 100.0).count(), found.iter().filter(|f| f.2.1 > 0).count());
    assert!(flashes > 20 && shakes > 20, "{flashes} {shakes}");
    let torn = found.iter().find(|f| f.0 == "Dimension slash").unwrap();
    assert!(torn.2.1 > 0, "the tear is not noticed: {torn:?}");
}

/// A fight that was chosen is played, also while real ads wait in the street; by himself he leaves the dummies for them.
#[test]
fn a_chosen_fight_is_the_one_that_is_played() {
    let all = groups();
    for act in all.iter().flat_map(|g| &g.acts).filter(|a| matches!(a.play, Play::Train(_) | Play::Fight(_) | Play::Gag(Gag::Train))) {
        let mut s = strip(420);
        let mut v = view(1.0);
        if let Some(d) = &mut v.dns {
            d.blocked += 900;
        }
        s.feed(&v, true);
        // until they are there and he is at them
        (0..12 * 60).find(|_| {
            s.tick();
            s.s.fight.borrow().is_some()
        });
        assert!(!s.s.waiting().is_empty(), "{}: no ads", act.title);
        s.cut();
        s.play(act);
        // Tux fights dummies then, the Berserker a pack of his own
        let (level, dummies) = match act.play {
            Play::Train(m) => (Some(m.level()), true),
            Play::Fight(b) => (Some(b.level()), false),
            // any of his blows
            Play::Gag(_) => (None, true),
            _ => unreachable!(),
        };
        let mut fought = false;
        for _ in 0..12 * 90 {
            s.tick();
            if !s.showing() {
                break;
            }
            assert!(!s.says().is_some_and(|b| b.words.starts_with("Real ones")), "{}", act.title);
            fought |= s.s.fight.borrow().as_ref().is_some_and(|f| f.training == dummies && level.is_none_or(|l| f.lv == l));
        }
        assert!(fought && !s.showing(), "{}: fought {fought}", act.title);
    }
}

/// The strong way: whatever hits whom, no frame is a wall of light, no hole in the picture, the blows are felt, every act
/// still ends, and then the street is as still as before.
#[test]
fn a_blow_has_weight_and_then_it_is_over() {
    let all = groups();
    let acts: Vec<&Act> = all.iter().flat_map(|g| &g.acts).collect();
    let moved = std::thread::scope(|threads| {
        let work: Vec<_> = acts.chunks(acts.len().div_ceil(6)).map(|part| threads.spawn(move || part.iter().filter(|a| {
            let mut s = strip(420);
            s.effects(Effects::Strong);
            s.tick();
            let (mut before, mut felt, mut stood, mut longest) = (s.canvas.light(), false, 0, 0);
            whole(&mut s, a, |s| {
                let now = s.canvas.light();
                assert!(now - before < 61.0, "{}: {before} to {now}", a.title);
                before = now;
                assert!(s.picture().1.iter().all(|p| p[3] == 255), "{}: a hole in the picture", a.title);
                felt |= !s.s.weight.borrow().still();
                stood = if s.s.weight.borrow().holds() { stood + 1 } else { 0 };
                longest = longest.max(stood);
            });
            assert!(longest <= 3, "{}: stood for {longest}", a.title);
            // nothing new comes, and all of it has to be over some time
            (0..80).for_each(|_| s.s.settle());
            assert!(s.s.weight.borrow().still(), "{}", a.title);
            felt
        }).count())).collect();
        work.into_iter().map(|w| w.join().unwrap()).sum::<usize>()
    });
    assert!((25..acts.len()).contains(&moved), "{moved} of {}", acts.len());
}

/// For looking at: FILM=DIR ACTS="Thunder,Slam" cargo test --release -p rtui film -- --ignored
#[test]
#[ignore = "writes pictures, for people to look at"]
fn film() {
    let (Ok(dir), Ok(acts)) = (std::env::var("FILM"), std::env::var("ACTS")) else { return };
    for act in groups().iter().flat_map(|g| &g.acts).filter(|a| acts.split(',').any(|t| t == a.title)) {
        for (name, how) in [("calm", Effects::Calm), ("web", Effects::Web), ("strong", Effects::Strong)] {
            let mut s = strip(340);
            s.effects(how);
            let (mut all, mut notes, mut n) = (Vec::new(), String::new(), 0);
            whole(&mut s, act, |s| {
                all.extend(s.picture().1.iter().flat_map(|p| [p[0], p[1], p[2]]));
                notes += &format!("{n} {}\n", s.s.shake.get());
                n += 1;
            });
            std::fs::write(format!("{dir}/{}-{name}.rgb", act.title.replace(' ', "_")), all).unwrap();
            std::fs::write(format!("{dir}/{}-{name}.txt", act.title.replace(' ', "_")), notes).unwrap();
        }
    }
}
