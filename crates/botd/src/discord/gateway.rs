//! The Discord gateway protocol (v10, JSON, no compression) as a state machine without I/O: the
//! caller feeds it "connected", text frames, timer ticks and "closed" with a monotonic time in
//! milliseconds, and executes what it returns. Tested with fake frames.
//!
//! - Hello (op 10) -> Identify (op 2, intents GUILDS only) or Resume (op 6) if a session exists.
//!   The first heartbeat goes after `interval * jitter`, then every `interval`.
//! - A heartbeat due while the previous one is unacknowledged means a zombie connection: close
//!   with 4000 (so the session stays resumable) and resume.
//! - Op 1: heartbeat now. Op 7: close 4000 and resume at once. Op 9: wait 1-5 s, then resume
//!   (d = true) or identify anew (d = false).
//! - Close codes: 4004 (bad token), 4010-4014 are fatal (no retry); 4007 and 4009 need a new
//!   session; everything else resumes. Reconnects back off exponentially (1 s doubling, capped at
//!   120 s, with jitter); the backoff resets only after READY/RESUMED, and at most 5 identifies
//!   happen in 10 minutes, so a session that breaks right away cannot burn the daily identify
//!   budget.
//! - No Hello within 20 s, or no READY/RESUMED within 30 s of identify/resume: reconnect.

use crate::secret::DiscordToken;
use serde::Deserialize;
use serde_json::json;
use serde_json::value::RawValue;
use std::collections::VecDeque;
use std::fmt;

pub const DEFAULT_URL: &str = "wss://gateway.discord.gg";
pub const QUERY: &str = "/?v=10&encoding=json";
/// GUILDS (1 << 0). Not privileged; interactions arrive regardless of intents.
pub const INTENTS: u64 = 1;

const HELLO_TIMEOUT_MS: u64 = 20_000;
const READY_TIMEOUT_MS: u64 = 30_000;
const BACKOFF_BASE_MS: u64 = 1_000;
const BACKOFF_CAP_MS: u64 = 120_000;
const IDENTIFY_WINDOW_MS: u64 = 600_000;
const IDENTIFY_MAX: usize = 5;
/// Our close code when the session should stay resumable (not 1000/1001).
pub const CLOSE_RESUMABLE: u16 = 4000;
pub const CLOSE_NORMAL: u16 = 1000;

/// A frame to send. Debug shows only the opcode (identify and resume carry the token).
pub struct Frame {
    pub op: u8,
    pub text: String,
}

impl fmt::Debug for Frame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Frame(op {})", self.op)
    }
}

#[derive(Debug)]
pub enum Event {
    Ready { user: String, user_id: String },
    Resumed,
    Interaction(Box<RawValue>),
    GuildCreate { id: String, channel_ids: Vec<String> },
    Ack { latency_ms: u64 },
}

#[derive(Debug)]
pub enum Out {
    Send(Frame),
    Close(u16),
    Event(Event),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    Reconnect { url: String, resume: bool, delay_ms: u64 },
    Fatal { code: u16, reason: &'static str },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    AwaitHello,
    Identifying,
    Resuming,
    Ready,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Idle => "backoff",
            Phase::AwaitHello => "connecting",
            Phase::Identifying => "identifying",
            Phase::Resuming => "resuming",
            Phase::Ready => "ready",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Closing {
    Reconnect,
    InvalidSession,
    Zombie,
    Timeout,
}

#[derive(Clone, Debug)]
struct Session {
    id: String,
    resume_url: String,
}

#[derive(Clone, Copy, Debug)]
struct Heartbeat {
    interval: u64,
    next_at: u64,
    awaiting_ack: bool,
    sent_at: u64,
}

/// xorshift64*: jitter only, no security role.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed | 1)
    }
    pub fn seeded() -> Rng {
        use std::hash::{BuildHasher, Hasher};
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(crate::timefmt::unix_now());
        Rng::new(h.finish())
    }
    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11) as f64 / (1u64 << 53) as f64
    }
    pub fn between(&mut self, lo: u64, hi: u64) -> u64 {
        lo + ((hi - lo) as f64 * self.unit()) as u64
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub identifies: u32,
    pub resumes: u32,
    pub reconnects: u32,
}

pub struct Gateway {
    token: DiscordToken,
    base_url: String,
    session: Option<Session>,
    seq: Option<u64>,
    phase: Phase,
    hb: Option<Heartbeat>,
    deadline: Option<u64>,
    closing: Option<Closing>,
    attempt: u32,
    identify_times: VecDeque<u64>,
    rng: Rng,
    pub stats: Stats,
    pub latency_ms: Option<u64>,
}

#[derive(Deserialize)]
struct Envelope<'a> {
    op: u8,
    #[serde(borrow)]
    d: Option<&'a RawValue>,
    s: Option<u64>,
    t: Option<String>,
}

/// `wss://<host>` with a Discord host, as READY's resume_gateway_url and /gateway/bot give it.
pub fn valid_gateway_url(u: &str) -> bool {
    let Some(rest) = u.strip_prefix("wss://") else { return false };
    let host = rest.split(['/', '?']).next().unwrap_or("");
    !host.is_empty()
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && (host == "gateway.discord.gg" || host.ends_with(".discord.gg"))
}

fn with_query(base: &str) -> String {
    let host = base.trim_end_matches('/').split('?').next().unwrap_or(base).trim_end_matches('/');
    format!("{host}{QUERY}")
}

impl Gateway {
    pub fn new(token: DiscordToken, base_url: &str, rng: Rng) -> Gateway {
        let base_url = if valid_gateway_url(base_url) { base_url.to_string() } else { DEFAULT_URL.to_string() };
        Gateway {
            token,
            base_url,
            session: None,
            seq: None,
            phase: Phase::Idle,
            hb: None,
            deadline: None,
            closing: None,
            attempt: 0,
            identify_times: VecDeque::new(),
            rng,
            stats: Stats::default(),
            latency_ms: None,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn resumable(&self) -> bool {
        self.session.is_some() && self.seq.is_some()
    }

    pub fn seq(&self) -> Option<u64> {
        self.seq
    }

    /// Where to connect now, and whether that will be a resume.
    pub fn connect_url(&self) -> (String, bool) {
        match (&self.session, self.seq) {
            (Some(s), Some(_)) => (with_query(&s.resume_url), true),
            _ => (with_query(&self.base_url), false),
        }
    }

    /// The socket is open (TLS + WebSocket handshake done).
    pub fn on_open(&mut self, now: u64) {
        self.phase = Phase::AwaitHello;
        self.hb = None;
        self.closing = None;
        self.deadline = Some(now + HELLO_TIMEOUT_MS);
    }

    /// The next time [`Gateway::on_tick`] has something to do.
    pub fn next_deadline(&self) -> Option<u64> {
        match (self.deadline, self.hb.map(|h| h.next_at)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn heartbeat_frame(&self) -> Frame {
        Frame { op: 1, text: json!({"op": 1, "d": self.seq}).to_string() }
    }

    fn identify_frame(&self) -> Frame {
        let d = json!({
            "token": self.token.expose(),
            "intents": INTENTS,
            "properties": {"os": "linux", "browser": "botd", "device": "botd"},
            "presence": {"status": "online", "afk": false, "since": null,
                         "activities": [{"name": "the OSSC router", "type": 3}]},
        });
        Frame { op: 2, text: json!({"op": 2, "d": d}).to_string() }
    }

    fn resume_frame(&self, s: &Session, seq: u64) -> Frame {
        let d = json!({"token": self.token.expose(), "session_id": s.id, "seq": seq});
        Frame { op: 6, text: json!({"op": 6, "d": d}).to_string() }
    }

    fn close(&mut self, why: Closing, code: u16) -> Vec<Out> {
        self.closing = Some(why);
        self.deadline = None;
        self.hb = None;
        vec![Out::Close(code)]
    }

    pub fn on_text(&mut self, text: &str, now: u64) -> Vec<Out> {
        let Ok(env) = serde_json::from_str::<Envelope>(text) else {
            return Vec::new();
        };
        if let Some(s) = env.s {
            self.seq = Some(s);
        }
        match env.op {
            10 => {
                #[derive(Deserialize)]
                struct Hello {
                    heartbeat_interval: u64,
                }
                let Some(h) = env.d.and_then(|d| serde_json::from_str::<Hello>(d.get()).ok()) else {
                    return self.close(Closing::Timeout, CLOSE_RESUMABLE);
                };
                let interval = h.heartbeat_interval.clamp(1_000, 600_000);
                let first = (interval as f64 * self.rng.unit()) as u64;
                self.hb = Some(Heartbeat { interval, next_at: now + first, awaiting_ack: false, sent_at: 0 });
                self.deadline = Some(now + READY_TIMEOUT_MS);
                match (self.session.clone(), self.seq) {
                    (Some(s), Some(seq)) => {
                        self.phase = Phase::Resuming;
                        self.stats.resumes += 1;
                        vec![Out::Send(self.resume_frame(&s, seq))]
                    }
                    _ => {
                        self.phase = Phase::Identifying;
                        self.stats.identifies += 1;
                        self.identify_times.push_back(now);
                        while self.identify_times.len() > IDENTIFY_MAX {
                            self.identify_times.pop_front();
                        }
                        vec![Out::Send(self.identify_frame())]
                    }
                }
            }
            11 => match &mut self.hb {
                Some(hb) if hb.awaiting_ack => {
                    hb.awaiting_ack = false;
                    let l = now.saturating_sub(hb.sent_at);
                    self.latency_ms = Some(l);
                    vec![Out::Event(Event::Ack { latency_ms: l })]
                }
                _ => Vec::new(),
            },
            1 => {
                let f = self.heartbeat_frame();
                if let Some(hb) = &mut self.hb {
                    hb.awaiting_ack = true;
                    hb.sent_at = now;
                }
                vec![Out::Send(f)]
            }
            7 => self.close(Closing::Reconnect, CLOSE_RESUMABLE),
            9 => {
                let resumable = env.d.map(|d| d.get().trim() == "true").unwrap_or(false);
                if !resumable {
                    self.session = None;
                    self.seq = None;
                }
                self.close(Closing::InvalidSession, if resumable { CLOSE_RESUMABLE } else { CLOSE_NORMAL })
            }
            0 => self.dispatch(env.t.as_deref().unwrap_or(""), env.d, now),
            _ => Vec::new(),
        }
    }

    fn dispatch(&mut self, t: &str, d: Option<&RawValue>, now: u64) -> Vec<Out> {
        match t {
            "READY" => {
                #[derive(Deserialize)]
                struct User {
                    id: String,
                    username: String,
                }
                #[derive(Deserialize)]
                struct Ready {
                    session_id: String,
                    resume_gateway_url: Option<String>,
                    user: User,
                }
                let Some(r) = d.and_then(|d| serde_json::from_str::<Ready>(d.get()).ok()) else {
                    return Vec::new();
                };
                let resume_url = r.resume_gateway_url.filter(|u| valid_gateway_url(u)).unwrap_or_else(|| self.base_url.clone());
                self.session = Some(Session { id: r.session_id, resume_url });
                self.ready(now);
                vec![Out::Event(Event::Ready { user: crate::report::clean(&r.user.username, 40), user_id: r.user.id })]
            }
            "RESUMED" => {
                self.ready(now);
                vec![Out::Event(Event::Resumed)]
            }
            "INTERACTION_CREATE" => match d {
                Some(d) => vec![Out::Event(Event::Interaction(d.to_owned()))],
                None => Vec::new(),
            },
            "GUILD_CREATE" => {
                #[derive(Deserialize)]
                struct Channel {
                    id: String,
                }
                #[derive(Deserialize)]
                struct Guild {
                    id: String,
                    #[serde(default)]
                    channels: Vec<Channel>,
                }
                match d.and_then(|d| serde_json::from_str::<Guild>(d.get()).ok()) {
                    Some(g) => vec![Out::Event(Event::GuildCreate { id: g.id, channel_ids: g.channels.into_iter().map(|c| c.id).collect() })],
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn ready(&mut self, _now: u64) {
        self.phase = Phase::Ready;
        self.deadline = None;
        self.attempt = 0;
    }

    pub fn on_tick(&mut self, now: u64) -> Vec<Out> {
        if self.deadline.is_some_and(|d| now >= d) {
            return self.close(Closing::Timeout, CLOSE_RESUMABLE);
        }
        let Some(hb) = self.hb else { return Vec::new() };
        if now < hb.next_at {
            return Vec::new();
        }
        if hb.awaiting_ack {
            return self.close(Closing::Zombie, CLOSE_RESUMABLE);
        }
        let f = self.heartbeat_frame();
        self.hb = Some(Heartbeat { next_at: now + hb.interval, awaiting_ack: true, sent_at: now, ..hb });
        vec![Out::Send(f)]
    }

    fn backoff(&mut self) -> u64 {
        let full = (BACKOFF_BASE_MS << self.attempt.min(10)).min(BACKOFF_CAP_MS);
        self.attempt = self.attempt.saturating_add(1);
        self.rng.between(full / 2, full + 1)
    }

    /// The socket is gone (closed by either side, or the connection attempt failed). `code`:
    /// the server's close code, if it sent one.
    pub fn on_closed(&mut self, code: Option<u16>, now: u64) -> Next {
        self.phase = Phase::Idle;
        self.hb = None;
        self.deadline = None;
        self.stats.reconnects += 1;
        let mut delay = match self.closing.take() {
            Some(Closing::Reconnect) => 0,
            Some(Closing::InvalidSession) => self.rng.between(1_000, 5_001),
            Some(Closing::Zombie) | Some(Closing::Timeout) => self.backoff(),
            None => match code {
                Some(4004) => {
                    return Next::Fatal { code: 4004, reason: "the bot token was rejected (4004): reset it in the Developer Portal and update the token file" };
                }
                Some(4010) => return Next::Fatal { code: 4010, reason: "invalid shard (4010)" },
                Some(4011) => return Next::Fatal { code: 4011, reason: "sharding required (4011): the bot is in too many servers for one connection" },
                Some(4012) => return Next::Fatal { code: 4012, reason: "invalid API version (4012)" },
                Some(4013) => return Next::Fatal { code: 4013, reason: "invalid intents (4013)" },
                Some(4014) => {
                    return Next::Fatal { code: 4014, reason: "disallowed intents (4014): botd asks only for GUILDS; check the app's Privileged Gateway Intents" };
                }
                Some(4007) | Some(4009) => {
                    self.session = None;
                    self.seq = None;
                    self.backoff()
                }
                _ => self.backoff(),
            },
        };
        let (url, resume) = self.connect_url();
        if !resume && self.identify_times.len() >= IDENTIFY_MAX {
            if let Some(oldest) = self.identify_times.front() {
                delay = delay.max((oldest + IDENTIFY_WINDOW_MS).saturating_sub(now));
            }
        }
        Next::Reconnect { url, resume, delay_ms: delay }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::DISCORD_FAKE;

    fn gw() -> Gateway {
        Gateway::new(DiscordToken::parse(DISCORD_FAKE).unwrap(), DEFAULT_URL, Rng::new(42))
    }

    fn sends(outs: &[Out]) -> Vec<serde_json::Value> {
        outs.iter()
            .filter_map(|o| match o {
                Out::Send(f) => Some(serde_json::from_str(&f.text).unwrap()),
                _ => None,
            })
            .collect()
    }

    fn closes(outs: &[Out]) -> Vec<u16> {
        outs.iter().filter_map(|o| if let Out::Close(c) = o { Some(*c) } else { None }).collect()
    }

    const HELLO: &str = r#"{"op":10,"d":{"heartbeat_interval":41250},"s":null,"t":null}"#;

    fn ready_frame(seq: u64) -> String {
        format!(
            r#"{{"op":0,"s":{seq},"t":"READY","d":{{"v":10,"session_id":"sess-abc","resume_gateway_url":"wss://gateway-us-east1-b.discord.gg",
               "user":{{"id":"123456789012345678","username":"OSSC Router","bot":true}},"guilds":[{{"id":"1","unavailable":true}}],
               "application":{{"id":"123456789012345678","flags":0}}}}}}"#
        )
    }

    /// Connect, Hello, Identify, READY at t=0.
    fn ready_gw() -> Gateway {
        let mut g = gw();
        g.on_open(0);
        g.on_text(HELLO, 10);
        g.on_text(&ready_frame(1), 50);
        g
    }

    #[test]
    fn hello_identify_heartbeat_ack() {
        let mut g = gw();
        assert_eq!(g.connect_url(), ("wss://gateway.discord.gg/?v=10&encoding=json".into(), false));
        g.on_open(1000);
        assert_eq!(g.phase(), Phase::AwaitHello);
        assert_eq!(g.next_deadline(), Some(1000 + HELLO_TIMEOUT_MS));
        let out = g.on_text(HELLO, 1100);
        let s = sends(&out);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0]["op"], 2);
        assert_eq!(s[0]["d"]["intents"], 1, "GUILDS only");
        assert_eq!(s[0]["d"]["token"], DISCORD_FAKE);
        assert!(format!("{out:?}").contains("Frame(op 2)") && !format!("{out:?}").contains("GfAkE1"), "Debug hides the token");
        assert_eq!(g.phase(), Phase::Identifying);
        // first heartbeat: jittered within one interval
        let first = g.hb.unwrap().next_at;
        assert!((1100..1100 + 41_250).contains(&first), "{first}");
        assert!(g.on_tick(first - 1).is_empty());
        let out = g.on_text(&ready_frame(1), 1200);
        assert!(matches!(&out[..], [Out::Event(Event::Ready { user, .. })] if user == "OSSC Router"));
        assert_eq!(g.phase(), Phase::Ready);
        assert_eq!(g.next_deadline(), Some(first), "ready: only the heartbeat timer");
        let out = g.on_tick(first);
        assert_eq!(sends(&out), [json!({"op": 1, "d": 1})], "heartbeat carries the last seq");
        let out = g.on_text(r#"{"op":11}"#, first + 87);
        assert!(matches!(&out[..], [Out::Event(Event::Ack { latency_ms: 87 })]));
        assert_eq!(g.latency_ms, Some(87));
        // the next one a full interval later
        assert!(g.on_tick(first + 41_249).is_empty());
        assert_eq!(sends(&g.on_tick(first + 41_250)).len(), 1);
        // seq advances with dispatches
        g.on_text(r#"{"op":0,"s":7,"t":"MESSAGE_CREATE","d":{}}"#, first + 41_300);
        g.on_text(r#"{"op":11}"#, first + 41_301);
        assert_eq!(sends(&g.on_tick(first + 82_500)), [json!({"op": 1, "d": 7})]);
    }

    #[test]
    fn server_heartbeat_request() {
        let mut g = ready_gw();
        let out = g.on_text(r#"{"op":1,"d":null}"#, 500);
        assert_eq!(sends(&out), [json!({"op": 1, "d": 1})]);
        let out = g.on_text(r#"{"op":11}"#, 520);
        assert!(matches!(&out[..], [Out::Event(Event::Ack { latency_ms: 20 })]));
    }

    #[test]
    fn missed_ack_closes_and_resumes() {
        let mut g = ready_gw();
        let first = g.hb.unwrap().next_at;
        assert_eq!(sends(&g.on_tick(first)).len(), 1);
        // no ACK before the next one is due: zombie
        let out = g.on_tick(first + 41_250);
        assert_eq!(closes(&out), [CLOSE_RESUMABLE], "non-1000 code keeps the session");
        match g.on_closed(None, first + 41_260) {
            Next::Reconnect { url, resume, delay_ms } => {
                assert_eq!(url, "wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json", "resume_gateway_url");
                assert!(resume);
                assert!((500..=1001).contains(&delay_ms), "first backoff ~1 s: {delay_ms}");
            }
            n => panic!("{n:?}"),
        }
        // the new connection resumes with the session and the last seq
        g.on_open(100_000);
        let s = sends(&g.on_text(HELLO, 100_010));
        assert_eq!(s, [json!({"op": 6, "d": {"token": DISCORD_FAKE, "session_id": "sess-abc", "seq": 1}})]);
        assert_eq!(g.phase(), Phase::Resuming);
        g.on_text(r#"{"op":0,"s":2,"t":"RESUMED","d":null}"#, 100_100);
        assert_eq!(g.phase(), Phase::Ready);
        assert_eq!(g.stats, Stats { identifies: 1, resumes: 1, reconnects: 1 });
    }

    #[test]
    fn reconnect_op7_is_immediate() {
        let mut g = ready_gw();
        assert_eq!(closes(&g.on_text(r#"{"op":7,"d":null}"#, 100)), [CLOSE_RESUMABLE]);
        assert_eq!(
            g.on_closed(Some(4000), 120),
            Next::Reconnect { url: "wss://gateway-us-east1-b.discord.gg/?v=10&encoding=json".into(), resume: true, delay_ms: 0 },
            "our own close: the server's echo of 4000 does not count as an error"
        );
    }

    #[test]
    fn invalid_session() {
        // d = true: resumable, wait 1-5 s, resume
        let mut g = ready_gw();
        assert_eq!(closes(&g.on_text(r#"{"op":9,"d":true}"#, 100)), [CLOSE_RESUMABLE]);
        match g.on_closed(None, 110) {
            Next::Reconnect { resume: true, delay_ms, .. } => assert!((1000..=5000).contains(&delay_ms), "{delay_ms}"),
            n => panic!("{n:?}"),
        }
        // d = false: session gone, wait 1-5 s, identify on the default gateway
        let mut g = ready_gw();
        assert_eq!(closes(&g.on_text(r#"{"op":9,"d":false}"#, 100)), [CLOSE_NORMAL]);
        match g.on_closed(None, 110) {
            Next::Reconnect { url, resume: false, delay_ms } => {
                assert_eq!(url, "wss://gateway.discord.gg/?v=10&encoding=json");
                assert!((1000..=5000).contains(&delay_ms), "{delay_ms}");
            }
            n => panic!("{n:?}"),
        }
        g.on_open(10_000);
        assert_eq!(sends(&g.on_text(HELLO, 10_010))[0]["op"], 2);
    }

    #[test]
    fn close_codes() {
        for code in [4004u16, 4010, 4011, 4012, 4013, 4014] {
            let mut g = ready_gw();
            match g.on_closed(Some(code), 100) {
                Next::Fatal { code: c, reason } => {
                    assert_eq!(c, code);
                    assert!(!reason.contains(DISCORD_FAKE));
                }
                n => panic!("{code}: {n:?}"),
            }
        }
        for code in [4007u16, 4009] {
            let mut g = ready_gw();
            assert!(matches!(g.on_closed(Some(code), 100), Next::Reconnect { resume: false, .. }), "{code}: new session");
        }
        for code in [Some(4000u16), Some(4001), Some(4002), Some(4003), Some(4005), Some(4008), Some(1000), Some(1001), Some(1006), None] {
            let mut g = ready_gw();
            assert!(matches!(g.on_closed(code, 100), Next::Reconnect { resume: true, .. }), "{code:?}: resume");
        }
    }

    #[test]
    fn backoff_grows_caps_and_resets_after_ready() {
        let mut g = gw();
        let mut delays = Vec::new();
        for i in 0..12 {
            // connection attempts that fail before Hello
            match g.on_closed(None, i * 1000) {
                Next::Reconnect { delay_ms, .. } => delays.push(delay_ms),
                n => panic!("{n:?}"),
            }
        }
        let bounds = [1, 2, 4, 8, 16, 32, 64, 120, 120, 120, 120, 120];
        for (d, b) in delays.iter().zip(bounds) {
            assert!(*d >= b * 500 && *d <= b * 1000 + 1, "{delays:?}");
        }
        // a TCP connect alone does not reset it; READY does
        g.on_open(100);
        assert!(matches!(g.on_closed(None, 200), Next::Reconnect { delay_ms, .. } if delay_ms >= 60_000));
        g.on_open(300);
        g.on_text(HELLO, 310);
        g.on_text(&ready_frame(1), 320);
        assert!(matches!(g.on_closed(Some(1006), 400), Next::Reconnect { delay_ms, .. } if delay_ms <= 1001));
    }

    #[test]
    fn timeouts_without_hello_or_ready() {
        let mut g = gw();
        g.on_open(0);
        assert!(g.on_tick(19_999).is_empty());
        assert_eq!(closes(&g.on_tick(20_000)), [CLOSE_RESUMABLE]);
        assert!(matches!(g.on_closed(None, 20_010), Next::Reconnect { resume: false, .. }));
        g.on_open(30_000);
        g.on_text(HELLO, 30_010);
        // identify sent, no READY within 30 s (heartbeats acked meanwhile)
        assert_eq!(closes(&g.on_tick(60_010)), [CLOSE_RESUMABLE]);
    }

    #[test]
    fn identify_budget() {
        let mut g = gw();
        let mut t = 0;
        for _ in 0..IDENTIFY_MAX {
            g.on_open(t);
            g.on_text(HELLO, t + 1);
            g.on_text(&ready_frame(1), t + 2);
            // the session dies at once and cannot be resumed
            g.on_closed(Some(4009), t + 3);
            t += 10_000;
        }
        match g.on_closed(Some(4009), t) {
            Next::Reconnect { resume: false, delay_ms, .. } => {
                assert!(delay_ms >= IDENTIFY_WINDOW_MS - t, "5 identifies in 10 min: wait for the window, got {delay_ms}");
            }
            n => panic!("{n:?}"),
        }
    }

    #[test]
    fn dispatches_and_garbage() {
        let mut g = ready_gw();
        let out = g.on_text(r#"{"op":0,"s":3,"t":"INTERACTION_CREATE","d":{"id":"9","type":2,"token":"x"}}"#, 100);
        match &out[..] {
            [Out::Event(Event::Interaction(raw))] => assert!(raw.get().contains("\"type\":2")),
            o => panic!("{o:?}"),
        }
        let out = g.on_text(r#"{"op":0,"s":4,"t":"GUILD_CREATE","d":{"id":"5","name":"OSSC","channels":[{"id":"6","type":0},{"id":"7"}],"members":[]}}"#, 100);
        assert!(matches!(&out[..], [Out::Event(Event::GuildCreate { id, channel_ids })] if id == "5" && channel_ids == &["6", "7"]));
        assert_eq!(g.seq(), Some(4));
        for junk in ["", "not json", r#"{"op":"x"}"#, r#"{"op":99}"#, r#"{"op":0,"t":"READY","d":{"bad":1}}"#, r#"{"op":11}"#] {
            assert!(g.on_text(junk, 200).is_empty(), "{junk}");
        }
        assert_eq!(g.phase(), Phase::Ready);
    }

    #[test]
    fn gateway_urls() {
        assert!(valid_gateway_url("wss://gateway.discord.gg"));
        assert!(valid_gateway_url("wss://gateway-us-east1-b.discord.gg"));
        assert!(!valid_gateway_url("ws://gateway.discord.gg"));
        assert!(!valid_gateway_url("wss://evil.example"));
        assert!(!valid_gateway_url("wss://discord.gg.evil.example"));
        assert!(!valid_gateway_url("wss://gateway.discord.gg@evil.example"));
        assert_eq!(with_query("wss://gateway.discord.gg/"), "wss://gateway.discord.gg/?v=10&encoding=json");
        // READY with a strange resume URL: resume on the default gateway instead
        let mut g = gw();
        g.on_open(0);
        g.on_text(HELLO, 1);
        g.on_text(r#"{"op":0,"s":1,"t":"READY","d":{"session_id":"s","resume_gateway_url":"wss://evil.example","user":{"id":"1","username":"b"}}}"#, 2);
        assert_eq!(g.connect_url(), ("wss://gateway.discord.gg/?v=10&encoding=json".into(), true));
        let g = Gateway::new(DiscordToken::parse(DISCORD_FAKE).unwrap(), "wss://evil.example", Rng::new(1));
        assert_eq!(g.connect_url().0, "wss://gateway.discord.gg/?v=10&encoding=json");
    }
}
