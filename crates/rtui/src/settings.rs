//! What can be changed about rtui: one table for the panel (`view/settings.rs`), the file and the options.
//!
//! The file is `key = value` a line, in ~/.config/rtui/settings, and may be written by hand: what is wrong in it is
//! said and left out, and never keeps the numbers from the screen. Changing something from the panel touches only the
//! line of that setting; comments and everything else stay.

use crate::app::Sort;
use crate::theme::{Glyphs, ROLES, Role, THEMES};
use ratatui::style::Color;
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Theme,
    Icons,
    Borders,
    Digits,
    Units,
    Clock,
    Refresh,
    Live,
    Day,
    Sort,
    Start,
    Router,
    Services,
    Devices,
    Mouse,
    Bell,
    Tux,
    Size,
    Who,
    Shapes,
    Effects,
    Speech,
    Pictures,
    Behind,
    Drawing,
}

pub struct Entry {
    pub key: Key,
    pub group: &'static str,
    /// In the file.
    pub name: &'static str,
    /// In the panel.
    pub title: &'static str,
    pub about: &'static str,
    pub choices: &'static [&'static str],
    /// Which of them it is without a file.
    pub usual: usize,
}

const fn entry(key: Key, group: &'static str, name: &'static str, title: &'static str, choices: &'static [&'static str], usual: usize, about: &'static str) -> Entry {
    Entry { key, group, name, title, about, choices, usual }
}

const SHOW: &[&str] = &["show", "hide"];

/// In the order of `Key`.
pub static ENTRIES: [Entry; 25] = [
    entry(Key::Theme, "Look", "theme", "Theme", &["auto", "router", "berserker", "paper", "terminal", "nord", "gruvbox", "dracula", "mocha", "tokyo", "contrast"], 0, "auto: router, and berserker while Berserk mode is on"),
    entry(Key::Icons, "Look", "icons", "Icons", &["on", "off", "ascii"], 0, "off for a font without icons, ascii for old terminals"),
    entry(Key::Borders, "Look", "borders", "Boxes", &["round", "square", "double", "thick", "none"], 0, "the lines around the boxes"),
    entry(Key::Digits, "Look", "digits", "Digits", &["big", "small"], 0, "the speed in big digits where there is room"),
    entry(Key::Units, "Numbers", "units", "Speeds in", &["bits", "bytes"], 0, "Mbit/s as providers say, or MB/s as downloads show"),
    entry(Key::Clock, "Numbers", "clock", "Clock", &["24 h", "12 h"], 0, "18:05 or 6:05 pm"),
    entry(Key::Refresh, "Numbers", "refresh", "New numbers", &["0.5 s", "1 s", "2 s", "5 s", "10 s"], 1, "how often; less often costs less"),
    entry(Key::Live, "Numbers", "live", "Live graphs", &["1 min", "3 min", "10 min"], 1, "how much time they show, also with + and -"),
    entry(Key::Day, "Numbers", "history", "History", &["1 h", "6 h", "24 h"], 0, "how much time it shows, also with + and -"),
    entry(Key::Sort, "Numbers", "devices.order", "Device order", &["number", "download", "upload", "used", "signal"], 0, "also with s, or a click on a heading"),
    entry(Key::Start, "Pages", "start", "First page", &["overview", "devices", "history", "services", "tux"], 0, "the page rtui starts with"),
    entry(Key::Router, "Pages", "overview.router", "Router box", SHOW, 0, "processor, memory and temperature on the overview"),
    entry(Key::Services, "Pages", "overview.services", "Services box", SHOW, 0, "Wi-Fi, ads, DNS, VPN and limits on the overview"),
    entry(Key::Devices, "Pages", "overview.devices", "Devices box", SHOW, 0, "the devices on the overview"),
    entry(Key::Mouse, "Pages", "mouse", "Mouse", &["on", "off"], 0, "off leaves it to the terminal, to select text"),
    entry(Key::Bell, "Pages", "bell", "Bell", &["off", "on"], 0, "rings when the internet goes away and when it is back"),
    entry(Key::Tux, "Tux", "tux", "Tux is", &["everywhere", "on his page", "nowhere"], 0, "also with w"),
    entry(Key::Size, "Tux", "tux.size", "Size", &["small", "medium", "large"], 1, "how much of the window he gets; on his page also + and -"),
    entry(Key::Who, "Tux", "tux.who", "Who", &["auto", "tux", "berserker"], 0, "auto: the Berserker while Berserk mode is on"),
    entry(Key::Shapes, "Tux", "tux.shapes", "Shapes", &["auto", "finest", "smooth", "pixels"], 0, "auto: finest, or smooth when the router itself draws"),
    entry(Key::Effects, "Tux", "tux.effects", "Effects", &["strong", "calm", "full"], 0, "strong: you feel every blow; full: as on the web page"),
    entry(Key::Speech, "Tux", "tux.speech", "Speech", &["on", "off"], 0, "what he says"),
    entry(Key::Pictures, "Tux", "tux.pictures", "Pictures", &["12 a second", "6 a second", "4 a second"], 0, "fewer cost less; he is as fast as before"),
    entry(Key::Behind, "Tux", "tux.background", "In the back", &["half as many", "as many", "none"], 0, "pictures while another window has the keys"),
    entry(Key::Drawing, "Tux", "tux.drawing", "Drawn with", &["auto", "picture", "octants", "blocks"], 0, "auto: the best this terminal can do"),
];

const N: usize = ENTRIES.len();
/// A file bigger than this is not ours.
const MOST: u64 = 64 * 1024;
/// A change is written down when nothing else was changed for this long.
const CALM: Duration = Duration::from_millis(800);

pub struct Settings {
    /// What is in force, by the entry's place: which of its choices.
    now: [u8; N],
    /// What the file says; an option on the command line is not written down.
    kept: [u8; N],
    pub colours: Vec<(&'static Role, Color)>,
    /// `--interval`: any time, until another one is chosen.
    pub interval: Option<Duration>,
    /// Where the router is, for ssh, if this is another computer.
    pub router: Option<String>,
    file: Option<PathBuf>,
    /// Not in the file yet, and since when.
    changed: Vec<Key>,
    since: Option<Instant>,
}

impl Default for Settings {
    fn default() -> Settings {
        let usual = usual();
        Settings { now: usual, kept: usual, colours: Vec::new(), interval: None, router: None, file: None, changed: Vec::new(), since: None }
    }
}

fn usual() -> [u8; N] {
    std::array::from_fn(|i| ENTRIES[i].usual as u8)
}

/// $XDG_CONFIG_HOME/rtui/settings, or ~/.config/rtui/settings.
pub fn usual_file() -> Option<PathBuf> {
    let dir = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    Some(dir("XDG_CONFIG_HOME").or_else(|| Some(dir("HOME")?.join(".config")))?.join("rtui/settings"))
}

impl Settings {
    /// Reads the file, if there is one; with it what is wrong in it.
    pub fn load(file: Option<PathBuf>) -> (Settings, Vec<String>) {
        let mut s = Settings::default();
        let mut wrong = Vec::new();
        match file.as_deref().map(read) {
            None | Some(Ok(None)) => {}
            Some(Ok(Some(text))) => wrong = s.take(&text),
            Some(Err(e)) => wrong.push(format!("not read: {e}")),
        }
        s.file = file;
        (s, wrong)
    }

    /// Every line of a file; what it says that nobody understands comes back.
    fn take(&mut self, text: &str) -> Vec<String> {
        let mut wrong = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let Some((name, value)) = split(line) else {
                let l = line.trim_start_matches('\u{feff}').trim();
                if !l.is_empty() && !l.starts_with('#') {
                    wrong.push(format!("line {}: not `key = value`", i + 1));
                }
                continue;
            };
            match self.set(name, value) {
                Ok(()) => {}
                Err(e) => wrong.push(format!("line {}: {e}", i + 1)),
            }
        }
        self.kept = self.now;
        wrong
    }

    /// One setting by the words of the file, for now only (`--set`, and reading the file).
    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let name = name.trim().to_ascii_lowercase();
        if let Some(role) = name.strip_prefix("color.").or(name.strip_prefix("colour.")) {
            let role = ROLES.iter().find(|r| r.name == role).ok_or_else(|| format!("no colour '{}'; there are {}", short(role), ROLES.iter().map(|r| r.name).collect::<Vec<_>>().join(", ")))?;
            let c = colour(value).ok_or_else(|| format!("'{}' is not a colour like #4fb286", short(value)))?;
            self.colours.retain(|(r, _)| r.name != role.name);
            self.colours.push((role, c));
            return Ok(());
        }
        if name == "router" {
            let here = value.is_empty() || value.eq_ignore_ascii_case("here");
            self.router = if here { None } else { Some(crate::remote::host(value).ok_or_else(|| format!("'{}' is no host for ssh", short(value)))?) };
            return Ok(());
        }
        let (i, e) = ENTRIES.iter().enumerate().find(|(_, e)| e.name == name).ok_or_else(|| format!("no setting '{}'", short(&name)))?;
        let plain = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
        // what the Berserker was called at first
        let value = if plain(value) == "swordsman" { "berserker" } else { value };
        let k = e.choices.iter().position(|c| plain(c) == plain(value)).ok_or_else(|| format!("{name} wants one of: {}", e.choices.join(", ")))?;
        self.now[i] = k as u8;
        Ok(())
    }

    /// Which of its choices a setting has.
    pub fn get(&self, k: Key) -> usize {
        self.now[k as usize].into()
    }

    pub fn word(&self, k: Key) -> &'static str {
        ENTRIES[k as usize].choices[self.get(k)]
    }

    /// For this session only.
    pub fn lend(&mut self, k: Key, to: usize) {
        self.now[k as usize] = to.min(ENTRIES[k as usize].choices.len() - 1) as u8;
    }

    /// For now and for the next time.
    pub fn put(&mut self, k: Key, to: usize) {
        self.lend(k, to);
        if k == Key::Refresh {
            self.interval = None;
        }
        self.kept[k as usize] = self.now[k as usize];
        if !self.changed.contains(&k) {
            self.changed.push(k);
        }
        self.since = Some(Instant::now());
    }

    /// The next choice, or the one before; around at the ends.
    pub fn turn(&mut self, k: Key, back: bool) {
        let n = ENTRIES[k as usize].choices.len();
        self.put(k, (self.get(k) + if back { n - 1 } else { 1 }) % n);
    }

    /// Everything as it is without a file, but for the colours in it.
    pub fn reset(&mut self) {
        for e in &ENTRIES {
            if [self.now, self.kept].iter().any(|v| usize::from(v[e.key as usize]) != e.usual) {
                self.put(e.key, e.usual);
            }
        }
        self.interval = None;
    }

    // -------------------------------------------------------------- what they mean

    pub fn is(&self, k: Key, word: &str) -> bool {
        debug_assert!(ENTRIES[k as usize].choices.contains(&word), "{k:?} is never {word}");
        self.word(k) == word
    }

    /// `None`: it depends on the router.
    pub fn theme(&self) -> Option<usize> {
        self.get(Key::Theme).checked_sub(1).filter(|t| *t < THEMES.len())
    }

    pub fn glyphs(&self) -> Glyphs {
        [Glyphs::Nerd, Glyphs::Unicode, Glyphs::Ascii][self.get(Key::Icons)]
    }

    /// Seconds in the live graphs, and in the history.
    pub fn live(&self) -> f64 {
        [60.0, 180.0, 600.0][self.get(Key::Live)]
    }
    pub fn day(&self) -> f64 {
        [3600.0, 6.0 * 3600.0, 24.0 * 3600.0][self.get(Key::Day)]
    }

    pub fn sort(&self) -> Sort {
        Sort::ALL[self.get(Key::Sort)]
    }

    pub fn interval(&self) -> Duration {
        self.interval.unwrap_or(Duration::from_millis([500, 1000, 2000, 5000, 10_000][self.get(Key::Refresh)]))
    }

    // -------------------------------------------------------------- writing them down

    /// How long until something has to be written.
    pub fn wait(&self) -> Option<Duration> {
        self.since.map(|t| CALM.saturating_sub(t.elapsed()))
    }

    /// Writes down what was changed, if it is time or `now`. `Err`: what to tell.
    pub fn save(&mut self, now: bool) -> Result<(), String> {
        if self.since.is_none() || !now && self.wait() != Some(Duration::ZERO) {
            return Ok(());
        }
        self.since = None;
        let changed = std::mem::take(&mut self.changed);
        let Some(file) = &self.file else { return Ok(()) };
        // the file as it is now: somebody may have written in it since
        let text = read(file).map(|t| t.unwrap_or_else(template)).map_err(|e| e.to_string());
        let new = text.map(|t| changed.iter().fold(t, |t, k| edit(&t, *k, ENTRIES[*k as usize].choices[usize::from(self.kept[*k as usize])])));
        new.and_then(|t| replace(file, &t).map_err(|e| e.to_string())).map_err(|e| format!("Settings not saved: {e}"))
    }
}

/// The beginning of something somebody wrote, fit for the screen.
fn short(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(24).collect()
}

/// `key = value  # words`; the # of a colour begins no comment.
fn split(line: &str) -> Option<(&str, &str)> {
    let line = line.trim_start_matches('\u{feff}').trim();
    if line.starts_with('#') {
        return None;
    }
    let (name, value) = line.split_once('=')?;
    let value = value.trim_start();
    let end = value.char_indices().skip(1).find(|(i, c)| *c == '#' && value[..*i].ends_with(char::is_whitespace)).map_or(value.len(), |c| c.0);
    Some((name.trim(), value[..end].trim_end()))
}

fn colour(s: &str) -> Option<Color> {
    let hex = s.trim().strip_prefix('#')?;
    let v = u32::from_str_radix(hex, 16).ok().filter(|_| hex.len() == 6)?;
    Some(Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// `None`: there is no file.
fn read(file: &Path) -> io::Result<Option<String>> {
    // a pipe or a device would never end, or not even open
    match fs::metadata(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
        Ok(m) if !m.is_file() => return Err(io::Error::other("not a file")),
        Ok(m) if m.len() > MOST => return Err(io::Error::other("too big for settings")),
        Ok(_) => {}
    }
    let mut text = String::new();
    File::open(file)?.take(MOST).read_to_string(&mut text)?;
    Ok(Some(text))
}

/// A new file: every setting there is, as it is without one.
fn template() -> String {
    let mut s = String::from("# rtui: settings. Changed with o in rtui, or here by hand (read when it starts).\n# Remove the # in front of a line to use it.\n");
    s += "\n# The router, when rtui runs on another computer: only the numbers come over ssh (as with --ssh)\n#router = arduino@10.42.0.1\n";
    let mut group = "";
    for e in &ENTRIES {
        if e.group != group {
            group = e.group;
            s += &format!("\n# {group}\n");
        }
        s += &format!("#{} = {}  # {}\n", e.name, e.choices[e.usual], e.choices.join(", "));
    }
    s += "\n# Colours of your own, over those of the theme\n";
    for r in &ROLES {
        s += &format!("#color.{} = #4fb286\n", r.name);
    }
    s
}

/// The same text with one setting changed: its line, or the line of the template that waits for it, or a new one.
fn edit(text: &str, k: Key, value: &str) -> String {
    let e = &ENTRIES[k as usize];
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let is = |l: &str| split(l).is_some_and(|(n, _)| n.eq_ignore_ascii_case(e.name));
    let waits = |l: &str| l.strip_prefix('#').is_some_and(is);
    // of two the last one counts
    let at = lines.iter().rposition(|l| is(l)).or_else(|| lines.iter().rposition(|l| waits(l)));
    let note = |l: &str| l.split_once('=').and_then(|(_, v)| v.find(" #").map(|i| v[i..].trim().to_string())).map_or(String::new(), |n| format!("  {n}"));
    match at {
        Some(i) => lines[i] = format!("{} = {value}{}", e.name, note(&lines[i])),
        None => lines.push(format!("{} = {value}", e.name)),
    }
    lines.join("\n") + "\n"
}

/// Puts a new file in the place of the old one. A power cut leaves the one or the other, never half of it.
fn replace(file: &Path, text: &str) -> io::Result<()> {
    // a link stays a link: what it points to is replaced
    let file = fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let dir = file.parent().ok_or(ErrorKind::NotFound)?;
    fs::create_dir_all(dir)?;
    let new = dir.join(format!(".settings.{}", std::process::id()));
    let write = || {
        let mut f = File::create(&new)?;
        if let Ok(old) = fs::metadata(&file) {
            f.set_permissions(old.permissions())?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        fs::rename(&new, &file)?;
        File::open(dir)?.sync_all()
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&new);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rtui-settings-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_table_is_in_order_and_says_what_the_code_means() {
        for (i, e) in ENTRIES.iter().enumerate() {
            assert_eq!(e.key as usize, i, "{}", e.name);
            assert!(e.choices.len() > 1 && e.usual < e.choices.len() && e.about.chars().count() <= 56, "{}", e.name);
        }
        let themes = ENTRIES[Key::Theme as usize].choices;
        assert_eq!(themes[1..], THEMES.iter().map(|t| t.name).collect::<Vec<_>>());
        assert_eq!(ENTRIES[Key::Sort as usize].choices, Sort::ALL.map(Sort::words));
        // the words and the numbers that go with them
        let seconds = |w: &str| {
            let (n, unit) = w.split_once(' ').unwrap();
            n.parse::<f64>().unwrap() * match unit { "s" => 1.0, "min" => 60.0, _ => 3600.0 }
        };
        let mut s = Settings::default();
        for (k, of) in [(Key::Refresh, (|s| s.interval().as_secs_f64()) as fn(&Settings) -> f64), (Key::Live, Settings::live), (Key::Day, Settings::day)] {
            for i in 0..ENTRIES[k as usize].choices.len() {
                s.lend(k, i);
                assert_eq!(of(&s), seconds(s.word(k)), "{k:?}");
            }
        }
    }

    /// Files from before the Berserker had his name still mean the same.
    #[test]
    fn his_first_name_still_counts() {
        let mut s = Settings::default();
        assert_eq!(s.take("theme = swordsman\ntux.who = swordsman  # auto, tux, swordsman\n"), Vec::<String>::new());
        assert_eq!((s.word(Key::Theme), s.word(Key::Who)), ("berserker", "berserker"));
    }

    #[test]
    fn a_file_by_hand_with_mistakes() {
        let mut s = Settings::default();
        let wrong = s.take("\u{feff}theme = nord\r\n\n# units = bytes\nunits=BYTES # as downloads show it\nclock = 12h\ncolor.download = #11aaff   # mine\ncolour.text = red\nsize = big\ntux.size = huge\nrubbish\nlive = 10  min\ntheme = gruvbox\n");
        assert_eq!((s.word(Key::Theme), s.word(Key::Units), s.word(Key::Clock), s.live()), ("gruvbox", "bytes", "12 h", 600.0));
        assert_eq!(s.colours.iter().map(|(r, c)| (r.name, *c)).collect::<Vec<_>>(), [("download", Color::Rgb(0x11, 0xaa, 0xff))]);
        assert_eq!(wrong.len(), 4, "{wrong:?}");
        assert_eq!(wrong[0], "line 7: 'red' is not a colour like #4fb286");
        assert_eq!(wrong[1], "line 8: no setting 'size'");
        assert_eq!(wrong[2], "line 9: tux.size wants one of: small, medium, large");
        assert_eq!(wrong[3], "line 10: not `key = value`");
        // nothing that can be in a file does any harm
        for junk in ["=", "= =", "color. = #000000", "color.text = #ééé", "theme", "\0\0\0", "theme = \u{1b}[31m", "#", "color.text=#", "é = é # é"] {
            for w in s.take(junk) {
                assert!(!w.contains('\u{1b}'), "{w:?}");
            }
        }
    }

    #[test]
    fn a_new_file_says_all_there_is_and_means_nothing_yet() {
        let mut s = Settings::default();
        assert!(s.take(&template()).is_empty() && s.now == usual() && s.colours.is_empty());
        // every line of it works once its # is gone
        let all: String = template().lines().filter_map(|l| l.strip_prefix('#')).filter(|l| l.contains(" = ")).map(|l| format!("{l}\n")).collect();
        assert_eq!(all.lines().count(), N + ROLES.len() + 1, "and the router");
        assert_eq!(s.take(&all), Vec::<String>::new());
        assert!(s.router.take().is_some_and(|r| r.contains('@')) && s.take("router = here").is_empty() && s.router.is_none());
        assert_eq!(s.take("router = -oProxyCommand=x").len(), 1);
        assert_eq!(s.colours.len(), ROLES.len());
    }

    #[test]
    fn a_change_touches_only_its_line() {
        let text = "# mine\ntheme = nord   # I like it\nfuture = 7\nclock = 24 h\nclock = 12 h\n";
        assert_eq!(edit(text, Key::Theme, "tokyo"), text.replace("nord   #", "tokyo  #"));
        assert_eq!(edit(text, Key::Clock, "24 h"), text.replace("12 h", "24 h"), "the last one counts");
        assert_eq!(edit(text, Key::Units, "bytes"), format!("{text}units = bytes\n"));
        let t = edit(&template(), Key::Size, "large");
        assert!(t.contains("\ntux.size = large  # small, medium, large\n") && !t.contains("#tux.size"), "{t}");
        assert_eq!(t.lines().count(), template().lines().count());
        for e in &ENTRIES {
            for c in e.choices {
                let mut s = Settings::default();
                assert!(s.take(&edit(&template(), e.key, c)).is_empty());
                assert_eq!(s.word(e.key), *c);
            }
        }
    }

    #[test]
    fn what_is_chosen_is_there_the_next_time_and_an_option_is_not() {
        let d = folder("kept");
        let file = d.join("new/settings");
        let (mut s, wrong) = Settings::load(Some(file.clone()));
        assert!(wrong.is_empty() && s.wait().is_none() && s.save(true).is_ok() && !file.exists(), "nothing changed, nothing written");
        s.lend(Key::Theme, 3); // --theme
        s.turn(Key::Units, false);
        assert!(s.save(false).is_ok() && !file.exists() && s.wait() > Some(Duration::ZERO), "not at once: more may come");
        s.turn(Key::Sort, true);
        s.save(true).unwrap();
        let (mut t, wrong) = Settings::load(Some(file.clone()));
        assert!(wrong.is_empty());
        assert_eq!((t.word(Key::Theme), t.word(Key::Units), t.word(Key::Sort)), ("auto", "bytes", "signal"));
        // another rtui wrote meanwhile: both changes stay
        s.put(Key::Bell, 1);
        t.put(Key::Clock, 1);
        s.save(true).unwrap();
        t.save(true).unwrap();
        let (mut u, _) = Settings::load(Some(file.clone()));
        assert_eq!((u.word(Key::Bell), u.word(Key::Clock)), ("on", "12 h"));
        u.reset();
        u.save(true).unwrap();
        assert!(Settings::load(Some(file.clone())).0.now == usual());
        assert_eq!(fs::read_dir(d.join("new")).unwrap().count(), 1, "nothing left lying around");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn odd_files_are_left_alone() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let d = folder("odd");
        // a link into a folder of dotfiles stays one, and who may read it stays too
        let (real, link) = (d.join("dotfiles"), d.join("link"));
        fs::write(&real, "theme = nord\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&real, &link).unwrap();
        let (mut s, _) = Settings::load(Some(link.clone()));
        s.put(Key::Bell, 1);
        s.save(true).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "theme = nord\nbell = on\n");
        assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o600);
        // what is no settings file is not read, and not written over
        let (bytes, big) = (d.join("bytes"), d.join("big"));
        fs::write(&bytes, [0xff, 0xfe, 0, 1]).unwrap();
        fs::write(&big, vec![b'#'; MOST as usize + 1]).unwrap();
        for f in [&d, &bytes, &big, &PathBuf::from("/dev/null")] {
            let (mut s, wrong) = Settings::load(Some(f.clone()));
            assert_eq!(wrong.len(), 1, "{f:?}");
            s.put(Key::Bell, 1);
            assert!(s.save(true).is_err_and(|e| e.starts_with("Settings not saved: ")), "{f:?}");
            assert!(s.is(Key::Bell, "on") && s.save(true).is_ok(), "it still works, and is said once");
        }
        assert_eq!(fs::read(&bytes).unwrap(), [0xff, 0xfe, 0, 1]);
        fs::remove_dir_all(&d).unwrap();
    }
}
