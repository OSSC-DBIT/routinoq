//! When to update: only when the detected address differs from the published one, or the forced
//! refresh is due (force_days), or the admin pressed "update now" (SIGHUP); never two attempts
//! closer than min_interval_s (10 s for "update now"); exponential backoff after a retryable
//! error (60 s doubling, at most an hour, at least what the provider asked for); and no attempt
//! at all after a fatal answer until the config or secret changes or "update now". Pure: the
//! caller passes the clock in (unix seconds), so it is tested without waiting.

use crate::provider::{Outcome, Verdict};
use serde::{Deserialize, Serialize};
use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub min_interval_s: u64,
    pub force_s: u64,
    pub backoff_base_s: u64,
    pub backoff_cap_s: u64,
    /// "update now" may follow the previous attempt after this long.
    pub debounce_s: u64,
}

impl Timing {
    pub fn new(min_interval_s: u64, force_days: u64) -> Timing {
        Timing { min_interval_s, force_s: force_days * 86_400, backoff_base_s: 60, backoff_cap_s: 3600, debounce_s: 10 }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct LastUpdate {
    pub time: u64,
    pub ok: bool,
    pub result: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Machine {
    pub published4: Option<Ipv4Addr>,
    pub published6: Option<Ipv6Addr>,
    pub last_success: Option<u64>,
    pub last_attempt: Option<u64>,
    pub failures: u32,
    /// Backoff: no attempt before this time.
    pub retry_at: Option<u64>,
    /// Why updates stopped (a fatal answer).
    pub fatal: Option<String>,
    /// "update now" was asked for and not yet done.
    pub forced: bool,
    pub last_update: Option<LastUpdate>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing to publish (nothing detected, or a fatal stop).
    Nothing,
    /// Up to date.
    Idle,
    /// An update is due but must wait until this time (backoff or min interval).
    Wait(u64),
    /// Send now.
    Update { v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr> },
}

impl Machine {
    /// "Update now": try again even after a fatal answer or without a change.
    pub fn force(&mut self) {
        self.forced = true;
        self.fatal = None;
        self.retry_at = None;
    }

    pub fn plan(&self, t: &Timing, now: u64, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>) -> Plan {
        if self.fatal.is_some() && !self.forced {
            return Plan::Nothing;
        }
        if v4.is_none() && v6.is_none() {
            return Plan::Nothing;
        }
        let changed = (v4.is_some() && v4 != self.published4) || (v6.is_some() && v6 != self.published6);
        let refresh_due = self.last_success.is_none_or(|s| now.saturating_sub(s) >= t.force_s);
        if !(changed || refresh_due || self.forced) {
            return Plan::Idle;
        }
        let mut not_before = 0;
        if !self.forced {
            if let Some(r) = self.retry_at {
                not_before = not_before.max(r);
            }
        }
        if let Some(a) = self.last_attempt {
            let gap = if self.forced { t.debounce_s } else { t.min_interval_s };
            not_before = not_before.max(a + gap);
        }
        if now < not_before {
            return Plan::Wait(not_before);
        }
        Plan::Update { v4, v6 }
    }

    /// What happened to the update planned with these addresses.
    pub fn record(&mut self, t: &Timing, now: u64, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>, o: &Outcome) {
        self.last_attempt = Some(now);
        self.forced = false;
        self.last_update = Some(LastUpdate { time: now, ok: o.verdict == Verdict::Ok, result: o.result.clone(), message: o.message.clone() });
        match &o.verdict {
            Verdict::Ok => {
                if v4.is_some() {
                    self.published4 = v4;
                }
                if v6.is_some() {
                    self.published6 = v6;
                }
                self.last_success = Some(now);
                self.failures = 0;
                self.retry_at = None;
                self.fatal = None;
            }
            Verdict::Retry { min_backoff_s } => {
                self.failures = self.failures.saturating_add(1);
                let exp = t.backoff_base_s.saturating_mul(1u64 << (self.failures - 1).min(20));
                let wait = exp.min(t.backoff_cap_s).max(*min_backoff_s);
                self.retry_at = Some(now + wait);
            }
            Verdict::Fatal => {
                self.failures = self.failures.saturating_add(1);
                self.retry_at = None;
                self.fatal = Some(o.message.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t() -> Timing {
        Timing::new(60, 25)
    }
    fn a(n: u8) -> Option<Ipv4Addr> {
        Some(Ipv4Addr::new(203, 0, 113, n))
    }
    fn ok() -> Outcome {
        Outcome { verdict: Verdict::Ok, result: "good".into(), message: "ok".into() }
    }
    fn retry(min: u64) -> Outcome {
        Outcome { verdict: Verdict::Retry { min_backoff_s: min }, result: "911".into(), message: "later".into() }
    }
    fn fatal() -> Outcome {
        Outcome { verdict: Verdict::Fatal, result: "badauth".into(), message: "badauth: no".into() }
    }

    #[test]
    fn updates_only_on_change_and_respects_min_interval() {
        let t = t();
        let mut m = Machine::default();
        assert_eq!(m.plan(&t, 1000, None, None), Plan::Nothing, "nothing detected yet");
        assert_eq!(m.plan(&t, 1000, a(1), None), Plan::Update { v4: a(1), v6: None });
        m.record(&t, 1000, a(1), None, &ok());
        assert_eq!(m.published4, a(1));
        assert_eq!(m.plan(&t, 1010, a(1), None), Plan::Idle);
        assert_eq!(m.plan(&t, 1010, a(2), None), Plan::Wait(1060), "min interval");
        assert_eq!(m.plan(&t, 1060, a(2), None), Plan::Update { v4: a(2), v6: None });
        m.record(&t, 1060, a(2), None, &ok());
        assert_eq!(m.plan(&t, 5000, a(2), None), Plan::Idle);
    }

    #[test]
    fn forced_refresh_after_force_days() {
        let t = t();
        let mut m = Machine::default();
        m.record(&t, 1000, a(1), None, &ok());
        assert_eq!(m.plan(&t, 1000 + 25 * 86_400 - 1, a(1), None), Plan::Idle);
        assert_eq!(m.plan(&t, 1000 + 25 * 86_400, a(1), None), Plan::Update { v4: a(1), v6: None });
    }

    #[test]
    fn exponential_backoff_with_cap_and_provider_minimum() {
        let t = t();
        let mut m = Machine::default();
        let mut now = 1000;
        let mut waits = Vec::new();
        for _ in 0..8 {
            match m.plan(&t, now, a(1), None) {
                Plan::Update { .. } => {}
                p => panic!("{p:?}"),
            }
            m.record(&t, now, a(1), None, &retry(0));
            let r = m.retry_at.unwrap();
            waits.push(r - now);
            assert_eq!(m.plan(&t, r - 1, a(1), None), Plan::Wait(r));
            now = r;
        }
        assert_eq!(waits, [60, 120, 240, 480, 960, 1920, 3600, 3600]);
        assert_eq!(m.failures, 8);
        m.record(&t, now, a(1), None, &ok());
        assert_eq!((m.failures, m.retry_at), (0, None), "reset on success");
        // 911: at least 30 minutes
        m.record(&t, now + 100, a(2), None, &retry(1800));
        assert_eq!(m.retry_at, Some(now + 100 + 1800));
    }

    #[test]
    fn fatal_stops_until_forced() {
        let t = t();
        let mut m = Machine::default();
        m.record(&t, 1000, a(1), None, &fatal());
        assert_eq!(m.fatal.as_deref(), Some("badauth: no"));
        assert_eq!(m.plan(&t, 99_999, a(2), None), Plan::Nothing);
        m.force();
        assert_eq!(m.plan(&t, 1005, a(2), None), Plan::Wait(1010), "debounce");
        assert_eq!(m.plan(&t, 1010, a(2), None), Plan::Update { v4: a(2), v6: None });
        m.record(&t, 1010, a(2), None, &ok());
        assert!(m.fatal.is_none() && !m.forced);
        assert_eq!(m.last_update.as_ref().map(|l| l.ok), Some(true));
    }

    #[test]
    fn update_now_without_change_and_ipv6() {
        let t = t();
        let mut m = Machine::default();
        let six: Option<Ipv6Addr> = Some("2001:db8::5".parse().unwrap());
        m.record(&t, 1000, a(1), six, &ok());
        assert_eq!(m.plan(&t, 2000, a(1), six), Plan::Idle);
        m.force();
        assert_eq!(m.plan(&t, 2000, a(1), six), Plan::Update { v4: a(1), v6: six });
        // ignores the backoff too
        m.record(&t, 2000, a(1), six, &retry(0));
        m.force();
        assert_eq!(m.plan(&t, 2010, a(1), six), Plan::Update { v4: a(1), v6: six });
        // a v6 change alone triggers an update
        m.record(&t, 2010, a(1), six, &ok());
        assert!(matches!(m.plan(&t, 3000, a(1), Some("2001:db8::6".parse().unwrap())), Plan::Update { .. }));
        // a family that is not detected now keeps its published value
        assert_eq!(m.plan(&t, 3000, None, six), Plan::Idle);
    }
}
