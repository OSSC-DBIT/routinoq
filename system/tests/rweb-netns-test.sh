#!/usr/bin/env bash
# rweb-netns-test: the web admin page end to end with curl, WITHOUT root, in a throwaway user + network
# namespace (rweb listens on 10.42.0.1:8080 on that namespace's loopback). Checks the first-run page,
# login, the Host-header guard, sessions, CSRF, escaping of hostile client names, security headers,
# the logo and footer, the font/script/stylesheet assets (caching, gzip), alertd's temperature banner,
# the Telegram access page (botd's requests, an Allow queued for rweb apply), queued changes, the
# login rate limit, and the statistics (traffic over a veth called wlan0 shows up as a rate on /stats; the history is saved
# on SIGTERM). Also the SQM, UPnP, Backup and Diagnostics pages: a backup download, a restore upload, and real
# diagnostics through rweb-diag (next to the rweb binary) behind a socket: ping, and a traceroute through a router
# namespace.                                                       bash rweb-netns-test.sh [RWEB_BINARY]
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
RWEB=${1:-$HOME/bin/sbx/rweb}
if [ -z "${RWEB_NETNS_INNER:-}" ]; then exec env RWEB_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$RWEB"; fi
T=$(mktemp -d); PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; umount "$T/sys" 2>/dev/null; rm -rf --one-file-system "$T"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
ip link set lo up; ip addr add 10.42.0.1/32 dev lo; ip addr add 10.42.0.2/32 dev lo
U=http://10.42.0.1:8080
PW='correct-horse-battery-staple'
# rweb reads interface counters from sysfs, and /sys/class/net lists the interfaces of the network
# namespace that mounted it (the board's real one): give rweb a sysfs of this namespace instead.
mkdir -p "$T/sys"
mount -t sysfs sysfs "$T/sys" 2>"$T/sysfs.err" && pass "fresh sysfs for this network namespace" || fail "mount -t sysfs in the namespace: $(cat "$T/sysfs.err")"

# --- fixtures: status files (one hostile hostname) and the configs rweb edits ----------------------
mkdir -p "$T/run" "$T/etc" "$T/state"
now=$(date +%s)
cat > "$T/run/routerd.json" <<EOF
{"version":1,"updated":$now,"lans":[{"name":"lan","interface":"wlan0","address":"10.42.0.1/24"}],
 "leases":[{"lan":"lan","ip":"10.42.0.105","mac":"aa:bb:cc:dd:ee:01","hostname":"phone","expires_in":3000,"static":false},
           {"lan":"lan","ip":"10.42.0.106","mac":"aa:bb:cc:dd:ee:02","hostname":"<script>alert(1)</script>","expires_in":3000,"static":false}],
 "dns":{"upstreams":["192.168.2.1:53"],"cache_entries":10,"hits":5,"misses":2,"blocked":1,"blocklist_domains":3,"adblock":true}}
EOF
cat > "$T/run/apd.json" <<EOF
{"version":1,"updated":$now,"country":"IN","aps":[{"role":"lan","interface":"wlan0","ssid":"ardn5\"><img src=x onerror=alert(2)>","channel":36,"freq":5180,"width":20,"band":"5","up_since":$now,
 "clients":[{"mac":"aa:bb:cc:dd:ee:01","signal_dbm":-57,"connected_s":100,"inactive_ms":10,"rx_bitrate_mbps":96.3,"tx_bitrate_mbps":null,"rx_bytes":1,"tx_bytes":2}]}]}
EOF
printf 'country = "IN"\nssid = "ardn5"\n' > "$T/etc/ap.toml"
printf '[telegram]\n# who may use the bot\nallowed_chat_ids = [5550001]\n' > "$T/etc/botd.toml"
printf 'chat_id = 5550001\n' > "$T/etc/alertd.toml"
cat > "$T/run/botd.json" <<EOF
{"version":1,"updated":$now,"telegram":{"state":"polling","connected":true,"bot_user":"@OSSCRTBot"},"telegram_allowed":[5550001],
 "access_requests":[{"chat_id":7770007,"type":"private","name":"<b>Stranger</b>","username":"stranger_1","last_seen":$now,"count":2}]}
EOF
printf 'lan_interface = "wlan0"\nlan_address = "10.42.0.1/24"\n[dhcp]\npool_start = "10.42.0.100"\npool_end = "10.42.0.199"\n[dns]\nupstreams = "resolv.conf"\n' > "$T/etc/routerd.toml"
printf '# sqmd\nenabled = false\ndownload_kbit = 76500\nupload_kbit = 225000\n' > "$T/etc/sqm.toml"
printf '# upnpd\nenabled = true\n' > "$T/etc/upnp.toml"
printf 'lanpassword1' > "$T/etc/ap.psk"
cat > "$T/run/upnpd.json" <<EOF
{"version":1,"updated":$now,"enabled":true,"state":"running","wan_interface":"usb0","external_ip":"10.55.0.23","upnp":true,"natpmp":true,"pcp":true,
 "mappings":[{"protocol":"TCP","external_port":8080,"internal_ip":"10.42.0.105","internal_port":8080,"description":"<img src=x onerror=alert(3)>game","enabled":true,"expires_in":3500,"source":"upnp"}],"firewall":"ok"}
EOF
cat > "$T/rweb.toml" <<EOF
listen = "10.42.0.1:8080"
state_dir = "$T/state"
passwd_file = "$T/etc/rweb.passwd"
[status]
routerd = "$T/run/routerd.json"
apd = "$T/run/apd.json"
wand = "$T/run/wand-missing.json"
wgd = "$T/run/wgd-missing.json"
alertd = "$T/run/alertd.json"
botd = "$T/run/botd.json"
sqmd = "$T/run/sqmd-missing.json"
upnpd = "$T/run/upnpd.json"
sys_root = "$T/sys"
[stats]
interval_s = 1
[files]
ap = "$T/etc/ap.toml"
routerd = "$T/etc/routerd.toml"
wand = "$T/etc/wan-missing.toml"
firewall = "$T/etc/fw-missing.toml"
botd = "$T/etc/botd.toml"
alertd = "$T/etc/alertd.toml"
lan_psk = "$T/etc/ap.psk"
guest_psk = "$T/etc/ap-guest.psk"
sqm = "$T/etc/sqm.toml"
upnp = "$T/etc/upnp.toml"
wireguard = "$T/etc/wireguard-missing.toml"
mdnsd = "$T/etc/mdnsd-missing.toml"
rweb = "$T/rweb.toml"
[diag]
socket = "$T/diag.sock"
[logs]
socket = "$T/log.sock"
EOF
"$RWEB" check-config "$T/rweb.toml" >/dev/null 2>&1 && pass "rweb check-config" || fail "rweb check-config: $("$RWEB" check-config "$T/rweb.toml" 2>&1 | head -3)"
start() { "$RWEB" --config "$T/rweb.toml" > "$T/rweb.log" 2>&1 & RW=$!; PIDS+=("$RW"); for _ in $(seq 40); do curl -s -o /dev/null "$U/login" && return; sleep 0.1; done; }
code() { curl -s -o /dev/null -w '%{http_code}' "$@"; }

# --- first run: no password yet ------------------------------------------------------------------
start
curl -s "$U/login" | grep -q "rweb passwd" && pass "first run: page says to run 'rweb passwd'" || fail "first-run page"
kill "$RW"; wait "$RW" 2>/dev/null
printf '%s\n%s\n' "$PW" "$PW" | script -qec "$RWEB passwd --file $T/etc/rweb.passwd" /dev/null > "$T/passwd.out" 2>&1
[ -s "$T/etc/rweb.passwd" ] && pass "rweb passwd wrote a hash ($(cut -c1-10 "$T/etc/rweb.passwd")...)" || fail "rweb passwd: $(cat "$T/passwd.out")"
grep -q "$PW" "$T/etc/rweb.passwd" && fail "password stored in clear text" || pass "password not stored in clear text"
start

# --- host guard, redirects, headers -----------------------------------------------------------------
[ "$(code -H 'Host: evil.example' "$U/login")" -ge 400 ] && pass "foreign Host header refused (DNS rebinding guard)" || fail "foreign Host header accepted"
[ "$(code -H 'Host: router.lan' "$U/login")" = 200 ] && pass "Host router.lan accepted" || fail "Host router.lan refused"
[ "$(code "$U/clients")" = 303 ] && pass "pages need a login (303 to /login)" || fail "unauthenticated /clients: $(code "$U/clients")"
H=$(curl -s -D - -o /dev/null "$U/login")
echo "$H" | grep -qi '^content-security-policy:.*default-src' && pass "Content-Security-Policy header" || fail "no CSP header"
echo "$H" | grep -i '^content-security-policy:' | grep -q "img-src 'self'" && ! echo "$H" | grep -qi 'unsafe-inline' && pass "CSP: img-src 'self', no unsafe-inline" || fail "CSP: $(echo "$H" | grep -i '^content-security-policy:')"
echo "$H" | grep -qi '^x-frame-options: *deny' && pass "X-Frame-Options DENY" || fail "no X-Frame-Options"
L=$(curl -s -o /dev/null -w '%{http_code} %{content_type}' "$U/logo.png")
[ "$L" = "200 image/png" ] && pass "/logo.png without a login -> 200 image/png" || fail "/logo.png -> $L"
curl -s -D - -o /dev/null "$U/logo.png" | grep -qi '^cache-control:.*max-age=31536000' && pass "/logo.png cached for a year" || fail "/logo.png: no long Cache-Control"
CSP="default-src 'none'; style-src 'self'; img-src 'self'; font-src 'self'; script-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"
[ "$(echo "$H" | grep -i '^content-security-policy:' | sed 's/^[^:]*: *//' | tr -d '\r')" = "$CSP" ] && pass "CSP is exactly the pinned policy" || fail "CSP: $(echo "$H" | grep -i '^content-security-policy:')"
L=$(curl -s "$U/login")
for a in "style.css" "app.js" "font/geist-mono.woff2"; do
  url=$(echo "$L" | grep -o "/$a?v=[0-9a-f]*" | head -1)
  [ -n "$url" ] || { fail "/login does not link /$a?v=..."; continue; }
  AH=$(curl -s -D - -o /dev/null -H 'Accept-Encoding: gzip' "$U$url")
  echo "$AH" | grep -q '^HTTP/1.1 200' && echo "$AH" | grep -qi '^cache-control: public, max-age=31536000, immutable' \
    && pass "$url: 200, cached for a year ($(echo "$AH" | grep -i '^content-type:' | tr -d '\r' | cut -d' ' -f2-)$(echo "$AH" | grep -qi '^content-encoding: gzip' && echo ', gzip'))" || fail "$url: $(echo "$AH" | head -1)"
done
[ "$(curl -s "$U$(echo "$L" | grep -o '/style.css?v=[0-9a-f]*' | head -1)" | head -c 2000 | grep -c '@font-face')" = 1 ] && pass "style.css plain without Accept-Encoding" || fail "style.css without gzip"
FOOTER='Managed by Pavan Gowda S K, Mithun Gowda B.'
curl -s "$U/login" | grep -qF "$FOOTER" && pass "footer on /login" || fail "footer missing on /login"

# --- login ------------------------------------------------------------------------------------------
[ "$(code -d 'password=wrong-password-1' "$U/login")" = 401 ] && pass "wrong password -> 401" || fail "wrong password not refused"
curl -s -c "$T/jar" -o /dev/null -d "password=$PW" "$U/login"
grep -q rweb_session "$T/jar" && pass "right password -> session cookie" || fail "no session cookie after login"
grep -i rweb_session "$T/jar" | grep -q '#HttpOnly_' && pass "session cookie is HttpOnly" || fail "session cookie not HttpOnly"
C=$(curl -s -b "$T/jar" "$U/clients")
echo "$C" | grep -q "phone" && pass "clients page lists the DHCP client" || fail "clients page: no 'phone'"
echo "$C" | grep -q "<script>alert(1)" && fail "hostile hostname NOT escaped (XSS)" || pass "hostile hostname escaped"
echo "$C" | grep -q "&lt;script&gt;" && pass "hostile hostname shown escaped" || fail "hostile hostname missing"
W=$(curl -s -b "$T/jar" "$U/")
echo "$W" | grep -q '<img src=x onerror' && fail "hostile SSID NOT escaped (XSS)" || pass "hostile SSID escaped on overview"
echo "$W" | grep -qF "$FOOTER" && pass "footer on the overview (logged in)" || fail "footer missing on the overview"

# --- alertd's temperature banner: shown while its status says "hot", gone without the file ---------
now=$(date +%s)
printf '{"version":1,"updated":%s,"temperature_c":47.2,"zone":"cpuss1-thermal","threshold_c":45.0,"state":"hot","hot_since":%s,"last_alert":%s,"telegram":"ok","discord":"not configured"}\n' \
  "$now" $((now - 180)) $((now - 120)) > "$T/run/alertd.json"
B=$(curl -s -b "$T/jar" "$U/wifi" | grep -o '<p class="alert" role="alert">.*</p>' | head -1)
echo "$B" | grep -qF 'Temperature 47.2 °C, above 45 °C for 3 min; Telegram alert sent 2 min ago' && pass "hot: banner on /wifi" || fail "no hot banner on /wifi: '$B'"
rm -f "$T/run/alertd.json"
curl -s -b "$T/jar" "$U/" | grep -q 'role="alert"' && fail "banner shown without alertd" || pass "no alertd status file: no banner"
curl -s -b "$T/jar" "$U/system" | grep -q 'Temperature alerts (alertd)</b><small>not running' && pass "System page: alertd not running" || fail "System page does not say alertd is not running"
# --- the script's question about a change: only with a session, only for an id, a new connection each time
[ "$(code "$U/api/change?id=000000000001-00000000")" = 401 ] && pass "/api/change without a login -> 401" || fail "/api/change without a login: $(code "$U/api/change?id=000000000001-00000000")"
[ "$(code -b "$T/jar" "$U/api/change?id=../../etc/passwd")" = 400 ] && pass "/api/change refuses what is not an id" || fail "/api/change with a path as the id"
A=$(curl -s -i -b "$T/jar" "$U/api/change?id=000000000001-00000000" | tr -d '\r')
echo "$A" | grep -qi '^connection: close' && echo "$A" | grep -q '{"done":false}' && pass "/api/change: not applied yet, and it closes the connection" || fail "/api/change: $A"
for p in / /clients /stats /wifi /network /firewall /dns /sqm /upnp /vpn /telegram /system /diag /backup /changes /more /ui \
         /reservations /routes /access /parental /ipmac /dmz /wifi-schedule /time /logs /admin /led; do
  c=$(code -b "$T/jar" "$U$p"); [ "$c" = 200 ] || fail "GET $p -> $c (missing wand/firewall files are expected to be handled)"
done; pass "all pages render with partial status files"

# --- CSRF and queued changes ------------------------------------------------------------------------
[ "$(code -b "$T/jar" -d 'lan=1' "$U/dns/adblock")" = 403 ] && pass "POST without CSRF token -> 403" || fail "POST without CSRF accepted"
TOK=$(curl -s -b "$T/jar" "$U/dns" | grep -o 'name="csrf" value="[^"]*"' | head -1 | sed 's/.*value="//; s/"//')
[ -n "$TOK" ] && pass "CSRF token present in forms" || fail "no CSRF token in /dns forms"
curl -s -b "$T/jar" -o /dev/null -d "csrf=$TOK&lan=1&guest=1" "$U/dns/adblock"
sleep 0.3; ls "$T/state"/pending/* >/dev/null 2>&1 && pass "adblock change queued for 'rweb apply' ($(ls "$T/state/pending" | tr '\n' ' '))" || fail "no pending change queued"
if grep -rqF 'enabled = true\nlans = [\"lan\", \"guest\"]' "$T/state/pending" 2>/dev/null; then
  pass "queued routerd config: [dns.blocking] enabled = true, lans = [lan, guest]"
else
  fail "queued routerd config content: $(head -c 400 "$T"/state/pending/* 2>/dev/null)"
fi

# --- Telegram access: botd's request shown (escaped), Allow queued as an intent for rweb apply -------
TG=$(curl -s -b "$T/jar" "$U/telegram")
echo "$TG" | grep -q '&lt;b&gt;Stranger&lt;/b&gt;' && ! echo "$TG" | grep -q '<b>Stranger</b>' && pass "Telegram page: the request's name shown escaped" || fail "Telegram page: request name"
echo "$TG" | grep -q 'name="chat_id" value="7770007"' && pass "Telegram page: Allow / Ignore for chat 7770007" || fail "Telegram page: no Allow form"
[ "$(code -b "$T/jar" -d 'chat_id=7770007' "$U/telegram/allow")" = 403 ] && pass "Telegram Allow without CSRF -> 403" || fail "Telegram Allow without CSRF accepted"
[ "$(code -b "$T/jar" -d "csrf=$TOK&chat_id=12x" "$U/telegram/allow")" = 400 ] && pass "Telegram Allow with a bad id -> 400" || fail "Telegram bad id not refused"
curl -s -b "$T/jar" -o /dev/null -d "csrf=$TOK&chat_id=7770007" "$U/telegram/allow"
grep -lq '"kind":"telegram-chat","op":"allow","chat_id":7770007' "$T"/state/pending/*.json 2>/dev/null && pass "Telegram Allow queued for rweb apply (botd.toml untouched: $(grep -c 7770007 "$T/etc/botd.toml"))" || fail "Telegram Allow not queued: $(cat "$T"/state/pending/*.json 2>/dev/null | head -c 300)"
J=$(curl -s -b "$T/jar" "$U/api/live"); echo "$J" | grep -q '"state":' && pass "/api/live: JSON with a session" || fail "/api/live: $J"
[ "$(code "$U/api/live")" = 401 ] && pass "/api/live without a session -> 401" || fail "/api/live without a session"

peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }

# --- SQM, UPnP, Backup ------------------------------------------------------------------------------
curl -s -b "$T/jar" "$U/sqm" | grep -q 'action="/sqm/save"' && pass "SQM page: the settings form" || fail "SQM page"
UP=$(curl -s -b "$T/jar" "$U/upnp")
echo "$UP" | grep -q '&lt;img src=x onerror=alert(3)&gt;game' && ! echo "$UP" | grep -q '<img src=x' && pass "UPnP page: a mapping's description shown escaped" || fail "UPnP page: mapping description"
curl -s -b "$T/jar" -D "$T/bk.h" -o "$T/bk.json" -d "csrf=$TOK" "$U/backup/download"
grep -qi '^content-disposition: attachment; filename="ossc-backup-' "$T/bk.h" && grep -q '"etc/rustino/ap.toml"' "$T/bk.json" && ! grep -q lanpassword1 "$T/bk.json" \
  && pass "backup download: attachment with ap.toml, no secrets ($(wc -c < "$T/bk.json") bytes)" || fail "backup download: $(head -c 300 "$T/bk.json")"
sed 's/ssid = \\"ardn5\\"/ssid = \\"restored\\"/' "$T/bk.json" > "$T/bk2.json"
R=$(curl -s -b "$T/jar" -o /dev/null -w '%{http_code} %{redirect_url}' -F "csrf=$TOK" -F "file=@$T/bk2.json;type=application/json" "$U/backup/restore")
case "$R" in "303 "*/backup/restore?id=*) pass "restore upload (multipart) staged and its check queued (${R#303 })";; *) fail "restore upload: $R";; esac
RID=${R##*id=}
grep -lq '"kind":"restore-check"' "$T"/state/pending/"$RID".json 2>/dev/null && [ "$(stat -c %a "$T/state/restore/$RID.json" 2>/dev/null)" = 600 ] \
  && pass "restore check queued for rweb apply, upload kept 0600" || fail "restore check not queued: $(ls "$T/state/pending" "$T/state/restore" 2>&1 | tr '\n' ' ')"
curl -s -b "$T/jar" "$U/backup/restore?id=$RID" | grep -q '<li><b>ssid</b> changed</li>' && pass "restore page: the diff summary names the changed key" || fail "restore page: no diff summary"
printf '{"format":"ossc-router-backup","version":1,"created":1,"host":"x","rweb":"0","secrets":false,"files":{"etc/rustino/../../root/.ssh/authorized_keys":"x"}}' > "$T/evil.json"
[ "$(code -b "$T/jar" -F "csrf=$TOK" -F "file=@$T/evil.json" "$U/backup/restore")" = 400 ] && pass "restore upload with a traversal name refused (400)" || fail "traversal name not refused"

# --- Diagnostics: rweb-diag behind a socket (Accept=yes like rweb-diag.socket), real ping ----------
DIAG=$(dirname "$RWEB")/rweb-diag
if [ -x "$DIAG" ] && command -v socat >/dev/null; then
  printf 'ping auto -c\n' | "$DIAG" --dns 10.42.0.1:53 > "$T/refused.out" 2>/dev/null
  grep -q $'^\x1efail: refused' "$T/refused.out" && pass "rweb-diag refuses an option as the host: $(tr -d '\036' < "$T/refused.out" | tail -1)" || fail "rweb-diag accepted '-c': $(cat "$T/refused.out")"
  printf 'trace auto 1.1.1.1;reboot\n' | "$DIAG" > "$T/refused2.out" 2>/dev/null
  grep -q $'^\x1efail: refused' "$T/refused2.out" && pass "rweb-diag refuses shell characters" || fail "rweb-diag: $(cat "$T/refused2.out")"
  # (no ':' or ',' in socat's EXEC address: the helper's defaults already ask 10.42.0.1:53)
  socat UNIX-LISTEN:"$T/diag.sock",fork EXEC:"$DIAG" 2>"$T/socat.err" & PIDS+=("$!")
  # a router namespace between us and a destination: 198.51.100.1 -- R -- 203.0.113.2
  peer rtr; peer dst
  ip link add tr0 type veth peer name tr1 && ip link set tr1 netns "$NS_rtr"
  ip addr add 198.51.100.1/30 dev tr0; ip link set tr0 up; ip route add 203.0.113.0/30 via 198.51.100.2
  in_ns "$NS_rtr" sh -c 'ip link set lo up; ip addr add 198.51.100.2/30 dev tr1; ip link set tr1 up; sysctl -qw net.ipv4.ip_forward=1'
  in_ns "$NS_rtr" ip link add td0 type veth peer name td1 && in_ns "$NS_rtr" ip link set td1 netns "$NS_dst"
  in_ns "$NS_rtr" sh -c 'ip addr add 203.0.113.1/30 dev td0; ip link set td0 up'
  in_ns "$NS_dst" sh -c 'ip link set lo up; ip addr add 203.0.113.2/30 dev td1; ip link set td1 up; ip route add default via 203.0.113.1'
  run_diag() { # run_diag FORM-BODY: posts it, waits until the page stops reloading, prints the page
    local loc p i; loc=$(curl -s -b "$T/jar" -o /dev/null -w '%{redirect_url}' -d "csrf=$TOK&$1" "$U/diag/run")
    for i in $(seq 60); do p=$(curl -s -b "$T/jar" "$loc"); echo "$p" | grep -q 'data-reload' || break; sleep 0.5; done
    echo "$p"
  }
  sleep 0.3
  P=$(run_diag "kind=ping&family=auto&host=10.42.0.1")
  [ -s "$T/socat.err" ] && echo "      rweb-diag log: $(head -c 300 "$T/socat.err")"
  echo "$P" | grep -q '64 bytes from 10.42.0.1' && echo "$P" | grep -q '>Done</span>' && pass "Diagnostics: ping 10.42.0.1 through rweb-diag ($(echo "$P" | grep -o '[0-9]* packets transmitted, [0-9]* received' | head -1))" || fail "Diagnostics ping: $(echo "$P" | grep -o '<pre class="out"[^<]*' | head -c 400)"
  P=$(run_diag "kind=trace&family=4&host=203.0.113.2")
  echo "$P" | grep -q ' 1  198.51.100.2' && echo "$P" | grep -q 'reached 203.0.113.2 in 2 hops' && pass "Diagnostics: traceroute (ping -t per hop) shows the router namespace as hop 1, the destination at hop 2" \
    || fail "Diagnostics traceroute: $(echo "$P" | grep -o '<pre class="out"[^<]*' | head -c 600)"
  P=$(curl -s -b "$T/jar" -w '\n%{http_code}' -d "csrf=$TOK&kind=trace&family=4&host=-c+5" "$U/diag/run")
  [ "${P##*$'\n'}" = 400 ] && echo "$P" | grep -q 'is not a host name' && pass "Diagnostics: an option as the host is refused by the page too (400)" || fail "Diagnostics: '-c 5' not refused"
  P=$(run_diag "kind=check")
  echo "$P" | grep -q '<b>default route</b><small>none' && pass "Diagnostics: check internet reports the missing default route (this namespace has none)" || fail "check internet: $(echo "$P" | grep -o '<b>[^<]*</b><small>[^<]*' | head -5 | tr '\n' ' ')"
else
  fail "rweb-diag next to $RWEB (or socat) missing: diagnostics not tested"
fi

# --- System log: rweb-log behind a socket (like rweb-log.socket), the board's real journalctl -------
LOGH=$(dirname "$RWEB")/rweb-log
if [ -x "$LOGH" ] && command -v socat >/dev/null; then
  printf 'log ../../etc info 100\n' | "$LOGH" > "$T/log-refused.out" 2>/dev/null
  grep -q $'^\x1efail: choose a service' "$T/log-refused.out" && pass "rweb-log refuses a unit outside its list" || fail "rweb-log: $(cat "$T/log-refused.out")"
  printf 'log rfw err 100 --since=1970\n' | "$LOGH" > "$T/log-refused2.out" 2>/dev/null
  grep -q $'^\x1efail: bad request' "$T/log-refused2.out" && pass "rweb-log refuses extra arguments" || fail "rweb-log: $(cat "$T/log-refused2.out")"
  socat UNIX-LISTEN:"$T/log.sock",fork EXEC:"$LOGH" 2>"$T/socat-log.err" & PIDS+=("$!")
  sleep 0.3
  P=$(curl -s -b "$T/jar" "$U/logs?unit=all&prio=info&n=100&q=")
  n=$(echo "$P" | grep -oE '[0-9]+ lines?' | head -1)
  echo "$P" | grep -q '<pre class="out"' && pass "System log: the board's real journal through rweb-log ($n of the router's services)" \
    || fail "System log: $(echo "$P" | grep -o 'class="note n-err"[^<]*<[^<]*<p>[^<]*' | head -c 300)"
  P=$(curl -s -b "$T/jar" "$U/logs?unit=kernel&prio=info&n=100&q=")
  echo "$P" | grep -q '<pre class="out"\|No lines' && pass "System log: the kernel ring through rweb-log" || fail "System log kernel: $(echo "$P" | grep -o 'n-err.\{0,300\}' | head -1)"
else
  fail "rweb-log next to $RWEB (or socat) missing: the System log not tested"
fi

# --- rate limit (another source address, so the session above is unaffected) ------------------------
for i in 1 2 3 4 5; do code --interface 10.42.0.2 -d "password=bad-$i-xxxxxx" "$U/login" >/dev/null; done
[ "$(code --interface 10.42.0.2 -d "password=$PW" "$U/login")" = 429 ] && pass "5 failures -> 429 even with the right password" || fail "rate limit not applied"
[ "$(code -b "$T/jar" "$U/")" = 200 ] && pass "other client's session unaffected by the lockout" || fail "session broken by lockout"

# --- statistics: TCP traffic over a veth called wlan0 to a peer namespace ---------------------------
peer lanc
ip link add wlan0 type veth peer name lanc0 && ip link set lanc0 netns "$NS_lanc"
ip addr add 192.0.2.1/24 dev wlan0; ip link set wlan0 up
in_ns "$NS_lanc" sh -c 'ip link set lo up; ip addr add 192.0.2.2/24 dev lanc0; ip link set lanc0 up'
want=$(ip -o link show wlan0 | cut -d: -f1); got=$(cat "$T/sys/class/net/wlan0/ifindex" 2>/dev/null)
[ -n "$want" ] && [ "$want" = "$got" ] && pass "rweb's sysfs shows this namespace's wlan0 (ifindex $got)" || fail "sysfs wlan0 ifindex '$got' != '$want' from ip: rweb would read another interface"
in_ns "$NS_lanc" socat -u TCP-LISTEN:9000,bind=192.0.2.2,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
sleep 0.5
# about 80 Mbit/s for at most 20 s (1 MiB every 0.1 s), so the 1 s sampler sees it while we poll
( timeout 20 bash -c 'while :; do dd if=/dev/zero bs=64k count=16 status=none; sleep 0.1; done' | socat -u STDIN TCP:192.0.2.2:9000,connect-timeout=3 ) >/dev/null 2>&1 &
PIDS+=("$!")
row=""
for _ in $(seq 10); do
  sleep 1
  row=$(curl -s -b "$T/jar" "$U/stats" | grep -o '<tr id="if-wlan0"[^>]*>')
  echo "$row" | grep -q 'data-tx-bps="[1-9]' && break
done
if echo "$row" | grep -q 'data-tx-bps="[1-9]'; then
  pass "/stats shows a rate for wlan0 ($(echo "$row" | grep -o 'data-[rt]x-bps="[0-9]*"' | tr '\n' ' '))"
else
  fail "/stats shows no rate for wlan0 (row: ${row:-none}; wlan0 tx_bytes $(cat "$T/sys/class/net/wlan0/statistics/tx_bytes" 2>/dev/null))"
fi
S=$(curl -s -b "$T/jar" "$U/stats?range=24h")
echo "$S" | grep -q '<svg' && pass "/stats?range=24h has charts" || fail "/stats?range=24h: no <svg>"
echo "$S" | grep -qi 'style=' && fail "/stats uses inline style (the CSP forbids it)" || pass "/stats has no inline style"

echo "      rweb RSS: $(grep VmRSS /proc/$RW/status | awk '{print $2, $3}')"
rm -f "$T/state/stats.json"   # the first run (before 'rweb passwd') saved one when it was stopped
kill -TERM "$RW"; wait "$RW" 2>/dev/null
if grep -q '"version":1' "$T/state/stats.json" 2>/dev/null; then
  pass "statistics saved on SIGTERM ($(wc -c < "$T/state/stats.json") bytes, mode $(stat -c %a "$T/state/stats.json"))"
else
  fail "no statistics file after SIGTERM: $(ls -la "$T/state" 2>&1 | tr '\n' ' ') $(tail -3 "$T/rweb.log")"
fi
echo "== $FAILS failure(s)"
exit "$FAILS"
