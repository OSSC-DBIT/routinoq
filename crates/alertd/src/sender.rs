//! Delivery off the sampling loop: one worker thread per channel (Telegram, Discord), each with a
//! small queue. The loop only hands an alert over (never blocks on the network); the worker
//! sends it, and on a network error, a 5xx or a 429 retries with backoff (2 s, 5 s, 15 s, 30 s,
//! 1 min, 2 min, then every 5 min; a 429's retry_after is honoured) until it is delivered or an
//! hour old. A permanent error (bad token, unknown chat, deleted webhook) drops that message.
//! At start each worker checks its credentials once (Telegram getMe, Discord GET webhook).

use crate::http::SendError;
use crate::message::Alert;
use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A place alerts can go.
pub trait Channel: Send + 'static {
    fn name(&self) -> &'static str;
    /// Check the credentials; Ok: a short description for the log.
    fn probe(&self) -> Result<String, SendError>;
    fn deliver(&self, alert: &Alert) -> Result<(), SendError>;
}

/// Status file text for one channel: "ok", "not configured" or "error: <short text>".
pub fn error_text(e: &impl std::fmt::Display) -> String {
    crate::http::clip(&format!("error: {e}"), 160)
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub delays: Vec<Duration>,
    pub max_age: Duration,
    pub capacity: usize,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            delays: [2, 5, 15, 30, 60, 120, 300].map(Duration::from_secs).to_vec(),
            max_age: Duration::from_secs(3600),
            capacity: 8,
        }
    }
}

impl Policy {
    /// Wait before retry number `attempt` (0-based); a server hint (429 retry_after) can only
    /// lengthen it, up to 15 minutes.
    pub fn delay(&self, attempt: usize, hint: Option<Duration>) -> Duration {
        let base = self.delays.get(attempt).or(self.delays.last()).copied().unwrap_or(Duration::from_secs(60));
        match hint {
            Some(h) => base.max(h.min(Duration::from_secs(900))),
            None => base,
        }
    }
}

enum Job {
    Probe { queued: Instant },
    Alert { alert: Alert, queued: Instant },
}

impl Job {
    fn queued(&self) -> Instant {
        match self {
            Job::Probe { queued } | Job::Alert { queued, .. } => *queued,
        }
    }
}

/// The sampling loop's handle on one channel's worker.
pub struct Outbox {
    name: &'static str,
    tx: Sender<Job>,
    status: Arc<Mutex<String>>,
}

impl Outbox {
    pub fn start(channel: impl Channel, policy: Policy) -> std::io::Result<Outbox> {
        let (tx, rx) = mpsc::channel();
        let status = Arc::new(Mutex::new("ok".to_string()));
        let name = channel.name();
        let s = status.clone();
        std::thread::Builder::new()
            .name(format!("alertd-{name}"))
            .spawn(move || worker(channel, rx, s, policy))?;
        let _ = tx.send(Job::Probe { queued: Instant::now() });
        Ok(Outbox { name, tx, status })
    }

    pub fn send(&self, alert: Alert) {
        if self.tx.send(Job::Alert { alert, queued: Instant::now() }).is_err() {
            crate::error!("{}: delivery thread is gone; alert dropped", self.name);
        }
    }

    pub fn status(&self) -> String {
        self.status.lock().map(|s| s.clone()).unwrap_or_else(|_| "error: internal".into())
    }
}

fn set(status: &Mutex<String>, v: String) {
    if let Ok(mut s) = status.lock() {
        *s = v;
    }
}

fn enqueue(name: &str, queue: &mut VecDeque<Job>, job: Job, capacity: usize) {
    if matches!(job, Job::Alert { .. }) {
        // a delivered alert proves the credentials as well as a probe would
        queue.retain(|j| !matches!(j, Job::Probe { .. }));
    }
    if queue.len() >= capacity.max(1) {
        queue.pop_front();
        crate::warn!("{name}: queue full; dropped the oldest undelivered message");
    }
    queue.push_back(job);
}

fn worker(ch: impl Channel, rx: Receiver<Job>, status: Arc<Mutex<String>>, policy: Policy) {
    let name = ch.name();
    let mut queue: VecDeque<Job> = VecDeque::new();
    let mut attempt = 0usize;
    let mut next_try: Option<Instant> = None;
    let mut last_logged: Option<String> = None;
    loop {
        if queue.is_empty() {
            match rx.recv() {
                Ok(j) => enqueue(name, &mut queue, j, policy.capacity),
                Err(_) => return,
            }
        }
        if let Some(t) = next_try {
            let now = Instant::now();
            if now < t {
                match rx.recv_timeout(t - now) {
                    Ok(j) => {
                        enqueue(name, &mut queue, j, policy.capacity);
                        continue; // keep waiting for the retry time
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        }
        while let Ok(j) = rx.try_recv() {
            enqueue(name, &mut queue, j, policy.capacity);
        }
        let before = queue.len();
        queue.retain(|j| j.queued().elapsed() <= policy.max_age);
        if queue.len() < before {
            crate::warn!("{name}: gave up on {} message(s) older than {} min", before - queue.len(), policy.max_age.as_secs() / 60);
        }
        let Some(job) = queue.front() else {
            attempt = 0;
            next_try = None;
            continue;
        };
        let result = match job {
            Job::Probe { .. } => ch.probe().map(Some),
            Job::Alert { alert, .. } => ch.deliver(alert).map(|()| None),
        };
        match result {
            Ok(probe) => {
                match probe {
                    Some(desc) => crate::info!("{name}: ready ({desc})"),
                    None if attempt > 0 => crate::info!("{name}: alert delivered (after {attempt} failed attempt(s))"),
                    None => crate::info!("{name}: alert delivered"),
                }
                queue.pop_front();
                set(&status, "ok".into());
                attempt = 0;
                next_try = None;
                last_logged = None;
            }
            Err(e) if e.retryable() => {
                let wait = policy.delay(attempt, e.retry_after());
                let text = e.to_string();
                if last_logged.as_deref() != Some(text.as_str()) {
                    crate::warn!("{name}: {text}; retrying in {} s (and with backoff after that)", wait.as_secs());
                    last_logged = Some(text);
                }
                set(&status, error_text(&e));
                attempt += 1;
                next_try = Some(Instant::now() + wait);
            }
            Err(e) => {
                let what = if matches!(job, Job::Probe { .. }) { "check failed" } else { "alert not delivered" };
                crate::warn!("{name}: {what}: {e}");
                queue.pop_front();
                set(&status, error_text(&e));
                attempt = 0;
                next_try = None;
                last_logged = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::Kind;

    type Delivered = Arc<Mutex<Vec<(Instant, String)>>>;

    /// Fails with the scripted errors first, then succeeds; records what it delivered.
    struct Fake {
        script: Mutex<VecDeque<SendError>>,
        delivered: Delivered,
    }

    impl Channel for Fake {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn probe(&self) -> Result<String, SendError> {
            Ok("fake".into())
        }
        fn deliver(&self, a: &Alert) -> Result<(), SendError> {
            if let Some(e) = self.script.lock().unwrap().pop_front() {
                return Err(e);
            }
            self.delivered.lock().unwrap().push((Instant::now(), a.headline.clone()));
            Ok(())
        }
    }

    fn alert(h: &str) -> Alert {
        Alert { kind: Kind::Test, tag: "t".into(), headline: h.into(), lines: vec![] }
    }

    fn fast() -> Policy {
        Policy { delays: vec![Duration::from_millis(20)], max_age: Duration::from_secs(60), capacity: 8 }
    }

    fn wait_for(cond: impl Fn() -> bool) {
        let t = Instant::now();
        while !cond() {
            assert!(t.elapsed() < Duration::from_secs(5), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn fake(errors: Vec<SendError>) -> (Fake, Delivered) {
        let delivered = Delivered::default();
        (Fake { script: Mutex::new(errors.into()), delivered: delivered.clone() }, delivered)
    }

    #[test]
    fn retries_network_errors_and_keeps_order() {
        let (ch, delivered) = fake(vec![SendError::Network("timeout".into()), SendError::Network("timeout".into())]);
        let ob = Outbox::start(ch, fast()).unwrap();
        ob.send(alert("first"));
        ob.send(alert("second"));
        wait_for(|| delivered.lock().unwrap().len() == 2);
        let d = delivered.lock().unwrap();
        assert_eq!(d.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), ["first", "second"]);
        wait_for(|| ob.status() == "ok");
    }

    #[test]
    fn permanent_errors_drop_the_message_and_show_in_status() {
        let e = SendError::Rejected { code: 400, description: "Bad Request: chat not found".into(), retry_after: None };
        let (ch, delivered) = fake(vec![e]);
        let ob = Outbox::start(ch, fast()).unwrap();
        ob.send(alert("lost"));
        wait_for(|| ob.status().starts_with("error: 400"));
        assert_eq!(ob.status(), "error: 400 Bad Request: chat not found");
        ob.send(alert("next"));
        wait_for(|| delivered.lock().unwrap().len() == 1);
        assert_eq!(delivered.lock().unwrap()[0].1, "next");
        wait_for(|| ob.status() == "ok");
    }

    #[test]
    fn rate_limit_429_waits_for_retry_after() {
        let e = SendError::Rejected { code: 429, description: "slow down".into(), retry_after: Some(Duration::from_millis(300)) };
        // the base delay is 20 ms, so only the hint can make it wait 300 ms
        let (ch, delivered) = fake(vec![e]);
        let ob = Outbox::start(ch, fast()).unwrap();
        let t0 = Instant::now();
        ob.send(alert("throttled"));
        wait_for(|| ob.status().starts_with("error: 429"));
        wait_for(|| delivered.lock().unwrap().len() == 1);
        let took = delivered.lock().unwrap()[0].0 - t0;
        assert!(took >= Duration::from_millis(300), "retried after {took:?}");
    }

    #[test]
    fn delay_schedule_and_hints() {
        let p = Policy::default();
        let s = Duration::from_secs;
        assert_eq!((0..9).map(|a| p.delay(a, None).as_secs()).collect::<Vec<_>>(), [2, 5, 15, 30, 60, 120, 300, 300, 300]);
        assert_eq!(p.delay(0, Some(s(7))), s(7), "429 retry_after lengthens the wait");
        assert_eq!(p.delay(4, Some(s(7))), s(60), "but never shortens it");
        assert_eq!(p.delay(0, Some(s(86_400))), s(900), "capped");
        assert_eq!(error_text(&"x".repeat(300)).chars().count(), 163);
    }

    #[test]
    fn queue_is_bounded_and_alerts_replace_the_probe() {
        let mut q = VecDeque::new();
        let now = Instant::now();
        enqueue("t", &mut q, Job::Probe { queued: now }, 3);
        for i in 0..5 {
            enqueue("t", &mut q, Job::Alert { alert: alert(&i.to_string()), queued: now }, 3);
        }
        let heads: Vec<String> = q
            .iter()
            .map(|j| match j {
                Job::Alert { alert, .. } => alert.headline.clone(),
                Job::Probe { .. } => "probe".into(),
            })
            .collect();
        assert_eq!(heads, ["2", "3", "4"]);
    }
}
