#!/usr/bin/env bash
# deploy-vpn-test: run the real `deploy vpn`, `deploy firewall-commit` and `deploy vpn-off` steps WITHOUT
# root, in throwaway user + net + mount + pid namespaces. Temporary directories are mounted over
# /usr/local/bin, /etc/systemd/system and /etc/rustino, so the board's real files are never touched;
# systemctl/journalctl are stubs that start the real wgd the way wgd.service does (ExecStartPre check,
# the key as the credential wg-key). The firewall is the real rfw + nftables of the namespace.
#
#   bash deploy-vpn-test.sh [DEPLOY] [STAGE]
# Covers: first install (key 0600, config, unit, wgd up, vpn zone added + applied with rollback),
# letting the 120 s window lapse (rules roll back), re-running `deploy vpn` (re-applies without adding
# the zone twice, keeps the key), firewall-commit (confirm); then the VPN client (`deploy vpn-client`
# with a [client] as the admin page writes it, `vpn-client-off`, the rollback guard against an older
# wgd), vpn-off (removes a kill switch route left behind), and `deploy ddns` / `ddns-off` (the empty
# 0600 secret before the unit, off by default, on when ddns.toml says so). Exit status = number of FAILs.
# Optional: OLD_WGD=path (default ~/bin/stage/wgd, the deployed version) for the rollback guard.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DEPLOY=${1:-$HOME/bin/wgc/deploy}
STAGE=${2:-$HOME/bin/wgc}
if [ -z "${DVT_INNER:-}" ]; then
  exec env DVT_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$DEPLOY" "$STAGE"
fi

DT=$(mktemp -d); export DT
trap 'rm -rf "$DT"' EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
check() { local d=$1 want=$2 got; shift 2; if "$@" >/dev/null 2>&1; then got=0; else got=1; fi
  [ "$got" = "$want" ] && pass "$d" || fail "$d"; }
now_ms() { echo $(( $(date +%s%N) / 1000000 )); }
waitfor() { local t=$1 d=$2 s; shift 2; s=$(now_ms)
  while :; do "$@" >/dev/null 2>&1 && { pass "$d (after $(( ($(now_ms) - s) / 1000 )) s)"; return 0; }
    [ $(( $(now_ms) - s )) -ge $((t * 1000)) ] && break; sleep 0.5; done; fail "$d (not within ${t}s)"; }

# --- sandbox: fake system directories, stubs, a "deployed" firewall without the vpn zone -------------
mkdir -p "$DT"/{bin,units,etc,stubs,run,creds,wgdrun}
mount --bind "$DT/bin" /usr/local/bin
mount --bind "$DT/units" /etc/systemd/system
mount --bind "$DT/etc" /etc/rustino
ip link set lo up
cat > "$DT/stubs/systemctl" <<'EOF'
#!/bin/sh
# stub: records each call; restart wgd.service / ddnsd.service = what the units do (ExecStartPre,
# credential, ExecStart); reload wgd.service = SIGHUP
echo "systemctl $*" >> "$DT/calls"
case "$1" in
  restart|try-restart)
    case "$2" in
      wgd.service)
        [ -s "$DT/wgd.pid" ] && kill "$(cat "$DT/wgd.pid")" 2>/dev/null && sleep 0.5
        : > "$DT/wgd.log"
        cp /etc/rustino/wg.key "$DT/creds/wg-key" && chmod 0400 "$DT/creds/wg-key"
        CREDENTIALS_DIRECTORY="$DT/creds" /usr/local/bin/wgd --check-config /etc/rustino/wireguard.toml >> "$DT/wgd.log" 2>&1 || exit 1
        CREDENTIALS_DIRECTORY="$DT/creds" RUNTIME_DIRECTORY="$DT/wgdrun" \
          /usr/local/bin/wgd --config /etc/rustino/wireguard.toml >> "$DT/wgd.log" 2>&1 &
        echo $! > "$DT/wgd.pid" ;;
      ddnsd.service)
        [ -s "$DT/ddnsd.pid" ] && kill "$(cat "$DT/ddnsd.pid")" 2>/dev/null && sleep 0.5
        : > "$DT/ddnsd.log"
        [ -e /etc/rustino/ddns.secret ] || { echo "243/CREDENTIALS" >> "$DT/ddnsd.log"; exit 1; }
        mkdir -p "$DT/creds2" "$DT/ddrun" "$DT/ddstate"
        cp /etc/rustino/ddns.secret "$DT/creds2/ddns-secret" && chmod 0400 "$DT/creds2/ddns-secret"
        /usr/local/bin/ddnsd --check-config /etc/rustino/ddns.toml >> "$DT/ddnsd.log" 2>&1 || exit 1
        CREDENTIALS_DIRECTORY="$DT/creds2" RUNTIME_DIRECTORY="$DT/ddrun" STATE_DIRECTORY="$DT/ddstate" \
          /usr/local/bin/ddnsd --config /etc/rustino/ddns.toml >> "$DT/ddnsd.log" 2>&1 &
        echo $! > "$DT/ddnsd.pid" ;;
    esac ;;
  reload)
    [ "$2" = wgd.service ] && [ -s "$DT/wgd.pid" ] && kill -HUP "$(cat "$DT/wgd.pid")" ;;
  disable)
    if [ "$2" = --now ] && [ -s "$DT/${3%.service}.pid" ]; then kill "$(cat "$DT/${3%.service}.pid")" 2>/dev/null; rm -f "$DT/${3%.service}.pid"; fi ;;
  is-active|is-enabled) exit 3 ;;
esac
exit 0
EOF
cat > "$DT/stubs/journalctl" <<'EOF'
#!/bin/sh
# stub: the log of the unit after -u
u=wgd; while [ $# -gt 0 ]; do [ "$1" = -u ] && u=${2%.service}; shift; done
cat "$DT/$u.log" 2>/dev/null
EOF
chmod 0755 "$DT/stubs/systemctl" "$DT/stubs/journalctl"
export PATH="$DT/stubs:/usr/local/bin:$PATH"
export RUNTIME_DIRECTORY=$DT/run   # rfw's rollback state
install -m 0755 "$STAGE/rfw" /usr/local/bin/rfw
# this test needs the stage of the VPN client work (wgd with [client], rfw with full_tunnel)
case "$("$STAGE/wgd" --help 2>&1)" in *client-cleanup*) ;; *) echo "FAIL  $STAGE/wgd has no VPN client support: stage the new build (see the header)"; exit 1;; esac
install -m 0644 "$STAGE/firewall.toml.example" /etc/rustino/firewall.toml
rfw --config /etc/rustino/firewall.toml show | nft -f - && pass "sandbox: committed firewall without the vpn zone" \
  || fail "sandbox firewall"
has_vpn_rules() { nft list chain inet rustino input_vpn; }
d() { STAGE=$STAGE bash "$DEPLOY" "$@"; }

# --- 1: first install ----------------------------------------------------------------------------------
out=$(d vpn 2>&1); rc=$?
echo "$out" | sed 's/^/      | /'
[ $rc = 0 ] && pass "deploy vpn exits 0" || fail "deploy vpn exit $rc"
check "wgd installed (same as staged)" 0 cmp "$STAGE/wgd" /usr/local/bin/wgd
check "wgd.service installed (same as staged)" 0 cmp "$STAGE/wgd.service" /etc/systemd/system/wgd.service
check "wireguard.toml installed from the example" 0 cmp "$STAGE/wireguard.toml.example" /etc/rustino/wireguard.toml
[ "$(stat -c %a /etc/rustino/wg.key 2>/dev/null)" = 600 ] && pass "wg.key created, mode 0600" || fail "wg.key mode $(stat -c %a /etc/rustino/wg.key 2>&1)"
check "  and it is a valid key (wgd pubkey)" 0 sh -c 'wgd pubkey < /etc/rustino/wg.key'
KEY1=$(sha256sum /etc/rustino/wg.key | cut -c1-16)
check "wgd started from the unit's credential and is up (wg0)" 0 sh -c 'grep -q "wgd ready" "$DT/wgd.log" && ip link show wg0'
check "deploy enabled wgd.service" 0 grep -qx "systemctl enable wgd.service" "$DT/calls"
[ "$(grep -c '^name = "vpn"' /etc/rustino/firewall.toml)" = 1 ] && pass "vpn zone added to firewall.toml once" || fail "vpn zone count"
check "firewall.toml.prev is the old file" 0 cmp "$STAGE/firewall.toml.example" /etc/rustino/firewall.toml.prev
check "running firewall now has the vpn zone" 0 has_vpn_rules
check "rfw reports a pending rollback" 0 sh -c 'rfw status | grep -q pending'
check "deploy told how to commit" 0 sh -c "echo \"\$1\" | grep -q 'deploy firewall-commit'" _ "$out"

# --- 2: the confirm window lapses -----------------------------------------------------------------------
waitfor 135 "no commit: the vpn rules roll back by themselves" sh -c '! nft list chain inet rustino input_vpn'
check "  back to the previous firewall (table still there)" 0 nft list chain inet rustino input

# --- 3: run deploy vpn again ---------------------------------------------------------------------------
out=$(d vpn 2>&1); rc=$?
echo "$out" | sed 's/^/      | /'
[ $rc = 0 ] && pass "deploy vpn (again) exits 0" || fail "deploy vpn (again) exit $rc"
check "  says the file already has the zone" 0 sh -c "echo \"\$1\" | grep -q 'already has the vpn zone'" _ "$out"
[ "$(grep -c '^name = "vpn"' /etc/rustino/firewall.toml)" = 1 ] && pass "  zone still listed once" || fail "  zone duplicated"
check "  re-applied: vpn rules running again" 0 has_vpn_rules
[ "$(sha256sum /etc/rustino/wg.key | cut -c1-16)" = "$KEY1" ] && pass "  kept the existing key" || fail "  key was replaced"
check "  wgd restarted and up" 0 sh -c 'grep -q "wgd ready" "$DT/wgd.log" && ip link show wg0'

# --- 4: commit ------------------------------------------------------------------------------------------
out=$(d firewall-commit 2>&1); rc=$?
[ $rc = 0 ] && pass "deploy firewall-commit exits 0" || { fail "firewall-commit exit $rc"; echo "$out" | sed 's/^/      | /'; }
sleep 1
check "  no rollback pending any more" 1 sh -c 'rfw status | grep -q pending'
check "  vpn rules stay" 0 has_vpn_rules
check "  rfw.service enabled" 0 grep -qx "systemctl enable rfw.service" "$DT/calls"

# --- 5: the VPN client ----------------------------------------------------------------------------------
out=$(d vpn-client 2>&1); rc=$?
echo "$out" | sed 's/^/      | /'
[ $rc = 0 ] && pass "deploy vpn-client exits 0" || fail "deploy vpn-client exit $rc"
check "  wgd (re)installed from the stage, the previous one kept as wgd.prev" 0 sh -c "cmp '$STAGE/wgd' /usr/local/bin/wgd && [ -e /usr/local/bin/wgd.prev ]"
check "  it checked that rfw knows full_tunnel" 0 sh -c "echo \"\$1\" | grep -q 'rfw knows the VPN client'" _ "$out"
check "  wgd restarted and up (server part as before)" 0 sh -c 'grep -q "wgd ready" "$DT/wgd.log" && ip link show wg0'
# the admin page writes [client] and the key (as rweb apply does: root, 0600)
wgd genkey --file /etc/rustino/wgc.key >/dev/null
cat >> /etc/rustino/wireguard.toml <<EOF

[client]
enabled = true
address = ["10.77.0.2/32"]
peer_public_key = "$(wgd pubkey < /etc/rustino/wg.key)"
endpoint = "127.0.0.1:51999"
allowed_ips = ["0.0.0.0/0"]
persistent_keepalive = 25
mode = "full"
kill_switch = true
mtu = 1420
EOF
out=$(WGD_STATUS=$DT/wgdrun/status.json d vpn-client 2>&1); rc=$?
[ $rc = 0 ] && pass "deploy vpn-client with a configured [client] exits 0" || { fail "vpn-client (configured) exit $rc"; echo "$out" | sed 's/^/      | /'; }
waitfor 5 "  the client runs: wgc0 up, kill switch route in place" sh -c 'ip link show wgc0 && ip route show proto 83 | grep -q "^unreachable default tos 0x1c"'
check "  deploy shows the client's state" 0 sh -c "echo \"\$1\" | grep -q '^client wgc0'" _ "$out"
sleep 5
out=$(d status 2>&1)
check "  deploy status has a vpn client line" 0 sh -c "echo \"\$1\" | grep -q '^vpn client: .*(configured), kill switch route present'" _ "$out"
echo "$out" | grep -E '^(vpn client|ddns)' | sed 's/^/      | /'
# rollback guard: an older wgd would refuse [client] and leave the VPN down
OLD=${OLD_WGD:-$HOME/bin/stage/wgd}
if [ -x "$OLD" ] && ! "$OLD" --check-config /etc/rustino/wireguard.toml >/dev/null 2>&1; then
  cp /usr/local/bin/wgd.prev "$DT/wgd.prev.saved"; install -m 0755 "$OLD" /usr/local/bin/wgd.prev
  out=$(d rollback wgd 2>&1); rc=$?
  { [ $rc != 0 ] && echo "$out" | grep -q 'does not know \[client\]'; } && pass "rollback wgd refused while [client] is set (the old wgd would not start)" || fail "rollback guard: rc $rc: $out"
  check "  the running wgd is untouched" 0 cmp "$STAGE/wgd" /usr/local/bin/wgd
  install -m 0755 "$DT/wgd.prev.saved" /usr/local/bin/wgd.prev
else echo "SKIP  rollback guard (no older wgd at $OLD)"; fi
out=$(d vpn-client-off 2>&1); rc=$?
[ $rc = 0 ] && pass "deploy vpn-client-off exits 0" || { fail "vpn-client-off exit $rc"; echo "$out" | sed 's/^/      | /'; }
check "  [client] enabled = false, the rest kept" 0 sh -c 'grep -q "^enabled = false" /etc/rustino/wireguard.toml && grep -q "^kill_switch = true" /etc/rustino/wireguard.toml'
check "  wireguard.toml.prev kept" 0 grep -q "^enabled = true" /etc/rustino/wireguard.toml.prev
check "  wgd reloaded (SIGHUP)" 0 grep -qx "systemctl reload wgd.service" "$DT/calls"
waitfor 5 "  the client's routes and wgc0 are gone, wg0 stays" sh -c '[ -z "$(ip route show proto 83)" ] && ! ip link show wgc0 && ip link show wg0'
check "  the config still passes wgd --check-config" 0 wgd --check-config /etc/rustino/wireguard.toml

# --- 6: vpn-off (and a kill switch route left behind by a client that stopped with it on) -----------------
ip route add unreachable 0.0.0.0/0 tos 0x1c metric 4294967295 proto 83
out=$(d vpn-off 2>&1); rc=$?
[ $rc = 0 ] && pass "deploy vpn-off exits 0" || fail "vpn-off exit $rc"
waitfor 3 "  wgd stopped, wg0 gone" sh -c '! ip link show wg0'
check "  disabled" 0 grep -qx "systemctl disable --now wgd.service" "$DT/calls"
check "  no kill switch route left (it would block the LAN with wgd off for good)" 0 sh -c '[ -z "$(ip route show proto 83)" ]'

# --- 7: ddns -----------------------------------------------------------------------------------------------
if [ -e "$STAGE/ddnsd" ]; then
  out=$(d ddns 2>&1); rc=$?
  echo "$out" | sed 's/^/      | /'
  [ $rc = 0 ] && pass "deploy ddns exits 0" || fail "deploy ddns exit $rc"
  check "  ddnsd + unit installed" 0 sh -c "cmp '$STAGE/ddnsd' /usr/local/bin/ddnsd && cmp '$STAGE/ddnsd.service' /etc/systemd/system/ddnsd.service"
  check "  ddns.toml from the example (off)" 0 sh -c "cmp '$STAGE/ddns.toml.example' /etc/rustino/ddns.toml && grep -q '^enabled = false' /etc/rustino/ddns.toml"
  [ "$(stat -c '%a %s' /etc/rustino/ddns.secret 2>/dev/null)" = "600 0" ] && pass "  ddns.secret created empty, 0600 (LoadCredential needs it)" || fail "  ddns.secret: $(stat -c '%a %s' /etc/rustino/ddns.secret 2>&1)"
  check "  off by default: disabled, not started" 0 sh -c "grep -qx 'systemctl disable --now ddnsd.service' '$DT/calls' && [ ! -s '$DT/ddnsd.pid' ]"
  printf 'secret-token-123\n' > /etc/rustino/ddns.secret
  cat > /etc/rustino/ddns.toml <<'EOF'
enabled = true
provider = "custom"
hostname = "router.example.org"
ipv4_detect = ["http://127.0.0.1:9/ip"]
[custom]
url = "http://127.0.0.1:9/update?host={hostname}&ip={ipv4}&token={secret}"
EOF
  out=$(d ddns 2>&1); rc=$?
  [ $rc = 0 ] && pass "deploy ddns with enabled = true: started" || { fail "deploy ddns (on) exit $rc"; echo "$out" | sed 's/^/      | /'; }
  check "  enabled at boot" 0 grep -qx "systemctl enable ddnsd.service" "$DT/calls"
  check "  the existing secret was kept" 0 grep -qx "secret-token-123" /etc/rustino/ddns.secret
  check "  running" 0 sh -c "kill -0 \$(cat '$DT/ddnsd.pid')"
  sleep 1
  check "  the secret is not in its log" 1 grep -q "secret-token-123" "$DT/ddnsd.log"
  out=$(d status 2>&1)
  check "  deploy status lists ddnsd and its state" 0 sh -c "echo \"\$1\" | grep -q '^ddnsd ' && echo \"\$1\" | grep -q '^ddns: '" _ "$out"
  out=$(d ddns-off 2>&1); rc=$?
  [ $rc = 0 ] && pass "deploy ddns-off exits 0" || fail "ddns-off exit $rc"
  check "  stopped and disabled, config and secret stay" 0 sh -c "grep -qx 'systemctl disable --now ddnsd.service' '$DT/calls' && [ ! -e '$DT/ddnsd.pid' ] && [ -s /etc/rustino/ddns.secret ] && [ -e /etc/rustino/ddns.toml ]"
else echo "SKIP  ddns (no ddnsd in $STAGE)"; fi

echo "== $FAILS failure(s)"
exit "$FAILS"
