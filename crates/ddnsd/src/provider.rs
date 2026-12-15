//! The four update protocols. Each builds its requests from the config, the secret and the
//! addresses, and turns the answer into an `Outcome`: published, retry later, or stop (a fatal
//! answer: wrong credentials, unknown host, abuse) until the config changes. Every provider text
//! that reaches the status file or the log is redacted and clipped.

use crate::config::Provider;
use crate::http::{Http, Method, Reply, Request, clip};
use crate::secret::Secret;
use crate::url::encode;
use base64::Engine;
use serde_json::{Value, json};
use std::net::{Ipv4Addr, Ipv6Addr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    /// Try again later; the backoff is at least `min_backoff_s`.
    Retry { min_backoff_s: u64 },
    /// Do not try again until the config or secret changes (or "update now").
    Fatal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub verdict: Verdict,
    /// A short code: good, nochg, badauth, nohost, 911, http 503, network ...
    pub result: String,
    /// Sanitised provider text or our explanation (at most 200 characters).
    pub message: String,
}

impl Outcome {
    fn ok(result: &str, message: String) -> Outcome {
        Outcome { verdict: Verdict::Ok, result: result.into(), message: clip(&message, 200) }
    }
    fn retry(result: &str, message: String, min_backoff_s: u64) -> Outcome {
        Outcome { verdict: Verdict::Retry { min_backoff_s }, result: result.into(), message: clip(&message, 200) }
    }
    fn fatal(result: &str, message: String) -> Outcome {
        Outcome { verdict: Verdict::Fatal, result: result.into(), message: clip(&message, 200) }
    }
    fn network(e: String) -> Outcome {
        Outcome::retry("network", e, 0)
    }
}

/// What the provider said, cleaned for the status file.
fn said(secret: &Secret, body: &str) -> String {
    clip(&secret.redact(body), 160)
}

// ------------------------------------------------------------------ DuckDNS

pub fn duckdns_request(api: &str, domain: &str, secret: &Secret, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>) -> Request {
    let mut url = format!("{api}/update?domains={}&token={}", encode(domain), encode(secret.expose()));
    if let Some(a) = v4 {
        url.push_str(&format!("&ip={a}"));
    }
    if let Some(a) = v6 {
        url.push_str(&format!("&ipv6={}", encode(&a.to_string())));
    }
    url.push_str("&verbose=true");
    Request::get(url)
}

pub fn duckdns_parse(secret: &Secret, r: &Reply) -> Outcome {
    let first = r.body.lines().next().unwrap_or("").trim();
    match (r.status, first) {
        (200, "OK") => {
            let res = if r.body.contains("NOCHANGE") { "nochg" } else { "good" };
            Outcome::ok(res, format!("DuckDNS: {}", said(secret, &r.body)))
        }
        (200, "KO") => Outcome::fatal("badauth", "DuckDNS answered KO: the token or the domain is wrong".into()),
        (s, _) => Outcome::retry(&format!("http {s}"), format!("DuckDNS: HTTP {s} {}", said(secret, &r.body)), 0),
    }
}

// ------------------------------------------------------------------ dyndns2 (No-IP, Dynu, ...)

pub fn dyndns2_request(base: &str, username: &str, hostname: &str, secret: &Secret, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>) -> Request {
    let ips: Vec<String> = v4.map(|a| a.to_string()).into_iter().chain(v6.map(|a| encode(&a.to_string()))).collect();
    let url = format!("{base}/nic/update?hostname={}&myip={}", encode(hostname), ips.join(","));
    let auth = base64::engine::general_purpose::STANDARD.encode(format!("{username}:{}", secret.expose()));
    Request::get(url).header("authorization", format!("Basic {auth}"))
}

pub fn dyndns2_parse(secret: &Secret, r: &Reply) -> Outcome {
    let line = r.body.lines().next().unwrap_or("").trim();
    let word = line.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
    let text = said(secret, line);
    let fatal = |why: &str| Outcome::fatal(&word, format!("{word}: {why}"));
    match word.as_str() {
        "good" | "nochg" if r.status == 200 => Outcome::ok(&word, text),
        "badauth" => fatal("the provider refused the user name or password"),
        "nohost" => fatal("the host name does not exist in this account"),
        "notfqdn" => fatal("the host name is not a fully qualified domain name"),
        "abuse" => fatal("the provider blocked updates for this host (abuse); check the account"),
        "badagent" => fatal("the provider refused this client"),
        "!donator" => fatal("the request needs a paid account"),
        "numhost" => fatal("too many hosts in one request"),
        "!yours" => fatal("the host name belongs to another account"),
        "911" | "dnserr" => Outcome::retry(&word, format!("{word}: the provider has a problem; trying again in 30 min or later"), 1800),
        _ if r.status == 401 || r.status == 403 => Outcome::fatal("badauth", format!("HTTP {}: the provider refused the user name or password", r.status)),
        _ => Outcome::retry(if word.is_empty() { "empty" } else { "unknown" }, format!("HTTP {}: {text}", r.status), 0),
    }
}

// ------------------------------------------------------------------ custom URL

pub fn custom_request(template: &str, hostname: &str, secret: &Secret, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>) -> Request {
    let a4 = v4.map(|a| a.to_string()).unwrap_or_default();
    let a6 = v6.map(|a| a.to_string()).unwrap_or_default();
    Request::get(crate::config::fill(template, hostname, &a4, &a6, secret.expose()))
}

pub fn custom_parse(secret: &Secret, r: &Reply) -> Outcome {
    match r.status {
        200..=299 => Outcome::ok("good", format!("HTTP {}: {}", r.status, said(secret, &r.body))),
        401 | 403 => Outcome::fatal("badauth", format!("HTTP {}: the server refused the request (check the secret)", r.status)),
        s => Outcome::retry(&format!("http {s}"), format!("HTTP {s}: {}", said(secret, &r.body)), 0),
    }
}

// ------------------------------------------------------------------ Cloudflare (API v4)

/// Zone and record ids learned from the API (kept while ddnsd runs).
#[derive(Default, Debug, Clone)]
pub struct CfCache {
    pub zone_id: Option<String>,
    pub a: Option<String>,
    pub aaaa: Option<String>,
}

/// Cloudflare ids are hex; anything else from the network never goes into a URL path.
fn cf_id(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    ((1..=64).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())).then(|| s.to_string())
}

/// Auth problems (invalid token, authentication error, unknown key).
const CF_AUTH_CODES: [i64; 5] = [9109, 10000, 9103, 6003, 6111];

/// Ok(parsed JSON) when the API says success; Err(outcome) otherwise.
fn cf_check(secret: &Secret, r: &Reply, what: &str) -> Result<Value, Outcome> {
    let v: Option<Value> = serde_json::from_str(&r.body).ok();
    let errors: Vec<(i64, String)> = v
        .as_ref()
        .and_then(|v| v.get("errors"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|e| (e.get("code").and_then(Value::as_i64).unwrap_or(0), e.get("message").and_then(Value::as_str).unwrap_or("").to_string()))
                .collect()
        })
        .unwrap_or_default();
    let text = || {
        let t = errors.iter().map(|(c, m)| format!("{c} {m}")).collect::<Vec<_>>().join("; ");
        format!("cloudflare {what}: HTTP {}{}{}", r.status, if t.is_empty() { "" } else { ": " }, said(secret, &t))
    };
    if r.status == 401 || r.status == 403 || errors.iter().any(|(c, _)| CF_AUTH_CODES.contains(c)) {
        return Err(Outcome::fatal("badauth", format!("{} (the API token is wrong or lacks Zone.DNS edit)", text())));
    }
    if r.status == 429 || r.status >= 500 {
        return Err(Outcome::retry(&format!("http {}", r.status), text(), 0));
    }
    match v {
        Some(v) if v.get("success").and_then(Value::as_bool) == Some(true) && (200..300).contains(&r.status) => Ok(v),
        Some(_) if (400..500).contains(&r.status) => Err(Outcome::fatal(&format!("http {}", r.status), text())),
        _ => Err(Outcome::retry(&format!("http {}", r.status), text(), 0)),
    }
}

fn cf_req(method: Method, url: String, secret: &Secret, body: Option<Value>) -> Request {
    let mut r = Request::get(url).header("authorization", format!("Bearer {}", secret.expose()));
    r.method = method;
    r.body = body.map(|b| b.to_string());
    r
}

#[allow(clippy::too_many_arguments)]
fn cf_record(
    http: &mut dyn Http,
    api: &str,
    zone: &str,
    hostname: &str,
    proxied: bool,
    ttl: u32,
    secret: &Secret,
    cache: &mut CfCache,
    kind: &str,
    content: String,
) -> Outcome {
    let send = |http: &mut dyn Http, r: Request| http.send(&r).map_err(Outcome::network);
    let zid = match &cache.zone_id {
        Some(z) => z.clone(),
        None => {
            let rep = match send(http, cf_req(Method::Get, format!("{api}/zones?name={}", encode(zone)), secret, None)) {
                Ok(r) => r,
                Err(o) => return o,
            };
            let v = match cf_check(secret, &rep, "zone lookup") {
                Ok(v) => v,
                Err(o) => return o,
            };
            match v.pointer("/result/0/id").and_then(cf_id) {
                Some(z) => {
                    cache.zone_id = Some(z.clone());
                    z
                }
                None => return Outcome::fatal("nozone", format!("cloudflare: zone {zone} not found (or the API token cannot see it)")),
            }
        }
    };
    let slot = if kind == "A" { &mut cache.a } else { &mut cache.aaaa };
    let rid = match slot.clone() {
        Some(r) => Some(r),
        None => {
            let url = format!("{api}/zones/{zid}/dns_records?type={kind}&name={}", encode(hostname));
            let rep = match send(http, cf_req(Method::Get, url, secret, None)) {
                Ok(r) => r,
                Err(o) => return o,
            };
            let v = match cf_check(secret, &rep, "record lookup") {
                Ok(v) => v,
                Err(o) => return o,
            };
            let rec = v.pointer("/result/0");
            if let Some(rec) = rec {
                if rec.get("content").and_then(Value::as_str) == Some(content.as_str()) {
                    *slot = rec.get("id").and_then(cf_id);
                    return Outcome::ok("nochg", format!("cloudflare: {kind} {hostname} is already {content}"));
                }
            }
            rec.and_then(|r| r.get("id")).and_then(cf_id)
        }
    };
    let body = json!({"type": kind, "name": hostname, "content": content, "ttl": ttl, "proxied": proxied});
    let (m, url, what) = match &rid {
        Some(r) => (Method::Put, format!("{api}/zones/{zid}/dns_records/{r}"), "update"),
        None => (Method::Post, format!("{api}/zones/{zid}/dns_records"), "create"),
    };
    let rep = match send(http, cf_req(m, url, secret, Some(body))) {
        Ok(r) => r,
        Err(o) => return o,
    };
    if rep.status == 404 && rid.is_some() {
        *slot = None; // deleted meanwhile: look it up (and create it) next time
        return Outcome::retry("http 404", format!("cloudflare: the {kind} record went away; creating it again"), 0);
    }
    match cf_check(secret, &rep, what) {
        Ok(v) => {
            *slot = v.pointer("/result/id").and_then(cf_id).or(rid);
            Outcome::ok("good", format!("cloudflare: {kind} {hostname} {}d to {content}", what))
        }
        Err(o) => o,
    }
}

// ------------------------------------------------------------------ one update

pub struct Updater {
    pub provider: Provider,
    pub hostname: String,
    pub cf: CfCache,
}

impl Updater {
    pub fn new(provider: Provider, hostname: String) -> Updater {
        Updater { provider, hostname, cf: CfCache::default() }
    }

    /// Publish these addresses (None: that family is off or unknown).
    pub fn update(&mut self, http: &mut dyn Http, secret: &Secret, v4: Option<Ipv4Addr>, v6: Option<Ipv6Addr>) -> Outcome {
        let h = self.hostname.clone();
        match &self.provider {
            Provider::DuckDns { domain, api } => match http.send(&duckdns_request(api, domain, secret, v4, v6)) {
                Ok(r) => duckdns_parse(secret, &r),
                Err(e) => Outcome::network(e),
            },
            Provider::Dyndns2 { base, username } => match http.send(&dyndns2_request(base, username, &h, secret, v4, v6)) {
                Ok(r) => dyndns2_parse(secret, &r),
                Err(e) => Outcome::network(e),
            },
            Provider::Custom { url } => match http.send(&custom_request(url, &h, secret, v4, v6)) {
                Ok(r) => custom_parse(secret, &r),
                Err(e) => Outcome::network(e),
            },
            Provider::Cloudflare { zone, proxied, ttl, api } => {
                let (zone, proxied, ttl, api) = (zone.clone(), *proxied, *ttl, api.clone());
                let mut outs = Vec::new();
                if let Some(a) = v4 {
                    outs.push(cf_record(http, &api, &zone, &h, proxied, ttl, secret, &mut self.cf, "A", a.to_string()));
                }
                if let Some(a) = v6 {
                    if outs.iter().all(|o: &Outcome| o.verdict == Verdict::Ok) {
                        outs.push(cf_record(http, &api, &zone, &h, proxied, ttl, secret, &mut self.cf, "AAAA", a.to_string()));
                    }
                }
                combine(outs)
            }
        }
    }
}

/// Several records (Cloudflare's A and AAAA): the worst verdict wins; all ok = good unless
/// nothing changed.
fn combine(outs: Vec<Outcome>) -> Outcome {
    if let Some(o) = outs.iter().find(|o| o.verdict == Verdict::Fatal) {
        return o.clone();
    }
    if let Some(o) = outs.iter().find(|o| matches!(o.verdict, Verdict::Retry { .. })) {
        return o.clone();
    }
    let msg = outs.iter().map(|o| o.message.clone()).collect::<Vec<_>>().join("; ");
    let res = if outs.iter().any(|o| o.result == "good") { "good" } else { "nochg" };
    Outcome::ok(res, msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::fake::Fake;

    const TOK: &str = "tok/en+&=1";

    fn s() -> Secret {
        Secret::parse(TOK).unwrap()
    }
    fn rep(status: u16, body: &str) -> Reply {
        Reply { status, body: body.into() }
    }
    fn v4() -> Option<Ipv4Addr> {
        Some(Ipv4Addr::new(203, 0, 113, 7))
    }
    fn v6() -> Option<Ipv6Addr> {
        Some("2001:db8::5".parse().unwrap())
    }

    #[test]
    fn duckdns() {
        let r = duckdns_request("https://www.duckdns.org", "my-router", &s(), v4(), v6());
        assert_eq!(r.url, "https://www.duckdns.org/update?domains=my-router&token=tok%2Fen%2B%26%3D1&ip=203.0.113.7&ipv6=2001%3Adb8%3A%3A5&verbose=true");
        assert_eq!(r.method, Method::Get);
        let r = duckdns_request("https://www.duckdns.org", "x", &s(), None, v6());
        assert!(!r.url.contains("&ip=") && r.url.contains("&ipv6="));
        assert_eq!(duckdns_parse(&s(), &rep(200, "OK\n203.0.113.7\n\nUPDATED")).result, "good");
        assert_eq!(duckdns_parse(&s(), &rep(200, "OK\n203.0.113.7\n\nNOCHANGE")).result, "nochg");
        let o = duckdns_parse(&s(), &rep(200, "KO"));
        assert_eq!((o.verdict, o.result.as_str()), (Verdict::Fatal, "badauth"));
        assert_eq!(duckdns_parse(&s(), &rep(502, "bad gateway")).verdict, Verdict::Retry { min_backoff_s: 0 });
    }

    #[test]
    fn dyndns2() {
        let r = dyndns2_request("https://dynupdate.no-ip.com", "me@x.org", "r.ddns.net", &s(), v4(), v6());
        assert_eq!(r.url, "https://dynupdate.no-ip.com/nic/update?hostname=r.ddns.net&myip=203.0.113.7,2001%3Adb8%3A%3A5");
        let auth = r.header_value("authorization").unwrap();
        let dec = base64::engine::general_purpose::STANDARD.decode(auth.strip_prefix("Basic ").unwrap()).unwrap();
        assert_eq!(String::from_utf8(dec).unwrap(), format!("me@x.org:{TOK}"));
        assert!(!format!("{r:?}").contains("Basic"));
        let r = dyndns2_request("http://127.0.0.1:9", "u", "a b", &s(), None, v6());
        assert!(r.url.ends_with("hostname=a%20b&myip=2001%3Adb8%3A%3A5"), "{}", r.url);
        for (body, verdict, res) in [
            ("good 203.0.113.7", Verdict::Ok, "good"),
            ("nochg 203.0.113.7\n", Verdict::Ok, "nochg"),
            ("badauth", Verdict::Fatal, "badauth"),
            ("nohost", Verdict::Fatal, "nohost"),
            ("notfqdn", Verdict::Fatal, "notfqdn"),
            ("abuse", Verdict::Fatal, "abuse"),
            ("badagent", Verdict::Fatal, "badagent"),
            ("!donator", Verdict::Fatal, "!donator"),
            ("numhost", Verdict::Fatal, "numhost"),
            ("911", Verdict::Retry { min_backoff_s: 1800 }, "911"),
            ("dnserr", Verdict::Retry { min_backoff_s: 1800 }, "dnserr"),
            ("something odd", Verdict::Retry { min_backoff_s: 0 }, "unknown"),
            ("", Verdict::Retry { min_backoff_s: 0 }, "empty"),
        ] {
            let o = dyndns2_parse(&s(), &rep(200, body));
            assert_eq!((o.verdict.clone(), o.result.as_str()), (verdict, res), "{body}");
        }
        assert_eq!(dyndns2_parse(&s(), &rep(401, "Unauthorized")).verdict, Verdict::Fatal);
        assert_eq!(dyndns2_parse(&s(), &rep(500, "good")).verdict, Verdict::Retry { min_backoff_s: 0 }, "good needs 200");
        let o = dyndns2_parse(&s(), &rep(200, &format!("weird {TOK}")));
        assert!(!o.message.contains(TOK), "{}", o.message);
    }

    #[test]
    fn custom() {
        let r = custom_request("https://x.example/u?h={hostname}&a={ipv4}&b={ipv6}&k={secret}", "r.example.org", &s(), v4(), None);
        assert_eq!(r.url, "https://x.example/u?h=r.example.org&a=203.0.113.7&b=&k=tok%2Fen%2B%26%3D1");
        assert_eq!(custom_parse(&s(), &rep(204, "")).verdict, Verdict::Ok);
        assert_eq!(custom_parse(&s(), &rep(403, "no")).verdict, Verdict::Fatal);
        assert_eq!(custom_parse(&s(), &rep(404, "no")).verdict, Verdict::Retry { min_backoff_s: 0 });
        assert!(!custom_parse(&s(), &rep(500, TOK)).message.contains(TOK));
    }

    const API: &str = "https://api.cf.test/client/v4";

    fn cf_updater() -> Updater {
        Updater::new(Provider::Cloudflare { zone: "example.org".into(), proxied: false, ttl: 1, api: API.into() }, "r.example.org".into())
    }

    #[test]
    fn cloudflare_create_then_update_then_nochg() {
        let mut f = Fake::default();
        f.on(Method::Get, &format!("{API}/zones?name=example.org"), 200, r#"{"success":true,"errors":[],"result":[{"id":"0123abcd"}]}"#)
            .on(Method::Get, &format!("{API}/zones/0123abcd/dns_records?type=A&name=r.example.org"), 200, r#"{"success":true,"result":[]}"#)
            .on(Method::Post, &format!("{API}/zones/0123abcd/dns_records"), 200, r#"{"success":true,"result":{"id":"beef01"}}"#)
            .on(Method::Put, &format!("{API}/zones/0123abcd/dns_records/beef01"), 200, r#"{"success":true,"result":{"id":"beef01"}}"#);
        let mut u = cf_updater();
        let o = u.update(&mut f, &s(), v4(), None);
        assert_eq!((o.verdict.clone(), o.result.as_str()), (Verdict::Ok, "good"), "{o:?}");
        assert_eq!(f.sent.len(), 3);
        assert_eq!(f.sent[0].header_value("authorization"), Some(format!("Bearer {TOK}").as_str()));
        let body: Value = serde_json::from_str(f.sent[2].body.as_deref().unwrap()).unwrap();
        assert_eq!(body, json!({"type":"A","name":"r.example.org","content":"203.0.113.7","ttl":1,"proxied":false}));
        // cached ids: the next update is one PUT
        let o = u.update(&mut f, &s(), Some(Ipv4Addr::new(203, 0, 113, 8)), None);
        assert_eq!(o.verdict, Verdict::Ok);
        assert_eq!(f.sent.len(), 4);
        assert_eq!(f.sent[3].method, Method::Put);
        // a fresh updater finds the record already right: no write
        let mut f2 = Fake::default();
        f2.on(Method::Get, &format!("{API}/zones?name="), 200, r#"{"success":true,"result":[{"id":"0123abcd"}]}"#)
            .on(Method::Get, &format!("{API}/zones/0123abcd/dns_records?type=A"), 200, r#"{"success":true,"result":[{"id":"beef01","content":"203.0.113.7"}]}"#);
        let o = cf_updater().update(&mut f2, &s(), v4(), None);
        assert_eq!(o.result, "nochg");
        assert_eq!(f2.sent.len(), 2);
    }

    #[test]
    fn cloudflare_errors() {
        let mut f = Fake::default();
        f.on(Method::Get, API, 403, r#"{"success":false,"errors":[{"code":9109,"message":"Invalid access token"}]}"#);
        let o = cf_updater().update(&mut f, &s(), v4(), None);
        assert_eq!((o.verdict, o.result.as_str()), (Verdict::Fatal, "badauth"));
        let mut f = Fake::default();
        f.on(Method::Get, API, 200, r#"{"success":true,"result":[]}"#);
        assert_eq!(cf_updater().update(&mut f, &s(), v4(), None).result, "nozone");
        let mut f = Fake::default();
        f.on(Method::Get, API, 429, r#"{"success":false,"errors":[{"code":971,"message":"slow down"}]}"#);
        assert!(matches!(cf_updater().update(&mut f, &s(), v4(), None).verdict, Verdict::Retry { .. }));
        let mut f = Fake::default();
        f.fail(Method::Get, API, "timeout");
        assert_eq!(cf_updater().update(&mut f, &s(), v4(), None).result, "network");
        let mut f = Fake::default();
        f.on(Method::Get, API, 200, "<html>");
        assert!(matches!(cf_updater().update(&mut f, &s(), v4(), None).verdict, Verdict::Retry { .. }));
        // ids from the network never go into a path unless they are hex
        let mut f = Fake::default();
        f.on(Method::Get, API, 200, r#"{"success":true,"result":[{"id":"../../x"}]}"#);
        assert_eq!(cf_updater().update(&mut f, &s(), v4(), None).result, "nozone");
        // AAAA after A; a record deleted meanwhile is looked up again
        let mut f = Fake::default();
        f.on(Method::Get, &format!("{API}/zones?"), 200, r#"{"success":true,"result":[{"id":"aa"}]}"#)
            .on(Method::Get, &format!("{API}/zones/aa/dns_records?type=A&"), 200, r#"{"success":true,"result":[{"id":"b1","content":"1.1.1.1"}]}"#)
            .on(Method::Get, &format!("{API}/zones/aa/dns_records?type=AAAA&"), 200, r#"{"success":true,"result":[]}"#)
            .on(Method::Put, &format!("{API}/zones/aa/dns_records/b1"), 404, r#"{"success":false,"errors":[{"code":81044,"message":"Record does not exist."}]}"#);
        let mut u = cf_updater();
        let o = u.update(&mut f, &s(), v4(), v6());
        assert_eq!(o.result, "http 404");
        assert!(u.cf.a.is_none());
        assert!(!f.sent.iter().any(|r| r.url.contains("AAAA")), "AAAA waits for A");
    }
}
