//! The whole service against a made-up router: files in a temporary directory, no sockets except in the
//! gate's own test.

use crate::config::{Config, Net, Paths};
use crate::gate::{Gate, Meter};
use crate::sample::{Own, Sampler};
use crate::server::{App, host_ok, router};
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use serde_json::Value;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

const MAC_A: &str = "02:aa:00:00:00:0a";
const MAC_B: &str = "02:AA:00:00:00:0B";

struct Fake {
    dir: PathBuf,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Fake {
    fn new(name: &str) -> Fake {
        let dir = std::env::temp_dir().join(format!("rdash-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let f = Fake { dir };
        f.put("proc/stat", "cpu  100 0 100 800 0 0 0 0 0 0\n");
        f.put("proc/meminfo", "MemTotal:        3755752 kB\nMemFree: 1 kB\nMemAvailable:    3317464 kB\n");
        f.put("proc/uptime", "93784.12 1.0\n");
        f.put("sys/class/thermal/thermal_zone0/temp", "46200\n");
        f.put("sys/class/thermal/thermal_zone1/temp", "44100\n");
        f.uplink(4, 1_000, 2_000);
        f.put("wand.json", r#"{"pid":1,"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","address":"10.55.0.2/24","gateway":"10.55.0.1","dns":["10.55.0.1"],"healthy":true,"probe_rtt_ms":33.9,"active":true}],"time":{"server":"162.159.200.1"}}"#);
        f.put("alertd.json", r#"{"version":1,"temperature_c":43.4,"zone":"cpuss1-thermal","threshold_c":45.0,"state":"ok","telegram":"error: chat 5550001"}"#);
        f.put("sqmd.json", r#"{"state":"active","interface":"usb0","download_kbit":79000,"upload_kbit":216000}"#);
        f.put(
            "wgd.json",
            r#"{"address":"10.44.0.1/24","public_key":"c2VjcmV0LXB1YmxpYy1rZXk=","peers":[{"name":"alices-laptop","public_key":"cGVlci1rZXk=","allowed_ips":["10.44.0.2/32"],"endpoint":"203.0.113.9:5678","last_handshake_s":12},{"name":"bob","last_handshake_s":4000},{"name":"carol","last_handshake_s":null}],
               "client":{"enabled":true,"state":"up","endpoint":"vpn.example.org:51820","endpoint_address":"203.0.113.10:51820","kill_switch_active":false}}"#,
        );
        f.dns(5000, 300, 42);
        f.apd(&[(MAC_A, 1_000, 9_000, 50), (MAC_B, 500, 500, 10)]);
        f
    }

    fn put(&self, p: &str, text: &str) {
        let p = self.dir.join(p);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Rewritten `s` seconds after the test's zero, by the file's own time.
    fn put_at(&self, p: &str, text: &str, s: f64) {
        self.put(p, text);
        let f = std::fs::File::options().write(true).open(self.dir.join(p)).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_secs_f64(WALL + s)).unwrap();
    }

    fn uplink(&self, ifindex: u32, rx: u64, tx: u64) {
        self.put("sys/class/net/usb0/ifindex", &format!("{ifindex}\n"));
        self.put("sys/class/net/usb0/statistics/rx_bytes", &format!("{rx}\n"));
        self.put("sys/class/net/usb0/statistics/tx_bytes", &format!("{tx}\n"));
    }

    fn dns_at(&self, hits: u64, misses: u64, blocked: u64, s: f64) {
        let t = format!(
            r#"{{"version":1,"lans":[{{"name":"lan","interface":"wlan0","address":"10.42.0.1/24","ipv6":{{"addresses":["fd12:3456:789a::1"]}}}}],
             "leases":[{{"lan":"lan","ip":"10.42.0.105","mac":"{MAC_A}","hostname":"alices-phone"}},{{"lan":"lan","ip":"10.42.0.106","mac":"{MAC_B}","hostname":"bobs-tv"}}],
             "dns":{{"upstreams":["94.140.14.14:53"],"cache_entries":120,"hits":{hits},"misses":{misses},"blocked":{blocked},"blocklist_domains":90755,"adblock":true}}}}"#
        );
        self.put_at("routerd.json", &t, s);
    }

    fn dns(&self, hits: u64, misses: u64, blocked: u64) {
        self.dns_at(hits, misses, blocked, 0.0);
    }

    fn apd_at(&self, stations: &[(&str, u64, u64, u64)], s: f64) {
        let c: Vec<String> = stations
            .iter()
            .map(|(m, rx, tx, c)| format!(r#"{{"mac":"{m}","signal_dbm":-57,"connected_s":{c},"rx_bitrate_mbps":390.0,"tx_bitrate_mbps":433.3,"rx_bytes":{rx},"tx_bytes":{tx}}}"#))
            .collect();
        let t = format!(
            r#"{{"version":1,"country":"IN","aps":[{{"role":"lan","interface":"wlan0","ssid":"ossc router","channel":36,"width":80,"band":"5","clients":[{}]}},{{"role":"guest","interface":"wlan0g","ssid":"ossc router guest","channel":36,"width":80,"band":"5","clients":[]}}]}}"#,
            c.join(",")
        );
        self.put_at("apd.json", &t, s);
    }

    fn apd(&self, stations: &[(&str, u64, u64, u64)]) {
        self.apd_at(stations, 0.0);
    }

    fn paths(&self) -> Paths {
        let p = |n: &str| self.dir.join(n);
        // the files written without a time get the test's zero too
        for n in ["wand.json", "alertd.json", "sqmd.json", "wgd.json"] {
            if let Ok(f) = std::fs::File::options().write(true).open(p(n)) {
                f.set_modified(UNIX_EPOCH + Duration::from_secs_f64(WALL)).unwrap();
            }
        }
        Paths { apd: p("apd.json"), routerd: p("routerd.json"), wand: p("wand.json"), wgd: p("wgd.json"), alertd: p("alertd.json"), sqmd: p("sqmd.json"), proc_root: p("proc"), sys_root: p("sys") }
    }

    fn app(&self) -> Arc<App> {
        Arc::new(App::new(Config { status: self.paths(), ..Config::default() }))
    }
}

/// The wall clock at the tests' zero.
const WALL: f64 = 1_797_000_000.0;

fn tick(s: &mut Sampler, at: f64) {
    s.tick(at, WALL + at, Own::default());
}

fn live(s: &Sampler) -> Value {
    serde_json::to_value(s.live(0)).unwrap()
}

async fn get(app: &Arc<App>, path: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let r = router(app.clone()).oneshot(Request::get(path).header(header::HOST, "10.55.0.2:8088").body(Body::empty()).unwrap()).await.unwrap();
    let (p, b) = r.into_parts();
    (p.status, p.headers, String::from_utf8_lossy(&to_bytes(b, 1 << 20).await.unwrap()).into_owned())
}

/// Anything that looks like a MAC address, an IPv4 address or an IPv6 address.
fn addresses(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_hexdigit() || c == ':' || c == '.'))
        .map(|w| w.trim_matches(|c| c == ':' || c == '.'))
        .filter(|w| w.parse::<IpAddr>().is_ok() || (w.len() == 17 && w.split(':').count() == 6))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn nothing_private_leaves() {
    assert_eq!(addresses(&format!("x \"{MAC_B}\", 10.42.0.105/24 fd12:3456:789a::1 12:30 1.5")).len(), 3, "the check itself");
    let f = Fake::new("private");
    let app = f.app();
    tick(&mut app.sampler(), 1.0);
    f.apd_at(&[(MAC_A, 2_000, 90_000, 55), (MAC_B, 500, 500, 15)], 5.0);
    f.dns_at(5100, 310, 60, 5.0);
    tick(&mut app.sampler(), 6.0);
    for path in ["/", "/app.js", "/scene.js", "/knight.js", "/style.css", "/api/live", "/api/day"] {
        let (st, _, body) = get(&app, path).await;
        assert_eq!(st, StatusCode::OK, "{path}");
        assert_eq!(addresses(&body), Vec::<String>::new(), "{path}");
        let low = body.to_ascii_lowercase();
        for secret in ["alice", "bob", "carol", "example.org", "c2vjcmv0", "cgvlci1r", "5550001", "aa:00", "wlan0", "cpuss1", "hostname", "\"mac"] {
            assert!(!low.contains(secret), "{path} contains {secret}");
        }
    }
    let (_, _, body) = get(&app, "/api/live").await;
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["devices"].as_array().unwrap().len(), 2, "the devices are there, without their names");
}

#[test]
fn uplink_rates_totals_and_resets() {
    let f = Fake::new("uplink");
    let mut s = Sampler::new(f.paths());
    tick(&mut s, 1.0);
    let v = live(&s);
    assert!(v["down"].is_null() && v["up"].is_null(), "the first sight is only a baseline");
    f.uplink(4, 1_000 + 1_000_000, 2_000 + 250_000);
    tick(&mut s, 2.0);
    let v = live(&s);
    assert_eq!((v["down"].as_u64(), v["up"].as_u64()), (Some(8_000_000), Some(2_000_000)));
    assert_eq!((v["day"]["down_bytes"].as_u64(), v["day"]["up_bytes"].as_u64(), v["day"]["covered_s"].as_u64()), (Some(1_000_000), Some(250_000), Some(1)));
    // the board's interface came back with new counters: no spike, no underflow
    f.uplink(9, 10, 10);
    tick(&mut s, 3.0);
    assert_eq!(live(&s)["down"].as_u64(), Some(0));
    f.uplink(9, 5, 5);
    tick(&mut s, 4.0);
    assert_eq!(live(&s)["down"].as_u64(), Some(0));
    // the page's own traffic does not count
    f.uplink(9, 5 + 3_000, 5 + 50_000);
    s.tick(5.0, WALL + 5.0, Own { rx: 1_000, tx: 60_000 });
    let v = live(&s);
    assert_eq!((v["down"].as_u64(), v["up"].as_u64()), (Some(16_000), Some(0)));
    // the uplink is gone: null, not 0
    std::fs::remove_dir_all(f.dir.join("sys/class/net/usb0")).unwrap();
    tick(&mut s, 6.0);
    let v = live(&s);
    assert!(v["down"].is_null());
    assert_eq!(v["samples"].as_array().unwrap().last().unwrap(), &serde_json::json!([6, null, null]));
    assert_eq!(v["samples"].as_array().unwrap().len(), 6);
    assert_eq!(serde_json::to_value(s.live(4)).unwrap()["samples"].as_array().unwrap().len(), 2, "only what is new");
}

#[test]
fn memory_is_bounded() {
    let f = Fake::new("bounded");
    let mut s = Sampler::new(f.paths());
    // 26 h, one tick every 20 s
    for i in 0..(26 * 180) {
        f.uplink(4, 1_000 + i * 2_000, 2_000);
        tick(&mut s, 1.0 + i as f64 * 20.0);
    }
    assert_eq!(live(&s)["samples"].as_array().unwrap().len(), 600);
    let d = serde_json::to_value(s.day()).unwrap();
    assert_eq!(d["points"].as_array().unwrap().len(), 1440);
    let covered = live(&s)["day"]["covered_s"].as_u64().unwrap();
    assert!((86_300..=86_420).contains(&covered), "{covered}");
    assert_eq!(d["points"][5][1].as_u64(), Some(800));
}

#[test]
fn devices_keep_their_number() {
    let f = Fake::new("devices");
    let mut s = Sampler::new(f.paths());
    tick(&mut s, 1.0);
    let row = |v: &Value, i: usize| (v["devices"][i]["n"].as_u64(), v["devices"][i]["down"].as_u64(), v["devices"][i]["up"].as_u64());
    assert_eq!(row(&live(&s), 0), (Some(1), None, None));
    f.apd_at(&[(MAC_A, 1_000 + 500_000, 9_000 + 5_000_000, 55), (MAC_B, 500, 500, 15)], 5.0);
    tick(&mut s, 6.0);
    let v = live(&s);
    assert_eq!(row(&v, 0), (Some(1), Some(8_000_000), Some(800_000)), "down is what the router sent");
    assert_eq!(row(&v, 1), (Some(2), Some(0), Some(0)));
    assert_eq!((v["devices"][0]["net"].as_str(), v["devices"][0]["signal_dbm"].as_i64(), v["devices"][0]["down_bytes"].as_u64()), (Some("main"), Some(-57), Some(5_009_000)));
    // a file written again right away (a state change) does not disturb the rate
    f.apd_at(&[(MAC_A, 501_001, 5_009_001, 56), (MAC_B, 500, 500, 16)], 5.4);
    tick(&mut s, 7.0);
    assert_eq!(row(&live(&s), 0).1, Some(8_000_000));
    // the first device leaves; the second stays Device 2; a third gets a new number
    f.apd_at(&[(MAC_B, 500, 500, 20), ("02:aa:00:00:00:0c", 1, 1, 1)], 10.0);
    tick(&mut s, 11.0);
    let v = live(&s);
    assert_eq!((row(&v, 0).0, row(&v, 1).0), (Some(2), Some(3)));
    // it returns with fresh counters: the same number, and no spike
    f.apd_at(&[(MAC_A, 10, 20, 2), (MAC_B, 500, 500, 25)], 15.0);
    tick(&mut s, 16.0);
    assert_eq!(row(&live(&s), 0), (Some(1), Some(0), Some(0)));
    // the board's clock jumps by two days: the rate follows the monotonic clock
    f.apd_at(&[(MAC_A, 10, 20 + 625_000, 7), (MAC_B, 500, 500, 30)], 172_800.0);
    tick(&mut s, 21.0);
    assert_eq!(row(&live(&s), 0).1, Some(1_000_000));
}

#[test]
fn numbers_from_the_daemons() {
    let f = Fake::new("numbers");
    let mut s = Sampler::new(f.paths());
    tick(&mut s, 1.0);
    f.put("proc/stat", "cpu  150 0 150 900 0 0 0 0 0 0\n");
    f.dns_at(5040, 305, 47, 5.0);
    tick(&mut s, 6.0);
    let v = live(&s);
    assert_eq!(v["net"], serde_json::json!({"state":"online","ping_ms":33.9,"via":"USB cable"}));
    assert_eq!(v["cpu"].as_f64(), Some(50.0));
    assert_eq!(v["uptime_s"].as_u64(), Some(93784));
    assert_eq!(v["temp"], serde_json::json!({"c":43.4,"limit_c":45.0,"hot":false}));
    assert_eq!(v["dns"]["rates"], serde_json::json!({"qps":10.0,"blocked_ps":1.0}));
    assert_eq!((v["dns"]["queries"].as_u64(), v["dns"]["blocked"].as_u64()), (Some(5392), Some(47)));
    assert!(v["dns"]["berserk_until"].is_null(), "Berserk mode is off");
    let r: crate::status::Routerd = serde_json::from_str(r#"{"dns":{"adblock":true,"strict":{"until":2000,"domains":283000}}}"#).unwrap();
    assert_eq!(r.dns.strict.map(|s| s.until), Some(2000));
    assert_eq!(v["vpn"], serde_json::json!({"peers":3,"online":1,"client":"up","blocking":false}));
    assert_eq!(v["sqm"], serde_json::json!({"on":true,"auto":false,"down_kbit":79000,"up_kbit":216000}));
    // automatic: the rates in place now, not where it started; a direction without one keeps its own
    f.put("sqmd.json", r#"{"state":"active","download_kbit":79000,"upload_kbit":0,"auto":{"state":"adjusting","download":{"kbit":183000},"upload":null}}"#);
    tick(&mut s, 11.0);
    assert_eq!(live(&s)["sqm"], serde_json::json!({"on":true,"auto":true,"down_kbit":183000,"up_kbit":0}));
    assert_eq!(v["wifi"][0], serde_json::json!({"net":"main","ssid":"ossc router","band":"5","channel":36,"width":80,"devices":2}));
    assert_eq!(v["alerts"], serde_json::json!([]));
}

#[test]
fn trouble_is_said_and_old_numbers_are_dropped() {
    let f = Fake::new("trouble");
    let mut s = Sampler::new(f.paths());
    tick(&mut s, 1.0);
    let texts = |v: &Value| v["alerts"].as_array().unwrap().iter().map(|a| format!("{}: {}", a["level"].as_str().unwrap(), a["text"].as_str().unwrap())).collect::<Vec<_>>();
    f.put("wand.json", r#"{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","healthy":false,"probe_rtt_ms":33.9}]}"#);
    f.put("alertd.json", r#"{"temperature_c":47.23,"threshold_c":45.0,"state":"hot"}"#);
    f.put("wgd.json", r#"{"client":{"enabled":true,"state":"down","kill_switch_active":true}}"#);
    tick(&mut s, 2.0);
    let v = live(&s);
    assert_eq!(v["net"]["state"], "offline");
    assert!(v["net"]["ping_ms"].is_null(), "no ping figure from before the outage");
    let t = texts(&v);
    assert_eq!(t.len(), 3, "{t:?}");
    assert!(t[0].starts_with("critical: No internet") && t[1] == "warning: The router is hot: 47.2 °C (alert above 45 °C)" && t[2].contains("kill switch"), "{t:?}");
    // a jammed line: pings are answered, but late
    f.put("wand.json", r#"{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","healthy":false,"probe_rtt_ms":null,"late_rtt_ms":6800.0}]}"#);
    tick(&mut s, 2.5);
    let v = live(&s);
    assert_eq!((v["net"]["state"].as_str(), v["net"]["ping_ms"].as_f64()), (Some("slow"), Some(6800.0)));
    let t = texts(&v);
    assert!(t[0] == "warning: The internet is slow: answers take 6.8 s. The line is probably busy with a big upload or download" && !t.iter().any(|t| t.contains("No internet")), "{t:?}");
    f.put("wand.json", r#"{"active":null,"wans":[]}"#);
    tick(&mut s, 3.0);
    assert_eq!(live(&s)["net"]["state"], "no_uplink");
    // every daemon stops writing: nothing old is shown as current
    tick(&mut s, 60.0);
    let v = live(&s);
    assert_eq!(v["net"]["state"], "unknown");
    for k in ["wifi", "devices", "dns", "vpn", "sqm"] {
        assert!(v[k].is_null(), "{k}");
    }
    assert_eq!(v["temp"], serde_json::json!({"c":46.2,"limit_c":null,"hot":false}), "the sensor itself still works");
    assert_eq!(texts(&v).len(), 3, "{:?}", texts(&v));
    // an empty router: no file, no /proc, no /sys
    let mut none = Sampler::new(Paths { proc_root: "/nonexistent".into(), sys_root: "/nonexistent".into(), apd: "/nonexistent/a".into(), ..f.paths() });
    tick(&mut none, 1.0);
    assert!(live(&none)["cpu"].is_null());
}

#[tokio::test]
async fn only_reading() {
    let f = Fake::new("http");
    let app = f.app();
    tick(&mut app.sampler(), 1.0);
    let send = |r: Request<Body>| router(app.clone()).oneshot(r);
    for m in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        for p in ["/", "/api/live"] {
            let r = send(Request::builder().method(m).uri(p).header(header::HOST, "10.55.0.2").body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(r.status(), StatusCode::METHOD_NOT_ALLOWED, "{m} {p}");
        }
    }
    for host in [None, Some("evil.example"), Some("evil.example:8088"), Some(""), Some("10.55.0.2.evil.example")] {
        let mut b = Request::get("/api/live");
        if let Some(h) = host {
            b = b.header(header::HOST, h);
        }
        assert_eq!(send(b.body(Body::empty()).unwrap()).await.unwrap().status(), StatusCode::MISDIRECTED_REQUEST, "{host:?}");
    }
    let cfg = Config { hosts: vec!["router-screen".into()], ..Config::default() };
    assert!(host_ok(&cfg, Some("Router-Screen:8088")) && host_ok(&cfg, Some("localhost:9000")) && host_ok(&cfg, Some("10.55.0.247")));
    let (st, h, _) = get(&app, "/").await;
    assert_eq!(st, StatusCode::OK);
    assert!(h[header::CONTENT_SECURITY_POLICY].to_str().unwrap().starts_with("default-src 'none'"));
    assert_eq!((&h[header::X_FRAME_OPTIONS], &h[header::CACHE_CONTROL], &h[header::X_CONTENT_TYPE_OPTIONS]), (&"DENY".parse().unwrap(), &"no-store".parse().unwrap(), &"nosniff".parse().unwrap()));
    assert_eq!(get(&app, "/clients").await.0, StatusCode::NOT_FOUND);
    // samples: from `since` in this run, all of them for a page left over from another run
    for i in 2..=5 {
        tick(&mut app.sampler(), f64::from(i));
    }
    let n = |b: String| serde_json::from_str::<Value>(&b).unwrap()["samples"].as_array().unwrap().len();
    assert_eq!(n(get(&app, &format!("/api/live?run={}&since=3", app.run)).await.2), 2);
    assert_eq!(n(get(&app, "/api/live?run=old&since=3").await.2), 5);
    assert_eq!(get(&app, "/api/live?since=x").await.0, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_page_fits_its_policy() {
    let f = Fake::new("page");
    let app = f.app();
    let (_, _, html) = get(&app, "/").await;
    assert!(!html.contains("{{") && !html.contains("style=") && !html.contains("<style") && !html.contains(" onclick"), "no inline style or script: the CSP blocks them");
    assert_eq!(html.matches("<script").count(), html.matches("<script src=").count());
    let mut n = 0;
    for link in html.split("href=\"").chain(html.split("src=\"")).skip(1).filter_map(|p| p.split('"').next()).filter(|p| p.starts_with('/')) {
        assert_eq!(get(&app, link).await.0, StatusCode::OK, "{link}");
        n += 1;
    }
    assert!(n >= 4, "{n} links");
    let (_, _, css) = get(&app, "/style.css").await;
    assert!(!css.contains("http") && css.matches("url(").count() == 1, "nothing from elsewhere");
    for font in css.split("url(").skip(1).filter_map(|p| p.split(')').next()) {
        assert_eq!(get(&app, font).await.0, StatusCode::OK, "{font}");
    }
    let (_, _, js) = get(&app, "/app.js").await;
    let (_, _, scene) = get(&app, "/scene.js").await;
    let (_, _, knight) = get(&app, "/knight.js").await;
    for part in [&js, &scene, &knight] {
        assert!(!part.contains("innerHTML") && !part.contains("eval("), "names of networks are text, never markup");
    }
    // every element the script fills exists in the page
    for id in js.split("$(\"").skip(1).filter_map(|s| s.split('"').next()) {
        assert!(html.contains(&format!("id=\"{id}\"")), "no #{id} in the page");
    }
}

#[tokio::test]
async fn the_gate() {
    let f = Fake::new("gate");
    let start = |allow: &str, max: usize| {
        let mut cfg = Config { status: f.paths(), max_connections: max, ..Config::default() };
        cfg.allow = vec![Net::try_from(allow.to_string()).unwrap()];
        async move {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = l.local_addr().unwrap();
            let meter = Arc::new(Meter::default());
            let app = Arc::new(App::new(cfg));
            let gate = Gate::new(l, app.cfg.clone(), meter.clone());
            tokio::spawn(async move { axum::serve(gate, router(app)).await });
            (at, meter)
        }
    };
    async fn ask(at: SocketAddr) -> String {
        let mut c = tokio::net::TcpStream::connect(at).await.unwrap();
        let _ = c.write_all(b"GET /api/live HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await;
        let mut v = Vec::new();
        let _ = c.read_to_end(&mut v).await;
        String::from_utf8_lossy(&v).into_owned()
    }
    let (at, meter) = start("127.0.0.0/8", 2).await;
    let r = ask(at).await;
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    let own = meter.own();
    assert!(own.tx as usize > r.len() && own.rx > 60, "{own:?} for {} bytes", r.len());
    // someone else gets nothing at all, not even an error page
    let (other, meter) = start("10.55.0.1", 2).await;
    assert_eq!(ask(other).await, "");
    assert_eq!(meter.own(), Own::default());
    // two idle connections take both slots: the third is closed; when one goes, there is room again
    let (a, _b) = (tokio::net::TcpStream::connect(at).await.unwrap(), tokio::net::TcpStream::connect(at).await.unwrap());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(ask(at).await, "");
    drop(a);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(ask(at).await.starts_with("HTTP/1.1 200"));
}

#[test]
fn the_unit_and_the_firewall_say_the_same() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let unit = std::fs::read_to_string(root.join("rdash.service")).unwrap();
    let fw = std::fs::read_to_string(root.join("../../system/router/firewall-dashboard.toml")).unwrap();
    assert!(unit.contains("\nIPAddressAllow=localhost 10.55.0.1\n") && unit.contains("\nIPAddressDeny=any\n"));
    assert!(fw.contains("src_ip = \"10.55.0.1\"") && fw.contains(&format!("dest_port = {}", Config::default().listen.port())));
}

/// A slip in a script (a name used twice) takes the whole scene away, and nothing else notices. Needs
/// node, which the CI machines have; without it there is nothing to check with.
#[test]
fn the_scripts_parse() {
    for f in ["app.js", "scene.js", "knight.js"] {
        match std::process::Command::new("node").arg("--check").arg(format!("{}/assets/{f}", env!("CARGO_MANIFEST_DIR"))).output() {
            Ok(o) => assert!(o.status.success(), "{f}: {}", String::from_utf8_lossy(&o.stderr)),
            Err(e) => eprintln!("skipped {f}: node: {e}"),
        }
    }
}
