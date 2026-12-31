# Runtime status files (shared contract between the daemons, rweb, rdash and rtui)

All are JSON, written atomically (temp file + rename), mode 0644, refreshed at least every 5 s while the
daemon runs and on every state change. Readers must ignore unknown fields. `"version": 1` everywhere.

## /run/routerd/status.json  (routerd)
{"version":1,"updated":<unix s>,
 "lans":[{"name":"lan","interface":"wlan0","address":"10.42.0.1/24"},{"name":"guest","interface":"wlan0g","address":"10.43.0.1/24"}],
 "leases":[{"lan":"lan","ip":"10.42.0.105","mac":"aa:bb:..","hostname":"mac","expires_in":3511,"static":false}],
 "dns":{"upstreams":["192.168.2.1:53"],"cache_entries":120,"hits":5000,"misses":300,
        "blocked":42,"blocklist_domains":120000,"adblock":true}}
 "dns" also has "strict":{"until":<unix s>,"domains":283560} while Berserk mode is in force (added later;
 its lists loaded and its end ahead), absent otherwise.

IPv6 (added later; only with `[ipv6]` in routerd.toml, absent otherwise): each LAN that has IPv6
gets an `ipv6` object, and the document a top-level `ipv6`:
 "lans":[{"name":"lan",...,"ipv6":{"addresses":["2001:db8:0:10::1"],
          "prefixes":[{"prefix":"2001:db8:0:10::/64","source":"delegated","preferred_s":2700,"valid_s":5400,"deprecated":false},
                      {"prefix":"fd12:3456:789a::/64","source":"ula","preferred_s":0,"valid_s":7100,"deprecated":true}],
          "router_lifetime":1800}}, ...],
 "ipv6":{"ula":"fd12:3456:789a::/48","delegated":"2001:db8:0:10::/60"|null,"wan_default_route":true}
- `addresses`: the router's current (not deprecated) addresses on that LAN: its RDNSS/DNS server.
- `prefixes`: what the RAs carry now; lifetimes are the advertised ones (seconds, counting down).
  `source` is "delegated" (a /64 of wand's delegated prefix) or "ula". A deprecated prefix is
  advertised with preferred lifetime 0 until `valid_s` runs out, then disappears.
- `router_lifetime`: 0 = "not a default router" (the WAN has no IPv6 default route).

Per-device DNS filtering and static routes (added later; each array only when configured in
routerd.toml: `[[dns.profile]]`, `[[route]]`):
 "profiles":[{"name":"kids","macs":["02:aa:00:00:00:0a"],"categories":["adult","gambling"],"safesearch":true,
              "block":1,"allow":1,"domains":2,"queries":8,"blocked":3}],
 "categories":[{"name":"adult","domains":76843,"loaded":true,"error":null},
               {"name":"gambling","domains":0,"loaded":false,"error":"<dir>/gambling.txt is missing (the blocklists timer downloads it)"}],
 "neighbours":{"ok":true,"entries":2},
 "routes":[{"dest":"192.168.50.0/24","gateway":"10.42.0.101","interface":"wlan0"|null,"metric":100,
            "state":"installed"|"waiting"|"error","detail":null|"<text>"}]
- `domains` is the profile's own block list plus its loaded categories; `queries`/`blocked` count
  since routerd started (blocks are also counted in `dns.blocked`).
- `categories`: the fixed category files (`<category_dir>/<name>.txt`) some profile uses.
- `routes`: `waiting` = no interface or gateway not reachable yet (retried every 2 s); routerd's own
  routes carry rtm_protocol 82. Reader: rweb's Parental controls and Static routes pages.

## /run/apd/status.json  (apd)
{"version":1,"updated":<unix s>,"country":"IN",
 "aps":[{"role":"lan","interface":"wlan0","ssid":"ardn5","channel":36,"freq":5180,"width":20,"band":"5",
         "up_since":<unix s>,
         "clients":[{"mac":"..","signal_dbm":-57,"connected_s":197,"inactive_ms":804,"rx_bitrate_mbps":96.3,
                     "tx_bitrate_mbps":null,"rx_bytes":0,"tx_bytes":0}]},
        {"role":"guest","interface":"wlan0g", ...same fields...}]}

Wi-Fi schedule (added later; only with `[[schedule]]` or `[guest] until` in ap.toml):
 "schedule":{"main":"on"|"off","guest":"on"|"off"|"none","reason":null|"schedule"|"time limit",
             "next_change":<unix s>|null,"guest_until":<unix s>|null}
- A network that is scheduled off is absent from `aps`. Reader: rweb's Wi-Fi schedule page.

## /run/wand/state.json  (wand) — format defined in crates/wand/src/state.rs

Slow, not dead (added later): a WAN with `"healthy":false` has `"late_rtt_ms":6800.0` while its pings are answered, but
after wand's time limit: a jammed line. The number is how long the newest answer took. Absent while healthy, and when
nothing answers at all ("no internet"). Readers: rweb's overview, rdash and rtui.

IPv6 (added later; only with `[ipv6]` in wan.toml, absent otherwise): every IPv6 WAN in `wans`
gets an `ipv6` object, and the document a top-level `ipv6` (routerd reads `ipv6.delegated`):
 "wans":[{"name":"server",...,"ipv6":{"dhcp6":"bound"|null,"addresses":["2001:db8::5/64"],
          "delegated":[{"prefix":"2001:db8:0:10::/60","preferred_s":3000,"valid_s":6000}],
          "dns":["2001:db8::53"],"domains":["lab.example"],"router":"fe80::1"|null,"router_left_s":1700|null}}],
 "ipv6":{"uplink":"server"|null,"delegated":[{"prefix":"2001:db8:0:10::/60","preferred_s":3000,"valid_s":6000}],
         "default_route":true,"dns":["2001:db8::53"]}
- `uplink`: the WAN whose IPv6 the LANs follow (the active WAN if it has IPv6, else another one
  with carrier that has it). `delegated` is that WAN's prefixes, newest first, with the seconds
  left when the file was written (it is rewritten at least every 5 s while wand runs); empty
  means the LANs fall back to their ULA. `default_route`: some WAN has an RA default route.
- `dhcp6` is the client's state (init, soliciting, requesting, bound, renewing, rebinding), null
  while it does not run (no carrier).

## /run/wgd/status.json  (wgd)
{"version":1,"updated":<unix s>,"interface":"wg0","address":"10.44.0.1/24","listen_port":51820,
 "public_key":"base64","peers":[{"name":"phone","public_key":"base64","allowed_ips":["10.44.0.2/32"],
 "endpoint":"1.2.3.4:5678","last_handshake_s":12,"rx_bytes":0,"tx_bytes":0}]}

VPN client (added later; only with `[client]` in wireguard.toml, absent otherwise, so a server-only
config writes the file exactly as before): a top-level `client` object. The client's server is never
in `peers`.
 "client":{"enabled":true,"interface":"wgc0","addresses":["10.77.0.2/32"],
           "state":"up"|"connecting"|"down"|"no endpoint"|"disabled"|"error",
           "endpoint":"vpn.example.org:51820","endpoint_address":"203.0.113.10:51820"|null,
           "public_key":"base64 (the router's own client key: give it to the server)"|null,
           "peer_public_key":"base64","last_handshake_s":12|null,"rx_bytes":0,"tx_bytes":0,
           "mode":"split"|"full","kill_switch":true,"kill_switch_active":false,
           "allowed_ips":["0.0.0.0/0"],"routes":["0.0.0.0/0 tos 0x1c","203.0.113.10/32 via 10.55.0.1"],
           "dns":["10.77.0.1"],"mtu":1420,"since":<unix s>|null,"error":null|"<short text>"}
- `state`: `up` = a session younger than 180 s and no handshake initiation unanswered for 20 s;
  `connecting` = no handshake since the client started; `down` = it was up, now the session
  expired or the server stopped answering; `no endpoint` = the name does not resolve (retried);
  `error` = setting up the interface failed (`error` says why; retried every 30 s).
- `kill_switch` is on only in full mode; `kill_switch_active` = on and the tunnel not up (the
  LAN's internet is dropped, not sent to the WAN).
- `routes`: what wgd installed (rtm_protocol 83, main table); `tos 0x1c` = the full-mode route
  that only DSCP-7-marked LAN traffic takes. `since`: when `state` last changed.
- Never a private or preshared key. Rewritten with the rest every 5 s and at once when the
  client's state, endpoint or routes change. Readers: rweb's VPN page, `wgd status`, `deploy status`.

## /run/alertd/status.json  (alertd)
{"version":1,"updated":<unix s>,"temperature_c":43.4,"zone":"cpuss1-thermal","threshold_c":45.0,
 "state":"ok"|"hot","hot_since":<unix s>|null,"last_alert":<unix s>|null,
 "telegram":"ok"|"not configured"|"error: <short text>",
 "discord":"ok"|"not configured"|"error: <short text>"}
Rewritten every `interval_s` (default 10 s; not 5 s like the others).
- `temperature_c` (one decimal) and `zone` are the hottest watched zone. They are null only while
  no thermal zone can be read.
- `hot_since` is when the current hot period began: the first sample at or above the threshold.
  It is null while "ok".
- `last_alert` is the last "too hot" message (first or repeat). It is kept after recovery and is
  null until the first alert since alertd started.
- Neither secret ever appears here; the error texts are redacted.
- `discord` was added after `telegram`; readers should tolerate either key being missing.

## /run/botd/status.json  (botd)
{"version":1,"updated":<unix s>,"pid":1234,"started":<unix s>,"last_online_post":<unix s>|null,
 "discord":{"state":"ready","connected":true,"since":<unix s>|null,
            "session":{"resumable":true,"seq":42,"identifies":1,"resumes":0,"reconnects":0},
            "bot_user":"OSSC Router","latency_ms":87,"last_event":<unix s>|null,
            "last_error":{"time":<unix s>,"message":"<short text>"}|null,
            "commands_served":5,"commands_denied":1,"notifications_sent":3,"notifications_failed":0}|null,
 "telegram":{...same fields; "session" is null, "bot_user" is "@OSSCRTBot"...}|null,
 "telegram_allowed":[5550001,-1001234567890],
 "access_requests":[{"chat_id":7770007,"type":"private"|"group"|"supergroup"|"channel"|"unknown",
                     "name":"First Last or group title","username":"alice"|null,"last_seen":<unix s>,"count":2}]}
- A frontend is null when it is not configured (no table in botd.toml, or an empty token file).
- `state`: discord `starting`, `connecting`, `identifying`, `resuming`, `ready`, `backoff`,
  `fatal`, `stopped`; telegram `starting`, `polling`, `backoff`, `fatal`, `stopped`.
- No token, session id or message text ever appears here; `last_error.message` is redacted and at
  most 200 characters. Chat ids appear only in the two Telegram access fields below (added for
  rweb's Telegram access page; readers must tolerate both being missing).
- `telegram_allowed`: `[telegram] allowed_chat_ids` as botd runs with it (from its config at start;
  `[]` without a [telegram] table). rweb compares it with botd.toml to show a pending restart.
- `access_requests`: chats that sent /start or /id without being allowed: the last 20 distinct
  chats (deduplicated by `chat_id`; the one seen least recently is dropped first), newest first.
  `name` is "First Last" for a person and the title for a group, written by a stranger: control
  and bidi-override characters removed, at most 64 characters (+ "…"); readers must escape it.
  `username` is `[A-Za-z0-9_]{1,32}` or null. `count` counts every /start and /id (replies stay
  limited to one a minute). An entry stays after the chat is allowed (rweb shows its name), and the
  list survives restarts (`$STATE_DIRECTORY/access-requests.json`, 0600, saved at most once a
  minute and at stop).
- `last_online_post` is this run's "router online" post (null until then). Rewritten every 5 s
  and on connection state changes.

## /run/sqmd/status.json  (sqmd)
{"version":1,"updated":<unix s>,"enabled":true,"state":"active"|"waiting"|"disabled"|"error"|"stopped",
 "interface":"usb0"|null,"mode":"cake"|"fallback"|null,"fallback_reason":"<short text>"|null,
 "download_kbit":76500,"upload_kbit":225000,
 "egress":{"device":"usb0","qdisc":"cake"|"htb+fq_codel","kbit":225000,"sent_bytes":0,"sent_packets":0,
           "drops":0,"overlimits":0,"backlog_bytes":0,"qlen":0}|null,
 "ingress":{...same fields; "device" is the ifb, e.g. "ifb4wan"...}|null,
 "ingress_note":"<why downloads are not shaped>"|null,"error":"<short text>"|null,
 "options":{"diffserv":"diffserv4","nat":true,"per_host_fairness":true,"wash":true,"ack_filter":"off",
            "linklayer":"ethernet","overhead":38|null,"mpu":84,"rtt_ms":100},
 "auto":{"state":"quiet"|"adjusting"|"no answers"|"waiting"|"error","delay_ms":6|null,"base_rtt_ms":9|null,
         "download":{"kbit":183000,"min_kbit":1000,"max_kbit":250000,"cuts":2}|null,"upload":{...}|null,
         "error":"<short text>"|null}}
- `state`: `waiting` = enabled but no default route through a WAN interface yet; `error` = the last
  apply failed (`error` says why; retried every 30 s); `disabled` = `enabled = false` in sqm.toml.
- `mode` is `fallback` when htb + fq_codel shapes at least one direction: either configured
  (`qdisc = "fq_codel"`, `fallback_reason` null) or because the kernel refused cake
  (`fallback_reason` = the request and the kernel's errno/message).
- `egress` is uploads (root qdisc of the WAN), `ingress` downloads (root qdisc of the ifb the WAN's
  ingress is redirected to); null when that direction is not shaped (rate 0, or `ingress_note`).
- `auto` is there only with `auto = true` in sqm.toml (added 2026-12-31). `download`/`upload`: the rate now, its
  range and how often it was cut since the start; null = not shaped. `download_kbit`/`upload_kbit` above stay the
  configured ones (where it starts), `egress`/`ingress` `kbit` are what is in place. `delay_ms` = the extra delay now,
  `base_rtt_ms` = the usual round trip. `error` = it cannot ping (`error` says why); the rates stay.
- Counters are the root qdisc's since it was (re)created: they restart on a WAN change or reload (not when the
  automatic rates move). Rewritten every 5 s and on every change.
- Readers: rdash and rtui (On/Auto and the rates now) and rweb's SQM page (`[status] sqmd`). It counts the file as current while `updated` is at
  most 30 s old (or `state` is `stopped`/`disabled`); every field may be missing or null.

## /run/upnpd/status.json  (upnpd)
{"version":1,"updated":<unix s>,"enabled":true,"state":"running"|"no wan"|"disabled"|"stopped",
 "wan_interface":"usb0"|null,"external_ip":"10.55.0.23"|null,
 "interfaces":[{"name":"wlan0","address":"10.42.0.1/24"|null,"state":"ok"|"down"|"missing"|"no address"|"error: ..."}],
 "http_port":5000,"igd_version":1,"upnp":true,"natpmp":true,"pcp":true,
 "mappings":[{"protocol":"TCP"|"UDP","external_port":8080,"internal_ip":"10.42.0.105","internal_port":8080,
              "description":"<client text>","enabled":true,"expires_in":3511,"expires":<unix s>,
              "source":"upnp"|"natpmp"|"pcp"}],
 "limits":{"max_mappings":64,"max_per_client":16,"min_lease_s":120,"max_lease_s":3600,
           "external_ports":"1024-65535","internal_ports":"1024-65535"},
 "counters":{"requests":0,"mappings_added":0,"refused":0,"rate_limited":0,"expired":0},
 "firewall":"ok"|"error: <short text>"}
- `description` is written by a LAN client (UPnP NewPortMappingDescription): control and
  bidi-override characters removed, at most 64 characters; readers must HTML-escape it.
  NAT-PMP/PCP mappings get "NAT-PMP TCP 8080" / "PCP UDP 9000".
- `mappings` is sorted by protocol, then external port (the order of GetGenericPortMappingEntry).
  Mappings are in memory only: empty after a restart or reload (clients renew them).
- `external_ip` is what clients are told: `external_ip` from upnp.toml, or the WAN's own address
  (here a 10.55.0.x address behind the server's NAT).
- `firewall`: the last update of `table ip rustino_upnp` (nft). Rewritten every 5 s and on every
  change.
- Reader: rweb's UPnP page (`[status] upnpd`): the mappings only while `updated` is at most 30 s
  old; `description` is HTML-escaped and stripped of control characters there.

## /run/ledd/status.json  (ledd)
{"version":1,"updated":<unix s>,"level":0..7|null,"wanted":0..7,"night":true|false,
 "next_change":<unix s>|null,"mcu":"ok"|"error: <short text>"}
- `level` is what the MCU sketch reported (`led_get`), null until it answered; `wanted` what
  ledd computes from led.toml and the local time (night mode). `mcu` says why the MCU is not
  reached (no router socket, or a sketch without `led_level`). 0644, removed when ledd stops.
  Reader: rweb's LED page.
- Added with sketch v4 (readers must tolerate them missing): `"router_up":true|false` (apd's status was
  fresh once: the sketch was told to stop its boot run), `"effects":"waiting"|"ok"|"unsupported"|"error: <text>"`
  (`unsupported`: a sketch without `led_mode`), `"known_devices":<n>` (MACs seen on the Wi-Fi, never listed
  here), `"hearts":<n>` (since ledd started), `"last_heart":<unix s>|null`, `"hellos":<n>`, `"last_hello":<unix s>|null`
  (Tux waved at a known device back after 5 min or more), `"lcd":"ok 0x27"|"no LCD attached"|"waiting"|
  "unsupported"|"off"|"error: <text>"` (the 16x2 LCD of sketch v5), `"demos":{"matrix":[[<name>,<label>],..],
  "lcd":[[<name>,<label>],..]}` (what the LED page's Demo card offers), `"last_demo":"<what>: <outcome>"|null`,
  `"last_demo_at":<unix s>|null` (since ledd started; added 2026-12-16).

## /run/ddnsd/status.json  (ddnsd)
{"version":1,"updated":<unix s>,"enabled":true,
 "state":"ok"|"disabled"|"waiting"|"updating"|"backoff"|"fatal"|"error"|"stopped",
 "provider":"duckdns"|"cloudflare"|"dyndns2"|"custom"|null,"hostname":"myrouter.duckdns.org"|null,
 "ipv4":{"detected":"203.0.113.7"|null,"published":"203.0.113.7"|null,
         "source":"https://api.ipify.org/"|null,"checked":<unix s>|null,"error":null|"<short text>"}|null,
 "ipv6":{...same fields; "source" is "wand"...}|null,
 "last_update":{"time":<unix s>,"ok":true,"result":"good"|"nochg"|"badauth"|"nohost"|"911"|"http 503"|"network"|...,
                "message":"<short provider text, redacted, <=200 chars>"}|null,
 "last_success":<unix s>|null,"next_attempt":<unix s>|null,"failures":0,
 "fatal":null|"<why updates stopped, e.g. badauth: the provider refused the user name or password>"}
- `ipv4`/`ipv6` are null when that family is off in ddns.toml. `detected` keeps the last good
  answer while detection fails (`error` says why); `published` is what the provider has now
  (kept across restarts in `$STATE_DIRECTORY/state.json`). `source` is the echo service as
  scheme://host/path (never a query).
- `state`: `waiting` = no address detected yet, or an update waits for `min_interval_s`;
  `backoff` = retrying after an error (`next_attempt`, `failures`); `fatal` = stopped after a
  fatal answer until the config or secret changes or `systemctl reload ddnsd` (`next_attempt`
  null); `error` = no or unusable secret (`fatal` says why); `stopped` = written at a clean exit.
- `provider`/`hostname` are as configured, also while disabled (null if absent).
- Neither the secret nor a URL query ever appears here. Rewritten on every change and at least
  every 60 s (not every 5 s); readers should treat it as current while ddnsd runs. Reader: rweb's
  Dynamic DNS page.

## Zones / subnets (fixed; rfw's firewall.toml uses the same)
lan   wlan0   10.42.0.0/24   (apd, routerd)
guest wlan0g  10.43.0.0/24   (apd, routerd; isolated from lan by rfw)
vpn   wg0     10.44.0.0/24   (wgd)
vpnc  wgc0    (the tunnel's address from [client])   (wgd's VPN client; added by the VPN page)
wan   usb0, enx*             (wand)
