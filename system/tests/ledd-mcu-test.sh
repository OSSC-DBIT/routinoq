#!/usr/bin/env bash
# ledd-mcu-test: ledd against the real arduino-router and MCU, as the arduino user (group
# arduino-router), nothing installed: one-shot calls, then the daemon for a few seconds with a
# temporary config and runtime directory. Run it after flashing the night-mode sketch (v3):
#   bash ledd-mcu-test.sh [LEDD_BINARY]
# Before the flash it reports the clean "does not provide led_level" error and exits 1 (expected).
# Leaves the matrix at full brightness (level 7). Exit status = number of FAILs.
set -uo pipefail
LEDD=${1:-$HOME/bin/tplink/apd/ledd}
TMP=$(mktemp -d); trap 'kill $PID 2>/dev/null; rm -rf "$TMP"' EXIT
PID=
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
expect() { # expect "description" "wanted output" command...
  local d=$1 want=$2; shift 2
  local got; got=$("$@" 2>&1)
  if [ "$got" = "$want" ]; then pass "$d"; else fail "$d: got '$got'"; fi
}
if ! out=$("$LEDD" get 2>&1); then
  case "$out" in *"does not provide"*) echo "NOTE  $out"; echo "== the night-mode sketch is not flashed yet"; exit 1;; esac
  fail "ledd get: $out"; exit "$FAILS"
fi
expect "set 0 (matrix off)"      "level 0" "$LEDD" set 0
expect "get after set 0"         "level 0" "$LEDD" get
expect "set 3 (dimmed)"          "level 3" "$LEDD" set 3
expect "get after set 3"         "level 3" "$LEDD" get
expect "set 7 (full)"            "level 7" "$LEDD" set 7
if "$LEDD" set 8 >/dev/null 2>&1; then fail "set 8 refused"; else pass "set 8 refused (exit $?)"; fi
# the daemon: a night window around now (local time) with brightness 1
from=$(date -d '-1 hour' +%H:%M); to=$(date -d '+1 hour' +%H:%M)
printf 'brightness = 7\n[night]\nenabled = true\nfrom = "%s"\nto = "%s"\nbrightness = 1\n' "$from" "$to" > "$TMP/led.toml"
"$LEDD" check-config "$TMP/led.toml" >/dev/null && pass "check-config of a night window $from-$to" || fail "check-config"
mkdir -p "$TMP/run"
RUNTIME_DIRECTORY=$TMP/run "$LEDD" run --config "$TMP/led.toml" > "$TMP/log" 2>&1 & PID=$!
sleep 4
if grep -q '"level":1,"wanted":1,"night":true' "$TMP/run/status.json" 2>/dev/null && grep -q '"mcu":"ok"' "$TMP/run/status.json"; then
  pass "daemon: night level 1 confirmed by the MCU ($(cat "$TMP/run/status.json"))"
else
  fail "daemon status: $(cat "$TMP/run/status.json" 2>/dev/null) log: $(tr '\n' ' ' < "$TMP/log")"
fi
expect "MCU shows the daemon's level" "level 1" "$LEDD" get
kill -TERM $PID; wait $PID 2>/dev/null; PID=
[ -e "$TMP/run/status.json" ] && fail "status.json removed at stop" || pass "status.json removed at stop"
"$LEDD" set 7 >/dev/null 2>&1
echo "== $FAILS failure(s)"
exit "$FAILS"
