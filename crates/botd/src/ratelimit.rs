//! Discord REST rate limits, roughly per route: each route key (method + path template + its
//! major id, e.g. `POST /channels/123/messages`) keeps the remaining count and reset time from
//! the X-RateLimit-* headers; a 429 sets the bucket (or, with `global`, every route) to wait
//! `retry_after`. Pure: the caller passes the time.

use crate::http::RateHeaders;
use std::collections::HashMap;
use tokio::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
struct Bucket {
    remaining: u32,
    reset_at: Instant,
}

#[derive(Debug, Default)]
pub struct Limiter {
    buckets: HashMap<String, Bucket>,
    global_until: Option<Instant>,
}

fn secs(v: f64) -> Option<Duration> {
    (v.is_finite() && v >= 0.0).then(|| Duration::from_secs_f64(v.min(3600.0)))
}

impl Limiter {
    /// How long to wait before sending on `route` now (None: go).
    pub fn wait(&self, route: &str, now: Instant) -> Option<Duration> {
        let g = self.global_until.filter(|t| *t > now).map(|t| t - now);
        let b = self.buckets.get(route).filter(|b| b.remaining == 0 && b.reset_at > now).map(|b| b.reset_at - now);
        match (g, b) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// Learn from a response's headers.
    pub fn update(&mut self, route: &str, h: &RateHeaders, now: Instant) {
        if let (Some(remaining), Some(after)) = (h.remaining, h.reset_after.and_then(secs)) {
            self.buckets.insert(route.to_string(), Bucket { remaining, reset_at: now + after });
        }
        // keep the table small: drop buckets that reset long ago
        if self.buckets.len() > 256 {
            self.buckets.retain(|_, b| b.reset_at + Duration::from_secs(60) > now);
        }
    }

    /// A 429. `retry_after`: from the JSON body (float seconds) or the Retry-After header.
    pub fn limited(&mut self, route: &str, retry_after: Duration, global: bool, now: Instant) {
        let until = now + retry_after;
        if global {
            self.global_until = Some(self.global_until.map_or(until, |g| g.max(until)));
        } else {
            self.buckets.insert(route.to_string(), Bucket { remaining: 0, reset_at: until });
        }
    }
}

/// The wait a 429 asks for: the body's `retry_after` (float seconds) wins over the header;
/// without either, 1 s. `global` from the body or the X-RateLimit-Global header.
pub fn retry_after(body: &[u8], h: &RateHeaders) -> (Duration, bool) {
    #[derive(serde::Deserialize)]
    struct B {
        retry_after: Option<f64>,
        global: Option<bool>,
    }
    let b: Option<B> = serde_json::from_slice(body).ok();
    let ra = b.as_ref().and_then(|b| b.retry_after).or(h.retry_after).and_then(secs).unwrap_or(Duration::from_secs(1));
    (ra, b.and_then(|b| b.global).unwrap_or(false) || h.global)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(remaining: u32, reset_after: f64) -> RateHeaders {
        RateHeaders { remaining: Some(remaining), reset_after: Some(reset_after), ..Default::default() }
    }

    #[test]
    fn buckets_from_headers() {
        let t0 = Instant::now();
        let mut l = Limiter::default();
        let r = "POST /channels/1/messages";
        assert_eq!(l.wait(r, t0), None);
        l.update(r, &h(3, 2.0), t0);
        assert_eq!(l.wait(r, t0), None, "requests left");
        l.update(r, &h(0, 1.5), t0);
        assert_eq!(l.wait(r, t0), Some(Duration::from_millis(1500)));
        assert_eq!(l.wait(r, t0 + Duration::from_secs(1)), Some(Duration::from_millis(500)));
        assert_eq!(l.wait(r, t0 + Duration::from_secs(2)), None, "reset passed");
        assert_eq!(l.wait("POST /channels/2/messages", t0), None, "other channel, other bucket");
        // headers without reset info change nothing
        l.update(r, &RateHeaders { remaining: Some(0), ..Default::default() }, t0 + Duration::from_secs(3));
        assert_eq!(l.wait(r, t0 + Duration::from_secs(3)), None);
    }

    #[test]
    fn limited_route_and_global() {
        let t0 = Instant::now();
        let mut l = Limiter::default();
        l.limited("A", Duration::from_secs(2), false, t0);
        assert_eq!(l.wait("A", t0), Some(Duration::from_secs(2)));
        assert_eq!(l.wait("B", t0), None);
        l.limited("B", Duration::from_secs(5), true, t0);
        assert_eq!(l.wait("C", t0), Some(Duration::from_secs(5)), "global applies to every route");
        assert_eq!(l.wait("A", t0 + Duration::from_secs(4)), Some(Duration::from_secs(1)));
        assert_eq!(l.wait("A", t0 + Duration::from_secs(6)), None);
    }

    #[test]
    fn retry_after_parsing() {
        let d = RateHeaders::default();
        assert_eq!(
            retry_after(br#"{"message":"You are being rate limited.","retry_after":0.529,"global":false}"#, &d),
            (Duration::from_secs_f64(0.529), false)
        );
        let hd = RateHeaders { retry_after: Some(4.0), global: true, ..Default::default() };
        assert_eq!(retry_after(b"", &hd), (Duration::from_secs(4), true));
        assert_eq!(retry_after(b"<html>", &d), (Duration::from_secs(1), false));
        assert_eq!(retry_after(br#"{"retry_after":-3}"#, &d), (Duration::from_secs(1), false));
        assert_eq!(retry_after(br#"{"retry_after":99999,"global":true}"#, &d), (Duration::from_secs(3600), true));
    }
}
