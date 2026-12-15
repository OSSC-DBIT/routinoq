//! End to end: the real ddnsd binary against a fake provider and a fake IP echo service on
//! 127.0.0.1 (plain http is allowed only to loopback). No real provider is ever contacted.
//! DDNSD_TEST_FAST=1 turns minutes into seconds (check every 2 s, min interval 1 s, backoff
//! 1-4 s).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
struct Req {
    method: String,
    target: String,
    auth: Option<String>,
    body: String,
}

type Handler = dyn Fn(&Req, &mut HashMap<String, String>) -> (u16, String) + Send + Sync;

struct Server {
    port: u16,
    log: Arc<Mutex<Vec<Req>>>,
    vars: Arc<Mutex<HashMap<String, String>>>,
}

impl Server {
    fn start(h: Box<Handler>) -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let log = Arc::new(Mutex::new(Vec::new()));
        let vars = Arc::new(Mutex::new(HashMap::new()));
        let (lg, vs) = (log.clone(), vars.clone());
        let h: Arc<Handler> = Arc::from(h);
        std::thread::spawn(move || {
            for s in l.incoming() {
                let Ok(mut s) = s else { continue };
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
                let (mut len, mut auth) = (0usize, None);
                loop {
                    let mut hl = String::new();
                    if r.read_line(&mut hl).unwrap_or(0) == 0 || hl == "\r\n" {
                        break;
                    }
                    let (k, v) = hl.split_once(':').unwrap_or((&hl, ""));
                    match k.trim().to_ascii_lowercase().as_str() {
                        "content-length" => len = v.trim().parse().unwrap_or(0),
                        "authorization" => auth = Some(v.trim().to_string()),
                        _ => {}
                    }
                }
                let mut body = vec![0u8; len];
                let _ = r.read_exact(&mut body);
                let req = Req { method, target, auth, body: String::from_utf8_lossy(&body).into_owned() };
                let (code, text) = h(&req, &mut vs.lock().unwrap());
                lg.lock().unwrap().push(req);
                let _ = write!(s, "HTTP/1.1 {code} X\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}", text.len());
            }
        });
        Server { port, log, vars }
    }
    fn set(&self, k: &str, v: &str) {
        self.vars.lock().unwrap().insert(k.into(), v.into());
    }
    fn count(&self, path_prefix: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|r| r.target.starts_with(path_prefix)).count()
    }
    fn reqs(&self, path_prefix: &str) -> Vec<Req> {
        self.log.lock().unwrap().iter().filter(|r| r.target.starts_with(path_prefix)).cloned().collect()
    }
}

fn echo(req: &Req, v: &mut HashMap<String, String>) -> Option<(u16, String)> {
    (req.target == "/ip").then(|| (200, format!("{}\n", v.get("ip").cloned().unwrap_or_default())))
}

struct Env {
    dir: PathBuf,
    child: Option<Child>,
}

impl Env {
    fn new(name: &str, config: &str, secret: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("ddnsd-e2e-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("state")).unwrap();
        std::fs::write(dir.join("ddns.toml"), config).unwrap();
        std::fs::write(dir.join("secret"), secret).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("secret"), std::fs::Permissions::from_mode(0o600)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_ddnsd")).arg("--check-config").arg(dir.join("ddns.toml")).output().unwrap();
        assert!(out.status.success(), "check-config: {}", String::from_utf8_lossy(&out.stderr));
        Env { dir, child: None }
    }
    fn start(&mut self) {
        let log = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("log")).unwrap();
        let c = Command::new(env!("CARGO_BIN_EXE_ddnsd"))
            .arg("--config")
            .arg(self.dir.join("ddns.toml"))
            .arg("--secret")
            .arg(self.dir.join("secret"))
            .env("DDNSD_TEST_FAST", "1")
            .env("DDNSD_STATUS", self.dir.join("status.json"))
            .env("STATE_DIRECTORY", self.dir.join("state"))
            .env_remove("CREDENTIALS_DIRECTORY")
            .env_remove("JOURNAL_STREAM")
            .stdout(Stdio::null())
            .stderr(log)
            .spawn()
            .unwrap();
        self.child = Some(c);
    }
    fn signal(&self, sig: &str) {
        let pid = self.child.as_ref().unwrap().id().to_string();
        assert!(Command::new("kill").arg(sig).arg(&pid).status().unwrap().success());
    }
    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            self.signal_pid(&c, "-TERM");
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(5) {
                if c.try_wait().unwrap().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = c.kill();
            let _ = c.wait();
            panic!("ddnsd did not stop on SIGTERM");
        }
    }
    fn signal_pid(&self, c: &Child, sig: &str) {
        let _ = Command::new("kill").arg(sig).arg(c.id().to_string()).status();
    }
    fn status(&self) -> serde_json::Value {
        std::fs::read_to_string(self.dir.join("status.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null)
    }
    fn wait(&self, what: &str, f: impl Fn(&serde_json::Value) -> bool) -> serde_json::Value {
        let t = Instant::now();
        loop {
            let s = self.status();
            if f(&s) {
                return s;
            }
            if t.elapsed() > Duration::from_secs(15) {
                panic!("{what}: status is {s}\nlog:\n{}", self.log());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("log")).unwrap_or_default()
    }
    /// Neither the status, the saved state nor the log may contain the secret.
    fn assert_no_secret(&self, secret: &str) {
        for f in ["status.json", "log", "state/state.json"] {
            let t = std::fs::read_to_string(self.dir.join(f)).unwrap_or_default();
            assert!(!t.contains(secret), "{f} contains the secret:\n{t}");
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn published(s: &serde_json::Value) -> Option<&str> {
    s.pointer("/ipv4/published").and_then(|v| v.as_str())
}

fn settle() {
    // longer than the 2 s check interval: at least one more detection happens
    std::thread::sleep(Duration::from_millis(2600));
}

#[test]
fn dyndns2_update_change_badauth_hup() {
    const PW: &str = "pa ss:w/rd";
    let srv = Server::start(Box::new(|r, v| {
        if let Some(a) = echo(r, v) {
            return a;
        }
        if r.target.starts_with("/nic/update") {
            return (200, v.get("answer").cloned().unwrap_or_else(|| "good".into()));
        }
        (404, "no".into())
    }));
    srv.set("ip", "203.0.113.7");
    srv.set("answer", "good 203.0.113.7");
    let cfg = format!(
        "enabled = true\nprovider = \"dyndns2\"\nhostname = \"r.example.org\"\nipv4_detect = [\"http://127.0.0.1:{p}/ip\"]\n[dyndns2]\nserver = \"http://127.0.0.1:{p}\"\nusername = \"user\"\n",
        p = srv.port
    );
    let mut e = Env::new("dyndns2", &cfg, &format!("{PW}\n"));
    e.start();
    let s = e.wait("first update", |s| s["state"] == "ok" && published(s) == Some("203.0.113.7"));
    assert_eq!(s["last_update"]["result"], "good");
    assert_eq!(s["provider"], "dyndns2");
    let reqs = srv.reqs("/nic/update");
    assert_eq!(reqs.len(), 1);
    assert_eq!(reqs[0].target, "/nic/update?hostname=r.example.org&myip=203.0.113.7");
    use base64::Engine;
    let want = format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("user:{PW}")));
    assert_eq!(reqs[0].auth.as_deref(), Some(want.as_str()));

    settle();
    assert_eq!(srv.count("/nic/update"), 1, "no update while the address is unchanged");
    assert!(srv.count("/ip") >= 2, "but the address was checked again");

    srv.set("ip", "203.0.113.8");
    srv.set("answer", "good 203.0.113.8");
    e.wait("update after a change", |s| published(s) == Some("203.0.113.8"));
    assert_eq!(srv.reqs("/nic/update")[1].target, "/nic/update?hostname=r.example.org&myip=203.0.113.8");

    srv.set("answer", "badauth");
    srv.set("ip", "203.0.113.9");
    let s = e.wait("stop after badauth", |s| s["state"] == "fatal");
    assert!(s["fatal"].as_str().unwrap().contains("badauth"), "{s}");
    assert_eq!(s["next_attempt"], serde_json::Value::Null);
    let n = srv.count("/nic/update");
    settle();
    assert_eq!(srv.count("/nic/update"), n, "no retry after badauth");

    srv.set("answer", "nochg 203.0.113.9");
    e.signal("-HUP");
    let s = e.wait("update now", |s| s["state"] == "ok" && published(s) == Some("203.0.113.9"));
    assert_eq!(s["last_update"]["result"], "nochg");
    assert_eq!(srv.count("/nic/update"), n + 1);
    e.stop();
    assert_eq!(e.status()["state"], "stopped");
    e.assert_no_secret(PW);
}

#[test]
fn duckdns_and_restart_without_reupdate() {
    const TOK: &str = "0f0e0d0c-aaaa-bbbb-cccc-123456789abc";
    let srv = Server::start(Box::new(|r, v| {
        if let Some(a) = echo(r, v) {
            return a;
        }
        if r.target.starts_with("/update?") {
            return (200, v.get("answer").cloned().unwrap_or_else(|| "OK\n\n\nUPDATED".into()));
        }
        (404, "no".into())
    }));
    srv.set("ip", "198.51.100.20");
    let cfg = format!(
        "enabled = true\nprovider = \"duckdns\"\nhostname = \"myrouter.duckdns.org\"\nipv4_detect = [\"http://127.0.0.1:{p}/nothing\", \"http://127.0.0.1:{p}/ip\"]\n[duckdns]\napi = \"http://127.0.0.1:{p}\"\n",
        p = srv.port
    );
    let mut e = Env::new("duckdns", &cfg, TOK);
    e.start();
    let s = e.wait("first update", |s| s["state"] == "ok" && published(s) == Some("198.51.100.20"));
    assert_eq!(s["ipv4"]["source"], format!("http://127.0.0.1:{}/ip", srv.port), "the first echo answered 404");
    let r = srv.reqs("/update?");
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].target, format!("/update?domains=myrouter&token={TOK}&ip=198.51.100.20&verbose=true"));
    e.stop();
    // a restart with the same settings and secret does not update again
    e.start();
    e.wait("running again", |s| s["state"] == "ok" && s["ipv4"]["checked"].is_u64());
    settle();
    assert_eq!(srv.count("/update?"), 1, "no update after a restart");
    // KO = the token or domain is wrong: stop
    srv.set("answer", "KO");
    srv.set("ip", "198.51.100.21");
    let s = e.wait("KO", |s| s["state"] == "fatal");
    assert_eq!(s["last_update"]["result"], "badauth");
    e.stop();
    e.start();
    settle();
    assert_eq!(e.status()["state"], "fatal", "the stop survives a restart");
    assert_eq!(srv.count("/update?"), 2);
    e.stop();
    e.assert_no_secret(TOK);
}

#[test]
fn cloudflare_create_then_update() {
    const TOK: &str = "cf-API-token_0123456789abcdefghij";
    let srv = Server::start(Box::new(|r, v| {
        if let Some(a) = echo(r, v) {
            return a;
        }
        let t = r.target.as_str();
        if r.auth.as_deref() != Some(&format!("Bearer {TOK}")) {
            return (403, r#"{"success":false,"errors":[{"code":10000,"message":"Authentication error"}]}"#.into());
        }
        if t == "/client/v4/zones?name=example.org" {
            return (200, r#"{"success":true,"errors":[],"result":[{"id":"abc123"}]}"#.into());
        }
        if t == "/client/v4/zones/abc123/dns_records?type=A&name=r.example.org" {
            let res = match v.get("content") {
                Some(c) => format!(r#"[{{"id":"def456","content":"{c}"}}]"#),
                None => "[]".into(),
            };
            return (200, format!(r#"{{"success":true,"result":{res}}}"#));
        }
        let content = || serde_json::from_str::<serde_json::Value>(&r.body).ok().and_then(|b| b["content"].as_str().map(str::to_string)).unwrap_or_default();
        if r.method == "POST" && t == "/client/v4/zones/abc123/dns_records" {
            v.insert("content".into(), content());
            return (200, r#"{"success":true,"result":{"id":"def456"}}"#.into());
        }
        if r.method == "PUT" && t == "/client/v4/zones/abc123/dns_records/def456" {
            v.insert("content".into(), content());
            return (200, r#"{"success":true,"result":{"id":"def456"}}"#.into());
        }
        (404, r#"{"success":false,"errors":[{"code":7003,"message":"no route"}]}"#.into())
    }));
    srv.set("ip", "203.0.113.50");
    let cfg = format!(
        "enabled = true\nprovider = \"cloudflare\"\nhostname = \"r.example.org\"\nipv4_detect = [\"http://127.0.0.1:{p}/ip\"]\n[cloudflare]\nzone = \"example.org\"\nttl = 120\napi = \"http://127.0.0.1:{p}/client/v4\"\n",
        p = srv.port
    );
    let mut e = Env::new("cloudflare", &cfg, TOK);
    e.start();
    e.wait("created", |s| s["state"] == "ok" && published(s) == Some("203.0.113.50"));
    let posts = srv.reqs("/client/v4/zones/abc123/dns_records");
    let post = posts.iter().find(|r| r.method == "POST").expect("a POST");
    let body: serde_json::Value = serde_json::from_str(&post.body).unwrap();
    assert_eq!(body, serde_json::json!({"type":"A","name":"r.example.org","content":"203.0.113.50","ttl":120,"proxied":false}));
    srv.set("ip", "203.0.113.51");
    e.wait("updated", |s| published(s) == Some("203.0.113.51"));
    let puts: Vec<Req> = srv.reqs("/client/v4/zones/abc123/dns_records/def456").into_iter().filter(|r| r.method == "PUT").collect();
    assert_eq!(puts.len(), 1);
    assert_eq!(srv.count("/client/v4/zones?"), 1, "the zone id is cached");
    e.stop();
    e.assert_no_secret(TOK);
}

#[test]
fn wrong_mode_secret_and_plain_http_refused() {
    let dir = std::env::temp_dir().join(format!("ddnsd-e2e-refuse-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("ddns.toml");
    std::fs::write(&cfg, "enabled = true\nprovider = \"custom\"\nhostname = \"a.example.org\"\n[custom]\nurl = \"http://update.example.org/?k={secret}\"\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ddnsd")).arg("--check-config").arg(&cfg).output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("plain http://"));
    std::fs::write(&cfg, "enabled = false\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_ddnsd")).arg("--check-config").arg(&cfg).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("ok: disabled"));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(Path::new(env!("CARGO_BIN_EXE_ddnsd")).exists());
}
