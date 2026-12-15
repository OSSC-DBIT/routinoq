#!/usr/bin/env bash
# ddnsd-netns-test: the real ddnsd binary on the board against a FAKE provider and a FAKE IP echo
# service on 127.0.0.1, WITHOUT root and without touching the board's network: everything runs in
# a throwaway user + network + PID namespace (the namespace has only its own loopback, so no
# real provider can be reached even by mistake). DDNSD_TEST_FAST=1 turns minutes into seconds.
#
#   bash ddnsd-netns-test.sh [DDNSD]
#
# Checks: dyndns2 (first update with Basic auth, no update while unchanged, update after a change,
# badauth stops it, SIGHUP = update now), DuckDNS (token in the query, a restart does not update
# again, KO stops it and the stop survives a restart), Cloudflare (zone lookup, create, then a
# PUT with the cached ids), the custom URL (2xx ok, 403 stops), IPv6 from wand's state file, the
# secret never in the status/state/log, file modes, SIGTERM -> "stopped".
# Each check prints PASS/FAIL; exit status = number of FAILs.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DDNSD=${1:-$HOME/bin/wgc/ddns/ddnsd}
if [ -z "${DDNSD_NETNS_INNER:-}" ]; then
  exec env DDNSD_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc \
    bash "$0" "$DDNSD"
fi

TMP=$(mktemp -d)
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.3; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
now_ms() { echo $(( $(date +%s%N) / 1000000 )); }
waitfor() { # waitfor SECONDS "description" command...
  local t=$1 d=$2 s; shift 2; s=$(now_ms)
  while :; do
    "$@" >/dev/null 2>&1 && { pass "$d (after $(( $(now_ms) - s )) ms)"; return 0; }
    [ $(( $(now_ms) - s )) -ge $((t * 1000)) ] && break; sleep 0.1
  done
  fail "$d (not within ${t}s)"; return 1
}
check() { local d=$1; shift; if "$@" >/dev/null 2>&1; then pass "$d"; else fail "$d"; fi; }
[ -x "$DDNSD" ] || { echo "missing $DDNSD"; exit 99; }
command -v python3 >/dev/null || { echo "missing python3"; exit 99; }
echo "ddnsd: $("$DDNSD" --version)   kernel: $(uname -r)"
ip link set lo up

# --- the fake provider + echo (python3 -I: no site packages, no current-dir imports) --------------
F=$TMP/fake; mkdir -p "$F"
cat > "$TMP/fake.py" <<'PY'
import http.server, json, os, socketserver, sys
D = sys.argv[1]
def get(n, d=""):
    try:
        with open(os.path.join(D, n)) as f: return f.read()
    except FileNotFoundError: return d
def put(n, v):
    with open(os.path.join(D, n), "w") as f: f.write(v)
def route(m, p, body):
    if p == "/ip": return 200, get("ip") + "\n"
    if p.startswith("/nic/update"): return 200, get("answer", "good")
    if p.startswith("/update?"): return 200, get("duck", "OK\n\n\nUPDATED")
    if p.startswith("/custom"): return int(get("custom_code", "200")), "done"
    if p.startswith("/cf/zones?name="): return 200, '{"success":true,"result":[{"id":"abc123"}]}'
    if p.startswith("/cf/zones/abc123/dns_records?type=A&"):
        c = get("cf_content")
        return 200, json.dumps({"success": True, "result": [{"id": "def456", "content": c}] if c else []})
    if m in ("POST", "PUT") and p.startswith("/cf/zones/abc123/dns_records"):
        put("cf_content", json.loads(body)["content"])
        return 200, '{"success":true,"result":{"id":"def456"}}'
    return 404, "no"
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def go(self, m):
        n = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(n).decode() if n else ""
        with open(os.path.join(D, "log.jsonl"), "a") as f:
            f.write(json.dumps({"m": m, "p": self.path, "auth": self.headers.get("authorization"), "body": body}) + "\n")
        code, text = route(m, self.path, body)
        b = text.encode()
        self.send_response(code); self.send_header("content-length", str(len(b)))
        self.send_header("connection", "close"); self.end_headers(); self.wfile.write(b)
    def do_GET(self): self.go("GET")
    def do_PUT(self): self.go("PUT")
    def do_POST(self): self.go("POST")
class S(socketserver.ThreadingMixIn, http.server.HTTPServer): daemon_threads = True
s = S(("127.0.0.1", 0), H)
put("port", str(s.server_address[1]))
s.serve_forever()
PY
python3 -I "$TMP/fake.py" "$F" > "$TMP/fake.log" 2>&1 & PIDS+=("$!")
waitfor 5 "fake provider listening on 127.0.0.1" test -s "$F/port"
P=$(cat "$F/port")
setf() { printf '%s' "$2" > "$F/$1"; }
reqs() { grep -c "$1" "$F/log.jsonl" 2>/dev/null || echo 0; }   # how many requests matched
# js FILE PYEXPR: evaluate an expression over the JSON in FILE (s = the document)
js() { python3 -I -c 'import json,sys; s=json.load(open(sys.argv[1])); print(eval(sys.argv[2]))' "$1" "$2" 2>/dev/null; }
st() { js "$RUN/status.json" "$1"; }
is() { [ "$(st "$1")" = "$2" ]; }

# --- run ddnsd: start NAME CONFIG SECRET ------------------------------------------------------------
start() {
  RUN=$TMP/$1; mkdir -p "$RUN/state"; printf '%s' "$2" > "$RUN/ddns.toml"
  printf '%s\n' "$3" > "$RUN/secret"; chmod 600 "$RUN/secret"
  DDNSD_TEST_FAST=1 DDNSD_STATUS=$RUN/status.json STATE_DIRECTORY=$RUN/state \
    "$DDNSD" --config "$RUN/ddns.toml" --secret "$RUN/secret" >> "$RUN/log" 2>&1 & DPID=$!; PIDS+=("$DPID")
}
stop() { kill -TERM "$DPID"; waitfor 5 "  SIGTERM: ddnsd exits" sh -c "! kill -0 $DPID"; }
nosecret() { # nosecret SECRET: not in status, state or log
  ! grep -qF -- "$1" "$RUN/status.json" "$RUN/log" "$RUN/state/state.json" 2>/dev/null
}

# --- config checks ------------------------------------------------------------------------------------
printf 'enabled = false\n' > "$TMP/off.toml"
check "--check-config: disabled config prints 'ok: disabled'" sh -c "\"$DDNSD\" --check-config $TMP/off.toml | grep -q '^ok: disabled'"
printf 'enabled = true\nprovider = "custom"\nhostname = "a.example.org"\n[custom]\nurl = "http://update.example.org/?k={secret}"\n' > "$TMP/http.toml"
check "--check-config refuses plain http:// to a non-loopback host" sh -c "! \"$DDNSD\" --check-config $TMP/http.toml"

# --- dyndns2 ------------------------------------------------------------------------------------------
PW='s3cret pass:word'
setf ip 203.0.113.7; setf answer "good 203.0.113.7"
start dyndns2 "enabled = true
provider = \"dyndns2\"
hostname = \"r.example.org\"
ipv4_detect = [\"http://127.0.0.1:$P/ip\"]
[dyndns2]
server = \"http://127.0.0.1:$P\"
username = \"user\"
" "$PW"
waitfor 10 "dyndns2: first update published 203.0.113.7" is "s['ipv4']['published']" 203.0.113.7
check "  request: /nic/update?hostname=r.example.org&myip=203.0.113.7" grep -q '"p": "/nic/update?hostname=r.example.org&myip=203.0.113.7"' "$F/log.jsonl"
AUTH="Basic $(printf 'user:%s' "$PW" | base64 -w0)"
check "  HTTP Basic auth user:password" grep -qF "\"auth\": \"$AUTH\"" "$F/log.jsonl"
check "  status: state ok" is "s['state']" ok
check "  status: last result good" is "s['last_update']['result']" good
echo "      ddnsd $(grep -E 'VmRSS' /proc/$DPID/status | tr -s ' \t' ' ')"
check "  status.json is 0644, state.json 0600" sh -c "[ \$(stat -c %a $RUN/status.json) = 644 ] && [ \$(stat -c %a $RUN/state/state.json) = 600 ]"
n=$(reqs nic/update); sleep 2.6
check "  no update while the address is unchanged (re-checked $(reqs '"/ip"') times)" [ "$(reqs nic/update)" = "$n" ]
setf ip 203.0.113.8; setf answer "good 203.0.113.8"
waitfor 8 "  a new address is published (203.0.113.8)" is "s['ipv4']['published']" 203.0.113.8
setf answer badauth; setf ip 203.0.113.9
waitfor 8 "  badauth stops it (state fatal)" is "s['state']" fatal
n=$(reqs nic/update); sleep 2.6
check "  no retry after badauth" [ "$(reqs nic/update)" = "$n" ]
setf answer "nochg 203.0.113.9"; kill -HUP "$DPID"
waitfor 8 "  SIGHUP (update now) tries again: published 203.0.113.9" is "s['ipv4']['published']" 203.0.113.9
stop
check "  status says stopped" is "s['state']" stopped
check "  the password appears in no status, state or log" nosecret "$PW"

# --- DuckDNS ------------------------------------------------------------------------------------------
TOK=0f0e0d0c-aaaa-bbbb-cccc-123456789abc
setf ip 198.51.100.20
DUCK="enabled = true
provider = \"duckdns\"
hostname = \"myrouter.duckdns.org\"
ipv4_detect = [\"http://127.0.0.1:$P/nothing\", \"http://127.0.0.1:$P/ip\"]
[duckdns]
api = \"http://127.0.0.1:$P\"
"
start duckdns "$DUCK" "$TOK"
waitfor 10 "duckdns: published 198.51.100.20 (the first echo answered 404)" is "s['ipv4']['published']" 198.51.100.20
check "  request: /update?domains=myrouter&token=...&ip=198.51.100.20&verbose=true" \
  grep -q "\"p\": \"/update?domains=myrouter&token=$TOK&ip=198.51.100.20&verbose=true\"" "$F/log.jsonl"
stop
n=$(reqs '/update?'); start duckdns "$DUCK" "$TOK"
waitfor 8 "  restarted" is "s['state']" ok
sleep 2.6
check "  a restart does not update again" [ "$(reqs '/update?')" = "$n" ]
setf duck KO; setf ip 198.51.100.21
waitfor 8 "  KO stops it (fatal, result badauth)" is "s['last_update']['result']" badauth
stop; n=$(reqs '/update?'); start duckdns "$DUCK" "$TOK"; sleep 2.6
check "  the stop survives a restart (state fatal)" is "s['state']" fatal
check "  ... and no new request" [ "$(reqs '/update?')" = "$n" ]
stop
check "  the token appears in no status, state or log" nosecret "$TOK"

# --- Cloudflare -----------------------------------------------------------------------------------------
CF=cf-API-token_0123456789abcdefghij
setf ip 203.0.113.50
start cloudflare "enabled = true
provider = \"cloudflare\"
hostname = \"r.example.org\"
ipv4_detect = [\"http://127.0.0.1:$P/ip\"]
[cloudflare]
zone = \"example.org\"
api = \"http://127.0.0.1:$P/cf\"
" "$CF"
waitfor 10 "cloudflare: record created with 203.0.113.50" is "s['ipv4']['published']" 203.0.113.50
check "  zone lookup, record lookup, POST with Bearer auth" sh -c "grep -q '\"m\": \"POST\", \"p\": \"/cf/zones/abc123/dns_records\", \"auth\": \"Bearer $CF\"' $F/log.jsonl"
setf ip 203.0.113.51
waitfor 8 "  updated to 203.0.113.51" is "s['ipv4']['published']" 203.0.113.51
check "  by one PUT to the cached record id" sh -c "[ \$(grep -c '\"m\": \"PUT\", \"p\": \"/cf/zones/abc123/dns_records/def456\"' $F/log.jsonl) = 1 ] && [ \$(grep -c '/cf/zones?name=' $F/log.jsonl) = 1 ]"
stop
check "  the API token appears in no status, state or log" nosecret "$CF"

# --- custom URL + IPv6 from wand --------------------------------------------------------------------------
cat > "$TMP/wand.json" <<'EOF'
{"pid":1,"uptime_s":9,"active":"server","pending":false,"wans":[{"name":"server","interface":"usb0","ipv6":{"addresses":["fd00::5/64","2001:db8::5/64"]}}],"time":{}}
EOF
SEC='k&y=1'
nip=$(reqs '"/ip"')
start custom "enabled = true
provider = \"custom\"
hostname = \"r.example.org\"
ipv4 = false
ipv6 = true
wan_state = \"$TMP/wand.json\"
[custom]
url = \"http://127.0.0.1:$P/custom?h={hostname}&ip6={ipv6}&k={secret}\"
" "$SEC"
waitfor 10 "custom + IPv6 from wand: published 2001:db8::5" is "s['ipv6']['published']" 2001:db8::5
check "  request: /custom?h=r.example.org&ip6=2001%3Adb8%3A%3A5&k=k%26y%3D1 (URL-encoded)" grep -q '"p": "/custom?h=r.example.org&ip6=2001%3Adb8%3A%3A5&k=k%26y%3D1"' "$F/log.jsonl"
check "  no IPv4 echo request with ipv4 = false" [ "$(reqs '"/ip"')" = "$nip" ]
setf custom_code 403
sed -i 's#2001:db8::5/64#2001:db8::6/64#' "$TMP/wand.json"
waitfor 8 "  a new IPv6 address; HTTP 403 stops it" is "s['state']" fatal
stop
check "  the secret appears in no status, state or log" nosecret "$SEC"

echo "      binary $(stat -c %s "$DDNSD") bytes"
echo "== $FAILS failure(s)"
exit "$FAILS"
