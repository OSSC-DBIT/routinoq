use super::*;
use axum::body::Body;
use axum::http::Request as HttpRequest;
use tower::ServiceExt;

fn test_app(dir: &Path, with_password: bool) -> Arc<App> {
    let mut cfg = Config::default();
    cfg.files.ap = dir.join("ap.toml");
    cfg.files.firewall = dir.join("firewall.toml");
    cfg.files.wand = dir.join("wan.toml"); // absent: wand not deployed yet
    cfg.files.routerd = dir.join("routerd.toml");
    cfg.files.botd = dir.join("botd.toml");
    cfg.files.alertd = dir.join("alertd.toml");
    cfg.files.sqm = dir.join("sqm.toml");
    cfg.files.upnp = dir.join("upnp.toml");
    cfg.files.wireguard = dir.join("wireguard.toml"); // absent: wgd not deployed
    cfg.files.wgc_key = dir.join("wgc.key");
    cfg.files.wgc_psk = dir.join("wgc.psk");
    cfg.files.ddns = dir.join("ddns.toml"); // absent: ddnsd not deployed
    cfg.files.ddns_secret = dir.join("ddns.secret");
    cfg.status.ddnsd = dir.join("ddnsd.json");
    cfg.files.mdnsd = dir.join("mdnsd.toml");
    cfg.files.rweb = dir.join("rweb.toml");
    cfg.files.lan_psk = dir.join("ap.psk");
    cfg.files.guest_psk = dir.join("ap-guest.psk");
    cfg.files.wg_key = dir.join("wg.key");
    cfg.files.telegram_token = dir.join("telegram.token");
    cfg.files.discord_token = dir.join("discord-bot.token");
    cfg.files.discord_webhook = dir.join("discord.webhook");
    cfg.passwd_file = dir.join("rweb.passwd");
    cfg.state_dir = dir.join("state");
    cfg.diag.socket = dir.join("diag.sock");
    cfg.logs.socket = dir.join("log.sock");
    cfg.files.led = dir.join("led.toml");
    cfg.files.led_demo = dir.join("led-demo");
    cfg.files.reboot_timer = dir.join("rweb-reboot.timer");
    cfg.files.reboot_service = dir.join("rweb-reboot.service");
    cfg.status.ledd = dir.join("ledd.json");
    cfg.status.localtime = dir.join("localtime");
    cfg.status.zoneinfo = dir.join("zoneinfo");
    std::fs::create_dir_all(dir.join("zoneinfo/Asia")).unwrap();
    std::fs::write(dir.join("zoneinfo/Asia/Kolkata"), std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../rtime/testdata/Asia_Kolkata.tzif")).unwrap()).unwrap();
    std::fs::write(dir.join("zoneinfo/zone1970.tab"), "IN\t+2232+08822\tAsia/Kolkata\n").unwrap();
    cfg.status.sqmd = dir.join("sqmd.json");
    cfg.status.upnpd = dir.join("upnpd.json");
    cfg.status.routerd = dir.join("none.json");
    // never the board's real files
    cfg.status.alertd = dir.join("alertd.json");
    cfg.status.botd = dir.join("botd.json");
    cfg.status.apd = dir.join("apd.json");
    cfg.status.wand = dir.join("wand.json");
    cfg.status.wgd = dir.join("wgd.json");
    cfg.status.proc_root = dir.join("proc");
    cfg.status.sys_root = dir.join("sys");
    std::fs::create_dir_all(dir.join("proc/sys/kernel")).unwrap();
    std::fs::write(dir.join("proc/sys/kernel/hostname"), "ossc-test\n").unwrap();
    std::fs::write(&cfg.files.ap, "country = \"IN\"\nssid = \"ardn5\"\n").unwrap();
    std::fs::write(
        &cfg.files.firewall,
        "[[zone]]\nname = \"lan\"\nsubnets = [\"10.42.0.0/24\"]\n[[rule]]\nname = \"Allow-SSH-WAN\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = 22\n[[redirect]]\nname = \"web\"\nsrc = \"wan\"\nproto = \"tcp\"\nsrc_dport = 8080\ndest = \"lan\"\ndest_ip = \"10.42.0.50\"\ndest_port = 80\n",
    )
    .unwrap();
    std::fs::write(&cfg.files.routerd, "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n[dns]\nupstreams = \"resolv.conf\"\n[dns.blocking]\nenabled = true\nlans = [\"lan\"]\n").unwrap();
    std::fs::write(&cfg.files.botd, "# botd\n[telegram]\n# who may use it\nallowed_chat_ids = [5550001, -1009]\nadmin_user_ids = [5550001]\n").unwrap();
    std::fs::write(&cfg.files.alertd, "# alertd\nchat_id = 5550001\n").unwrap();
    std::fs::write(&cfg.files.sqm, "# sqmd\nenabled = false\nwan_interfaces = [\"usb0\", \"enx*\"]\ndownload_kbit = 76500\nupload_kbit = 225000\n").unwrap();
    std::fs::write(&cfg.files.upnp, "# upnpd\nenabled = false\ninterfaces = [\"wlan0\"]\n").unwrap();
    std::fs::write(&cfg.files.rweb, "listen = \"10.42.0.1:80\"\n").unwrap();
    // secrets exist (0600 on the board): never in a plain backup
    std::fs::write(&cfg.files.lan_psk, "lanpassword1").unwrap();
    std::fs::write(&cfg.files.wg_key, format!("{}=\n", "K".repeat(43))).unwrap();
    std::fs::write(dir.join("wg-psk-phone"), format!("{}=\n", "P".repeat(43))).unwrap();
    let hash = with_password.then(|| auth::hash_password("the admin password").unwrap());
    if let Some(h) = &hash {
        std::fs::write(&cfg.passwd_file, format!("{h}\n")).unwrap();
    }
    Arc::new(App::new(cfg, dir.join("state"), hash))
}

/// Status files for every daemon (plain names, so the emoji scan means something).
fn with_status(app: &App) {
    let now = now_unix();
    let st = &app.cfg.status;
    std::fs::write(
        &st.apd,
        format!(r#"{{"version":1,"updated":{now},"country":"IN","aps":[{{"role":"lan","interface":"wlan0","ssid":"ardn5","channel":36,"band":"5","width":20,"clients":[{{"mac":"aa:bb:cc:dd:ee:01","signal_dbm":-50,"connected_s":60,"rx_bytes":1,"tx_bytes":2}}]}}]}}"#),
    )
    .unwrap();
    std::fs::write(&st.wgd, format!(r#"{{"version":1,"updated":{now},"interface":"wg0","address":"10.44.0.1/24","listen_port":51820,"public_key":"k","peers":[{{"name":"phone","public_key":"p","allowed_ips":["10.44.0.2/32"]}}]}}"#)).unwrap();
    std::fs::write(&st.alertd, format!(r#"{{"version":1,"updated":{now},"temperature_c":43.4,"zone":"cpuss1-thermal","threshold_c":45.0,"state":"ok","telegram":"ok"}}"#)).unwrap();
    std::fs::write(
        &st.botd,
        format!(
            r#"{{"version":1,"updated":{now},"telegram":{{"state":"polling","connected":true,"bot_user":"@OSSCRTBot"}},"telegram_allowed":[5550001,-1009],
            "access_requests":[{{"chat_id":7770007,"type":"private","name":"Stranger","username":"stranger_1","last_seen":{},"count":2}},
                               {{"chat_id":5550001,"type":"private","name":"Pavan","username":null,"last_seen":{},"count":1}}]}}"#,
            now - 60,
            now - 600
        ),
    )
    .unwrap();
}

fn req(method: &str, uri: &str, cookie: Option<&str>, body: &str) -> HttpRequest<Body> {
    let mut b = HttpRequest::builder().method(method).uri(uri).header(header::HOST, "10.42.0.1");
    if let Some(c) = cookie {
        b = b.header(header::COOKIE, format!("{COOKIE}={c}"));
    }
    if method == "POST" {
        b = b.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    }
    let mut r = b.body(Body::from(body.to_string())).unwrap();
    r.extensions_mut().insert(ConnectInfo(SocketAddr::from(([10, 42, 0, 9], 5555))));
    r
}

async fn send(app: &Arc<App>, r: HttpRequest<Body>) -> Response {
    router(app.clone()).oneshot(r).await.unwrap()
}

async fn get(app: &Arc<App>, uri: &str, cookie: Option<&str>) -> (StatusCode, String) {
    let r = send(app, req("GET", uri, cookie, "")).await;
    (r.status(), body_text(r).await)
}

async fn body_text(r: Response) -> String {
    let b = axum::body::to_bytes(r.into_body(), 1 << 22).await.unwrap();
    String::from_utf8_lossy(&b).into_owned()
}

/// Where an answer redirects to; the id of the queued change (it differs each time) as "1".
fn location(r: &Response) -> String {
    let l = raw_location(r);
    match l.split_once("queued=") {
        Some((a, id)) => {
            assert!(pending::valid_id(id), "{l}");
            format!("{a}queued=1")
        }
        None => l,
    }
}

fn raw_location(r: &Response) -> String {
    r.headers().get(header::LOCATION).map(|v| v.to_str().unwrap().to_string()).unwrap_or_default()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("rweb-server-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap()
}

/// A logged-in session: (cookie token, CSRF token).
fn login(app: &App) -> (String, String) {
    app.lock().sessions.create(Instant::now())
}

fn csrf_of(page: &str) -> String {
    page.split("name=\"csrf\" value=\"").nth(1).unwrap().split('"').next().unwrap().to_string()
}

#[test]
fn host_header_check() {
    let c = Config::default();
    assert!(host_allowed(&c, Some("10.42.0.1")));
    assert!(host_allowed(&c, Some("10.42.0.1:80")));
    assert!(host_allowed(&c, Some("Router.LAN")));
    assert!(!host_allowed(&c, Some("evil.example.com")));
    assert!(!host_allowed(&c, None));
}

#[test]
fn first_run_shows_only_setup_and_headers_are_strict() {
    rt().block_on(async {
        let d = tmp("setup");
        let app = test_app(&d, false);
        let r = send(&app, req("GET", "/", None, "")).await;
        assert_eq!(r.status(), StatusCode::OK);
        // exactly this policy: scripts, styles, fonts, images and fetches from here only; no
        // inline script or style, no eval
        let csp = r.headers().get(header::CONTENT_SECURITY_POLICY).unwrap().to_str().unwrap().to_string();
        assert_eq!(
            csp,
            "default-src 'none'; style-src 'self'; img-src 'self'; font-src 'self'; script-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"
        );
        assert!(!csp.contains("unsafe") && !csp.contains('*') && !csp.contains("data:") && !csp.contains("http"));
        assert_eq!(r.headers().get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
        assert!(body_text(r).await.contains("sudo rweb passwd"));
        let mut bad = req("GET", "/", None, "");
        bad.headers_mut().insert(header::HOST, HeaderValue::from_static("attacker.example"));
        assert_eq!(send(&app, bad).await.status(), StatusCode::MISDIRECTED_REQUEST);
        // no password yet: the API refuses too
        assert_eq!(send(&app, req("GET", "/api/live", None, "")).await.status(), StatusCode::UNAUTHORIZED);
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn login_session_csrf_and_queue() {
    rt().block_on(async {
        let d = tmp("flow");
        let app = test_app(&d, true);
        // not logged in: redirect to /login
        let r = send(&app, req("GET", "/wifi", None, "")).await;
        assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/login".to_string()));
        // wrong password
        let r = send(&app, req("POST", "/login", None, "password=nope")).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        // right password: cookie with the right attributes
        let r = send(&app, req("POST", "/login", None, "password=the+admin+password")).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        let sc = r.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        assert!(sc.contains("HttpOnly") && sc.contains("SameSite=Strict"));
        let token = sc.split(';').next().unwrap().trim_start_matches(&format!("{COOKIE}=")).to_string();
        let page = body_text(send(&app, req("GET", "/wifi", Some(&token), "")).await).await;
        let csrf = csrf_of(&page);
        // POST without / with a wrong CSRF token is refused
        let r = send(&app, req("POST", "/wifi/ssid", Some(&token), "ssid=home")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = send(&app, req("POST", "/wifi/ssid", Some(&token), &format!("ssid=home&csrf={}", "0".repeat(64)))).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        // invalid value: the page comes back with the error, nothing queued
        let r = send(&app, req("POST", "/wifi/ssid", Some(&token), &format!("ssid=&csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(pending::queued(&app.state_dir).is_empty());
        // valid: queued as a full edited ap.toml
        let r = send(&app, req("POST", "/wifi/ssid", Some(&token), &format!("ssid=home+net&csrf={csrf}"))).await;
        assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/wifi?queued=1".to_string()), "back to the page the change was made on");
        let q = pending::queued(&app.state_dir);
        assert_eq!(q.len(), 1);
        let env: Envelope = serde_json::from_slice(&std::fs::read(app.state_dir.join("pending").join(format!("{}.json", q[0]))).unwrap()).unwrap();
        assert!(matches!(env.request, Request::Config { target: Target::Ap, ref content } if content.contains("ssid = \"home net\"")));
        // the toast after the redirect
        let (_, w) = get(&app, "/wifi?queued=1", Some(&token)).await;
        assert!(w.contains("<div class=\"toast\" role=\"status\">") && w.contains("Change queued."), "{w}");
        let (_, ch) = get(&app, "/changes", Some(&token)).await;
        assert!(ch.contains("1 change waiting"), "{ch}");
        // a port forward outside the LAN is refused
        let r = send(&app, req("POST", "/firewall/forward-add", Some(&token), &format!("name=web2&proto=tcp&src_dport=8080&dest_ip=8.8.8.8&dest_port=80&csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        // logout ends the session
        let r = send(&app, req("POST", "/logout", Some(&token), &format!("csrf={csrf}"))).await;
        assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/login".to_string()));
        let r = send(&app, req("GET", "/", Some(&token), "")).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        std::fs::remove_dir_all(&d).unwrap();
    });
}

/// Every form: valid input queues (or does) it and redirects, invalid input comes back as the page
/// with a 400 and the error, a bad CSRF token is a 403, no session a redirect to /login.
/// Device policies in the fixture: a block list, a profile, a binding, a reservation, a route,
/// and routerd leases (the test client 10.42.0.9 is 02:00:00:00:00:99).
fn policy_fixture(app: &App) {
    let fw = std::fs::read_to_string(&app.cfg.files.firewall).unwrap();
    std::fs::write(
        &app.cfg.files.firewall,
        format!("{fw}[access]\nenabled = true\nmode = \"block\"\nblock = [\"02:00:00:00:00:b1\"]\nallow = [\"02:00:00:00:00:99\"]\n[[profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:10\"]\n[[ipmac]]\nip = \"10.42.0.70\"\nmac = \"02:00:00:00:00:70\"\n[server]\nenabled = false\nhosts = [\"10.55.0.0/24\"]\nallow = [\"02:00:00:00:00:e1\"]\n[berserk]\nuntil = 1000\n"),
    )
    .unwrap();
    let rd = std::fs::read_to_string(&app.cfg.files.routerd).unwrap();
    std::fs::write(&app.cfg.files.ap, "country = \"IN\"\nssid = \"ardn5\"\n[guest]\nenabled = true\nssid = \"ardn5-guest\"\n[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"sat\"]\noff = \"01:00\"\non = \"07:00\"\n").unwrap();
    std::fs::write(&app.cfg.files.led, "# ledd\nbrightness = 7\nsocket = \"/var/run/arduino-router.sock\"\n").unwrap();
    // [[dns.host]] as on the live router since 2026-12-16 (server.lan): page edits keep it
    std::fs::write(&app.cfg.files.routerd, format!("{rd}[[dhcp.static]]\nmac = \"02:00:00:00:00:d1\"\nip = \"10.42.0.40\"\n[[route]]\ndest = \"192.168.60.0/24\"\ngateway = \"10.42.0.20\"\n[[dns.host]]\nname = \"server\"\nip = \"10.55.0.1\"\n")).unwrap();
    std::fs::write(
        &app.cfg.status.routerd,
        format!(r#"{{"version":1,"updated":{},"leases":[{{"lan":"lan","ip":"10.42.0.9","mac":"02:00:00:00:00:99","hostname":"admin-laptop","expires_in":3000}},{{"lan":"lan","ip":"10.42.0.105","mac":"02:00:00:00:00:a5","hostname":"phone","expires_in":3000}}]}}"#, now_unix()),
    )
    .unwrap();
}

#[test]
fn every_form_post_valid_invalid_bad_csrf_and_logged_out() {
    rt().block_on(async {
        let d = tmp("forms");
        let app = test_app(&d, true);
        with_status(&app);
        std::fs::write(&app.cfg.files.wand, "[[wan]]\nname = \"server\"\ninterface = \"usb0\"\n[[wan]]\nname = \"ethernet\"\ninterface = \"enx*\"\n").unwrap();
        policy_fixture(&app);
        let (tok, csrf) = login(&app);
        // (route, valid body, where it goes, invalid body or "" when no input is invalid)
        let cases: &[(&str, &str, &str, &str)] = &[
            ("/clients/block", "mac=02:00:00:00:00:a1", "/clients?queued=1", "mac=ff:ff:ff:ff:ff:ff"),
            ("/clients/unblock", "mac=02:00:00:00:00:b1", "/clients?queued=1", "mac=02:00:00:00:00:c9"),
            ("/clients/server-allow", "mac=02:00:00:00:00:a7", "/clients?queued=1", "mac=ff:ff:ff:ff:ff:ff"),
            ("/clients/server-remove", "mac=02:00:00:00:00:e1", "/clients?queued=1", "mac=02:00:00:00:00:e9"),
            ("/access/add", "list=block&mac=02:00:00:00:00:a2", "/access?queued=1", "list=block&mac="),
            ("/access/remove", "list=block&mac=02:00:00:00:00:b1", "/access?queued=1", "list=block&mac=02:00:00:00:00:c9"),
            ("/access/mode", "mode=off", "/access?queued=1", "mode=sideways"),
            ("/parental/add", "name=teens", "/parental/profile?name=teens&queued=1", "name=bad+name"),
            ("/parental/remove", "name=kids", "/parental?queued=1", "name=nobody"),
            ("/parental/device", "name=kids&op=add&device=02:00:00:00:00:a3", "/parental/profile?name=kids&queued=1", "name=kids&op=add&mac="),
            ("/parental/schedule", "name=kids&count=2&w0_mon=1&w0_tue=1&w0_from=07:00&w0_to=21:00", "/parental/profile?name=kids&queued=1", "name=kids&count=1&w0_mon=1&w0_from=07:00&w0_to=07:00"),
            ("/parental/pause", "name=kids&action=1h", "/parental/profile?name=kids&queued=1", "name=kids&action=forever"),
            ("/parental/filter", "name=kids&cat_adult=1&safesearch=1&block=tiktok.com", "/parental/profile?name=kids&queued=1", "name=kids&block=%3Cx%3E"),
            ("/ipmac/add", "ip=10.42.0.71&mac=02:00:00:00:00:a4", "/ipmac?queued=1", "ip=10.99.0.1&mac=02:00:00:00:00:a4"),
            ("/ipmac/remove", "ip=10.42.0.70", "/ipmac?queued=1", "ip=10.42.0.99"),
            ("/ipmac/import", "", "/ipmac?queued=1", ""),
            ("/dmz/save", "enabled=1&host=10.42.0.60", "/dmz?queued=1", "enabled=1&host=10.43.0.60"),
            ("/server-access/mode", "enabled=1", "/server-access?queued=1", "enabled=0"),
            ("/server-access/add", "device=02:00:00:00:00:a6", "/server-access?queued=1", "mac=02:00:00:00:00:e1"),
            ("/server-access/remove", "mac=02:00:00:00:00:e1", "/server-access?queued=1", "mac=02:00:00:00:00:e9"),
            ("/server-access/hosts", "hosts=10.55.0.0%2F24%2C+128.0.88.26", "/server-access?queued=1", "hosts=10.42.0.0%2F16"),
            ("/berserk/start", "", "/berserk?queued=1", ""),
            ("/berserk/stop", "", "/berserk?queued=1", ""),
            ("/reservations/add", "mac=02:00:00:00:00:a5&ip=10.42.0.51&name=tv", "/reservations?queued=1", "mac=02:00:00:00:00:a5&ip=10.42.0.1"),
            ("/reservations/remove", "mac=02:00:00:00:00:d1", "/reservations?queued=1", "mac=02:00:00:00:00:d9"),
            ("/routes/add", "dest=192.168.50.0/24&gateway=10.42.0.20&metric=50", "/routes?queued=1", "dest=0.0.0.0/0&gateway=10.42.0.20"),
            ("/routes/remove", "dest=192.168.60.0/24", "/routes?queued=1", "dest=192.168.70.0/24"),
            ("/wifi-schedule/add", "networks=guest&s_mon=1&s_fri=1&s_from=23:00&s_to=06:00", "/wifi-schedule?queued=1", "networks=guest&s_from=23:00&s_to=06:00"),
            ("/wifi-schedule/remove", "index=0", "/wifi-schedule?queued=1", "index=5"),
            ("/wifi-schedule/guest", "action=start&hours=2", "/wifi-schedule?queued=1", "action=start&hours=99"),
            ("/time/zone", "zone=Asia/Kolkata", "/time?queued=1", "zone=Mars/Base"),
            ("/time/ntp", "servers=pool.ntp.org%0D%0A162.159.200.1", "/time?queued=1", "servers=http://x"),
            ("/admin/password", "current=the+admin+password&new=another+long+pass&new2=another+long+pass", "/admin?queued=1", "current=the+admin+password&new=another+long+pass&new2=different+long+pass"),
            ("/admin/session", "idle_min=60", "/admin?queued=1", "idle_min=1"),
            ("/led/save", "brightness=5&night=1&n_mon=1&n_from=22:00&n_to=07:00&night_brightness=0", "/led?queued=1", "brightness=9&night_brightness=0&n_mon=1&n_from=22:00&n_to=07:00"),
            ("/system/reboot-schedule", "enabled=1&r_sun=1&at=04:00", "/system?queued=1", "enabled=1&at=04:00"),
            ("/firewall/reapply", "", "/firewall?queued=1", ""),
            ("/wifi/ssid", "ssid=home", "/wifi?queued=1", "ssid="),
            ("/wifi/password", "psk=goodpassword1&psk2=goodpassword1", "/wifi?queued=1", "psk=goodpassword1&psk2=other"),
            ("/wifi/guest", "enabled=1&ssid=guests", "/wifi?queued=1", "enabled=1&ssid="),
            ("/wifi/guest-password", "psk=guestpass12&psk2=guestpass12", "/wifi?queued=1", "psk=short&psk2=short"),
            ("/network/wan-move", "name=ethernet&dir=up", "/network?queued=1", "name=ethernet&dir=sideways"),
            ("/network/wan-enable", "name=server&enabled=0", "/network?queued=1", "name=%3Cx%3E&enabled=0"),
            ("/network/dns", "upstreams=1.1.1.1+9.9.9.9", "/network?queued=1", "upstreams=evil.example.com"),
            ("/firewall/ssh", "enabled=0", "/firewall?queued=1", ""),
            ("/firewall/forward-add", "name=web2&proto=tcp&src_dport=8443&dest_ip=10.42.0.50&dest_port=443", "/firewall?queued=1", "name=web2&proto=icmp&src_dport=1&dest_ip=10.42.0.50&dest_port=1"),
            ("/firewall/forward-del", "name=web", "/firewall?queued=1", "name=nope"),
            ("/firewall/confirm", "", "/firewall?queued=1", ""),
            ("/dns/adblock", "lan=1&guest=1", "/dns?queued=1", "lan=1"),
            ("/dns/lists", "allow=good.example.com&deny=ads.example.net", "/dns?queued=1", "deny=%3Cscript%3E"),
            ("/system/reboot", "confirm=yes", "/system?queued=1", "confirm=no"),
            ("/system/poweroff", "confirm=shut+down", "/system?queued=1", "confirm=yes"),
            ("/telegram/allow", "chat_id=7770007", "/telegram?queued=1", "chat_id=5550001"),
            ("/telegram/add", "chat_id=-1001234567890", "/telegram?queued=1", "chat_id=0"),
            ("/telegram/remove", "chat_id=-1009", "/telegram?queued=1", "chat_id=5550001"),
            ("/telegram/ignore", "chat_id=7770007", "/telegram?ignored=1", "chat_id=seven"),
            ("/telegram/alerts", "chat_id=-1009", "/telegram?queued=1", "chat_id=7770007"),
            ("/theme", "theme=dark&next=/wifi", "/wifi", "theme=pink"),
            ("/ui/demo", "t=x", "/ui?saved=1", ""),
            ("/wifi/band", "band=2.4", "/wifi?queued=1", "band=6"),
            ("/sqm/save", "enabled=1&down=50&up=20.5", "/sqm?queued=1", "enabled=1&down=fast&up=1"),
            ("/upnp/switch", "enabled=1", "/upnp?queued=1", "enabled=maybe"),
        ];
        let mut queued = 0;
        for (route, valid, to, invalid) in cases {
            let sep = if valid.is_empty() { "" } else { "&" };
            let r = send(&app, req("POST", route, Some(&tok), &format!("{valid}{sep}csrf={csrf}"))).await;
            let code = r.status();
            let loc = location(&r);
            assert_eq!((code, loc.as_str()), (StatusCode::SEE_OTHER, *to), "{route} valid: {}", body_text(r).await);
            if to.contains("queued") {
                queued += 1;
                assert_eq!(pending::queued(&app.state_dir).len(), queued, "{route}");
            }
            if !invalid.is_empty() {
                let r = send(&app, req("POST", route, Some(&tok), &format!("{invalid}&csrf={csrf}"))).await;
                assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{route} invalid");
                let body = body_text(r).await;
                if *route != "/theme" {
                    // the page again, with the error
                    assert!(body.contains("<div class=\"note n-err\" role=\"status\">") && body.contains(html::FOOTER), "{route}: {body}");
                }
            }
            let r = send(&app, req("POST", route, Some(&tok), &format!("{valid}{sep}csrf={}", "f".repeat(64)))).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{route} bad csrf");
            let r = send(&app, req("POST", route, Some(&tok), valid)).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{route} no csrf");
            let r = send(&app, req("POST", route, None, &format!("{valid}{sep}csrf={csrf}"))).await;
            assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/login".to_string()), "{route} logged out");
            assert_eq!(pending::queued(&app.state_dir).len(), queued, "{route}: nothing more queued by the refused posts");
        }
        // logout last (it ends the session)
        let r = send(&app, req("POST", "/logout", Some(&tok), &format!("csrf={}", "f".repeat(64)))).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = send(&app, req("POST", "/logout", Some(&tok), &format!("csrf={csrf}"))).await;
        assert_eq!(location(&r), "/login");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn telegram_access_flow() {
    rt().block_on(async {
        let d = tmp("telegram");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let (code, p) = get(&app, "/telegram", t).await;
        assert_eq!(code, StatusCode::OK);
        // the stranger asks, Pavan is allowed (and gets the alerts), -1009 is allowed without a name
        assert!(p.contains("<b>Telegram bot @OSSCRTBot</b><small>polling, connected</small>"), "{p}");
        assert!(p.contains("Asking for access (1)") && p.contains("<b>Stranger</b><small>@stranger_1 · private chat · id 7770007 · asked 2 times"), "{p}");
        assert!(p.contains("Allowed chats (2)") && p.contains("<b>Pavan</b>") && p.contains("<b>Chat -1009</b>"), "{p}");
        assert!(p.contains("temperature alerts</span><button class=\"btn btn-g btn-sm\" disabled"), "the alerts chat cannot be removed: {p}");
        assert!(p.contains("id=\"sheet-rmn1009\"") && p.contains("href=\"#sheet-rmn1009\""), "remove goes through a confirmation sheet");
        assert!(p.contains("<option value=\"5550001\" selected>Pavan (5550001)</option><option value=\"-1009\">Chat -1009 (-1009)</option>"), "{p}");
        // Allow: queued as the intent; botd.toml itself is not touched by rweb
        let before = std::fs::read_to_string(&app.cfg.files.botd).unwrap();
        let r = send(&app, req("POST", "/telegram/allow", t, &format!("chat_id=7770007&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/telegram?queued=1");
        assert_eq!(std::fs::read_to_string(&app.cfg.files.botd).unwrap(), before);
        let q = pending::queued(&app.state_dir);
        let env: Envelope = serde_json::from_slice(&std::fs::read(app.state_dir.join("pending").join(format!("{}.json", q[0]))).unwrap()).unwrap();
        assert_eq!(env.request, Request::TelegramChat { op: ChatOp::Allow, chat_id: 7770007 });
        assert_eq!(env.summary, "Telegram: chat 7770007 allowed");
        let (_, p) = get(&app, "/telegram?queued=1", t).await;
        assert!(p.contains("<div class=\"toast\" role=\"status\">") && p.contains("Change queued."), "{p}");
        // errors come back on the page
        for (route, body, msg) in [
            ("/telegram/add", "chat_id=12a", "is not a chat id"),
            ("/telegram/add", "chat_id=5550001", "already allowed"),
            ("/telegram/remove", "chat_id=5550001", "gets the temperature alerts"),
            ("/telegram/remove", "chat_id=42", "not in the allowed list"),
            ("/telegram/alerts", "chat_id=5550001", "already gets the temperature alerts"),
            ("/telegram/alerts", "chat_id=42", "not an allowed chat"),
        ] {
            let r = send(&app, req("POST", route, t, &format!("{body}&csrf={csrf}"))).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{route} {body}");
            let page = body_text(r).await;
            assert!(page.contains(msg), "{route} {body}: {page}");
        }
        // Ignore: only hides it here, in rweb's state directory (0600)
        let r = send(&app, req("POST", "/telegram/ignore", t, &format!("chat_id=7770007&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/telegram?ignored=1");
        let (_, p) = get(&app, "/telegram?ignored=1", t).await;
        assert!(p.contains("Asking for access (0)") && p.contains("No one is waiting") && p.contains("Request hidden."), "{p}");
        assert!(telegram::load_ignored(&app.state_dir).ignored.contains_key(&7770007));
        // alerts to the group
        let r = send(&app, req("POST", "/telegram/alerts", t, &format!("chat_id=-1009&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/telegram?queued=1");
        // without [telegram] the page says so and offers no edits; the API to add refuses
        std::fs::write(&app.cfg.files.botd, "mac_bytes_shown = 3\n").unwrap();
        let (_, p) = get(&app, "/telegram", t).await;
        assert!(p.contains("no [telegram] table") && !p.contains("action=\"/telegram/add\"") && !p.contains("action=\"/telegram/allow\""), "{p}");
        let r = send(&app, req("POST", "/telegram/add", t, &format!("chat_id=7&csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        // botd not running, configs missing: still a page
        std::fs::remove_file(&app.cfg.files.botd).unwrap();
        std::fs::remove_file(&app.cfg.files.alertd).unwrap();
        std::fs::remove_file(&app.cfg.status.botd).unwrap();
        let (code, p) = get(&app, "/telegram", t).await;
        assert!(code == StatusCode::OK && p.contains("botd is not running") && p.contains("botd is not installed") && p.contains("alertd is not installed"), "{p}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn theme_cookie_and_api_live() {
    rt().block_on(async {
        let d = tmp("theme");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, csrf) = login(&app);
        // the no-script path: a cookie, back to the page given (local paths only)
        let r = send(&app, req("POST", "/theme", Some(&tok), &format!("theme=dark&next=%2Fstats%3Frange%3D24h&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/stats?range=24h");
        let sc = r.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        assert_eq!(sc, "rweb_theme=dark; Path=/; Max-Age=31536000; SameSite=Strict");
        for evil in ["https://evil.example/", "//evil.example", "/\\evil", "/x\"><script>", "javascript:alert(1)"] {
            assert_eq!(safe_next(evil), "/", "{evil}");
        }
        // pages follow the cookie (logged in or not)
        let mut r = req("GET", "/wifi", Some(&tok), "");
        r.headers_mut().insert(header::COOKIE, HeaderValue::from_str(&format!("{COOKIE}={tok}; rweb_theme=dark")).unwrap());
        let p = body_text(send(&app, r).await).await;
        assert!(p.starts_with("<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"dark\">") && p.contains("<meta name=\"color-scheme\" content=\"dark\">"));
        let mut r = req("GET", "/login", None, "");
        r.headers_mut().insert(header::COOKIE, HeaderValue::from_static("rweb_theme=light"));
        assert!(body_text(send(&app, r).await).await.contains("data-theme=\"light\""));
        let mut r = req("GET", "/login", None, "");
        r.headers_mut().insert(header::COOKIE, HeaderValue::from_static("rweb_theme=\"><x"));
        assert!(body_text(send(&app, r).await).await.contains("<html lang=\"en\"><head>"), "a bad cookie is the default");
        // /api/live: the session, JSON, not cached
        let r = send(&app, req("GET", "/api/live", None, "")).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(r.headers().get(header::CONTENT_TYPE).unwrap(), "application/json");
        let r = send(&app, req("GET", "/api/live", Some(&tok), "")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(r.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff");
        let j: serde_json::Value = serde_json::from_str(&body_text(r).await).unwrap();
        assert_eq!(j["devices"], "1");
        assert_eq!(j["temp"], "43.4 °C");
        for k in ["down", "up", "devices_d", "temp_d", "cpu", "mem", "uptime", "load", "state", "how"] {
            assert!(j[k].is_string(), "{k}");
        }
        // the overview asks for it (data-live) and has the elements it updates
        let (_, ov) = get(&app, "/", Some(&tok)).await;
        assert!(ov.contains("<body class=\"in\" data-live=\"1\">") && ov.contains("data-live-k=\"down\"") && ov.contains("data-live-r=\"cpu_p\""), "{ov}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn stats_page_logged_in_with_charts_under_the_strict_csp() {
    rt().block_on(async {
        let d = tmp("stats");
        let (proc_root, sys_root) = (d.join("proc"), d.join("sys"));
        std::fs::create_dir_all(&proc_root).unwrap();
        std::fs::write(proc_root.join("stat"), crate::sample::tests::PROC_STAT).unwrap();
        std::fs::write(proc_root.join("meminfo"), crate::sample::tests::MEMINFO).unwrap();
        let none = d.join("none.json");
        let status = crate::config::StatusPaths {
            routerd: none.clone(),
            apd: none.clone(),
            wand: none.clone(),
            wgd: none.clone(),
            alertd: none.clone(),
            botd: none.clone(),
            sqmd: none.clone(),
            upnpd: none.clone(),
            ledd: none.clone(),
            ddnsd: none,
            proc_root,
            sys_root: sys_root.clone(),
            localtime: d.join("localtime"),
            zoneinfo: d.join("zoneinfo"),
        };
        let cfg = Config { status, ..Config::default() };
        let app = Arc::new(App::new(cfg, d.join("state"), Some("$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaA".into())));
        // two samples of the fixture tree, usb0 (the uplink) and wlan0 moving 125 kB in 5 s
        let now = now_unix();
        crate::sample::tests::fake_iface(&sys_root, "wlan0", 3, 1000, 2000);
        crate::sample::tests::fake_iface(&sys_root, "usb0", 2, 1000, 2000);
        app.stats().tick(&sample::collect(&app.cfg.status), 0.0, now - 5);
        crate::sample::tests::fake_iface(&sys_root, "wlan0", 3, 1000, 127_000);
        crate::sample::tests::fake_iface(&sys_root, "usb0", 2, 126_000, 2000);
        app.stats().tick(&sample::collect(&app.cfg.status), 5.0, now);
        // login required
        let r = send(&app, req("GET", "/stats", None, "")).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        let (token, _) = login(&app);
        for uri in ["/stats", "/stats?range=10m", "/stats?range=24h", "/stats?range=30d", "/stats?range=%3Cscript%3E"] {
            let r = send(&app, req("GET", uri, Some(&token), "")).await;
            assert_eq!(r.status(), StatusCode::OK, "{uri}");
            let csp = r.headers().get(header::CONTENT_SECURITY_POLICY).unwrap().to_str().unwrap().to_string();
            assert!(csp.contains("default-src 'none'") && !csp.contains("unsafe-inline"), "{csp}");
            let body = body_text(r).await;
            assert!(body.contains("<svg class=\"chart\"") && body.contains("</svg>"), "{uri}");
            assert!(!body.contains("style=") && !body.contains("<script>") && !body.contains("%3C"), "{uri}");
            assert!(body.contains("data-tx-bps=\"200000\""), "{uri}: wlan0 sent 125 kB in 5 s");
            assert!(body.contains("href=\"/stats\" class=\"on\""), "{uri}: nav");
        }
        // the overview: the uplink's rate now, its sparkline, the hero
        let body = body_text(send(&app, req("GET", "/", Some(&token), "")).await).await;
        assert!(body.contains("<span>Temperature</span>") && body.contains("<span>Wi-Fi clients</span>") && body.contains("href=\"/stats\""), "{body}");
        assert!(body.contains("data-live-k=\"down\">200 kbit/s</b><small class=\"td\" data-live-k=\"down_d\">usb0</small>"), "{body}");
        assert!(body.contains("<svg class=\"spark\""), "sparkline box");
        assert!(body.contains("via usb0 (NetworkManager)"), "{body}");
        // saved atomically into the state directory, and loadable again
        pending::ensure_dirs(&app.state_dir).unwrap();
        app.save_stats();
        assert_eq!(app.stats_file, d.join("state/stats.json"));
        let (back, msg) = stats::load_file(&app.stats_file, app.cfg.stats.interval_s);
        assert!(msg.is_none(), "{msg:?}");
        assert_eq!(back.series(Range::Recent, "wlan0.tx").last().map(|p| p.1), Some(200_000.0));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

fn gunzip(b: &[u8]) -> Vec<u8> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(b).read_to_end(&mut out).unwrap();
    out
}

#[test]
fn assets_are_public_cached_and_gzipped() {
    rt().block_on(async {
        let d = tmp("assets");
        let app = test_app(&d, true);
        let v = html::ASSET_V;
        let css = format!("/style.css?v={v}");
        let js = format!("/app.js?v={v}");
        let font = format!("/font/geist-mono.woff2?v={}", html::FONT_V);
        type Case<'a> = (&'a str, &'a str, &'a [u8], Option<&'a [u8]>);
        let cases: [Case; 5] = [
            ("/logo.png", "image/png", html::LOGO, None),
            ("/favicon.png", "image/png", html::FAVICON, None),
            (&css, "text/css; charset=utf-8", html::CSS.as_bytes(), Some(html::CSS_GZ)),
            (&js, "text/javascript; charset=utf-8", html::JS.as_bytes(), Some(html::JS_GZ)),
            (&font, "font/woff2", html::FONT, None),
        ];
        for (uri, ctype, bytes, gz) in cases {
            for accept in [None, Some("gzip, deflate, br"), Some("gzip;q=0, br"), Some("identity")] {
                // no session cookie: the login page needs them
                let mut r = req("GET", uri, None, "");
                if let Some(a) = accept {
                    r.headers_mut().insert(header::ACCEPT_ENCODING, HeaderValue::from_static(a));
                }
                let r = send(&app, r).await;
                assert_eq!(r.status(), StatusCode::OK, "{uri}");
                let h = r.headers().clone();
                assert_eq!(h.get(header::CONTENT_TYPE).unwrap(), ctype, "{uri}");
                assert_eq!(h.get(header::CACHE_CONTROL).unwrap(), "public, max-age=31536000, immutable", "{uri}");
                assert_eq!(h.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff", "{uri}");
                assert_eq!(h.get(header::CONTENT_SECURITY_POLICY).unwrap(), CSP, "{uri}");
                let b = axum::body::to_bytes(r.into_body(), 1 << 22).await.unwrap();
                let gzipped = gz.is_some() && accept == Some("gzip, deflate, br");
                assert_eq!(h.get(header::CONTENT_ENCODING).is_some(), gzipped, "{uri} {accept:?}");
                assert_eq!(h.get(header::VARY).is_some(), gz.is_some(), "{uri}");
                // the .gz made at build time is exactly the file
                let body = if gzipped { gunzip(&b) } else { b.to_vec() };
                assert_eq!(&body[..], bytes, "{uri} {accept:?}");
            }
        }
        assert!(html::CSS_GZ.len() * 3 < html::CSS.len(), "gzip pays off: {} -> {}", html::CSS.len(), html::CSS_GZ.len());
        // licences ship with the source
        for f in ["assets/fonts/OFL.txt", "assets/icons/LICENSE"] {
            let t = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(f)).unwrap();
            assert!(t.contains("SIL OPEN FONT LICENSE") || t.contains("ISC License"), "{f}");
        }
        // the Host guard still applies; pages themselves stay uncached
        let mut bad = req("GET", "/logo.png", None, "");
        bad.headers_mut().insert(header::HOST, HeaderValue::from_static("attacker.example"));
        assert_eq!(send(&app, bad).await.status(), StatusCode::MISDIRECTED_REQUEST);
        let r = send(&app, req("GET", "/login", None, "")).await;
        assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        // no inline script anywhere in the script file's world: CSP has no hashes or nonces
        assert!(!CSP.contains("nonce") && !CSP.contains("sha256"));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

const FOOTER: &str = "Managed by Pavan Gowda S K, Mithun Gowda B.";

/// Logo, title, hostname and the footer on the first-run, login and logged-in pages.
fn branded(page: &str) -> bool {
    page.contains(&format!("<p>{FOOTER}</p>"))
        && page.contains("<p class=\"club\">OpenSource Students Club DBIT</p>")
        && page.contains(&format!("<img src=\"/logo.png?v={}\"", html::ASSET_V))
        && page.contains(&format!("<link rel=\"icon\" type=\"image/png\" href=\"/favicon.png?v={}\">", html::ASSET_V))
        && page.contains("<title>")
        && page.contains(">OSSC Router<")
        && page.contains("ossc-test")
        && !page.contains("style=")
        && page.matches("<script").count() == 1
        && page.contains(&format!("<script src=\"/app.js?v={}\" defer blocking=\"render\"></script>", html::ASSET_V))
}

/// The Berserk page's states: off, waiting for the Confirm, rolled back, on (from routerd's status).
#[test]
fn berserk_page_states() {
    rt().block_on(async {
        let d = tmp("berserk");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, _) = login(&app);
        let t = Some(tok.as_str());
        let fw = std::fs::read_to_string(&app.cfg.files.firewall).unwrap();
        let (_, p) = get(&app, "/berserk", t).await;
        assert!(p.contains("Go Berserk for 1 hour") && p.contains("Private DNS") && !p.contains("Stop now"), "{p}");
        assert!(p.contains("Open to every device") && p.contains("href=\"/server-access\""), "says when the server is not limited");
        let end = now_unix() + 3000;
        std::fs::write(&app.cfg.files.firewall, format!("{fw}[server]\nenabled = true\nhosts = [\"10.55.0.0/24\"]\nallow = [\"02:00:00:00:00:e1\"]\n[berserk]\nuntil = {end}\n")).unwrap();
        let rec = |deadline: u64| {
            let id = pending::new_id(now_unix());
            let r = pending::ResultRec { version: 1, id: id.clone(), summary: "Berserk mode on".into(), ok: true, message: String::new(), finished: now_unix(), rollback_deadline: Some(deadline) };
            let (_, _, rdir) = pending::dirs(&app.state_dir);
            std::fs::create_dir_all(&rdir).unwrap();
            let f = rdir.join(format!("{id}.json"));
            std::fs::write(&f, serde_json::to_vec(&r).unwrap()).unwrap();
            f
        };
        let f = rec(now_unix() + 100);
        let (_, p) = get(&app, "/berserk", t).await;
        assert!(p.contains("Waiting for your Confirm") && p.contains("Stop now") && !p.contains("Go Berserk") && p.contains("Closed to everyone but 1 device you listed"), "{p}");
        std::fs::remove_file(f).unwrap();
        let f = rec(now_unix() - 5);
        let (_, p) = get(&app, "/berserk", t).await;
        assert!(p.contains("not confirmed in time. Stop now drops it") && p.contains("Go Berserk") && p.contains("Stop now</"), "{p}");
        std::fs::remove_file(f).unwrap();
        std::fs::write(&app.cfg.status.routerd, format!(r#"{{"version":1,"updated":{},"dns":{{"adblock":true,"strict":{{"until":{end},"domains":283000}}}}}}"#, now_unix())).unwrap();
        let (_, p) = get(&app, "/berserk", t).await;
        std::fs::write(&app.cfg.files.firewall, format!("{fw}[berserk]\nuntil = {}\n", now_unix() - 60)).unwrap();
        let old = std::fs::read(&app.cfg.status.routerd).unwrap();
        std::fs::write(&app.cfg.status.routerd, "{}").unwrap();
        let (_, over) = get(&app, "/berserk", t).await;
        assert!(over.contains("the last one ended") && over.contains("Clear the old end") && over.contains("Go Berserk") && !over.contains("Stop now</"), "{over}");
        std::fs::write(&app.cfg.status.routerd, old).unwrap();
        assert!(p.contains("(50 min left)") && p.contains("283000 names") && p.contains("Stop now") && !p.contains("Go Berserk"), "{p}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

const PAGES: [&str; 30] = [
    "/", "/clients", "/stats", "/wifi", "/network", "/firewall", "/dns", "/sqm", "/upnp", "/vpn", "/telegram", "/system", "/diag", "/backup", "/changes", "/more", "/ui", "/stats?range=30d",
    "/reservations", "/routes", "/access", "/parental", "/ipmac", "/dmz", "/berserk", "/wifi-schedule", "/time", "/logs", "/admin", "/led",
];

#[test]
fn brand_footer_nav_and_no_emoji_on_every_page() {
    rt().block_on(async {
        let d = tmp("brand");
        let (code, first) = get(&test_app(&d, false), "/", None).await;
        assert!(code == StatusCode::OK && first.contains("sudo rweb passwd") && branded(&first), "{first}");
        let app = test_app(&d, true);
        with_status(&app);
        let (code, login_page) = get(&app, "/login", None).await;
        assert!(code == StatusCode::OK && branded(&login_page) && !login_page.contains("/logout") && login_page.contains("<body class=\"gate\">"), "{login_page}");
        let r = send(&app, req("POST", "/login", None, "password=wrong")).await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        let wrong = body_text(r).await;
        assert!(branded(&wrong) && wrong.contains("Wrong password."));
        // logged out: every page sends to /login, the assets do not
        for uri in PAGES {
            let r = send(&app, req("GET", uri, None, "")).await;
            assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/login".to_string()), "{uri} logged out");
        }
        let (token, _) = login(&app);
        let mut pages = vec![("/login".to_string(), login_page), ("first-run".to_string(), first)];
        for uri in PAGES {
            let (code, p) = get(&app, uri, Some(&token)).await;
            assert_eq!(code, StatusCode::OK, "{uri}");
            let path = uri.split('?').next().unwrap();
            assert!(branded(&p) && p.contains("action=\"/logout\""), "{uri}: {p}");
            if path != "/more" {
                assert!(p.contains(&format!("href=\"{path}\" class=\"on\"")), "{uri}: nav");
            }
            assert_eq!(p.matches(FOOTER).count(), 1, "{uri}");
            // every icon referenced is in the page's sprite, and only those
            for part in p.split("href=\"#i-").skip(1) {
                let n = part.split('"').next().unwrap();
                assert!(p.contains(&format!("<symbol id=\"i-{n}\"")), "{uri}: icon {n} missing from the sprite");
            }
            pages.push((uri.to_string(), p));
        }
        // no emoji anywhere: pages, stylesheet, script
        for (uri, p) in pages.iter().map(|(u, p)| (u.as_str(), p.as_str())).chain([("style.css", html::CSS), ("app.js", html::JS)]) {
            let bad: Vec<String> = p.chars().filter(|c| html::is_emoji(*c)).map(|c| format!("U+{:04X}", u32::from(c))).collect();
            assert!(bad.is_empty(), "{uri}: emoji {bad:?}");
        }
        // page weight: HTML of each page (the stylesheet is cached; its gzip is reported too)
        let mut sizes: Vec<(String, usize)> = pages.iter().map(|(u, p)| (u.clone(), p.len())).collect();
        sizes.sort_by_key(|s| std::cmp::Reverse(s.1));
        eprintln!("page sizes (HTML bytes): {sizes:?}; style.css {} B ({} B gzipped); app.js {} B ({} B gzipped)", html::CSS.len(), html::CSS_GZ.len(), html::JS.len(), html::JS_GZ.len());
        for (u, n) in &sizes {
            let limit = if u.starts_with("/stats") || u == "/ui" { 60_000 } else { 30_000 };
            assert!(*n < limit, "{u}: {n} bytes");
        }
        // wand not deployed (no wan.toml): a calm note on the Network page, no error box for it
        let (_, net) = get(&app, "/network", Some(&token)).await;
        assert!(net.contains("The WAN is managed by NetworkManager until wand is deployed (checklist step 7)."), "{net}");
        assert!(!net.contains("wan.toml) is not readable"));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn temperature_banner_from_alertd_status_file() {
    rt().block_on(async {
        let d = tmp("alertd");
        let app = test_app(&d, true);
        let (token, _) = login(&app);
        let t = Some(token.as_str());
        let file = app.cfg.status.alertd.clone();
        let now = now_unix();
        let status = |state: &str, updated: u64, telegram: &str| {
            format!(
                r#"{{"version":1,"updated":{updated},"temperature_c":47.2,"zone":"cpuss1-thermal","threshold_c":45.0,"state":"{state}","hot_since":{},"last_alert":{},"telegram":"{telegram}","future_field":{{"x":[1]}}}}"#,
                now - 180,
                now - 120
            )
        };
        let banner = "<p class=\"alert\" role=\"alert\"><svg class=\"i\" aria-hidden=\"true\"><use href=\"#i-thermometer\"/></svg><b>Hot</b> Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago</p>";
        // hot: on every page, the login page included
        std::fs::write(&file, status("hot", now, "ok")).unwrap();
        for uri in ["/", "/wifi", "/stats", "/system", "/telegram"] {
            let (_, p) = get(&app, uri, t).await;
            assert_eq!(p.matches(banner).count(), 1, "{uri}: {p}");
            assert_eq!(p.matches("role=\"alert\"").count(), 1, "{uri}: only the banner is an alert");
        }
        let (_, login_page) = get(&app, "/login", None).await;
        assert!(login_page.contains(banner), "{login_page}");
        let (_, ov) = get(&app, "/", t).await;
        assert!(ov.contains("<div class=\"tile hot\">") && ov.contains(">47.2 °C</b><small class=\"td\" data-live-k=\"temp_d\">hot for 3 min · alert above 45 °C · Telegram ok</small>"), "{ov}");
        // Telegram failing: the banner says so; the error text only on logged-in pages, escaped
        std::fs::write(&file, status("hot", now, "error: <b>401 bad token</b>")).unwrap();
        let (_, login_page) = get(&app, "/login", None).await;
        assert!(login_page.contains("; Telegram alert failed</p>") && !login_page.contains("401"), "{login_page}");
        let (_, sys) = get(&app, "/system", t).await;
        assert!(sys.contains("<dd>error: &lt;b&gt;401 bad token&lt;/b&gt;</dd>") && !sys.contains("<b>401"), "{sys}");
        // ok: no banner; the overview's temperature card shows the reading, threshold and channels
        std::fs::write(&file, status("ok", now, "ok").replace("47.2", "43.4").replace("\"future_field\"", "\"discord\":\"not configured\",\"future_field\"")).unwrap();
        let (_, ov) = get(&app, "/", t).await;
        assert!(!ov.contains("role=\"alert\""));
        assert!(ov.contains("<div class=\"tile\"><span class=\"tl\"><svg class=\"i\" aria-hidden=\"true\"><use href=\"#i-thermometer\"/></svg><span>Temperature</span></span><b class=\"tv\" data-live-k=\"temp\">43.4 °C</b><small class=\"td\" data-live-k=\"temp_d\">alert above 45 °C · Telegram ok · Discord not configured</small>"), "{ov}");
        // stale (alertd stopped while hot), missing, broken: no banner, System says not running
        for (content, state) in [
            (Some(status("hot", now - 120, "ok")), "not running (last update 2 min ago)"),
            (None, "not running (no status file)"),
            (Some("{not json".to_string()), "status file unreadable"),
        ] {
            match &content {
                Some(c) => std::fs::write(&file, c).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            for uri in ["/", "/system", "/login"] {
                let (code, p) = get(&app, uri, if uri == "/login" { None } else { t }).await;
                assert!(code == StatusCode::OK && !p.contains("role=\"alert\"") && !p.contains("n-err\" role=\"status\"><svg class=\"i\" aria-hidden=\"true\"><use href=\"#i-circle-alert\"/></svg><p>alertd"), "{uri} {state}: {p}");
                // said on the System page only
                assert_eq!(p.contains(state), uri == "/system", "{uri} {state}");
            }
            let (_, sys) = get(&app, "/system", t).await;
            assert!(sys.contains(&format!("<b>Temperature alerts (alertd)</b><small>{state}")), "{state}: {sys}");
            let (_, ov) = get(&app, "/", t).await;
            assert!(!ov.contains("Telegram ok") && !ov.contains("alertd"), "{state}: {ov}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn login_rate_limited() {
    rt().block_on(async {
        let d = tmp("rate");
        let app = test_app(&d, true);
        for _ in 0..auth::MAX_FAILS {
            let r = send(&app, req("POST", "/login", None, "password=x")).await;
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        }
        let r = send(&app, req("POST", "/login", None, "password=the+admin+password")).await;
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(body_text(r).await.contains("Too many failed attempts"));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn gzip_negotiation() {
    let h = |v: &'static str| {
        let mut m = HeaderMap::new();
        m.insert(header::ACCEPT_ENCODING, HeaderValue::from_static(v));
        m
    };
    assert!(accepts_gzip(&h("gzip")) && accepts_gzip(&h("br, GZIP;q=0.5")) && accepts_gzip(&h("*")));
    assert!(!accepts_gzip(&h("br")) && !accepts_gzip(&h("gzip;q=0")) && !accepts_gzip(&h("gzip; q=0.0")) && !accepts_gzip(&HeaderMap::new()));
}

// ------------------------------------------------------------------ Wi-Fi band, SQM, UPnP

/// The real filesystem with scripted commands (what `rweb apply` does, minus the programs):
/// `fail` = command-line prefixes that fail, `active` = units that run.
struct Script {
    calls: Vec<String>,
    fail: Vec<String>,
    active: Vec<String>,
}

impl Script {
    fn new() -> Self {
        Script { calls: vec![], fail: vec![], active: vec![] }
    }
}

impl crate::apply::Sys for Script {
    fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String) {
        let line = format!("{} {}", prog.display(), args.join(" "));
        self.calls.push(line.clone());
        if args.first() == Some(&"is-active") {
            return (self.active.iter().any(|u| args.contains(&u.as_str())), String::new());
        }
        let failed = self.fail.iter().any(|f| line.starts_with(f.as_str()));
        (!failed, if failed { "checker: bad value on line 3".into() } else { String::new() })
    }
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
    fn write(&mut self, path: &Path, data: &[u8], mode: u32) -> std::io::Result<()> {
        pending::write_atomic(path, data, mode)
    }
    fn copy(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        crate::apply::RealSys.copy(from, to)
    }
    fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::rename(from, to)
    }
    fn remove(&mut self, path: &Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }
    fn exists(&self, path: &Path) -> bool {
        // the daemons' binaries are "installed" except wgd (wireguard.toml is absent too)
        path.starts_with("/usr/local/bin") && !path.ends_with("wgd") || path.exists()
    }
}

/// `rweb apply` on the app's state directory with these scripted commands.
fn apply_now(app: &App, sys: &mut Script) -> Vec<pending::ResultRec> {
    crate::apply::process_dir(&app.cfg, &app.state_dir, sys, now_unix()).unwrap();
    pending::results(&app.state_dir, 50)
}

#[test]
fn band_sqm_and_upnp_pages_and_their_changes_applied() {
    rt().block_on(async {
        let d = tmp("bands");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        // Wi-Fi: the band choice, 5 GHz preferred by default
        let (_, w) = get(&app, "/wifi", t).await;
        assert!(w.contains("name=\"band\" value=\"5\" checked") && w.contains("name=\"band\" value=\"2.4\">") && w.contains("Running on 5 GHz, channel 36, 20 MHz"), "{w}");
        assert!(w.contains("share one channel") && w.contains("reconnects after a few seconds"), "{w}");
        let r = send(&app, req("POST", "/wifi/band", t, &format!("band=5&csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "5 GHz is already preferred");
        assert!(body_text(r).await.contains("5 GHz is already the preferred band"));
        let r = send(&app, req("POST", "/wifi/band", t, &format!("band=2.4&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/wifi?queued=1");
        let mut sys = Script::new();
        sys.active.push("apd.service".into());
        let res = apply_now(&app, &mut sys);
        assert!(res.iter().all(|r| r.ok), "{res:?}");
        let ap = std::fs::read_to_string(&app.cfg.files.ap).unwrap();
        assert!(ap.contains("bands = [\"2.4\", \"5\"]") && ap.contains("ssid = \"ardn5\""), "{ap}");
        assert!(sys.calls.iter().any(|c| c.ends_with("restart apd.service")), "{:?}", sys.calls);
        let (_, w) = get(&app, "/wifi", t).await;
        assert!(w.contains("name=\"band\" value=\"2.4\" checked"), "{w}");
        // SQM: off, the form, then on with new rates: sqmd checks it, the unit is enabled and started
        let (code, p) = get(&app, "/sqm", t).await;
        assert!(code == StatusCode::OK && p.contains("value=\"76.5\"") && p.contains("action=\"/sqm/save\""), "{p}");
        for (body, msg) in [("enabled=1&down=0&up=0", "nothing would be shaped"), ("enabled=1&down=0.01&up=1", "at least 0.064"), ("down=99999&up=1", "0 to 10000")] {
            let r = send(&app, req("POST", "/sqm/save", t, &format!("{body}&csrf={csrf}"))).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{body}");
            assert!(body_text(r).await.contains(msg), "{body}");
        }
        let r = send(&app, req("POST", "/sqm/save", t, &format!("enabled=1&down=74.2&up=0&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/sqm?queued=1");
        let (_, p) = get(&app, "/sqm?queued=1", t).await;
        assert!(p.contains("Change queued."), "{p}");
        let mut sys = Script::new();
        let res = apply_now(&app, &mut sys);
        let rec = res.iter().find(|r| r.summary == "SQM on: 74.2 Mbit/s down, not shaped up").unwrap();
        assert!(rec.ok, "{rec:?}");
        let sq = std::fs::read_to_string(&app.cfg.files.sqm).unwrap();
        assert!(sq.contains("enabled = true") && sq.contains("download_kbit = 74200") && sq.contains("upload_kbit = 0") && sq.contains("# sqmd") && sq.contains("wan_interfaces"), "{sq}");
        assert!(sys.calls[0].starts_with("/usr/local/bin/sqmd --check-config ") && sys.calls.last().unwrap() == "/usr/bin/systemctl enable --now sqmd.service", "{:?}", sys.calls);
        assert!(!sq.contains("auto"), "an older sqmd would refuse the key: {sq}");
        // the automatic speed: a range that makes no sense, then on; switched off, the range stays
        for (range, msg) in [("down_min=90&down_max=80", "not above the highest"), ("down_min=0&down_max=80", "more than 0"), ("down_min=x&down_max=80", "Lowest download"), ("", "Lowest download")] {
            let r = send(&app, req("POST", "/sqm/save", t, &format!("enabled=1&down=70&up=0&auto=1&{range}&csrf={csrf}"))).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{range}");
            assert!(body_text(r).await.contains(msg), "{range}");
        }
        for (switch, summary, line) in [("&auto=1", "SQM on, automatic: 20 Mbit/s to 250 Mbit/s down, not shaped up", "auto = true"), ("", "SQM on: 70 Mbit/s down, not shaped up", "auto = false")] {
            let r = send(&app, req("POST", "/sqm/save", t, &format!("enabled=1&down=70&up=0{switch}&down_min=20&down_max=250&up_min=1&up_max=2&csrf={csrf}"))).await;
            assert_eq!(location(&r), "/sqm?queued=1");
            let res = apply_now(&app, &mut Script::new());
            let rec = res.iter().find(|r| r.summary == summary).unwrap_or_else(|| panic!("{res:?}"));
            assert!(rec.ok, "{rec:?}");
            let sq = std::fs::read_to_string(&app.cfg.files.sqm).unwrap();
            assert!(sq.contains(line) && sq.contains("download_min_kbit = 20000") && sq.contains("download_max_kbit = 250000") && !sq.contains("upload_min"), "{sq}");
        }
        // running: a rate change reloads it; off: stop and disable
        let r = send(&app, req("POST", "/sqm/save", t, &format!("enabled=1&down=71&up=0&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/sqm?queued=1");
        let mut sys = Script::new();
        sys.active.push("sqmd.service".into());
        apply_now(&app, &mut sys);
        assert_eq!(sys.calls.last().unwrap(), "/usr/bin/systemctl reload sqmd.service");
        let r = send(&app, req("POST", "/sqm/save", t, &format!("down=71&up=0&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/sqm?queued=1");
        let mut sys = Script::new();
        sys.active.push("sqmd.service".into());
        apply_now(&app, &mut sys);
        assert_eq!(sys.calls.last().unwrap(), "/usr/bin/systemctl disable --now sqmd.service");
        // sqmd's status on the page
        std::fs::write(&app.cfg.status.sqmd, format!(r#"{{"version":1,"updated":{},"enabled":true,"state":"active","interface":"usb0","mode":"cake","download_kbit":70000,"upload_kbit":0,"ingress":{{"device":"ifb4wan","qdisc":"cake","kbit":70000,"sent_bytes":5000000,"drops":7,"backlog_bytes":0}},"egress":null}}"#, now_unix())).unwrap();
        let (_, p) = get(&app, "/sqm", t).await;
        assert!(p.contains("Shaping on usb0 with cake") && p.contains("cake on ifb4wan · 5.0 MB sent · 7 dropped") && p.contains("set to 0: not shaped"), "{p}");
        // UPnP: the warning, off; on queues one intent that root applies to both files
        let (_, p) = get(&app, "/upnp", t).await;
        assert!(p.contains("Malware") && p.contains("Turn UPnP on") && p.contains("does not let upnpd") && p.contains("No mappings"), "{p}");
        let r = send(&app, req("POST", "/upnp/switch", t, &format!("enabled=0&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("UPnP is already off"));
        let r = send(&app, req("POST", "/upnp/switch", t, &format!("enabled=1&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/upnp?queued=1");
        let fw_before = std::fs::read_to_string(&app.cfg.files.firewall).unwrap();
        let mut sys = Script::new();
        let res = apply_now(&app, &mut sys);
        let rec = res.iter().find(|r| r.summary == "UPnP on").unwrap();
        assert!(rec.ok && rec.rollback_deadline.is_some(), "{rec:?}");
        let fw = std::fs::read_to_string(&app.cfg.files.firewall).unwrap();
        assert_eq!(fw, format!("{fw_before}\n[upnp]\nenabled = true\n"), "only [upnp] added");
        assert!(std::fs::read_to_string(&app.cfg.files.upnp).unwrap().contains("enabled = true\ninterfaces"));
        let order: Vec<&String> = sys.calls.iter().filter(|c| c.contains("check") || c.contains("systemd-run") || c.contains("enable")).collect();
        assert!(order[0].starts_with("/usr/local/bin/rfw check ") && order[1].starts_with("/usr/bin/systemd-run --scope") && order[2].starts_with("/usr/local/bin/upnpd --check-config ") && order[3] == "/usr/bin/systemctl enable --now upnpd.service", "{order:?}");
        // the UPnP page now shows the pending Confirm and the firewall rule on
        let (_, p) = get(&app, "/upnp", t).await;
        assert!(p.contains("action=\"/firewall/confirm\"") && p.contains("accepts upnpd") && p.contains("Turn UPnP off"), "{p}");
        let (_, c) = get(&app, "/changes", t).await;
        assert!(c.contains("class=\"hold\"") && c.contains("name=\"back\" value=\"/changes\""), "{c}");
        // upnpd's mappings, its descriptions escaped
        std::fs::write(&app.cfg.status.upnpd, format!(r#"{{"version":1,"updated":{},"enabled":true,"state":"running","wan_interface":"usb0","external_ip":"10.55.0.23","upnp":true,"natpmp":true,"pcp":false,"igd_version":1,
            "mappings":[{{"protocol":"UDP","external_port":3074,"internal_ip":"10.42.0.105","internal_port":3074,"description":"<img src=x onerror=alert(1)>Xbox","enabled":true,"expires_in":3500,"source":"upnp"}}],
            "limits":{{"max_mappings":64,"max_per_client":16,"min_lease_s":120,"max_lease_s":3600,"external_ports":"1024-65535","internal_ports":"1024-65535"}},"firewall":"ok"}}"#, now_unix())).unwrap();
        let (_, p) = get(&app, "/upnp", t).await;
        assert!(p.contains("&lt;img src=x onerror=alert(1)&gt;Xbox") && !p.contains("<img src=x") && p.contains("10.42.0.105:3074") && p.contains("at most 64, 16 per device"), "{p}");
        assert!(p.contains("Active mappings (1)") && p.contains("UPnP IGD, NAT-PMP"), "{p}");
        // off: upnpd first, then the firewall
        let r = send(&app, req("POST", "/upnp/switch", t, &format!("enabled=0&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/upnp?queued=1");
        let mut sys = Script::new();
        sys.active.push("upnpd.service".into());
        apply_now(&app, &mut sys);
        let i_up = sys.calls.iter().position(|c| c == "/usr/bin/systemctl disable --now upnpd.service").unwrap();
        let i_fw = sys.calls.iter().position(|c| c.starts_with("/usr/local/bin/rfw check")).unwrap();
        assert!(i_up < i_fw, "{:?}", sys.calls);
        assert!(std::fs::read_to_string(&app.cfg.files.firewall).unwrap().ends_with("[upnp]\nenabled = false\n"));
        // not installed: calm pages, no forms
        std::fs::remove_file(&app.cfg.files.sqm).unwrap();
        std::fs::remove_file(&app.cfg.files.upnp).unwrap();
        let (_, p) = get(&app, "/sqm", t).await;
        assert!(p.contains("SQM is not installed") && !p.contains("action=\"/sqm/save\""));
        let (_, p) = get(&app, "/upnp", t).await;
        assert!(p.contains("UPnP is not installed") && !p.contains("action=\"/upnp/switch\""));
        let r = send(&app, req("POST", "/upnp/switch", t, &format!("enabled=1&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("sudo deploy upnp"));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

// ------------------------------------------------------------------ Diagnostics

/// A stand-in for rweb-diag.socket: reads the request line, answers with `lines`, then END.
fn fake_helper(sock: &Path, lines: &'static [&'static str], verdict: &'static str) -> std::thread::JoinHandle<Vec<String>> {
    let _ = std::fs::remove_file(sock);
    let l = std::os::unix::net::UnixListener::bind(sock).unwrap();
    std::thread::spawn(move || {
        let mut got = Vec::new();
        for c in l.incoming().take(1) {
            use std::io::{BufRead, Write};
            let mut c = c.unwrap();
            let mut r = std::io::BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
            got.push(line);
            for x in lines {
                writeln!(c, "{x}").unwrap();
                std::thread::sleep(Duration::from_millis(30));
            }
            writeln!(c, "\u{1e}{verdict}").unwrap();
        }
        got
    })
}

async fn wait_job(app: &Arc<App>, id: &str) {
    for _ in 0..100 {
        if app.jobs().get(id).is_some_and(|j| j.verdict.is_some()) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("job {id} did not finish");
}

#[test]
fn diagnostics_through_the_helper_socket() {
    rt().block_on(async {
        let d = tmp("diag");
        let app = test_app(&d, true);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let (code, p) = get(&app, "/diag", t).await;
        assert!(code == StatusCode::OK && p.contains("action=\"/diag/run\"") && p.contains("<option value=\"trace\">Traceroute</option>") && p.contains("Check internet"), "{p}");
        // validation: options, shell characters, too long, a check with a host is just a check
        for (host, msg) in [("-c 1000 example.com", "is not a host name"), ("example.com;reboot", "is not a host name"), ("$(id)", "is not a host name"), (&"a".repeat(300), "longer than 253"), ("", "type a host name")] {
            let body = format!("kind=ping&family=auto&host={}&csrf={csrf}", host.replace(' ', "+").replace(';', "%3B").replace('$', "%24").replace('(', "%28").replace(')', "%29"));
            let r = send(&app, req("POST", "/diag/run", t, &body)).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{host}");
            let b = body_text(r).await;
            assert!(b.contains(msg) && b.contains("n-err"), "{host}: {b}");
        }
        for bad in ["kind=rm&family=auto&host=x", "kind=ping&family=5&host=x", "kind=trace&family=6&host=1.1.1.1"] {
            let r = send(&app, req("POST", "/diag/run", t, &format!("{bad}&csrf={csrf}"))).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
        }
        // bad CSRF, no session
        let r = send(&app, req("POST", "/diag/run", t, "kind=ping&family=auto&host=example.com&csrf=00")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = send(&app, req("POST", "/diag/run", None, &format!("kind=ping&family=auto&host=example.com&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/login");
        assert!(app.jobs().recent().is_empty(), "nothing ran");
        // a run: the request line the helper gets, the lines as they come, the result
        let helper = fake_helper(&app.cfg.diag.socket, &["PING 93.184.215.14 (93.184.215.14) 56(84) bytes of data.", "64 bytes from 93.184.215.14: icmp_seq=1 ttl=57 time=12.3 ms", "<b>not markup</b>"], "ok");
        let r = send(&app, req("POST", "/diag/run", t, &format!("kind=ping&family=auto&host=Example.COM&csrf={csrf}"))).await;
        let loc = location(&r);
        assert!(r.status() == StatusCode::SEE_OTHER && loc.starts_with("/diag?job="), "{loc}");
        let id = loc.trim_start_matches("/diag?job=").to_string();
        let (_, running) = get(&app, &loc, t).await;
        assert!(running.contains("data-reload=\"1\"") && running.contains("<noscript><meta http-equiv=\"refresh\" content=\"1\"></noscript>"), "the page reloads while it runs");
        // another run while this one is busy is refused
        let r = send(&app, req("POST", "/diag/run", t, &format!("kind=dns&family=auto&host=example.com&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("still running"));
        wait_job(&app, &id).await;
        assert_eq!(helper.join().unwrap(), ["ping auto example.com\n"]);
        let (_, done) = get(&app, &loc, t).await;
        assert!(done.contains("<pre class=\"out\" tabindex=\"0\">PING 93.184.215.14") && done.contains("time=12.3 ms\n&lt;b&gt;not markup&lt;/b&gt;</pre>"), "{done}");
        assert!(done.contains(">Done</span>") && !done.contains("data-reload") && done.contains("value=\"example.com\""), "{done}");
        // check internet: rows from the OK/WARN/FAIL lines; the helper fails
        let helper = fake_helper(&app.cfg.diag.socket, &["OK   default route: via 10.55.0.1 dev usb0", "WARN gateway: 10.55.0.1 does not answer ping", "FAIL HTTP: cannot connect"], "fail: the internet check failed: HTTP: cannot connect");
        let r = send(&app, req("POST", "/diag/run", t, &format!("kind=check&host=ignored%3Brm&csrf={csrf}"))).await;
        let loc = location(&r);
        let id = loc.trim_start_matches("/diag?job=").to_string();
        wait_job(&app, &id).await;
        assert_eq!(helper.join().unwrap(), ["check auto -\n"], "never the typed host");
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains("<b>default route</b><small>via 10.55.0.1 dev usb0</small>") && p.contains(">Failed</span>") && p.contains("the internet check failed: HTTP: cannot connect"), "{p}");
        assert!(p.contains("Earlier runs") && p.contains("Ping example.com"), "{p}");
        // the helper is not there: the run fails with a clear message
        std::fs::remove_file(&app.cfg.diag.socket).unwrap();
        let r = send(&app, req("POST", "/diag/run", t, &format!("kind=trace&family=4&host=192.0.2.1&csrf={csrf}"))).await;
        let loc = location(&r);
        wait_job(&app, loc.trim_start_matches("/diag?job=")).await;
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains("the diagnostics helper is not available") && p.contains("sudo deploy web"), "{p}");
        let (code, p) = get(&app, "/diag?job=00000000000000ff", t).await;
        assert!(code == StatusCode::BAD_REQUEST && p.contains("That run is gone"), "{p}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

// ------------------------------------------------------------------ Backup and restore

fn upload(cookie: &str, csrf: &str, file: &[u8]) -> HttpRequest<Body> {
    let mut body = format!("--BOUNDARY42\r\nContent-Disposition: form-data; name=\"csrf\"\r\n\r\n{csrf}\r\n--BOUNDARY42\r\nContent-Disposition: form-data; name=\"file\"; filename=\"backup.json\"\r\nContent-Type: application/json\r\n\r\n").into_bytes();
    body.extend_from_slice(file);
    body.extend_from_slice(b"\r\n--BOUNDARY42--\r\n");
    let mut r = HttpRequest::builder()
        .method("POST")
        .uri("/backup/restore")
        .header(header::HOST, "10.42.0.1")
        .header(header::COOKIE, format!("{COOKIE}={cookie}"))
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=BOUNDARY42")
        .body(Body::from(body))
        .unwrap();
    r.extensions_mut().insert(ConnectInfo(SocketAddr::from(([10, 42, 0, 9], 5555))));
    r
}

async fn bytes_of(r: Response) -> Vec<u8> {
    axum::body::to_bytes(r.into_body(), 1 << 22).await.unwrap().to_vec()
}

#[test]
fn backup_downloads_with_and_without_secrets() {
    rt().block_on(async {
        let d = tmp("backup");
        let app = test_app(&d, true);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let (code, p) = get(&app, "/backup", t).await;
        assert!(code == StatusCode::OK && p.contains("action=\"/backup/download\"") && p.contains("enctype=\"multipart/form-data\"") && p.contains("Include passwords and keys"), "{p}");
        assert!(p.contains("ap.toml, routerd.toml, firewall.toml, botd.toml, alertd.toml, sqm.toml, upnp.toml, rweb.toml"), "{p}");
        // plain: an attachment of the readable configs, never a secret
        let r = send(&app, req("POST", "/backup/download", t, &format!("csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::OK);
        let disp = r.headers().get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap().to_string();
        assert!(disp.starts_with("attachment; filename=\"ossc-backup-ossc-test-") && disp.ends_with(".json\"") && !disp.contains("secrets"), "{disp}");
        assert_eq!(r.headers().get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(r.headers().get(header::CONTENT_TYPE).unwrap(), "application/json");
        let b: backup::Bundle = serde_json::from_slice(&bytes_of(r).await).unwrap();
        assert!(!b.secrets && b.host == "ossc-test");
        let names: Vec<&str> = b.files.keys().map(String::as_str).collect();
        assert_eq!(names, ["etc/routerd.toml", "etc/rustino/alertd.toml", "etc/rustino/ap.toml", "etc/rustino/botd.toml", "etc/rustino/firewall.toml", "etc/rustino/rweb.toml", "etc/rustino/sqm.toml", "etc/rustino/upnp.toml"]);
        assert!(!serde_json::to_string(&b).unwrap().contains("lanpassword1"));
        assert_eq!(b.files["etc/rustino/ap.toml"], std::fs::read_to_string(&app.cfg.files.ap).unwrap());
        // with secrets: the password first (wrong: nothing queued)
        let r = send(&app, req("POST", "/backup/download", t, &format!("secrets=1&password=nope&csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(body_text(r).await.contains("wrong admin password"));
        let r = send(&app, req("POST", "/backup/download", t, &format!("secrets=1&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("type the admin password"));
        assert!(pending::queued(&app.state_dir).is_empty());
        let r = send(&app, req("POST", "/backup/download", t, &format!("secrets=1&password=the+admin+password&csrf={csrf}"))).await;
        let loc = location(&r);
        assert!(loc.starts_with("/backup?prepared="), "{loc}");
        let id = loc.trim_start_matches("/backup?prepared=").to_string();
        let q = pending::queued(&app.state_dir);
        assert_eq!(q, std::slice::from_ref(&id));
        let raw = std::fs::read_to_string(app.state_dir.join("pending").join(format!("{id}.json"))).unwrap();
        assert!(raw.contains("\"kind\":\"backup\""));
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains("Preparing the backup") && p.contains("data-reload=\"1\""), "{p}");
        // root: checks the password again, reads the secrets, writes it for rweb's user
        let mut sys = Script::new();
        let res = apply_now(&app, &mut sys);
        assert!(res[0].ok, "{}", res[0].message);
        let made = pending::backups_dir(&app.state_dir).join(format!("{id}.json"));
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&made).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains("is ready") && p.contains("action=\"/backup/fetch\"") && !p.contains("data-reload"), "{p}");
        let r = send(&app, req("POST", "/backup/fetch", t, &format!("id={id}&csrf={csrf}"))).await;
        assert!(r.headers().get(header::CONTENT_DISPOSITION).unwrap().to_str().unwrap().contains("-with-secrets.json"));
        let b: backup::Bundle = serde_json::from_slice(&bytes_of(r).await).unwrap();
        assert!(b.secrets);
        assert_eq!(b.files["etc/rustino/ap.psk"], "lanpassword1");
        assert!(b.files.contains_key("etc/rustino/wg.key") && b.files.contains_key("etc/rustino/wg-psk-phone") && b.files.contains_key("etc/rustino/rweb.passwd"));
        assert!(!made.exists(), "downloaded once, then deleted");
        let r = send(&app, req("POST", "/backup/fetch", t, &format!("id={id}&csrf={csrf}"))).await;
        assert!(body_text(r).await.contains("downloaded already"));
        let r = send(&app, req("POST", "/backup/fetch", t, &format!("id=../../x&csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        // a wrong password reaching root (a bypassed page): refused there too, nothing written
        let id2 = enqueue(&app, "x".into(), Request::Backup { password: "guess".into() }).unwrap();
        let res = apply_now(&app, &mut Script::new());
        let r2 = res.iter().find(|r| r.id == id2).unwrap();
        assert!(!r2.ok && r2.message.contains("wrong admin password"));
        assert!(!pending::backups_dir(&app.state_dir).join(format!("{id2}.json")).exists());
        // the forms refuse bad tokens and logged-out posts
        for route in ["/backup/download", "/backup/fetch", "/backup/restore-apply"] {
            let r = send(&app, req("POST", route, t, "csrf=ff")).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{route}");
            let r = send(&app, req("POST", route, None, &format!("csrf={csrf}"))).await;
            assert_eq!(location(&r), "/login", "{route}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    });
}

fn bundle_of(files: &[(&str, &str)]) -> Vec<u8> {
    backup::Bundle::new("old-router", 1_797_000_000, false, files.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()).to_json()
}

#[test]
fn restore_checked_by_root_then_installed_all_or_nothing() {
    rt().block_on(async {
        let d = tmp("restore");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let ap_before = std::fs::read_to_string(&app.cfg.files.ap).unwrap();
        let bundle = bundle_of(&[
            ("etc/rustino/ap.toml", "country = \"IN\"\nssid = \"restored\"\n[guest]\nenabled = true\nssid = \"guests\"\n"),
            ("etc/rustino/sqm.toml", "enabled = true\ndownload_kbit = 50000\nupload_kbit = 20000\n"),
            ("etc/rustino/rweb.toml", "listen = \"0.0.0.0:80\"\n"),
            ("etc/rustino/wireguard.toml", "address = \"10.44.0.1/24\"\n"),
            ("etc/rustino/ap-guest.psk", "guestpass123\n"),
            ("etc/rustino/alertd.toml", "# alertd\nchat_id = 5550001\n"),
        ]);
        // the upload: CSRF from the form field, staged 0600, checked by root (queued)
        let r = send(&app, upload(&tok, "f00", &bundle)).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = send(&app, upload("not-a-session", &csrf, &bundle)).await;
        assert_eq!(location(&r), "/login");
        let r = send(&app, upload(&tok, &csrf, &bundle)).await;
        let loc = location(&r);
        assert!(loc.starts_with("/backup/restore?id="), "{loc}");
        let id = loc.trim_start_matches("/backup/restore?id=").to_string();
        let staged = pending::restore_dir(&app.state_dir).join(format!("{id}.json"));
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains("Backup from old-router, 2026-12-11 14:40 UTC") && p.contains("Checking every file") && p.contains("data-reload=\"1\""), "{p}");
        assert!(p.contains("<b>etc/rustino/ap.toml</b><small>Wi-Fi (apd) · 4 lines added, 1 removed</small>") && p.contains("<li><b>ssid</b> changed</li>") && p.contains("<li><b>guest.enabled</b> added</li>"), "{p}");
        assert!(p.contains("<b>etc/rustino/rweb.toml</b><small>not restored from the web page") && p.contains("VPN (wgd) is not installed here"), "{p}");
        assert!(p.contains("<b>etc/rustino/ap-guest.psk</b><small>Wi-Fi password · ") && p.contains(">Unchanged</span>"), "{p}");
        assert!(!p.contains("action=\"/backup/restore-apply\""), "no restore before the check");
        let r = send(&app, req("POST", "/backup/restore-apply", t, &format!("id={id}&password=the+admin+password&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("has not passed its check"));
        // root checks every changed file in a temporary directory: nothing installed yet
        let mut sys = Script::new();
        let res = apply_now(&app, &mut sys);
        let chk = res.iter().find(|r| r.id == id).unwrap();
        assert!(chk.ok && chk.summary.starts_with("Backup check: 6 files from old-router"), "{chk:?}");
        assert!(chk.message.contains("etc/rustino/ap.toml: Wi-Fi (apd) accepts it") && chk.message.contains("etc/rustino/rweb.toml: not restored"), "{}", chk.message);
        let checked: Vec<&String> = sys.calls.iter().filter(|c| c.contains("--check-config")).collect();
        assert_eq!(checked.len(), 2, "ap.toml and sqm.toml (alertd.toml is unchanged): {checked:?}");
        assert!(checked.iter().all(|c| c.contains("/rweb-restore-")), "{checked:?}");
        assert_eq!(std::fs::read_to_string(&app.cfg.files.ap).unwrap(), ap_before, "a check changes nothing");
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains("Every file passed its check") && p.contains("Restore 3 files") && p.contains("action=\"/backup/restore-apply\""), "{p}");
        // the password, on the page and again by root
        let r = send(&app, req("POST", "/backup/restore-apply", t, &format!("id={id}&password=wrong&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("wrong admin password"));
        let r = send(&app, req("POST", "/backup/restore-apply", t, &format!("id={id}&password=the+admin+password&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/changes?queued=1");
        let queued_raw = std::fs::read_dir(app.state_dir.join("pending")).unwrap().flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect::<String>();
        assert!(queued_raw.contains("\"kind\":\"restore\"") && queued_raw.contains(&id));
        let mut sys = Script::new();
        sys.active = vec!["apd.service".into()];
        let res = apply_now(&app, &mut sys);
        let done = res.iter().find(|r| r.summary.starts_with("Restore of the backup")).unwrap();
        assert!(done.ok, "{}", done.message);
        assert!(std::fs::read_to_string(&app.cfg.files.ap).unwrap().contains("ssid = \"restored\""));
        assert_eq!(std::fs::read_to_string(crate::apply::with_suffix(&app.cfg.files.ap, ".prev")).unwrap(), ap_before, "the old one is kept as .prev");
        assert_eq!(std::fs::read_to_string(&app.cfg.files.guest_psk).unwrap(), "guestpass123\n");
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&app.cfg.files.guest_psk).unwrap().permissions().mode() & 0o777, 0o600, "a new secret file is 0600");
        }
        assert_eq!(std::fs::read_to_string(&app.cfg.files.rweb).unwrap(), "listen = \"10.42.0.1:80\"\n", "rweb.toml is never restored");
        assert!(!app.cfg.files.wireguard.exists(), "skipped: wgd is not installed");
        for want in ["/usr/bin/systemctl restart apd.service", "/usr/bin/systemctl enable --now sqmd.service"] {
            assert!(sys.calls.iter().any(|c| c == want), "{want}: {:?}", sys.calls);
        }
        assert_eq!(sys.calls.iter().filter(|c| c.ends_with("restart apd.service")).count(), 1, "apd restarts once for ap.toml and the guest password");
        assert!(!staged.exists(), "the staged upload is removed after the restore");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn restore_refuses_traversal_unknown_files_symlinks_paths_and_failed_checks() {
    rt().block_on(async {
        let d = tmp("restore-bad");
        let app = test_app(&d, true);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let snapshot = |app: &App| -> Vec<(PathBuf, Vec<u8>)> {
            let mut v: Vec<(PathBuf, Vec<u8>)> = std::fs::read_dir(d.as_path()).unwrap().flatten().filter(|e| e.path().is_file()).map(|e| (e.path(), std::fs::read(e.path()).unwrap())).collect();
            v.sort();
            let _ = app;
            v
        };
        let before = snapshot(&app);
        // names outside the catalog: refused at the upload, nothing staged
        for name in ["etc/rustino/../../root/.ssh/authorized_keys", "/etc/shadow", "etc/rustino/sudoers.toml", "../etc/rustino/ap.toml", "etc/rustino/wg-psk-../../x"] {
            let r = send(&app, upload(&tok, &csrf, &bundle_of(&[("etc/rustino/ap.toml", "ssid = \"x\"\n"), (name, "x = 1\n")]))).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{name}");
            assert!(body_text(r).await.contains("unknown file"), "{name}");
        }
        for (bad, msg) in [(b"{\"format\":\"tar\"}".to_vec(), "not a backup file"), (b"not json".to_vec(), "not a backup file"), (bundle_of(&[("etc/rustino/ap.psk", "short")]), "8 to 63")] {
            let r = send(&app, upload(&tok, &csrf, &bad)).await;
            assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains(msg), "{msg}");
        }
        let r = send(&app, upload(&tok, &csrf, b"")).await;
        assert!(body_text(r).await.contains("choose a backup file"));
        assert!(std::fs::read_dir(pending::restore_dir(&app.state_dir)).map(|d| d.count()).unwrap_or(0) == 0, "nothing staged");
        // a path that differs from the router's: shown as refused, and root refuses it too
        let evil = bundle_of(&[("etc/rustino/ap.toml", "country = \"IN\"\nssid = \"x\"\nwpa_supplicant = \"/var/lib/private/rweb/evil\"\n")]);
        let r = send(&app, upload(&tok, &csrf, &evil)).await;
        let loc = location(&r);
        let id = loc.trim_start_matches("/backup/restore?id=").to_string();
        let res = apply_now(&app, &mut Script::new());
        let chk = res.iter().find(|r| r.id == id).unwrap();
        assert!(!chk.ok && chk.message.contains("wpa_supplicant") && chk.message.contains("never changes file or program paths"), "{chk:?}");
        let (_, p) = get(&app, &loc, t).await;
        assert!(p.contains(">Refused</span>") && p.contains("cannot be restored from the web page") && !p.contains("action=\"/backup/restore-apply\""), "{p}");
        let r = send(&app, req("POST", "/backup/restore-apply", t, &format!("id={id}&password=the+admin+password&csrf={csrf}"))).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("wpa_supplicant"));
        // even a Restore queued directly (a bypassed page) is refused by root
        let rid = enqueue(&app, "Restore".into(), Request::Restore { staged: id.clone(), password: "the admin password".into() }).unwrap();
        let res = apply_now(&app, &mut Script::new());
        let rec = res.iter().find(|r| r.id == rid).unwrap();
        assert!(!rec.ok && rec.message.contains("wpa_supplicant"), "{rec:?}");
        // a failing checker: the check fails and a restore changes nothing
        let good = bundle_of(&[("etc/rustino/ap.toml", "country = \"IN\"\nssid = \"good\"\n"), ("etc/rustino/sqm.toml", "enabled = true\ndownload_kbit = 1\n")]);
        let r = send(&app, upload(&tok, &csrf, &good)).await;
        let id = location(&r).trim_start_matches("/backup/restore?id=").to_string();
        let mut sys = Script::new();
        sys.fail.push("/usr/local/bin/sqmd --check-config".into());
        let res = apply_now(&app, &mut sys);
        let chk = res.iter().find(|r| r.id == id).unwrap();
        assert!(!chk.ok && chk.message.starts_with("nothing was changed.") && chk.message.contains("etc/rustino/sqm.toml: SQM (sqmd) rejects it: checker: bad value"), "{chk:?}");
        let rid = enqueue(&app, "Restore".into(), Request::Restore { staged: id.clone(), password: "the admin password".into() }).unwrap();
        let mut sys = Script::new();
        sys.fail.push("/usr/local/bin/sqmd --check-config".into());
        let res = apply_now(&app, &mut sys);
        let rec = res.iter().find(|r| r.id == rid).unwrap();
        assert!(!rec.ok && rec.message.starts_with("nothing was changed."), "{rec:?}");
        assert!(!sys.calls.iter().any(|c| c.contains("restart") || c.contains("enable")), "{:?}", sys.calls);
        // the wrong password at root: nothing
        let rid = enqueue(&app, "Restore".into(), Request::Restore { staged: id.clone(), password: "guess".into() }).unwrap();
        let res = apply_now(&app, &mut Script::new());
        let rec = res.iter().find(|r| r.id == rid).unwrap();
        assert!(!rec.ok && rec.message.contains("wrong admin password"), "{rec:?}");
        // the staged file swapped for a symlink to a root file: refused, never followed
        let staged = pending::restore_dir(&app.state_dir).join(format!("{id}.json"));
        std::fs::remove_file(&staged).unwrap();
        std::fs::write(d.join("secret-root-file"), "root only").unwrap();
        std::os::unix::fs::symlink(d.join("secret-root-file"), &staged).unwrap();
        let rid = enqueue(&app, "Restore".into(), Request::Restore { staged: id.clone(), password: "the admin password".into() }).unwrap();
        let res = apply_now(&app, &mut Script::new());
        let rec = res.iter().find(|r| r.id == rid).unwrap();
        assert!(!rec.ok && rec.message.contains("gone or unreadable") && !rec.message.contains("root only"), "{rec:?}");
        let (_, p) = get(&app, &format!("/backup/restore?id={id}"), t).await;
        assert!(p.contains("That backup is gone"), "rweb does not follow it either: {p}");
        std::fs::remove_file(d.join("secret-root-file")).unwrap();
        // every installed file is as it was
        let after: Vec<(PathBuf, Vec<u8>)> = snapshot(&app);
        assert_eq!(before, after, "no file in the config directory changed");
        // a symlinked destination is replaced, its target never written through
        std::fs::write(d.join("elsewhere.toml"), "untouched = true\n").unwrap();
        std::fs::remove_file(&app.cfg.files.sqm).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere.toml"), &app.cfg.files.sqm).unwrap();
        let b = bundle_of(&[("etc/rustino/sqm.toml", "enabled = false\ndownload_kbit = 1000\n")]);
        let r = send(&app, upload(&tok, &csrf, &b)).await;
        let id = location(&r).trim_start_matches("/backup/restore?id=").to_string();
        let rid = enqueue(&app, "Restore".into(), Request::Restore { staged: id, password: "the admin password".into() }).unwrap();
        let res = apply_now(&app, &mut Script::new());
        let done = res.iter().find(|r| r.id == rid).unwrap();
        assert!(done.ok, "{:?}", done);
        assert_eq!(std::fs::read_to_string(d.join("elsewhere.toml")).unwrap(), "untouched = true\n");
        assert!(std::fs::symlink_metadata(&app.cfg.files.sqm).unwrap().file_type().is_file());
        std::fs::remove_dir_all(&d).unwrap();
    });
}

/// Every page, the new ones included: the pinned CSP and the other security headers, no-store.
#[test]
fn security_headers_on_every_page() {
    rt().block_on(async {
        let d = tmp("headers");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, _) = login(&app);
        for uri in PAGES.iter().copied().chain(["/backup/restore?id=000000000001-00000000", "/diag?job=0123456789abcdef", "/backup?prepared=000000000001-00000000"]) {
            let r = send(&app, req("GET", uri, Some(&tok), "")).await;
            let h = r.headers();
            assert_eq!(h.get(header::CONTENT_SECURITY_POLICY).unwrap(), CSP, "{uri}");
            assert_eq!(h.get(header::X_FRAME_OPTIONS).unwrap(), "DENY", "{uri}");
            assert_eq!(h.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(), "nosniff", "{uri}");
            assert_eq!(h.get(header::REFERRER_POLICY).unwrap(), "no-referrer", "{uri}");
            assert_eq!(h.get(header::CACHE_CONTROL).unwrap(), "no-store", "{uri}");
            let body = body_text(r).await;
            assert!(!body.contains("style=") && body.matches("<script").count() == 1, "{uri}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    });
}

/// The restore upload has its own body limit (the bundle's 1 MiB plus the form): a 300 KiB backup
/// is staged, a larger upload than the limit is refused before it is read.
#[test]
fn restore_upload_limit() {
    rt().block_on(async {
        let d = tmp("upload-limit");
        let app = test_app(&d, true);
        let (tok, csrf) = login(&app);
        let pad = format!("# {}\n", "x".repeat(150 * 1024));
        let big = bundle_of(&[("etc/rustino/ap.toml", &format!("{pad}country = \"IN\"\nssid = \"big\"\n")), ("etc/rustino/sqm.toml", &format!("{pad}enabled = false\n"))]);
        assert!(big.len() > 300 * 1024 && big.len() < backup::MAX_BUNDLE_BYTES, "{}", big.len());
        let r = send(&app, upload(&tok, &csrf, &big)).await;
        assert!(r.status() == StatusCode::SEE_OTHER && location(&r).starts_with("/backup/restore?id="), "{:?}", r.status());
        // over the bundle's limit but within the body limit: refused as a backup
        let huge = format!("{{\"x\":\"{}\"}}", "y".repeat(backup::MAX_BUNDLE_BYTES + 10));
        let r = send(&app, upload(&tok, &csrf, huge.as_bytes())).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(body_text(r).await.contains("larger than 1024 KiB"));
        // over the body limit: 413, nothing read or staged
        let r = send(&app, upload(&tok, &csrf, &vec![b'z'; MAX_UPLOAD + 1])).await;
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
        // other forms keep the 64 KiB limit
        let r = send(&app, req("POST", "/wifi/ssid", Some(&tok), &format!("csrf={csrf}&ssid={}", "a".repeat(70 * 1024)))).await;
        assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(std::fs::read_dir(pending::restore_dir(&app.state_dir)).unwrap().count(), 1, "only the valid one is staged");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn a_queued_request_never_handled_stops_the_reloading() {
    rt().block_on(async {
        let d = tmp("stalled");
        let app = test_app(&d, true);
        let (tok, _) = login(&app);
        let old = pending::new_id(now_unix() - 300);
        std::fs::create_dir_all(pending::restore_dir(&app.state_dir)).unwrap();
        std::fs::write(pending::restore_dir(&app.state_dir).join(format!("{old}.json")), bundle_of(&[("etc/rustino/ap.toml", "ssid = \"x\"\n")])).unwrap();
        for uri in [format!("/backup?prepared={old}"), format!("/backup/restore?id={old}")] {
            let (_, p) = get(&app, &uri, Some(&tok)).await;
            assert!(!p.contains("data-reload") && p.contains("rweb-apply.path"), "{uri}: {p}");
        }
        let fresh = pending::new_id(now_unix());
        let (_, p) = get(&app, &format!("/backup?prepared={fresh}"), Some(&tok)).await;
        assert!(p.contains("data-reload=\"1\""));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

// ------------------------------------------------------------------ Security and LAN tables

#[test]
fn security_pages_queue_intents_that_root_applies() {
    rt().block_on(async {
        let d = tmp("security");
        let app = test_app(&d, true);
        with_status(&app);
        policy_fixture(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let post = |route: &'static str, body: String| {
            let app = app.clone();
            let tok = tok.clone();
            async move { send(&app, req("POST", route, Some(&tok), &body)).await }
        };
        // self-lockout guards (the test client is 10.42.0.9 = 02:00:00:00:00:99)
        let r = post("/clients/block", format!("mac=02:00:00:00:00:99&csrf={csrf}")).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("the device you are using"));
        let r = post("/ipmac/add", format!("ip=10.42.0.9&mac=02:00:00:00:00:77&csrf={csrf}")).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("lock you out"));
        let (_, p) = get(&app, "/clients", t).await;
        assert!(p.contains("this device") && !p.contains("blocked (access control)"), "{p}");
        // two quick clicks: both survive (root edits the current file each time)
        for m in ["02:00:00:00:00:a1", "02:00:00:00:00:a2"] {
            let r = post("/clients/block", format!("mac={m}&csrf={csrf}")).await;
            assert_eq!(location(&r), "/clients?queued=1");
        }
        let r = post("/parental/schedule", format!("name=kids&count=2&w0_sat=1&w0_sun=1&w0_from=09:00&w0_to=21:30&w1_mon=1&w1_from=16:00&w1_to=18:00&csrf={csrf}")).await;
        assert_eq!(location(&r), "/parental/profile?name=kids&queued=1");
        let r = post("/parental/filter", format!("name=kids&cat_gambling=1&safesearch=1&block=tiktok.com%0D%0Aroblox.com&csrf={csrf}")).await;
        assert_eq!(location(&r), "/parental/profile?name=kids&queued=1");
        let r = post("/reservations/add", format!("mac=02:00:00:00:00:a5&ip=10.42.0.150&name=phone&csrf={csrf}")).await;
        assert_eq!(location(&r), "/reservations?queued=1");
        let r = post("/dmz/save", format!("enabled=1&device=10.42.0.105&csrf={csrf}")).await;
        assert_eq!(location(&r), "/dmz?queued=1");
        let mut sys = Script::new();
        sys.active.push("routerd.service".into());
        let res = apply_now(&app, &mut sys);
        assert_eq!(res.len(), 6, "{res:?}");
        assert!(res.iter().all(|r| r.ok), "{res:#?}");
        let fw = std::fs::read_to_string(&app.cfg.files.firewall).unwrap();
        // both clicks survive (same second: either order)
        assert!(fw.contains("block = [\"02:00:00:00:00:b1\", \"02:00:00:00:00:a1\", \"02:00:00:00:00:a2\"]") || fw.contains("block = [\"02:00:00:00:00:b1\", \"02:00:00:00:00:a2\", \"02:00:00:00:00:a1\"]"), "{fw}");
        assert!(fw.contains("[[profile.allow]]\ndays = [\"sat\", \"sun\"]\nfrom = \"09:00\"\nto = \"21:30\"") && fw.contains("[dmz]\nenabled = true\nhost = \"10.42.0.105\""), "{fw}");
        assert!(fw.starts_with("[[zone]]\nname = \"lan\""), "the rest of the file is as it was");
        let rd = std::fs::read_to_string(&app.cfg.files.routerd).unwrap();
        assert!(rd.contains("[[dns.profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:10\"]\ncategories = [\"gambling\"]\nblock = [\"roblox.com\", \"tiktok.com\"]"), "{rd}");
        assert!(rd.contains("[[dhcp.static]]\nmac = \"02:00:00:00:00:a5\"\nip = \"10.42.0.150\"\nname = \"phone\""), "{rd}");
        // firewall changes go through rfw's rollback, routerd restarts
        assert!(sys.calls.iter().filter(|c| c.starts_with("/usr/local/bin/rfw check ")).count() == 4, "{:?}", sys.calls);
        assert!(sys.calls.iter().any(|c| c.ends_with("restart routerd.service")));
        assert!(res.iter().filter(|r| r.rollback_deadline.is_some()).count() >= 1);
        // the pages show it, with the Confirm card
        let (_, p) = get(&app, "/access", t).await;
        assert!(p.contains("action=\"/firewall/confirm\"") && p.contains("Block list (3), in force"), "{p}");
        let (_, p) = get(&app, "/parental/profile?name=kids", t).await;
        assert!(p.contains("name=\"w0_sat\" value=\"1\" checked") && p.contains("name=\"cat_gambling\" value=\"1\" checked") && p.contains("roblox.com\ntiktok.com"), "{p}");
        let (_, p) = get(&app, "/parental", t).await;
        assert!(p.contains("Filter: Gambling, 2 blocked sites, SafeSearch"), "{p}");
        let (_, p) = get(&app, "/reservations", t).await;
        assert!(p.contains("10.42.0.150") && p.contains("in the pool"), "{p}");
        let (_, p) = get(&app, "/dmz", t).await;
        assert!(p.contains("On: unsolicited traffic goes to 10.42.0.105"), "{p}");
        let (code, p) = get(&app, "/parental/profile?name=%3Cscript%3E", t).await;
        assert!(code == StatusCode::OK && p.contains("No such profile") && !p.contains("<script>"), "{p}");
        // the checker refusing a change leaves the file alone
        let r = post("/routes/add", format!("dest=192.168.80.0/24&gateway=10.42.0.20&csrf={csrf}")).await;
        assert_eq!(location(&r), "/routes?queued=1");
        let before = std::fs::read_to_string(&app.cfg.files.routerd).unwrap();
        let mut sys = Script::new();
        sys.fail.push("/usr/local/bin/routerd --check-config".into());
        let res = apply_now(&app, &mut sys);
        let rec = res.iter().find(|r| r.summary.starts_with("Static route: 192.168.80.0/24")).unwrap();
        assert!(!rec.ok && rec.message.contains("rejected"), "{rec:?}");
        assert_eq!(std::fs::read_to_string(&app.cfg.files.routerd).unwrap(), before);
        // allow mode: refused while this device is not on the allow list
        std::fs::write(&app.cfg.files.firewall, std::fs::read_to_string(&app.cfg.files.firewall).unwrap().replace("allow = [\"02:00:00:00:00:99\"]", "allow = []")).unwrap();
        let r = post("/access/mode", format!("mode=allow&csrf={csrf}")).await;
        assert!(r.status() == StatusCode::BAD_REQUEST && body_text(r).await.contains("not on the allow list"));
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn pause_until_is_the_next_local_time() {
    let k = rtime::Tz::fixed("Asia/Kolkata", 19_800);
    // Monday 2026-12-14 18:00 UTC = 23:30 IST
    let now = 1_797_271_200;
    assert_eq!(policy::next_local(&k, now, "23:45").unwrap(), now + 900, "later today");
    assert_eq!(policy::next_local(&k, now, "07:00").unwrap(), now + 7 * 3600 + 1800, "tomorrow morning");
    assert_eq!(policy::next_local(&k, now, "23:30").unwrap(), now + 86_400, "now is already past: tomorrow");
    assert!(policy::next_local(&k, now, "25:00").is_err());
}

#[test]
fn led_demo_buttons_leave_one_request_for_ledd() {
    rt().block_on(async {
        let d = tmp("leddemo");
        let app = test_app(&d, true);
        with_status(&app);
        std::fs::write(&app.cfg.files.led, "# ledd\nbrightness = 7\n").unwrap();
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        // an older ledd: no demos offered, nothing sent
        std::fs::write(&app.cfg.status.ledd, r#"{"version":1,"level":7,"wanted":7,"mcu":"ok"}"#).unwrap();
        let (_, p) = get(&app, "/led", t).await;
        assert!(p.contains("No demos yet") && !p.contains("action=\"/led/demo\""), "{p}");
        let r = send(&app, req("POST", "/led/demo", t, &format!("target=matrix&name=dance&csrf={csrf}"))).await;
        assert!(r.headers().get("location").is_none() && r.status() == StatusCode::BAD_REQUEST, "the page again, with the error");
        assert!(!app.cfg.files.led_demo.exists());
        // ledd from 2026-12-16
        std::fs::write(
            &app.cfg.status.ledd,
            r#"{"version":1,"level":7,"wanted":7,"mcu":"ok","demos":{"matrix":[["boot","Boot run"],["dance","Dance"]],"lcd":[["home","Home screen"],["tux_wave","Tux waves"]]},"last_demo":"matrix Dance: playing","last_demo_at":1}"#,
        )
        .unwrap();
        let (_, p) = get(&app, "/led", t).await;
        assert!(p.contains("data-pane-switch=\"demo\"") && p.contains("<option value=\"matrix\" selected>LED matrix</option>"), "{p}");
        assert!(p.contains("data-pane-value=\"matrix\"><form") && p.contains("data-pane-value=\"lcd\" hidden>"), "matrix first: {p}");
        assert!(p.contains("value=\"dance\"><span>Dance</span>") && p.contains("value=\"tux_wave\"><span>Tux waves</span>") && p.contains("Last: matrix Dance: playing"), "{p}");
        let r = send(&app, req("POST", "/led/demo", t, &format!("target=matrix&name=dance&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/led?demo=matrix&played=1");
        let first = std::fs::read_to_string(&app.cfg.files.led_demo).unwrap();
        assert!(first.ends_with(" matrix dance\n") && first.split(' ').count() == 3, "{first:?}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&app.cfg.files.led_demo).unwrap().permissions().mode() & 0o777, 0o644, "ledd runs as another user");
        // the LCD: a new id each time, the LCD's buttons first afterwards
        let r = send(&app, req("POST", "/led/demo", t, &format!("target=lcd&name=tux_wave&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/led?demo=lcd&played=1");
        let second = std::fs::read_to_string(&app.cfg.files.led_demo).unwrap();
        assert!(second.ends_with(" lcd tux_wave\n") && second.split(' ').next() != first.split(' ').next(), "{second:?}");
        let (_, p) = get(&app, "/led?demo=lcd&played=1", t).await;
        assert!(p.contains("<option value=\"lcd\" selected>") && p.contains("data-pane-value=\"matrix\" hidden>") && p.contains("Sent to the board"), "{p}");
        // not offered, the wrong target, junk, no CSRF: refused, the request unchanged
        for body in [format!("target=matrix&name=rest&csrf={csrf}"), format!("target=lcd&name=dance&csrf={csrf}"), format!("target=radio&name=dance&csrf={csrf}"), format!("target=matrix&name=da%0Ance&csrf={csrf}"), "target=matrix&name=dance".to_string()] {
            let r = send(&app, req("POST", "/led/demo", t, &body)).await;
            assert!(r.headers().get("location").is_none() || location(&r) != "/led?demo=matrix&played=1", "{body}");
            assert_eq!(std::fs::read_to_string(&app.cfg.files.led_demo).unwrap(), second, "{body}");
        }
        // signed out: nothing
        let r = send(&app, req("POST", "/led/demo", None, &format!("target=matrix&name=dance&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/login");
        assert_eq!(std::fs::read_to_string(&app.cfg.files.led_demo).unwrap(), second);
    });
}

#[test]
fn system_pages_wifi_schedule_led_reboot_and_the_log_helper() {
    rt().block_on(async {
        let d = tmp("syspages");
        let app = test_app(&d, true);
        with_status(&app);
        policy_fixture(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let post = |route: &'static str, body: String| {
            let app = app.clone();
            let tok = tok.clone();
            async move { send(&app, req("POST", route, Some(&tok), &body)).await }
        };
        assert_eq!(location(&post("/wifi-schedule/add", format!("networks=main&s_sun=1&s_from=00:30&s_to=06:00&csrf={csrf}")).await), "/wifi-schedule?queued=1");
        assert_eq!(location(&post("/led/save", format!("brightness=4&night=1&n_mon=1&n_tue=1&n_from=21:30&n_to=06:30&night_brightness=1&csrf={csrf}")).await), "/led?queued=1");
        assert_eq!(location(&post("/system/reboot-schedule", format!("enabled=1&r_wed=1&at=03:30&csrf={csrf}")).await), "/system?queued=1");
        let mut sys = Script::new();
        sys.active.push("apd.service".into());
        sys.active.push("ledd.service".into());
        let res = apply_now(&app, &mut sys);
        assert!(res.iter().all(|r| r.ok), "{res:#?}");
        let ap = std::fs::read_to_string(&app.cfg.files.ap).unwrap();
        assert!(ap.contains("[[schedule]]\nnetworks = [\"main\"]\ndays = [\"sun\"]\noff = \"00:30\"\non = \"06:00\""), "{ap}");
        let led = std::fs::read_to_string(&app.cfg.files.led).unwrap();
        assert!(led.starts_with("# ledd\nbrightness = 4\nsocket = \"/var/run/arduino-router.sock\"\n") && led.contains("[night]\nenabled = true\ndays = [\"mon\", \"tue\"]\nfrom = \"21:30\"\nto = \"06:30\"\nbrightness = 1"), "{led}");
        assert!(sys.calls.iter().any(|c| c.starts_with("/usr/local/bin/ledd check-config ")) && sys.calls.iter().any(|c| c.ends_with("restart ledd.service")), "{:?}", sys.calls);
        let timer = std::fs::read_to_string(&app.cfg.files.reboot_timer).unwrap();
        assert!(timer.contains("OnCalendar=Wed *-*-* 03:30:00"), "{timer}");
        let (_, p) = get(&app, "/system", t).await;
        assert!(p.contains("Wed at 03:30") && p.contains("action=\"/system/reboot-schedule\""), "{p}");
        let (_, p) = get(&app, "/wifi-schedule", t).await;
        assert!(p.contains("All Wi-Fi (main and guest)") && p.contains("00:30 to 06:00"), "{p}");
        // the guest time limit: on for 3 h, then no limit
        assert_eq!(location(&post("/wifi-schedule/guest", format!("action=start&hours=3&csrf={csrf}")).await), "/wifi-schedule?queued=1");
        apply_now(&app, &mut sys);
        let ap = std::fs::read_to_string(&app.cfg.files.ap).unwrap();
        let until: i64 = ap.lines().find_map(|l| l.strip_prefix("until = ")).unwrap().parse().unwrap();
        assert!((until - now_unix() as i64 - 3 * 3600).abs() < 30, "{ap}");
        let (_, p) = get(&app, "/wifi-schedule", t).await;
        assert!(p.contains("left)") && p.contains("No time limit"), "{p}");
        // the system log through a stand-in for rweb-log.socket
        let sock = app.cfg.logs.socket.clone();
        let _ = std::fs::remove_file(&sock);
        let l = std::os::unix::net::UnixListener::bind(&sock).unwrap();
        let h = std::thread::spawn(move || {
            use std::io::{BufRead, Write};
            let (s, _) = l.accept().unwrap();
            let mut line = String::new();
            std::io::BufReader::new(&s).read_line(&mut line).unwrap();
            let mut w = &s;
            write!(w, "2026-12-14T18:00:01+00:00 ossc routerd[1]: lease 10.42.0.105 to phone\n2026-12-14T18:00:02+00:00 ossc routerd[1]: <script>x</script>\n\u{1e}ok\n").unwrap();
            line
        });
        let (code, p) = get(&app, "/logs?unit=routerd&prio=warning&n=200&q=LEASE", t).await;
        assert_eq!(h.join().unwrap(), "log routerd warning 200\n");
        assert!(code == StatusCode::OK && p.contains("1 line of 2 containing") && p.contains("lease 10.42.0.105 to phone") && !p.contains("<script>x"), "{p}");
        let (code, p) = get(&app, "/logs?unit=sshd", t).await;
        assert!(code == StatusCode::BAD_REQUEST && p.contains("choose a service"), "{p}");
        let (code, p) = get(&app, "/logs", t).await;
        assert!(code == StatusCode::OK && p.contains("The journal could not be read"), "no helper: {p}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn lapsed_confirm_guest_limit_zone_not_listed_and_led_backup() {
    rt().block_on(async {
        let d = tmp("lapsed");
        let app = test_app(&d, true);
        with_status(&app);
        policy_fixture(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        // a firewall change whose deadline passed without a Confirm: every firewall page warns
        let id = pending::new_id(now_unix() - 600);
        let rec = pending::ResultRec { version: 1, id: id.clone(), summary: "Access control: 02:00:00:00:00:a1 added to the block list".into(), ok: true, message: "applied".into(), finished: now_unix() - 600, rollback_deadline: Some(now_unix() - 480) };
        pending::ensure_dirs(&app.state_dir).unwrap();
        pending::write_atomic(&app.state_dir.join("results").join(format!("{id}.json")), &serde_json::to_vec(&rec).unwrap(), 0o644).unwrap();
        for p in ["/firewall", "/access", "/parental", "/clients", "/time", "/dmz"] {
            let (_, b) = get(&app, p, t).await;
            assert!(b.contains("was not confirmed in time") && b.contains("action=\"/firewall/reapply\"") && !b.contains("action=\"/firewall/confirm\""), "{p}: {b}");
        }
        let r = send(&app, req("POST", "/firewall/reapply", t, &format!("csrf={csrf}"))).await;
        assert_eq!(location(&r), "/firewall?queued=1");
        let mut sys = Script::new();
        let res = apply_now(&app, &mut sys);
        let re = res.iter().find(|r| r.summary == "Firewall applied again").unwrap();
        assert!(re.ok && re.rollback_deadline.is_some(), "{re:?}");
        assert!(sys.calls.iter().any(|c| c.starts_with("/usr/bin/systemd-run --scope") && c.ends_with("apply --confirm 120")), "{:?}", sys.calls);
        let (_, b) = get(&app, "/access", t).await;
        assert!(b.contains("action=\"/firewall/confirm\"") && !b.contains("was not confirmed in time"), "now pending again: {b}");
        // the Devices page's Block switches a block list that is off back on
        std::fs::write(&app.cfg.files.firewall, std::fs::read_to_string(&app.cfg.files.firewall).unwrap().replace("[access]\nenabled = true", "[access]\nenabled = false")).unwrap();
        let (_, b) = get(&app, "/clients", t).await;
        assert!(!b.contains("action=\"/clients/unblock\""), "a list that is off blocks nobody: no Unblock");
        let r = send(&app, req("POST", "/clients/block", t, &format!("mac=02:00:00:00:00:b1&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/clients?queued=1", "already listed, list off: Block switches it on");
        apply_now(&app, &mut Script::new());
        assert!(std::fs::read_to_string(&app.cfg.files.firewall).unwrap().contains("[access]\nenabled = true\nmode = \"block\""));
        // a guest time limit that is over: the Wi-Fi page says so, and switching the guest on clears it
        let ap = std::fs::read_to_string(&app.cfg.files.ap).unwrap().replace("ssid = \"ardn5-guest\"\n", &format!("ssid = \"ardn5-guest\"\nuntil = {}\n", now_unix() - 60));
        std::fs::write(&app.cfg.files.ap, &ap).unwrap();
        let (_, b) = get(&app, "/wifi", t).await;
        assert!(b.contains("time limit is over"), "{b}");
        let r = send(&app, req("POST", "/wifi/guest", t, &format!("enabled=1&ssid=ardn5-guest&csrf={csrf}"))).await;
        assert_eq!(location(&r), "/wifi?queued=1");
        let mut sys = Script::new();
        let res = apply_now(&app, &mut sys);
        assert!(res.iter().all(|r| r.ok), "{res:#?}");
        assert!(!std::fs::read_to_string(&app.cfg.files.ap).unwrap().contains("until ="), "the expired limit is cleared");
        // a zone in force that zone1970.tab does not list (Etc/UTC on a fresh board): kept selected
        std::os::unix::fs::symlink(d.join("zoneinfo/Etc/UTC"), &app.cfg.status.localtime).unwrap();
        std::fs::create_dir_all(d.join("zoneinfo/Etc")).unwrap();
        std::fs::write(d.join("zoneinfo/Etc/UTC"), std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../rtime/testdata/UTC.tzif")).unwrap()).unwrap();
        let (_, b) = get(&app, "/time", t).await;
        assert!(b.contains("<option value=\"Etc/UTC\" selected>Etc/UTC (now)</option>") && b.contains("<option value=\"Asia/Kolkata\">"), "{b}");
        // led.toml is in a plain backup
        let r = send(&app, req("POST", "/backup/download", t, &format!("csrf={csrf}"))).await;
        let j: serde_json::Value = serde_json::from_slice(&bytes_of(r).await).unwrap();
        assert!(j["files"]["etc/rustino/led.toml"].as_str().is_some_and(|s| s.contains("brightness = 7")), "{j}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

// ------------------------------------------------------------------ VPN client

fn vpn_multipart(cookie: &str, fields: &[(&str, &str)], file: Option<&str>) -> HttpRequest<Body> {
    let mut body = String::new();
    for (k, v) in fields {
        body.push_str(&format!("--B9\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"));
    }
    if let Some(f) = file {
        body.push_str(&format!("--B9\r\nContent-Disposition: form-data; name=\"file\"; filename=\"vpn.conf\"\r\nContent-Type: text/plain\r\n\r\n{f}\r\n"));
    }
    body.push_str("--B9--\r\n");
    let mut r = HttpRequest::builder()
        .method("POST")
        .uri("/vpn/client/import")
        .header(header::HOST, "10.42.0.1")
        .header(header::COOKIE, format!("{COOKIE}={cookie}"))
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=B9")
        .body(Body::from(body))
        .unwrap();
    r.extensions_mut().insert(ConnectInfo(SocketAddr::from(([10, 42, 0, 9], 5555))));
    r
}

fn queued_requests(app: &App) -> Vec<String> {
    std::fs::read_dir(app.state_dir.join("pending")).map(|d| d.flatten().map(|e| std::fs::read_to_string(e.path()).unwrap()).collect()).unwrap_or_default()
}

#[test]
fn vpn_client_page_import_and_forms() {
    use crate::vpnc::tests::{PRIV, PSK, SERVER};
    rt().block_on(async {
        let d = tmp("vpnc");
        let app = test_app(&d, true);
        with_status(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        // wgd not deployed
        let (code, p) = get(&app, "/vpn", t).await;
        assert!(code == StatusCode::OK && p.contains("WireGuard is not deployed"), "{p}");
        std::fs::write(&app.cfg.files.wireguard, "interface = \"wg0\"\naddress = \"10.44.0.1/24\"\n").unwrap();
        let (_, p) = get(&app, "/vpn", t).await;
        assert!(p.contains("No VPN client yet") && p.contains("action=\"/vpn/client/import\"") && p.contains("WireGuard server"), "{p}");
        let conf = format!("[Interface]\nPrivateKey = {PRIV}\nAddress = 10.77.0.2/32\nDNS = 10.77.0.1\n\n[Peer]\nPublicKey = {SERVER}\nPresharedKey = {PSK}\nEndpoint = vpn.example.org:51820\nAllowedIPs = 0.0.0.0/0\n");
        // no CSRF token: refused, nothing queued
        let r = send(&app, vpn_multipart(&tok, &[("conf", &conf)], None)).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(queued_requests(&app).is_empty());
        // a broken config: the page with the reason, nothing queued, the key not echoed
        let r = send(&app, vpn_multipart(&tok, &[("csrf", &csrf), ("conf", &conf.replace("Endpoint", "Endpont")), ("mode", "auto")], None)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let body = body_text(r).await;
        assert!(body.contains("unknown key") && !body.contains(PRIV), "{body}");
        assert!(queued_requests(&app).is_empty());
        // pasted, full mode from the file, kill switch on
        let r = send(&app, vpn_multipart(&tok, &[("csrf", &csrf), ("conf", &conf), ("mode", "auto"), ("kill_switch", "1")], None)).await;
        assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/vpn?queued=1".to_string()));
        let q = queued_requests(&app);
        assert_eq!(q.len(), 1);
        assert!(q[0].contains("\"kind\":\"vpn-client\"") && q[0].contains("\"op\":\"set\"") && q[0].contains(PRIV) && q[0].contains("\"kill_switch\":true") && q[0].contains("\"mode\":\"full\""), "{}", q[0]);
        assert!(q[0].contains("imported a config for vpn.example.org:51820 (full mode, kill switch)"));
        // uploaded file wins over the textarea; mode forced to split is refused for 0.0.0.0/0
        let r = send(&app, vpn_multipart(&tok, &[("csrf", &csrf), ("conf", ""), ("mode", "split")], Some(&conf))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(body_text(r).await.contains("Split mode"));
        let split_conf = conf.replace("AllowedIPs = 0.0.0.0/0", "AllowedIPs = 172.30.0.0/24");
        let r = send(&app, vpn_multipart(&tok, &[("csrf", &csrf), ("mode", "auto"), ("guest", "1")], Some(&split_conf))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "the test firewall has no guest zone");
        let r = send(&app, vpn_multipart(&tok, &[("csrf", &csrf), ("mode", "auto")], Some(&split_conf))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        // the page after setup (the client table as root would write it)
        let mut wg: toml_edit::DocumentMut = std::fs::read_to_string(&app.cfg.files.wireguard).unwrap().parse().unwrap();
        let s = crate::vpnc::parse_conf(&conf).unwrap().settings;
        crate::vpnc::set_client(&mut wg, &s, Some("/etc/rustino/wgc.psk")).unwrap();
        std::fs::write(&app.cfg.files.wireguard, wg.to_string()).unwrap();
        let (_, p) = get(&app, "/vpn", t).await;
        assert!(p.contains("action=\"/vpn/client/options\"") && p.contains("Switch off") && p.contains("Remove the VPN client?"), "{p}");
        assert!(!p.contains(PRIV) && !p.contains(PSK), "keys are never rendered");
        // the manual form: empty key fields keep the keys
        let form = format!("csrf={csrf}&address=10.77.0.2%2F32&peer_public_key={}&endpoint=vpn.example.org%3A51820&allowed_ips=0.0.0.0%2F0&dns=&keepalive=25&mtu=1420&private_key=&preshared_key=&mode=full", SERVER.replace('+', "%2B").replace('=', "%3D").replace('/', "%2F"));
        let r = send(&app, req("POST", "/vpn/client/save", t, &form)).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        assert!(queued_requests(&app).iter().any(|x| x.contains("\"private_key\":\"keep\"") && x.contains("\"preshared_key\":\"keep\"")), "{:?}", queued_requests(&app));
        let r = send(&app, req("POST", "/vpn/client/save", t, &form.replace("private_key=&", "private_key=notakey&"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        // options, on/off, remove
        let r = send(&app, req("POST", "/vpn/client/options", t, &format!("csrf={csrf}&mode=full&kill_switch=1"))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        let r = send(&app, req("POST", "/vpn/client/options", t, &format!("csrf={csrf}&mode=full&kill_switch=1&guest=1"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "no guest zone");
        let r = send(&app, req("POST", "/vpn/client/enable", t, &format!("csrf={csrf}&enabled=1"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "already on");
        let r = send(&app, req("POST", "/vpn/client/enable", t, &format!("csrf={csrf}&enabled=0"))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        let r = send(&app, req("POST", "/vpn/client/remove", t, &format!("csrf={csrf}"))).await;
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        let r = send(&app, req("POST", "/vpn/client/remove", t, "csrf=wrong")).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let all = queued_requests(&app).join("\n");
        for op in ["\"op\":\"options\"", "\"op\":\"enable\"", "\"op\":\"remove\""] {
            assert!(all.contains(op), "{op}");
        }
        // the status part
        std::fs::write(&app.cfg.status.wgd, format!(r#"{{"version":1,"updated":{},"interface":"wg0","address":"10.44.0.1/24","listen_port":51820,"public_key":"k","peers":[],
            "client":{{"enabled":true,"interface":"wgc0","state":"down","endpoint":"vpn.example.org:51820","endpoint_address":"203.0.113.10:51820","mode":"full","kill_switch":true,"kill_switch_active":true,"public_key":"ROUTERPUB=","routes":["0.0.0.0/0 tos 0x1c"]}}}}"#, now_unix())).unwrap();
        let (_, p) = get(&app, "/vpn", t).await;
        assert!(p.contains("kill switch blocks") && p.contains("ROUTERPUB=") && p.contains("203.0.113.10:51820"), "{p}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}

#[test]
fn ddns_page_and_forms() {
    rt().block_on(async {
        let d = tmp("ddns");
        let app = test_app(&d, true);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let (_, p) = get(&app, "/ddns", t).await;
        assert!(p.contains("not installed"), "{p}");
        std::fs::write(&app.cfg.files.ddns, "enabled = false\n").unwrap();
        let (code, p) = get(&app, "/ddns", t).await;
        assert!(code == StatusCode::OK && p.contains("port forward on the upstream") && p.contains("action=\"/ddns/save\""), "{p}");
        let form = format!("csrf={csrf}&provider=duckdns&hostname=myrouter&ipv4=1&enabled=1&interval_min=5&force_days=25&ttl=1&zone=&server=&username=&url=&secret=tok-555");
        let r = send(&app, req("POST", "/ddns/save", t, &form)).await;
        assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, "/ddns?queued=1".to_string()));
        let q = queued_requests(&app).join("");
        assert!(q.contains("\"kind\":\"ddns\"") && q.contains("tok-555") && q.contains("\"interval_s\":300"), "{q}");
        let r = send(&app, req("POST", "/ddns/save", t, &form.replace("hostname=myrouter", "hostname=bad_name!"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let r = send(&app, req("POST", "/ddns/enable", t, &format!("csrf={csrf}&enabled=1"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "no provider yet");
        std::fs::write(&app.cfg.files.ddns, "enabled = true\nprovider = \"duckdns\"\nhostname = \"myrouter.duckdns.org\"\n").unwrap();
        let r = send(&app, req("POST", "/ddns/save", t, &form.replace("provider=duckdns", "provider=custom").replace("url=", "url=https%3A%2F%2Fexample.com%2Fu%3Fh%3D%7Bhostname%7D").replace("secret=tok-555", "secret=").replace("hostname=myrouter", "hostname=r.example.org"))).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "new destination needs the secret");
        for (path, body) in [("/ddns/update", format!("csrf={csrf}")), ("/ddns/enable", format!("csrf={csrf}&enabled=0"))] {
            let r = send(&app, req("POST", path, t, &body)).await;
            assert_eq!(r.status(), StatusCode::SEE_OTHER, "{path}");
        }
        assert_eq!(send(&app, req("POST", "/ddns/update", t, "csrf=bad")).await.status(), StatusCode::FORBIDDEN);
        std::fs::remove_dir_all(&d).unwrap();
    });
}

// ------------------------------------------------------------------ staying on the page

/// A change waits for its Confirm: the bar is on every page and returns to that page, and
/// /api/change tells the script how a change went.
#[test]
fn a_change_is_followed_and_confirmed_on_the_page_it_was_made_on() {
    rt().block_on(async {
        let d = tmp("follow");
        let app = test_app(&d, true);
        with_status(&app);
        policy_fixture(&app);
        let (tok, csrf) = login(&app);
        let t = Some(tok.as_str());
        let api = |id: &str| format!("/api/change?id={id}");
        let r = send(&app, req("POST", "/clients/block", t, &format!("mac=02:00:00:00:00:a1&csrf={csrf}"))).await;
        let l = raw_location(&r);
        let id = l.strip_prefix("/clients?queued=").unwrap().to_string();
        // not applied yet; only with a session; only for an id
        let r = send(&app, req("GET", &api(&id), t, "")).await;
        assert_eq!((r.status(), body_text(r).await.as_str()), (StatusCode::OK, "{\"done\":false}"));
        assert_eq!(get(&app, &api(&id), None).await.0, StatusCode::UNAUTHORIZED);
        for bad in ["", "..%2f..%2fetc%2fpasswd", "1"] {
            assert_eq!(get(&app, &api(bad), t).await.0, StatusCode::BAD_REQUEST, "{bad}");
        }
        // applied, waiting for its Confirm
        let results = app.state_dir.join("results");
        std::fs::create_dir_all(&results).unwrap();
        let write = |id: &str, ok: bool, summary: &str, message: &str, deadline: Option<u64>| {
            let r = pending::ResultRec { version: 1, id: id.into(), summary: summary.into(), ok, message: message.into(), finished: now_unix(), rollback_deadline: deadline };
            std::fs::write(results.join(format!("{id}.json")), serde_json::to_string(&r).unwrap()).unwrap();
        };
        write(&id, true, "Access control: <i>x</i> blocked", "applied", Some(now_unix() + 90));
        let (_, j) = get(&app, &api(&id), t).await;
        assert!(j.contains("\"done\":true") && j.contains("\"ok\":true") && j.contains("Confirm it to keep it") && j.contains("\"stay\":false"), "{j}");
        for p in PAGES {
            let (_, b) = get(&app, p, t).await;
            let back = p.split('?').next().unwrap();
            assert_eq!(b.matches("action=\"/firewall/confirm\"").count(), 1, "{p}: one bar");
            assert!(b.contains("class=\"hold\"") && b.contains(&format!("name=\"back\" value=\"{back}")) && b.contains("&lt;i&gt;x") && !b.contains("<i>x"), "{p}: {b}");
        }
        let (_, b) = get(&app, "/login", None).await;
        assert!(!b.contains("class=\"hold\""), "nothing for somebody who is not logged in");
        // a Confirm (and the page before it) comes over a new connection, so it shows that those get in
        for (m, p) in [("GET", "/clients"), ("GET", "/api/live"), ("GET", "/login"), ("POST", "/firewall/confirm")] {
            let r = send(&app, req(m, p, t, "")).await;
            assert_eq!(r.headers().get("connection").and_then(|v| v.to_str().ok()), Some("close"), "{p}");
        }
        // Confirm returns to the page the bar was on, never to another site
        for (back, to) in [("/parental/profile?name=kids", "/parental/profile?name=kids&queued=1"), ("/more", "/more?queued=1"), ("", "/firewall?queued=1"), ("//evil.example", "/?queued=1"), ("https://evil.example/", "/?queued=1")] {
            let r = send(&app, req("POST", "/firewall/confirm", t, &format!("back={back}&csrf={csrf}"))).await;
            assert_eq!(location(&r), to, "{back}");
        }
        // a login returns to the page the script remembered, never to another site
        for (next, to) in [("", "/"), ("next=%2Fparental%2Fprofile%3Fname%3Dkids&", "/parental/profile?name=kids"), ("next=%2F%2Fevil.example&", "/"), ("next=https%3A%2F%2Fevil.example&", "/")] {
            let r = send(&app, req("POST", "/login", None, &format!("{next}password=the+admin+password"))).await;
            assert_eq!((r.status(), location(&r).as_str()), (StatusCode::SEE_OTHER, to), "{next}");
        }
        // a failed change says why, and the line stays
        write(&id, false, "Wi-Fi name set to x", "the Wi-Fi did not start", None);
        let (_, j) = get(&app, &api(&id), t).await;
        assert!(j.contains("\"ok\":false") && j.contains("Not done: the Wi-Fi did not start") && j.contains("\"stay\":true"), "{j}");
        std::fs::remove_dir_all(&d).unwrap();
    });
}
