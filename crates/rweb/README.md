# rweb: the router's web admin page

rweb is the UNO Q router's admin page, the counterpart of OpenWrt's LuCI. It is server-rendered
HTML that works without JavaScript (a small optional script only enhances it), made for a phone
first. Unlike LuCI it never runs as root: the page is
served by an unprivileged process, and changes go through a small root helper that accepts only a
fixed set of edits. Diagnostics (ping, traceroute, DNS lookup) run in a second small helper,
`rweb-diag`, which is not root either.

The page is branded **OSSC Router**, for the OpenSource Students Club DBIT (Don Bosco Institute of
Technology Bangalore), and every page ends with "Managed by Pavan Gowda S K, Mithun Gowda B.".

## Pages

| Page | Shows | Can change |
|---|---|---|
| Overview | a hero with the state at a glance (Online / Internet is slow / No internet / No uplink, how, devices, uptime), download and upload now with 10-minute sparklines, Wi-Fi clients, temperature with a meter towards the alert threshold, quick actions; then Wi-Fi clients, temperature (alertd's reading, alert threshold and Telegram status; the CPU sensor while alertd is not running), uptime; load, memory, hottest sensor; WAN state, active uplink and failover (wand; until wand is deployed, a note that NetworkManager runs the WAN); Wi-Fi networks, channel, width, client count (apd); leases, DNS cache and blocking stats (routerd) | — |
| Devices (`/clients`) | a filter (with the script), every device: name, IP, MAC, main/guest, signal, link rate, connected time, data in/out, lease left (routerd leases merged with apd's stations), connected ones first; on a phone two lines each, the rest behind the three dots; why a device has no network now (access control, parental controls) | Block / Unblock (access control's block list; never the device you are using) |
| Wi-Fi schedule (`/wifi-schedule`) | apd's schedule state (main/guest on or off, why, next change), the off times, the guest network's time left | add/remove an off time (guest only, or all Wi-Fi; days, off, on again; overnight); guest network on for 1-24 h, or no limit (`[guest] until`) |
| Address reservation (`/reservations`) | reservations (name, MAC, address, in/outside the pool, online), current devices without one | reserve a current address, add one (MAC, address, name = DNS name), remove (routerd `[[dhcp.static]]`) |
| Static routes (`/routes`) | routes with routerd's state (installed / waiting / error), the kernel routing table (`/proc/net/route`, `ipv6_route`) | add (network, gateway, LAN for a link-local gateway, metric), remove (routerd `[[route]]`) |
| Access control (`/access`) | on/off, which list is in force, the block and allow lists (names from the leases, this device marked) | off / block list / allow list; add (pick a device or type a MAC) / remove (rfw `[access]`) |
| Parental controls (`/parental`, `/parental/profile?name=`) | profiles: devices, online or why not (paused, outside its times, next allowed), times, content filter, devices without network now; per profile routerd's lookups/blocked | add/delete a profile; devices; pause now / 1 h / 2 h / until HH:MM / resume; internet times (windows of days + from/to, overnight); content filter: categories, SafeSearch, always/never block lists |
| IP & MAC binding (`/ipmac`) | bindings with the lease now (matches / another address / not seen) | add, remove, import all current devices (rfw `[[ipmac]]`) |
| DMZ (`/dmz`) | a warning, on/off and the host | on/off, the host (a main-network device) |
| Berserk mode (`/berserk`) | on until when (from routerd's status), what it does, whether the server is limited | on for an hour (`berserk_s`), stop now (rfw `[berserk]`; routerd's `strict_until` follows with the Confirm) |
| Time (`/time`) | local time, UTC, zone and offset, wand's SNTP state | the time zone (`timedatectl`), the time servers (wand `[time] servers`) |
| System log (`/logs`) | the journal of one service (or all, or the kernel), by level and a text filter, newest last (through rweb-log) | — |
| Administration (`/admin`) | the session timeout | the admin password (the current one needed), the inactivity timeout (rweb.toml `session_idle_s`) |
| LED matrix (`/led`) | ledd: brightness now, night mode, next change, whether the MCU answers (and a note when the sketch lacks the RPC) | brightness 0-7, night mode (days, from, to, night brightness) (ledd's led.toml) |
| Statistics | charts over 10 min, 24 h or 30 days (`/stats?range=10m\|24h\|30d`): traffic per interface (wan, lan, guest, vpn), CPU, memory, temperature, DNS queries/blocked/cache hits; Wi-Fi devices and VPN peers by traffic (rate now, last 24 h) | — |
| Wi-Fi | name, country (read-only), what is running, the band in use | main network name and password; guest network on/off, name, password; band: 5 GHz (default) or 2.4 GHz |
| Network | uplinks in priority order with live state (no `wan.toml` yet: a note that NetworkManager manages the WAN until wand is deployed); DNS servers in use | reorder uplinks, enable/disable one; DNS servers (`resolv.conf` or up to 4 IPv4) |
| Firewall | SSH-from-WAN state, port forwards | allow/block SSH from WAN; add/remove port forwards (WAN → LAN only) |
| DNS blocking | blocked count, list size | blocking on/off for main and guest; own allow/deny lists |
| SQM (`/sqm`) | sqmd: on/off/waiting/error, interface, cake or the htb + fq_codel fallback (and why), what the automatic speed is doing, per direction the rate now, bytes sent, drops, queue; the uplink's highest rates seen (Statistics) as a hint | on/off, download and upload rate (Mbit/s; 0 = not shaped) |
| UPnP (`/upnp`) | a security warning; upnpd: state, WAN, the external address clients are told, protocols, its nft table, whether the firewall lets mappings in; the active mappings (description from the device, escaped); limits and counters; a pending firewall Confirm | on/off (upnp.toml and firewall.toml `[upnp]` together) |
| VPN | WireGuard server and peers (wgd); the VPN client: state (connected / connecting / down, kill switch active), endpoint, handshake, traffic, routes, the router's public key; a pending firewall Confirm | client: import a wg-quick .conf (pasted or uploaded), or the form; split/full, kill switch, guest network too; on/off; remove (peers: `sudo wgd peer add NAME` on the board) |
| Dynamic DNS (`/ddns`) | ddnsd: state, detected and published addresses, last update and its answer, next check, why it stopped; the note that behind NAT the upstream needs a port forward | provider (DuckDNS, Cloudflare, dyndns2, custom URL), host name, token/password (write-only), IPv4/IPv6, intervals; on/off; update now |
| System | which services are running (status-file freshness, alertd included), temperature alerts (reading, zone, threshold, state, Telegram status, last alert), temperatures, the scheduled reboot | reboot; scheduled reboot (days, time; rweb-reboot.timer) |
| Diagnostics (`/diag`) | the running or finished run (output in a monospace block, "check internet" as a list of checks), the last 8 runs | ping, traceroute, DNS lookup (A/AAAA, PTR for an address) to a host, IPv4/IPv6/automatic; check internet |
| Backup (`/backup`) | the settings files there are; a prepared backup with secrets; an uploaded backup: what each file would change (keys by name), the result of every daemon's checker | download a backup (with passwords and keys after the admin password); restore one (after the check, with the admin password) |
| Telegram access | botd's Telegram bot (state, @name, pending restart), chats asking for access (from botd's status: name, @username, type, id, how often, when), allowed chats, the chat that gets alertd's temperature alerts | Allow / Ignore a request, add a chat by id, remove a chat (confirmation sheet; not the alerts chat), choose the alerts chat |
| Changes | queued changes and the result of each (details folded; what failed is always shown) | — |
| More (`/more`) | on a phone: the sections outside the tab bar, the theme, log out | theme |
| Components (`/ui`) | every UI component with made-up values (a visual test page) | demo forms only (they change nothing) |

Data comes from the status files in `docs/status-files.md` (`/run/routerd/status.json`,
`/run/apd/status.json`, `/run/wgd/status.json`, `/run/alertd/status.json`,
`/run/botd/status.json`, `/run/sqmd/status.json`, `/run/upnpd/status.json`) and wand's
`/run/wand/state.json`. A missing or unreadable file is shown as such; partial files and unknown
fields are fine.

## Look

- Monochrome, in the manner of macOS and iOS: black, white and greys only (the OSSC logo keeps its
  colours). Light and dark follow the system (`prefers-color-scheme`); the admin can pin one with
  the Auto / Light / Dark control (sidebar, More page) or the toolbar button. The choice is a
  cookie (`rweb_theme`, a year): the script sets it without a reload; without the script the
  buttons post to `/theme` (CSRF-checked) and come back to the same page.
- Font: Geist Mono (Vercel, SIL OFL 1.1, `assets/fonts/OFL.txt`), the Latin subset of the variable
  font (weights 100-900, 23 kB woff2, from the Google Fonts distribution), `font-display: swap`,
  system fallbacks. Icons: a subset of Lucide (ISC, `assets/icons/LICENSE`) as inline SVG symbols,
  stroked in the text colour; each page carries only the symbols it uses. No emoji anywhere (a test
  scans every page; Telegram names written by strangers are stripped of emoji).
- Wide screens (800 px and up): a macOS System Settings layout, with a translucent sidebar (logo,
  name, hostname, sections with icon tiles, theme, log out) and a translucent sticky toolbar
  (backdrop blur) that shows the page title once the large title scrolls away. Phones: a compact
  header and an iOS tab bar (Overview, Devices, Statistics, Wi-Fi, More) with safe-area insets.
- Components (`src/ui.rs` + `style.css`, all on `/ui`): inset grouped lists with hairline
  separators, rows with icon tiles, key/value lists, buttons (primary, secondary, destructive,
  ghost, icon-only, small; pressed and busy states), switches, segmented controls, text fields,
  selects, a stepper, password reveal, stat tiles, badges, progress bars and rings, sparklines,
  tables that become lists on a phone, empty states, banners (info, warning, error), the
  post-redirect status line (a toast with the script), confirmation sheets (`:target`, so they work
  without the script; Escape closes them with it), skeletons, the statistics charts (theme colours
  from CSS classes; series 2 dashed). 16 px form fields, 44 px touch targets on touch screens.
- Motion: short transitions, cross-document View Transitions (`@view-transition`), all off with
  `prefers-reduced-motion`. No layout shift: images and charts have their size up front.
- **You stay where you are.** Every form returns to the page it is on (`?queued=<id>`), never to another one. With the
  script (`/app.js`) nothing reloads: it sends the form in the background, asks `GET /api/change?id=<id>` until `rweb apply`
  has written the result, says it in one line and renews the page's content in place (scroll position, open
  sheets and half-typed forms are kept). `/api/change` needs the session, changes nothing and does not count as activity.
  If the router does not answer (the Wi-Fi restarts with the change), it waits up to 10 minutes. Login, logout, backup files and
  diagnostics are sent the ordinary way. A login returns to the page you were on (the script remembers it; `safe_next` checks it).
- **Every answer closes its connection** (`Connection: close`), so each request comes over a new one: after a firewall
  change, a page that loads and a Confirm that arrives mean that new connections still get in. One opened before the change
  would pass the firewall anyway and prove nothing.
- **Confirm bar:** while a firewall change waits for its Confirm, every page has a bar at the bottom with the time left
  (`pages::confirm_bar`, built in `render`). Its `back` field returns to the same page and goes through `safe_next`.
- The More list and the sidebar keep their scroll position (`sessionStorage`); a phone's toolbar has a way back to More.
- Otherwise the script (20 kB, 6.6 kB gzipped) only enhances, and every page and form works without it: theme without
  reload, the overview's numbers refreshed every 5 s from `GET /api/live` (JSON, the same session, changes nothing, paused while
  the tab is hidden), busy buttons, Escape for sheets, the device filter, password reveal, steppers.
- Assets come from the binary: `/style.css` and `/app.js` (gzipped at build time by build.rs and
  sent gzipped when the browser accepts it, `Vary: Accept-Encoding`), `/font/geist-mono.woff2`,
  `/logo.png` (256 px, also the iPhone home-screen icon), `/favicon.png` (64 px). Pages link them
  with `?v=<hash>` and they are served with `Cache-Control: public, max-age=31536000, immutable`,
  so a phone fetches them once per build. They need no login (the login page shows them).
- Page weight: 3-18 kB of HTML for most pages (SQM 12 kB, UPnP 13 kB, Diagnostics 13 kB, Backup
  14 kB; Components 32 kB); Statistics carries its charts, 38 kB (10 min), 71 kB (24 h) and 69 kB
  (30 days) with full histories (a test measures it). The stylesheet is 35 kB (8.5 kB
  gzipped, cached), the font 23 kB (cached), the script 20 kB (6.6 kB gzipped, cached).
- A page with something still running (a diagnostic, a backup check, a backup being prepared)
  reloads itself every second: with the script (`data-reload`), and without it through a
  `<meta http-equiv="refresh">` inside `<noscript>`; a bar shows that it runs.

## Temperature alerts (alertd)

alertd watches the CPU temperature and sends Telegram (and Discord) alerts; rweb only shows what it
reports in `/run/alertd/status.json` (`[status] alertd`, contract in `docs/status-files.md`):

```json
{"version":1,"updated":1797000000,"temperature_c":47.2,"zone":"cpuss1-thermal","threshold_c":45.0,
 "state":"hot","hot_since":1796999820,"last_alert":1796999880,"telegram":"ok","discord":"not configured"}
```

- While `state` is `"hot"`, every page (the login page too) starts with a red banner:
  "Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago". `telegram` and
  `discord` are `"ok"`, `"not configured"` or `"error: <text>"` (either may be absent). The banner
  names the channels that sent the alert ("Telegram and Discord alerts sent …"), those that failed
  ("Discord alert failed"), and "not configured" only if no channel is set up. It never shows an
  error text; that is shown (escaped) on the logged-in Overview and System pages.
- The Overview's temperature tile shows alertd's reading, the threshold and each channel's status.
- alertd counts as running while `updated` (else the file's modification time) is at most 60 s old.
  A missing, unreadable or older file shows no banner and no error box: only the System page says
  "alertd ... not running". Every field may be missing or null; unknown fields are ignored; rweb
  never recomputes "hot" from the numbers.
- rweb runs as a dynamic user: the file must be world-readable (`/run/alertd` 0755, the file 0644).

## Statistics

The Statistics page is a small `luci-app-statistics` + `nlbwmon`. A task inside rweb samples every
`[stats] interval_s` (5 s):

- **Interfaces** `wlan0`, `wlan0g`, `usb0`, `enx*`, `wg0` (at most 8): bytes, packets, errors and
  drops from `/sys/class/net/<if>/statistics/*`. Rates use the measured time between samples.
- **CPU** busy % from `/proc/stat` deltas; **memory** used/available (`/proc/meminfo`); **load**;
  the **hottest thermal zone** (`/sys/class/thermal`).
- **DNS** queries/s, cache hits %, blocked/s from routerd's counters; **Wi-Fi devices** (apd's
  per-station bytes, named from routerd's leases) and **VPN peers** (wgd), keyed by MAC / key.

These are plain files, so they work inside rweb.service's sandbox (no netlink, `ProtectProc=invisible`).
Counter resets never show as spikes. A counter that goes down counts as 0 for that interval: an
interface recreated (also detected by its `ifindex`), a daemon restarted, or a Wi-Fi client
reconnected (also detected by its `connected_s`). The first sample after that is a new baseline. The
daemons' counters are compared between versions of their status file, over the files' modification
times, so sampling faster than they write (every 5 s) does not saw-tooth.

**Kept:** every sample for 10 min, 1-minute means for 24 h, hourly means for 30 days (interface
rates, CPU, memory, temperature, DNS). Devices: the rate now and hourly totals for 24 h, at most 64
Wi-Fi devices and 32 peers; the device seen least recently goes first. The history takes about
0.3 MB of memory (columns are allocated in full up front, so it does not grow).

**Saved** to `stats.json` in the state directory (`/var/lib/rweb`, `[stats] state_file` to change it)
every 15 minutes and when rweb stops (SIGTERM). The file is about 0.2-0.5 MB of JSON with integer
values, written atomically (temp file, fsync, rename) with mode 0600: about 100 writes a day. It has a
`"version"`. A file that does not load is renamed to `stats.json.corrupt`, and rweb starts empty.
The board has no RTC, so after a boot the clock can be behind the saved data until wand sets it.
Until then only the live values update, and the history waits. If the clock stays behind for 6 hours,
the saved data is taken to be from a wrong clock, and its "future" part is dropped.

## Security model

- **Network:** listens on the LAN address only (`10.42.0.1:80`). rfw rejects WAN input except SSH and
  guest input except DHCP/DNS/ping; the unit adds `IPAddressAllow=localhost 10.42.0.0/24`.
  Requests whose `Host` header is not the LAN IP, `router.lan`, `router` or `ossc.local` are refused
  (DNS rebinding).
- **Process:** `DynamicUser=yes`, no capability except `CAP_NET_BIND_SERVICE`, `ProtectSystem=strict`,
  `NoNewPrivileges`, `MemoryDenyWriteExecute`, `@system-service` syscalls only. It reads the status
  files, the world-readable configs and a few `/proc` and `/sys` files (statistics); it cannot read
  the password and key files (0600 root). Only a backup "with passwords and keys" contains them:
  `rweb apply` (root) reads them after checking the admin password itself, and leaves the file in
  rweb's state directory for one download (deleted after it, or after an hour). It writes only
  its state directory (queued changes, uploaded backups, `stats.json`).
- **Login:** one admin account. `sudo rweb passwd` stores an argon2id hash (m=19 MiB, t=2, p=1) in
  `/etc/rustino/rweb.passwd` (0640 root), passed to rweb as the systemd credential `rweb-passwd`.
  Five failed logins per minute from one address block it for 30 s, then 60 s, 120 s ... up to 15 min.
  Sessions: 256-bit random token in an `HttpOnly; SameSite=Strict` cookie, kept server-side, logged
  out after 30 min idle or 12 h. The overview's background refresh (`GET /api/live`) checks the
  session without counting as activity, so a page left open still logs out. Every form carries a per-session CSRF token (constant-time check).
- **Browser:** `Content-Security-Policy: default-src 'none'; style-src 'self'; img-src 'self';
  font-src 'self'; script-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors
  'none'; base-uri 'none'` (only the one script file from rweb itself, no inline script or style,
  no eval; `font-src` for Geist Mono, `connect-src` for the script's own requests (`/api/live`, `/api/change`, the forms); the charts and
  icons are inline SVG with presentation attributes and classes), `X-Frame-Options: DENY`, `nosniff`, `no-referrer`, `no-store` on pages (the
  versioned assets are cached). A test pins the exact policy. Every value from a status file or
  config is HTML-escaped; the tests render every page with hostile hostnames, SSIDs, peer names,
  thermal zones and Telegram errors.
- **Plain HTTP on the LAN:** like LuCI's default. The cookie has no `Secure` flag for that reason.
  Anyone who can sniff the main Wi-Fi (they know its WPA2 password) could see a session. TLS is a
  possible next step.

### Changes: rweb queues, root applies

1. A page edits the *current* config with toml_edit (comments and unknown keys survive), validates
   the input, and writes the whole new file as a request: `<state>/tmp/<id>.json` renamed into
   `<state>/pending/` (`/var/lib/rweb` = `/var/lib/private/rweb`).
2. `rweb-apply.path` starts `rweb-apply.service` (root, oneshot), which runs `rweb apply`:
   - treats the state directory as untrusted: fixed sub-directories that must not be symlinks,
     strict file names, lstat/fstat check against swapped files, 256 KiB limit, and its own writes
     use create-new + rename, so a planted symlink is replaced, never followed;
   - **refuses any difference outside the keys the pages may change** (see below);
   - writes `<file>.rweb-new`, runs the owning daemon's checker on it (`apd --check-config`,
     `routerd --check-config`, `wand --check-config`, `rfw check`), keeps `<file>.rweb-bak`,
     renames the new file into place, and restarts the daemon if it is running;
   - **firewall:** `rfw --config … apply --confirm 120`, inside its own systemd scope so rfw's
     rollback watcher outlives the oneshot. Every page then shows the Confirm bar; without
     a confirm within 120 s rfw restores the previous ruleset by itself;
   - Wi-Fi passwords are written to `/etc/rustino/ap.psk` / `ap-guest.psk` (0600 root);
   - writes `results/<id>.json` (shown on the Changes page), keeps the last 50.

What each target may change (everything else must be byte-for-byte the same TOML value):

| File | Allowed differences |
|---|---|
| `/etc/rustino/ap.toml` (apd) | `ssid`, `guest.enabled`, `guest.ssid` (valid SSIDs); `bands`: exactly `["5", "2.4"]` or `["2.4", "5"]` |
| `/etc/routerd.toml` (routerd) | `dns.upstreams` (`"resolv.conf"` or IPv4[:port] list), `dns.blocking.enabled` (bool), `dns.blocking.lans` (list of "lan"/"guest"), `dns.blocking.allow`, `dns.blocking.deny` (normalised domains, ≤1000) |
| `/etc/rustino/wan.toml` (wand) | order of `[[wan]]` entries and their `enabled` |
| `/etc/rustino/firewall.toml` (rfw) | `[[redirect]]` entries (wan → lan, a LAN host, tcp/udp/tcpudp, ports 1-65535, ≤64); presence of the standard `Allow-SSH-WAN` rule (tcp/22 from wan); `[upnp] enabled` (a bool, nothing else in that table) |
| `/etc/rustino/sqm.toml` (sqmd) | `enabled`, `download_kbit`, `upload_kbit` (0 or 64 to 10 000 000), `auto`, `download_min_kbit`, `download_max_kbit`, `upload_min_kbit`, `upload_max_kbit` (64 to 10 000 000, lowest not above highest) |
| `/etc/rustino/upnp.toml` (upnpd) | `enabled` |
| `/etc/rustino/botd.toml` (botd) | `[telegram] allowed_chat_ids` (distinct non-zero integers, ≤100); `[telegram]` must exist before and after (adding it would switch the bot on) |
| `/etc/rustino/alertd.toml` (alertd) | `chat_id` (a non-zero integer) |
| `/etc/rustino/ap.toml` (apd), also | `[[schedule]]` (≤16: `networks` main/guest, `days`, `off`, `on` as HH:MM), `guest.until` (unix seconds) |
| `/etc/rustino/wan.toml` (wand), also | `time.servers` (1-8 host names or IPv4 addresses) |
| `/etc/rustino/firewall.toml` (rfw), also | `[access]` (`enabled`, `mode`, `block`/`allow` lists of normalised MACs, `zones` lan/guest), `[[profile]]` (`name`, `macs`, `paused`, `paused_until`, `[[profile.allow]]` `days`/`from`/`to`), `[[ipmac]]` (`ip` in the lan/guest subnets, `mac`, `name`), `[dmz]` (`enabled`, `host` in the lan subnet) |
| `/etc/routerd.toml` (routerd), also | `[[dhcp.static]]` (`mac`, `ip` in the main LAN, `name` a DNS label), `[[route]]` (`dest`, `gateway` as addresses, `lan`, `metric` 0-65535), `[[dns.profile]]` (`name`, `macs`, `categories` from the fixed four, `block`/`allow` domains, `safesearch`); never `category_dir` |
| `/etc/rustino/led.toml` (ledd) | `brightness` 0-7, `[night]` `enabled`, `days`, `from`, `to`, `brightness` (never `socket`) |

The Telegram changes are queued as intents, not files: `{"kind":"telegram-chat","op":"allow"|"remove","chat_id":N}`
and `{"kind":"alert-chat","chat_id":N}`. `rweb apply` edits the *current* file itself with
toml_edit (comments and layout kept), so two queued clicks never undo each other, then runs the
same guard, `botd --check-config` / `alertd --check-config` on the candidate, keeps
`botd.toml.rweb-bak` / `alertd.toml.rweb-bak`, installs it (0644) and restarts botd / alertd if
running (after `systemctl reset-failed`, because both units allow only 5 starts in 300 s and a
manual restart counts: a few quick clicks must not leave the bot stopped). "Ignore" on a request only hides it on the page (`telegram-ignored.json` in the state
directory, 0600); it shows again if that chat asks again. rweb reads botd.toml and alertd.toml
(both 0644) and `/run/botd/status.json` (`[status] botd`, `[files] botd`/`alertd`, `[commands]
botd`/`alertd`/`botd_unit`/`alertd_unit`; all optional, with these defaults).

**Berserk mode** has two halves. The click changes firewall.toml (`[berserk] until`) with rfw's rollback, like every
firewall change; before that `rweb apply` checks that the end is at most `berserk_s` away, that the strict lists are on the
router (`[files] strict_lists`) and that routerd accepts its key. Only the Confirm writes the same end into routerd.toml
(`strict_until`) and restarts routerd, so an unconfirmed click leaves nothing behind. Stop works the same way. Both
halves end by themselves.

**Device policies and LAN tables** (Access control, Parental controls, IP & MAC binding, DMZ,
Address reservation, Static routes, the Devices page's Block) are queued as intents,
`{"kind":"policy","change":{"op":"access-add","list":"block","mac":"..."}}` (ops: access-add,
access-remove, access-mode, profile-add, profile-remove, profile-device, profile-schedule,
profile-pause, profile-filter, ipmac-add, ipmac-import, ipmac-remove, dmz, server-add, server-remove,
server-mode, server-hosts, berserk, static-add, static-remove, route-add, route-remove; `src/policy.rs`). `rweb apply` makes the change on the *current*
firewall.toml and/or routerd.toml (two quick Block clicks both stay), runs the guard and the
checkers, applies the firewall through rfw's rollback (every page shows the Confirm bar) and then
restarts routerd. A parental profile lives in both files: its devices, times and pause in rfw's
`[[profile]]`, its content filter (with the same devices) in routerd's `[[dns.profile]]`. The page
refuses what would lock the admin out: blocking the device the request comes from (its address,
then its lease's MAC), switching the allow list on without it, removing it from an allow list in
force, binding its address to another MAC.

**A Confirm that never came:** after `firewall_confirm_s` without Confirm, rfw puts the previous
ruleset back while firewall.toml keeps the change, so the pages would show a block or a pause that
is not in force. The Firewall, Security, Devices and Time pages then show a warning with "Apply
again" (`{"kind":"firewall-reapply"}`: the installed firewall.toml through rfw's rollback once more).
The Devices page's Block also switches the block list on when access control is off (refused while
the allow list is in force).

**System:** `{"kind":"time-zone","zone":"Asia/Kolkata"}` (a name present in the zone database):
`timedatectl set-timezone`, then the firewall again through rfw's rollback when a parental profile
has times (rfw converts them to UTC when it loads them), ledd restarted, apd notices by itself.
`{"kind":"reboot-schedule","days":["sun"],"at":"04:00"}` writes `rweb-reboot.timer`
(`OnCalendar=Sun *-*-* 04:00:00`, local time, `Persistent=false`) and `rweb-reboot.service`
(`systemctl reboot`) and enables the timer; `"at":null` disables and removes them.
`{"kind":"admin-password","current":"...","new_hash":"$argon2id$..."}`: the page hashes the new
password itself (it never reaches a file), `rweb apply` checks the current one against rweb.passwd
and installs the hash (0640), then restarts rweb (every session ends).
`{"kind":"session-timeout","idle_s":3600}` edits only `session_idle_s` in rweb.toml (5 min to 12 h,
at most `session_max_s`), runs `rweb check-config`, restarts rweb.

**VPN client** (`{"kind":"vpn-client","change":{"op":"set"|"options"|"enable"|"remove",...}}`, src/vpnc.rs):
`rweb apply` edits the current wireguard.toml (`[client]` only; `vpnc::guard_wireguard`: nothing
else may differ, `preshared_key_file` only the standard path, `private_key_file`/`interface`/
`wan_state` never) and firewall.toml (the `vpnc` zone of system/router/firewall-vpnc.toml,
lan/guest -> vpnc, in full mode `full_tunnel` and the rule `VPN-client-no-IPv6-around`; nothing
else), writes the keys to `[files] wgc_key`/`wgc_psk` (0600; old contents put back if a check
fails; `wgd genkey --file` when there is none), runs `wgd --check-config` and `rfw check`, then
firewall first (rfw rollback, Confirm) and `systemctl reload wgd` when switching on, wgd first when
off or removed. Keys are redacted in Debug and checker output. **Dynamic DNS**
(`{"kind":"ddns","change":{"op":"set"|"enable"|"update-now"}}`, src/ddns.rs): ddns.toml's page keys
only (`ddns::guard`), the secret to `[files] ddns_secret` (0600), `ddnsd --check-config`, then
restart / enable --now / disable --now; update now = `systemctl reload ddnsd`. A new provider,
server, zone or URL needs the secret again (the stored one is never sent somewhere new).

**SQM:** "Automatic speed" writes `auto` and each shaped direction's range; a file that never had `auto` gets these keys only when
it is switched on, so plain saves keep working with an sqmd from before 2026-12-31. The page queues the edited sqm.toml; `rweb apply` runs `sqmd --check-config`, installs it
and makes the unit follow `enabled`: on and running = `systemctl reload sqmd` (sqmd re-reads it on
SIGHUP), on and stopped = `enable --now`, off = `disable --now` (sqmd removes its qdiscs when it
stops). **UPnP** is one intent, `{"kind":"upnp","enabled":true}`: `rweb apply` edits the current
upnp.toml (`enabled`) and firewall.toml (`[upnp] enabled`, which makes rfw accept upnpd's DNATed
connections from wan to lan) itself, firewall first when switching on (through rfw's rollback:
the UPnP page shows the Confirm), upnpd first when switching off, and enables/starts or
stops/disables upnpd. **Band:** apd's `bands` preference order; apd restarts and every device
reconnects after a few seconds (the radio runs one channel for both networks). A channel choice
per band is not offered: apd orders the configured channels itself (widest, then least crowded),
so forcing one would mean shrinking `channels_5`/`channels_24`.

This matters because some config fields name programs or paths (apd's `wpa_supplicant`, `psk_file`):
whoever controlled rweb could otherwise get a program of theirs run as root. The key names are set
in `[keys]` of `rweb.toml`; keep them in step with apd's and routerd's schemas (the guest network
and DNS blocking keys are new there).

### Diagnostics: rweb-diag

rweb cannot run diagnostics itself: it may only talk to the LAN (`IPAddressAllow=localhost
10.42.0.0/24`) and has no raw sockets. They run in `rweb-diag` (a second, small binary of this
crate, `src/bin/rweb-diag/`), started per request by `rweb-diag.socket` (`Accept=yes`, socket
`/run/rweb-diag.sock`) as `rweb-diag@.service`: a dynamic user of its own with only
`CAP_NET_RAW` (for ping), no access to rweb's state, the configs or the secrets, 100 s at most.
Why a socket and not the root apply queue: a traceroute must not hold up a firewall Confirm (the
apply queue is serial), its output streams line by line, and nothing in it needs root.

- **Protocol** (`src/diag.rs`, shared by both): one line `KIND FAMILY HOST` (`ping auto
  example.com`, `trace 4 192.0.2.7`, `dns auto example.com`, `check auto -`); the answer is text
  lines, then one line starting with `\x1e`: `ok` or `fail: why`. At most 200 lines, 48 KiB,
  240 characters a line; control characters replaced.
- **Input:** both sides accept only an IPv4/IPv6 address or a DNS name (labels of letters, digits,
  `-`, `_`; 253 characters; the last label starts with a letter): no options (`-c`), no spaces,
  shell characters, `%` zones or URLs. The helper resolves the name itself and runs
  `/usr/bin/ping` with fixed options and the numeric address after `--`, no shell, a cleared
  environment, `LC_ALL=C`, a deadline (killed after it).
- **Ping:** `ping -4|-6 -n -c 4 -W 2 -w 10 -- ADDR` (iputils). **Traceroute:** the board has no
  traceroute or tracepath, so it is `ping -c 1 -W 1 -t N` per hop, five hops at a time, up to 20,
  reading "Time to live exceeded" from the router that dropped it (one probe per hop; times only
  for the destination). **DNS lookup:** its own small DNS client: A and AAAA (PTR for an address)
  from the router's DNS (routerd on 10.42.0.1, what the LAN sees, blocking included: `0.0.0.0`
  is marked as blocked) and from the uplink's first nameserver in `/etc/resolv.conf`.
  **Check internet** (fixed targets from the unit's command line, never the typed host): IPv4 and
  IPv6 default routes (`/proc/net/route`, `ipv6_route`), a ping to the gateway, to 1.1.1.1 (and
  2606:4700:4700::1111 with IPv6), `example.com` from both DNS servers, an HTTP GET of
  `http://connectivitycheck.gstatic.com/generate_204`; each OK / note / failed.
- **rweb's side:** one run at a time, the last 8 kept in memory (`/diag?job=ID`); the page reloads
  itself while it runs. The socket is 0666 (rweb's user is dynamic): any local user can ask for a
  fixed ping or lookup, which any local user can do anyway.

### System log: rweb-log

The journal is not world-readable, and rweb must not read it itself. `rweb-log` (a second helper
binary, `src/bin/rweb-log/`) runs per request from `rweb-log.socket` (`/run/rweb-log.sock`,
root:rweb-logs 0660; rweb.service joins the static group `rweb-logs` (not `rweb-log`: that is the helper's dynamic user, and systemd refuses a dynamic user whose name is a static group), which `deploy web` creates) as
`rweb-log@.service`: a dynamic user in group `systemd-journal`, no capabilities, `PrivateNetwork`,
AF_UNIX only. The request is one line, `log UNIT PRIORITY LINES` (`src/logreq.rs`): the unit is a
key of a fixed list (all router services, the kernel, or one of rfw, routerd, apd, wand, wgd, rweb,
rweb-apply, sqmd, upnpd, mdnsd, alertd, botd, ledd), the priority info/notice/warning/err, the
lines 100/200/500/1000. The helper runs `journalctl --no-pager --quiet --output short-iso --lines N
--priority P --unit U.service` (`--dmesg` for the kernel) with a cleared environment and a 12 s
deadline; lines are cleaned of control characters and cut at 400 characters. The page's text filter
is applied by rweb to the lines it got (never passed to journalctl).

### Backup and restore

A backup is one JSON file, `ossc-backup-HOST-YYYYMMDD-HHMM.json`:

```json
{"format":"ossc-router-backup","version":1,"created":1797000000,"host":"ossc","rweb":"0.1.0",
 "secrets":false,"files":{"etc/rustino/ap.toml":"country = \"IN\"\n...","etc/routerd.toml":"..."}}
```

- **Files:** `etc/routerd.toml` and `etc/rustino/` `ap.toml`, `wan.toml`, `firewall.toml`,
  `botd.toml`, `alertd.toml`, `sqm.toml`, `upnp.toml`, `wireguard.toml`, `mdnsd.toml`, `led.toml`,
  `rweb.toml` (those that exist). With "include passwords and keys" also `ap.psk`,
  `ap-guest.psk`, `wg.key`, every `wg-psk-NAME`, `telegram.token`, `discord-bot.token`,
  `discord.webhook` and `rweb.passwd`; that needs the admin password (rate-limited like the
  login), and `rweb apply` checks it again against rweb.passwd before it reads them. The page
  warns that such a file lets its holder join the Wi-Fi and take over the VPN and the bots.
- **The names are keys of a fixed list, never paths:** each maps to a destination from rweb.toml.
  A name outside the list (`../`, an absolute path, any other file) makes the whole backup
  invalid; JSON has no links, devices or modes. Every file is checked: at most 256 KiB, no NUL,
  TOML that parses, secrets of the right shape (a WPA passphrase, a 44-character WireGuard key,
  a one-line token, an https webhook, an argon2 hash).
- **Restore:** the upload (multipart, 1 MiB at most, CSRF from the form field) is checked and kept
  as `<state>/restore/<id>.json` (0600, an hour). Its check is queued at once: `rweb apply` reads
  it without following links, parses it again from scratch, writes every changed TOML file into a
  private temporary directory and runs its daemon's checker (`apd`, `routerd`, `wand`,
  `rfw check`, `botd`, `alertd`, `sqmd`, `upnpd`, `wgd`, `mdnsd --check-config`, `ledd check-config`). The page shows
  what each file would change (keys by name, lines added/removed), the check's result, and only
  then the Restore button (with the admin password). Restoring runs the checks again; a single
  failure means nothing changes. Then every changed file is installed with the old one kept as
  `<file>.prev`; if an install fails, the files already replaced are put back. The daemons
  concerned restart (once each), sqmd/upnpd follow their `enabled`, a firewall change goes through
  rfw's rollback (Confirm), a restored rweb.passwd applies when rweb restarts.
- **What a restore never does:** restore `rweb.toml` (it says what the page may change and which
  programs `rweb apply` runs as root); change a value that names a file, program or URL (a string
  with a `/` other than an address prefix, a rate like `10/second` or a TXT `key=value`) unless it
  is the same as in the installed file at the same key, or one of the standard secret files.
  Restoring a whole file bypasses the per-key guard above, so this keeps its promise: whoever
  controls the page cannot point a root daemon at a program or file of theirs. A daemon that is
  not installed here (no checker binary, no file) has its file skipped.

## Deploy (on the board)

```sh
sudo groupadd --system rweb-logs                                       # before rweb.service (SupplementaryGroups)
sudo install -m 0755 rweb rweb-diag rweb-log /usr/local/bin/
sudo install -m 0644 rweb.service rweb-apply.service rweb-apply.path rweb-diag.socket rweb-diag@.service rweb-log.socket rweb-log@.service /etc/systemd/system/
sudo install -m 0644 rweb.toml.example /etc/rustino/rweb.toml     # optional; missing = defaults
sudo rweb check-config /etc/rustino/rweb.toml
sudo rweb passwd                                                     # at least 10 characters
sudo systemctl daemon-reload
sudo systemctl enable --now rweb-apply.path rweb-diag.socket rweb-log.socket rweb
```

(`sudo deploy web` does all of this, `deploy sqm` / `deploy upnp` install sqmd and upnpd.)
Deploy rfw before an rweb whose UPnP switch is used: an older rfw refuses a firewall.toml with
`[upnp]`, and `deploy rollback rfw` to such a binary is unsafe while the key is in the file.

Then open `http://10.42.0.1/` (or `http://router.lan/`) from the main Wi-Fi. After changing the
password: `sudo systemctl restart rweb` (the credential is read at start).

Upgrading: install the new binary before a `rweb.toml` that uses new keys (e.g. `[status] alertd`).
Unknown keys are refused, so an older binary would not start with the newer file. A missing key
just means its default.

Remove: `sudo systemctl disable --now rweb rweb-apply.path rweb-diag.socket`. Nothing else depends on it; backups
of any edited config are next to it as `*.rweb-bak`.

## Commands

```
rweb [--config PATH]          serve (rweb.service)
rweb apply [--config PATH]    apply queued changes (rweb-apply.service, root)
rweb passwd [--file PATH]     set the admin password (root)
rweb check-config PATH        validate rweb.toml
rweb ensure-passwd-file PATH  create an empty password file if missing (unit ExecStartPre)
rweb example                  print the default rweb.toml
rweb-diag [--ping PATH] [--dns ADDR:PORT] [--resolv PATH] [--proc PATH] [--ip4 A] [--ip6 A]
          [--name NAME] [--http URL]
                              one diagnostic: a request line on stdin (rweb-diag@.service)
rweb-log [--journalctl PATH]  one journal read: a request line on stdin (rweb-log@.service)
```

## Not done yet

- A channel choice per band on the Wi-Fi page (apd picks the channel; see "Changes" above).
- Traceroute times for intermediate hops (ping reports none for "time to live exceeded").

- TLS (a self-signed certificate on the LAN); session survives only while rweb runs.
- Adding WireGuard peers from the page (CLI only for now).
- Live firewall counters (rfw's `nft` view needs root; a root exporter could publish them).
- Per-client traffic for wired or VPN-routed LAN hosts (only Wi-Fi stations and WireGuard peers have
  their own counters; nlbwmon-style per-host accounting would need conntrack, so netlink and root).
