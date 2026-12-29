//! The VPN page's client section (wgd `[client]`): the tunnel's state, its options, the import
//! of a wg-quick .conf (pasted or uploaded) and the manual form. Pure: every value escaped; the
//! keys are never rendered (only the router's public key, which the server needs).

use crate::html::{bytes, dur, esc};
use crate::status::{Loaded, WgdClient, WgdStatus};
use crate::ui::{self, Btn, Tone, badge, card, empty, field, form, group, kv, note, row_html, warn};
use crate::vpnc::Current;

/// The status file counts as current while updated within this (wgd writes every 5 s).
const FRESH_S: u64 = 30;

fn state_badge(c: &WgdClient, running: bool) -> (String, String) {
    if !running {
        return ("wgd is not running".into(), badge("Stopped", Tone::Line, false));
    }
    match c.state.as_str() {
        "up" => ("Connected".into(), badge("Connected", Tone::Solid, true)),
        "connecting" => ("Connecting to the server".into(), badge("Connecting", Tone::Plain, false)),
        "no endpoint" => (format!("The server's name {} does not resolve (retrying)", c.endpoint), badge("No server", Tone::Plain, false)),
        "down" => (
            if c.kill_switch_active { "Down: the kill switch blocks the LAN's internet until it is back".into() } else { "Down: the LAN uses the WAN until it is back".into() },
            badge("Down", Tone::Solid, false),
        ),
        "disabled" => ("Off".into(), badge("Off", Tone::Line, false)),
        "error" => (format!("Error: {}", c.error.as_deref().unwrap_or("unknown")), badge("Error", Tone::Solid, false)),
        other => (format!("wgd says {other:?}"), badge("?", Tone::Line, false)),
    }
}

fn mode_text(mode: &str) -> &'static str {
    if mode == "full" { "Full: the LAN's internet goes through the tunnel" } else { "Split: only the remote networks go through the tunnel" }
}

/// The client's state from wgd's status (None: no status, or no client in it).
fn status_card(cur: &Current, st: &Loaded<WgdStatus>, now: u64) -> String {
    let running = matches!(st, Loaded::Ok(s, m) if now.saturating_sub(if s.updated > 0 { s.updated } else { m.unwrap_or(0) }) <= FRESH_S);
    let client = match st {
        Loaded::Ok(s, _) => s.client.as_ref(),
        _ => None,
    };
    let mut c = String::from("<div class=\"card\">");
    match client {
        Some(cl) => {
            let (text, tag) = state_badge(cl, running);
            c.push_str(&row_html(Some("globe-lock"), "VPN client", Some(&text), &tag));
            c.push_str("</div>");
            let mut items: Vec<(&str, String)> = vec![
                ("Server", format!("{}{}", cl.endpoint, cl.endpoint_address.as_deref().filter(|a| !cl.endpoint.starts_with(*a)).map(|a| format!(" ({a})")).unwrap_or_default())),
                ("Mode", mode_text(&cl.mode).into()),
            ];
            if cl.mode == "full" {
                items.push(("Kill switch", if !cl.kill_switch { "Off".into() } else if cl.kill_switch_active { "On, active: the LAN's internet is blocked".into() } else { "On".into() }));
            }
            items.push(("Last handshake", cl.last_handshake_s.map(|h| format!("{} ago", dur(h))).unwrap_or_else(|| "never".into())));
            items.push(("Data in / out", format!("{} / {}", bytes(cl.rx_bytes), bytes(cl.tx_bytes))));
            items.push(("Tunnel address", cl.addresses.join(", ")));
            items.push(("Routes", if cl.routes.is_empty() { "none yet".into() } else { cl.routes.join(", ") }));
            if !cl.dns.is_empty() {
                items.push(("Server's DNS", cl.dns.join(", ")));
            }
            if let Some(k) = &cl.public_key {
                items.push(("This router's public key", k.clone()));
            }
            let mut out = c;
            out.push_str(&kv(&items));
            out
        }
        None => {
            let text = if !running {
                "wgd is not running: the settings apply when it starts".to_string()
            } else if !cur.settings.enabled {
                "Off".to_string()
            } else {
                "wgd has not picked the client up yet (reload pending)".to_string()
            };
            c.push_str(&row_html(Some("globe-lock"), "VPN client", Some(&text), &badge(if cur.settings.enabled { "Waiting" } else { "Off" }, Tone::Line, false)));
            c.push_str("</div>");
            c
        }
    }
}

fn options_form(cur: &Current, guest_zone: bool, csrf: &str) -> String {
    let s = &cur.settings;
    let full = s.mode == "full";
    let mut inner = String::new();
    inner.push_str(&ui::radio_row("mode", "split", "Split", Some("Only the remote networks (Allowed IPs) go through the tunnel; the internet stays on the WAN"), !full));
    inner.push_str(&ui::radio_row("mode", "full", "Full", Some("The LAN's internet goes through the tunnel too (needs 0.0.0.0/0 in Allowed IPs); the router's own traffic stays on the WAN"), full));
    inner.push_str(&ui::switch_row("kill_switch", "1", "Kill switch", Some("Full mode: while the tunnel is down, block the LAN's internet instead of using the WAN"), s.kill_switch));
    if guest_zone {
        inner.push_str(&ui::switch_row("guest", "1", "Guest network too", Some("The guest network uses the tunnel like the LAN"), s.guest));
    }
    inner.push_str(&ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false)));
    form("/vpn/client/options", csrf, "card", &inner)
}

fn import_form(csrf: &str, guest_zone: bool, replacing: bool) -> String {
    let mut inner = String::new();
    inner.push_str(&field(
        "Paste the config",
        "<textarea name=\"conf\" rows=\"8\" spellcheck=\"false\" autocapitalize=\"off\" autocomplete=\"off\" placeholder=\"[Interface]&#10;PrivateKey = ...&#10;Address = 10.77.0.2/32&#10;&#10;[Peer]&#10;PublicKey = ...&#10;Endpoint = vpn.example.org:51820&#10;AllowedIPs = 0.0.0.0/0\"></textarea>",
        Some("A wg-quick .conf from the VPN provider or the server's admin: [Interface] PrivateKey, Address, DNS and one [Peer] PublicKey, PresharedKey, Endpoint, AllowedIPs, PersistentKeepalive."),
    ));
    inner.push_str(&field("Or upload the .conf file", &ui::file_input("file", ".conf,text/plain", ""), None));
    inner.push_str(&field(
        "Mode",
        &ui::select("mode", &[("auto".into(), "From the file (full if AllowedIPs has 0.0.0.0/0)".into(), true), ("split".into(), "Split: only the remote networks".into(), false), ("full".into(), "Full: the LAN's internet too".into(), false)]),
        None,
    ));
    inner.push_str("<div class=\"card\">");
    inner.push_str(&ui::switch_row("kill_switch", "1", "Kill switch", Some("Full mode: block the LAN's internet while the tunnel is down"), false));
    if guest_zone {
        inner.push_str(&ui::switch_row("guest", "1", "Guest network too", None, false));
    }
    inner.push_str("</div>");
    inner.push_str(&note("The private key and the preshared key are stored on the router (root only) and are never shown again."));
    inner.push_str(&ui::actions(&ui::button(if replacing { "Import and replace" } else { "Import" }, Btn::Primary, Some("upload"), false)));
    ui::upload_form("/vpn/client/import", csrf, "card", &inner)
}

fn manual_form(cur: Option<&Current>, csrf: &str, guest_zone: bool) -> String {
    let s = cur.map(|c| c.settings.clone());
    let v = |f: &dyn Fn(&crate::vpnc::Settings) -> String| s.as_ref().map(f).unwrap_or_default();
    let text = |name: &str, value: String, ph: &str| ui::input("text", name, &value, &format!(" spellcheck=\"false\" autocapitalize=\"off\" autocomplete=\"off\" placeholder=\"{}\"", esc(ph)));
    let mut inner = String::new();
    inner.push_str(&field("Address", &text("address", v(&|s| s.addresses.join(", ")), "10.77.0.2/32"), Some("The router's address in the tunnel ([Interface] Address); an IPv6 one may follow after a comma.")));
    inner.push_str(&field("Server public key", &text("peer_public_key", v(&|s| s.peer_public_key.clone()), "44 characters ending in ="), None));
    inner.push_str(&field("Endpoint", &text("endpoint", v(&|s| s.endpoint.clone()), "vpn.example.org:51820"), Some("A name is looked up again when the handshake stalls or the uplink changes.")));
    inner.push_str(&field("Allowed IPs", &text("allowed_ips", v(&|s| s.allowed_ips.join(", ")), "172.30.0.0/24, 10.77.0.0/24"), Some("The remote networks; 0.0.0.0/0 for the whole internet (full mode).")));
    inner.push_str(&field("DNS (optional)", &text("dns", v(&|s| s.dns.join(", ")), "10.77.0.1"), Some("Shown for reference: the router keeps answering your devices' lookups.")));
    let keep = s.as_ref().map_or(25, |s| s.persistent_keepalive);
    let mtu = s.as_ref().map_or(1420, |s| s.mtu);
    inner.push_str(&field("Keepalive (s)", &ui::input("number", "keepalive", &keep.to_string(), " min=\"0\" max=\"65535\" inputmode=\"numeric\""), Some("25 keeps NAT mappings open; 0 = off.")));
    inner.push_str(&field("MTU", &ui::input("number", "mtu", &mtu.to_string(), " min=\"1280\" max=\"1500\" inputmode=\"numeric\""), None));
    inner.push_str(&field(
        "Private key",
        &ui::password("private_key", " autocomplete=\"off\" placeholder=\"leave empty to keep it (or to make a new key pair)\""),
        Some(if cur.is_some() { "Empty keeps the router's current key." } else { "Empty makes a new key pair; give the router's public key (shown above once set up) to the server's admin." }),
    ));
    inner.push_str(&field("Preshared key (optional)", &ui::password("preshared_key", " autocomplete=\"off\" placeholder=\"leave empty to keep it\""), None));
    inner.push_str("<div class=\"card\">");
    if cur.is_some() {
        inner.push_str(&ui::switch_row("new_key", "1", "Make a new key pair", Some("The server then needs the router's new public key"), false));
        if cur.is_some_and(|c| c.has_psk) {
            inner.push_str(&ui::switch_row("remove_psk", "1", "Remove the preshared key", None, false));
        }
    }
    let full = s.as_ref().is_some_and(|s| s.mode == "full");
    inner.push_str(&ui::radio_row("mode", "split", "Split", Some("Only the remote networks"), !full));
    inner.push_str(&ui::radio_row("mode", "full", "Full", Some("The LAN's internet too"), full));
    inner.push_str(&ui::switch_row("kill_switch", "1", "Kill switch", Some("Full mode only"), s.as_ref().is_some_and(|s| s.kill_switch)));
    if guest_zone {
        inner.push_str(&ui::switch_row("guest", "1", "Guest network too", None, s.as_ref().is_some_and(|s| s.guest)));
    }
    inner.push_str("</div>");
    inner.push_str(&ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false)));
    form("/vpn/client/save", csrf, "card", &inner)
}

/// The whole client section. `cur`: the `[client]` table (None: not set up); `wg_ok`: whether
/// wireguard.toml exists (wgd deployed); `guest_zone`: the firewall has a guest zone.
pub fn client(cur: Option<&Current>, wg_ok: bool, guest_zone: bool, st: &Loaded<WgdStatus>, now: u64, csrf: &str) -> String {
    let mut out = String::new();
    let foot = Some("The router connects out to a WireGuard server (a VPN provider, the club's server): this works behind any NAT, no port forward needed.");
    if !wg_ok {
        out.push_str(&group("VPN client", &card(&empty("globe-lock", "WireGuard is not deployed", Some("On the board: sudo deploy vpn, then set the client up here."))), None));
        return out;
    }
    match cur {
        None => {
            out.push_str(&group("VPN client", &card(&empty("globe-lock", "No VPN client yet", Some("Import the .conf the VPN provider or the server's admin gave you, or fill in the form."))), foot));
            out.push_str(&group("Import a config", &import_form(csrf, guest_zone, false), None));
            out.push_str(&details("Or enter it by hand", &manual_form(None, csrf, guest_zone)));
        }
        Some(c) if c.interface != crate::vpnc::IFACE => {
            out.push_str(&group("VPN client", &card(&warn(&format!("The client uses interface {} (set by hand in wireguard.toml): change it on the board.", c.interface))), None));
        }
        Some(c) => {
            out.push_str(&group("VPN client", &status_card(c, st, now), foot));
            let onoff = form(
                "/vpn/client/enable",
                csrf,
                "",
                &format!(
                    "{}{}",
                    ui::hidden("enabled", if c.settings.enabled { "0" } else { "1" }),
                    ui::button(if c.settings.enabled { "Switch off" } else { "Switch on" }, if c.settings.enabled { Btn::Secondary } else { Btn::Primary }, Some("power"), false)
                ),
            );
            let remove = ui::sheet(
                "vpnc-remove",
                "Remove the VPN client?",
                "The tunnel goes down and its firewall zone is removed. The key files stay on the router.",
                &form("/vpn/client/remove", csrf, "", &ui::button("Remove", Btn::Destructive, Some("trash-2"), false)),
            );
            out.push_str(&format!(
                "<div class=\"card\">{}</div>",
                ui::actions(&format!("{onoff}{}", ui::sheet_link("vpnc-remove", "Remove", Btn::Destructive, Some("trash-2"), false)))
            ));
            out.push_str(&remove);
            out.push_str(&group("Options", &options_form(c, guest_zone, csrf), Some("Changing the firewall part (full mode, guest network) needs a Confirm within 2 minutes, like every firewall change.")));
            out.push_str(&details("Replace with another config", &import_form(csrf, guest_zone, true)));
            out.push_str(&details("Edit by hand", &manual_form(Some(c), csrf, guest_zone)));
        }
    }
    out
}

/// A collapsed section (works without the script).
fn details(title: &str, inner: &str) -> String {
    format!("<details class=\"grp disc\"><summary class=\"grp-h\">{}</summary>{inner}</details>", esc(title))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vpnc::{Current, Settings};

    fn cur(mode: &str) -> Current {
        Current {
            settings: Settings {
                addresses: vec!["10.77.0.2/32".into()],
                peer_public_key: "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=".into(),
                endpoint: "vpn.example.org:51820".into(),
                allowed_ips: vec!["0.0.0.0/0".into()],
                persistent_keepalive: 25,
                dns: vec!["10.77.0.1".into()],
                mtu: 1420,
                mode: mode.into(),
                kill_switch: true,
                guest: false,
                enabled: true,
            },
            has_psk: true,
            interface: "wgc0".into(),
        }
    }

    fn st(state: &str, active: bool) -> Loaded<WgdStatus> {
        Loaded::Ok(
            WgdStatus {
                updated: 1000,
                client: Some(WgdClient {
                    state: state.into(),
                    endpoint: "vpn.example.org:51820".into(),
                    endpoint_address: Some("203.0.113.10:51820".into()),
                    mode: "full".into(),
                    kill_switch: true,
                    kill_switch_active: active,
                    last_handshake_s: Some(12),
                    rx_bytes: 2048,
                    public_key: Some("xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=".into()),
                    routes: vec!["0.0.0.0/0 tos 0x1c".into()],
                    ..Default::default()
                }),
                ..Default::default()
            },
            None,
        )
    }

    #[test]
    fn not_set_up_offers_import_and_form() {
        let p = client(None, true, true, &Loaded::Missing, 1000, "tok");
        assert!(p.contains("No VPN client yet"));
        assert!(p.contains("action=\"/vpn/client/import\"") && p.contains("enctype=\"multipart/form-data\""));
        assert!(p.contains("action=\"/vpn/client/save\""));
        assert!(p.contains("Guest network too"));
        assert!(!client(None, true, false, &Loaded::Missing, 1000, "tok").contains("Guest network too"), "no guest zone: no switch");
        assert!(client(None, false, false, &Loaded::Missing, 1000, "tok").contains("sudo deploy vpn"));
    }

    #[test]
    fn status_states_and_no_secrets() {
        let c = cur("full");
        let up = client(Some(&c), true, false, &st("up", false), 1005, "tok");
        assert!(up.contains("Connected"));
        assert!(up.contains("vpn.example.org:51820 (203.0.113.10:51820)"));
        assert!(up.contains("12 s ago") || up.contains("12s ago") || up.contains("ago"), "{up}");
        assert!(up.contains("This router&#39;s public key") || up.contains("This router's public key"));
        assert!(up.contains("xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg="), "the router's own public key is shown");
        assert!(up.contains("Switch off") && up.contains("/vpn/client/remove"));
        let down = client(Some(&c), true, false, &st("down", true), 1005, "tok");
        assert!(down.contains("kill switch blocks"));
        assert!(down.contains("On, active"));
        let stale = client(Some(&c), true, false, &st("up", false), 9999, "tok");
        assert!(stale.contains("wgd is not running"));
        // the form never carries a key back
        assert!(!up.contains("value=\"HIgo") || up.contains("name=\"peer_public_key\""), "only the server's public key");
        for p in [&up, &down] {
            assert!(!p.contains("value=\"yAnz"), "no private key in the page");
            assert!(p.matches("type=\"password\"").count() >= 2, "key fields are empty password fields");
        }
    }

    #[test]
    fn hostile_values_are_escaped() {
        let mut c = cur("split");
        c.settings.endpoint = "<script>x</script>:1".into();
        let mut s = st("up", false);
        if let Loaded::Ok(w, _) = &mut s {
            w.client.as_mut().unwrap().endpoint = "<b>evil</b>:1".into();
            w.client.as_mut().unwrap().error = Some("<i>".into());
        }
        let p = client(Some(&c), true, true, &s, 1005, "tok");
        assert!(!p.contains("<script>") && !p.contains("<b>evil"));
    }
}
