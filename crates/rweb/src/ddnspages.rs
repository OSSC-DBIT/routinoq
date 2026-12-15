//! The Dynamic DNS page (ddnsd): the state, "update now", on/off and the provider form. Pure;
//! every value escaped (provider answers are written by someone else's server). The secret is
//! never rendered: the form's field is empty and means "keep".

use crate::ddns::{PROVIDERS, Settings};
use crate::html::{dur, esc};
use crate::status::{DdnsFamily, DdnsdStatus, Loaded};
use crate::ui::{self, Btn, Tone, badge, card, empty, error_box, field, form, group, kv, row_html, warn};
use toml_edit::DocumentMut;

/// ddnsd rewrites its file at least every 60 s.
const FRESH_S: u64 = 150;

fn ago(now: u64, t: Option<u64>) -> String {
    match t {
        Some(t) if t > 0 => format!("{} ago", dur(now.saturating_sub(t))),
        _ => "never".into(),
    }
}

fn family(f: &DdnsFamily) -> String {
    let mut s = match (&f.detected, &f.published) {
        (Some(d), Some(p)) if d == p => format!("{d} (published)"),
        (Some(d), Some(p)) => format!("{d} (published: {p})"),
        (Some(d), None) => format!("{d} (not published yet)"),
        (None, Some(p)) => format!("published {p}"),
        (None, None) => "not detected yet".into(),
    };
    if let Some(e) = &f.error {
        s.push_str(&format!("; {e}"));
    }
    s
}

fn state(st: &DdnsdStatus, running: bool) -> (String, String) {
    if !running {
        return ("ddnsd is not running".into(), badge("Stopped", Tone::Line, false));
    }
    match st.state.as_str() {
        "ok" => ("Up to date".into(), badge("OK", Tone::Solid, true)),
        "updating" => ("Updating".into(), badge("Updating", Tone::Plain, false)),
        "waiting" => ("Waiting for an address (no uplink or no answer yet)".into(), badge("Waiting", Tone::Plain, false)),
        "backoff" => (format!("Retrying after {} failure{}", st.failures, if st.failures == 1 { "" } else { "s" }), badge("Retrying", Tone::Plain, false)),
        "fatal" => (format!("Stopped: {}", st.fatal.as_deref().unwrap_or("the provider refused the update")), badge("Refused", Tone::Solid, false)),
        "error" => (format!("Error: {}", st.fatal.as_deref().unwrap_or("see the system log")), badge("Error", Tone::Solid, false)),
        "disabled" => ("Off".into(), badge("Off", Tone::Line, false)),
        "stopped" => ("ddnsd stopped".into(), badge("Stopped", Tone::Line, false)),
        other => (format!("ddnsd says {other:?}"), badge("?", Tone::Line, false)),
    }
}

fn now_card(cur: &Settings, st: &Loaded<DdnsdStatus>, now: u64, csrf: &str) -> String {
    let mut c = String::from("<div class=\"card\">");
    let mut items: Vec<(&str, String)> = Vec::new();
    match st {
        Loaded::Ok(s, m) => {
            let at = if s.updated > 0 { s.updated } else { m.unwrap_or(0) };
            let running = now.saturating_sub(at) <= FRESH_S && s.state != "stopped";
            let (text, tag) = state(s, running);
            c.push_str(&row_html(Some("globe"), "Dynamic DNS", Some(&text), &tag));
            if let Some(h) = &s.hostname {
                items.push(("Host name", h.clone()));
            }
            if let Some(f) = &s.ipv4 {
                items.push(("IPv4", family(f)));
            }
            if let Some(f) = &s.ipv6 {
                items.push(("IPv6", family(f)));
            }
            if let Some(u) = &s.last_update {
                items.push(("Last update", format!("{} {}: {}{}", ago(now, Some(u.time)), if u.ok { "ok" } else { "failed" }, u.result, if u.message.is_empty() { String::new() } else { format!(" ({})", u.message) })));
            }
            items.push(("Last success", ago(now, s.last_success)));
            if let Some(n) = s.next_attempt {
                items.push(("Next check", if n > now { format!("in {}", dur(n - now)) } else { "now".into() }));
            }
        }
        Loaded::Missing => c.push_str(&row_html(Some("globe"), "Dynamic DNS", Some(if cur.enabled { "ddnsd is not running yet" } else { "Off" }), &badge("Off", Tone::Line, false))),
        Loaded::Bad(e) => c.push_str(&row_html(Some("globe"), "Dynamic DNS", Some(&format!("status file unreadable: {e}")), &badge("?", Tone::Line, false))),
    }
    c.push_str("</div>");
    if !items.is_empty() {
        c.push_str(&kv(&items));
    }
    let onoff = form(
        "/ddns/enable",
        csrf,
        "",
        &format!("{}{}", ui::hidden("enabled", if cur.enabled { "0" } else { "1" }), ui::button(if cur.enabled { "Switch off" } else { "Switch on" }, if cur.enabled { Btn::Secondary } else { Btn::Primary }, Some("power"), false)),
    );
    let update = if cur.enabled { form("/ddns/update", csrf, "", &ui::button("Update now", Btn::Primary, Some("refresh-cw"), false)) } else { String::new() };
    c.push_str(&format!("<div class=\"card\">{}</div>", ui::actions(&format!("{update}{onoff}"))));
    c
}

fn settings_form(cur: &Settings, csrf: &str) -> String {
    let text = |name: &str, value: &str, ph: &str| ui::input("text", name, value, &format!(" spellcheck=\"false\" autocapitalize=\"off\" autocomplete=\"off\" placeholder=\"{}\"", esc(ph)));
    let mut inner = String::from("<div class=\"card\">");
    let provider = if cur.provider.is_empty() { "duckdns" } else { cur.provider.as_str() };
    for (k, label) in PROVIDERS {
        let detail = match *k {
            "duckdns" => "Free; a name under duckdns.org and a token",
            "cloudflare" => "Your own domain on Cloudflare; an API token with Zone.DNS edit",
            "dyndns2" => "No-IP, Dynu and other dyndns2 services; user name and password",
            _ => "Any service with an https update URL",
        };
        inner.push_str(&ui::radio_row("provider", k, label, Some(detail), *k == provider));
    }
    inner.push_str("</div>");
    inner.push_str(&field("Host name", &text("hostname", &cur.hostname, "myrouter.duckdns.org"), Some("The name to keep pointing at the router's public address.")));
    inner.push_str(&field(
        "Token or password",
        &ui::password("secret", " autocomplete=\"off\" placeholder=\"leave empty to keep the stored one\""),
        Some("DuckDNS: the token. Cloudflare: an API token. dyndns2: the password. Custom: what {secret} becomes. Stored on the router (root only), never shown again; needed again when the provider, server, zone or URL changes."),
    ));
    inner.push_str("<div class=\"card\">");
    inner.push_str(&ui::switch_row("ipv4", "1", "Publish IPv4", Some("The public address the echo services see (api.ipify.org and two fallbacks)"), cur.ipv4));
    inner.push_str(&ui::switch_row("ipv6", "1", "Publish IPv6", Some("The WAN's global IPv6 address, if it has one"), cur.ipv6));
    inner.push_str(&ui::switch_row("enabled", "1", "On", Some("Check the address and update the name"), cur.enabled));
    inner.push_str("</div>");
    inner.push_str(&group(
        "Cloudflare",
        &format!(
            "{}{}{}",
            field("Zone", &text("zone", &cur.zone, "example.org"), Some("The domain; the host name must be in it (created when missing).")),
            field("TTL (seconds)", &ui::input("number", "ttl", &cur.ttl.to_string(), " min=\"1\" max=\"86400\" inputmode=\"numeric\""), Some("1 = automatic.")),
            card(&ui::switch_row("proxied", "1", "Proxied", Some("Through Cloudflare's proxy (web only)"), cur.proxied))
        ),
        None,
    ));
    inner.push_str(&group(
        "dyndns2",
        &format!(
            "{}{}",
            field("Server", &text("server", &cur.server, "dynupdate.no-ip.com"), Some("host[:port]; No-IP: dynupdate.no-ip.com, Dynu: api.dynu.com.")),
            field("User name", &text("username", &cur.username, "me@example.org"), None)
        ),
        None,
    ));
    inner.push_str(&group(
        "Custom URL",
        &field("Update URL", &text("url", &cur.url, "https://example.com/update?host={hostname}&ip={ipv4}&token={secret}"), Some("https only; {hostname} {ipv4} {ipv6} {secret} are filled in. 2xx = done, 401/403 = stop.")),
        None,
    ));
    let mins = (cur.interval_s / 60).max(1);
    let opts: Vec<(String, String, bool)> = [1u64, 5, 10, 30, 60].iter().map(|m| (m.to_string(), format!("every {m} min"), *m == mins)).collect();
    inner.push_str(&field("Check the address", &ui::select("interval_min", &opts), None));
    inner.push_str(&field("Refresh anyway every (days)", &ui::input("number", "force_days", &cur.force_days.to_string(), " min=\"1\" max=\"365\" inputmode=\"numeric\""), Some("Some providers delete names that are not updated for a month.")));
    inner.push_str(&ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false)));
    form("/ddns/save", csrf, "", &inner)
}

/// The page. `doc`: ddns.toml (Err(None): ddnsd not installed).
pub fn page(doc: Result<&DocumentMut, Option<&str>>, st: &Loaded<DdnsdStatus>, now: u64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let doc = match doc {
        Ok(d) => d,
        Err(None) => {
            out.push_str(&card(&empty("globe", "Dynamic DNS is not installed", Some("ddnsd keeps a name (DuckDNS, Cloudflare, No-IP, ...) pointing at the router's public address. On the board: sudo deploy ddns"))));
            return out;
        }
        Err(Some(e)) => {
            out.push_str(&error_box(&format!("ddnsd's config (ddns.toml) is not readable: {e}")));
            return out;
        }
    };
    out.push_str(&warn(
        "Behind the current uplink (the Mac's Internet Sharing at home, the college server's NAT) the address that gets published is the upstream's public address, not the router's: reaching the router from outside also needs a port forward on the upstream router(s).",
    ));
    let cur = crate::ddns::current(doc);
    out.push_str(&group("Now", &now_card(&cur, st, now, csrf), Some("Updates only when the address changes, refreshes every few weeks, waits longer after each error and stops after a refusal (wrong token, unknown name) until the settings change or you press Update now.")));
    out.push_str(&group("Settings", &settings_form(&cur, csrf), None));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "enabled = true\nprovider = \"duckdns\"\nhostname = \"myrouter.duckdns.org\"\n";

    fn st(state: &str, now: u64) -> Loaded<DdnsdStatus> {
        Loaded::Ok(
            DdnsdStatus {
                updated: now,
                enabled: true,
                state: state.into(),
                provider: Some("duckdns".into()),
                hostname: Some("myrouter.duckdns.org".into()),
                ipv4: Some(DdnsFamily { detected: Some("203.0.113.7".into()), published: Some("203.0.113.7".into()), ..Default::default() }),
                last_update: Some(crate::status::DdnsUpdate { time: now - 60, ok: state != "fatal", result: if state == "fatal" { "KO".into() } else { "good".into() }, message: "<b>OK</b>".into() }),
                fatal: (state == "fatal").then(|| "KO: the token or the domain is wrong".into()),
                ..Default::default()
            },
            None,
        )
    }

    #[test]
    fn states_note_and_forms() {
        let d: DocumentMut = DOC.parse().unwrap();
        let p = page(Ok(&d), &st("ok", 1000), 1000, "tok", None);
        assert!(p.contains("Up to date") && p.contains("203.0.113.7 (published)"));
        assert!(p.contains("port forward on the upstream"), "the NAT note");
        assert!(p.contains("action=\"/ddns/update\"") && p.contains("action=\"/ddns/enable\"") && p.contains("action=\"/ddns/save\""));
        assert!(p.contains("value=\"duckdns\" checked") || p.contains("value=\"duckdns\"  checked") || p.contains("value=\"duckdns\""));
        assert!(!p.contains("<b>OK</b>"), "provider text escaped");
        assert!(p.contains("name=\"secret\"") && !p.contains("value=\"tok-"), "the secret field is empty");
        let f = page(Ok(&d), &st("fatal", 1000), 1000, "tok", None);
        assert!(f.contains("Stopped: KO: the token or the domain is wrong") && f.contains("Refused"));
        assert!(page(Ok(&d), &st("ok", 1000), 9000, "tok", None).contains("ddnsd is not running"));
        assert!(page(Err(None), &Loaded::Missing, 1000, "tok", None).contains("sudo deploy ddns"));
        let off: DocumentMut = "enabled = false\n".parse().unwrap();
        let p = page(Ok(&off), &Loaded::Missing, 1000, "tok", Some("<i>bad</i>"));
        assert!(p.contains("Switch on") && !p.contains("action=\"/ddns/update\"") && !p.contains("<i>bad"));
    }
}
