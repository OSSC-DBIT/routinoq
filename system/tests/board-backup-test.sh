#!/usr/bin/env bash
# board-backup-test: `board-backup` on a small made-up board (folders and files), WITHOUT root.  bash board-backup-test.sh [TOOL]
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
BB=${1:-$HOME/bin/board-backup}
if [ -z "${BBT_INNER:-}" ]; then exec env BBT_INNER=1 unshare --user --map-root-user --mount --pid --fork --kill-child --mount-proc bash "$0" "$BB"; fi
T=$(mktemp -d) || exit 99; trap 'rm -r "${T:?}"' EXIT; FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); tail -6 "$T/out" | sed 's/^/      | /'; }
mkdir -p "$T"/r/{etc/rustino,usr/bin,var/log,var/tmp,home/arduino,boot/efi,run} "$T"/{h/tux-sketch/{ossc_matrix,build},h/mcu-matrix,e/loader,s}
echo "psk=TOPSECRET123" > "$T/r/etc/rustino/ap.toml"; chmod 600 "$T/r/etc/rustino/ap.toml"; ln -s /etc/x "$T/r/etc/link"; echo prog > "$T/r/usr/bin/prog"; chmod 4755 "$T/r/usr/bin/prog"; ln "$T/r/usr/bin/prog" "$T/r/usr/bin/hard"
head -c 3000000 /dev/urandom > "$T/r/usr/bin/big"; truncate -s 20M "$T/r/var/sparse"; echo "name with space" > "$T/r/var/log/a b"
echo key > "$T/h/.key"; echo sketch > "$T/h/tux-sketch/build/ossc_matrix.ino.elf-zsk.bin"; echo ino > "$T/h/tux-sketch/ossc_matrix/ossc_matrix.ino"; echo tool > "$T/h/mcu-matrix/flash-sketch-only"; echo entry > "$T/e/loader/a.conf"
head -c 4000000 /dev/urandom > "$T/disk"; echo b0 > "$T/diskboot0"; echo b1 > "$T/diskboot1"; echo "correct horse battery" > "$T/pw"
B=$T/r/var/tmp/board-backup
export BB_OUT=$B BB_ROOT=$T/r BB_HOME=$T/h BB_EFI=$T/e BB_DISK=$T/disk BB_HEAD=6000 BB_OWNER=0:0 BB_PASS_FILE=$T/pw BB_EXTRA=20 BB_ITER=1000
cp "$BB" "$T/bb"; sed "s|^export PATH=.*|export PATH=$T/s:\$PATH LC_ALL=C|" "$BB" > "$T/bb2"; chmod 755 "$T/bb" "$T/bb2"   # bb2: with our zstd
run() { "$@" > "$T/out" 2>&1 < /dev/null; }
bb() { run "$T/bb" "$@"; }
last() { ls -d "$B"/2* 2>/dev/null | grep -v part | tail -1; }

# space, on a stand-in disk of 200 MB: 100 MB of system (needs 60 + 20) and whatever lies in the backup folder
printf '#!/bin/sh\nb=$(du -sk %s | cut -f1); [ $# = 2 ] && n=1 || n=0; echo H; echo "d 0 $((102400 * (n == 0) + b * (n == 0) )) $((204800 - 102400 - b)) x /"\n' "$B" > "$T/s/df"; chmod 755 "$T/s/df"
mkdir -p "$B/20260101-000000.part"; head -c 60000000 /dev/urandom > "$B/20260101-000000.part/x"
run "$T/bb2" make; rc=$?; [ $rc = 0 ] && ! ls -d "$B"/*.part > /dev/null 2>&1 && pass "half a backup from before takes no space from the next one" || fail "space after a cut: exit $rc"
rm -r "${B:?}"; mkdir -p "$B/20260101-000000"; head -c 10000000 /dev/urandom > "$B/20260101-000000/x"
run "$T/bb2" make; [ $? = 0 ] && pass "an older backup that still leaves room: fine" || fail "space with an older one"
rm -r "${B:?}"; mkdir -p "$B/20260101-000000"; head -c 40000000 /dev/urandom > "$B/20260101-000000/x"
run "$T/bb2" make; [ $? != 0 ] && grep -q "not enough space" "$T/out" && grep -q "older backup.*20260101" "$T/out" && [ -s "$B/20260101-000000/x" ] && pass "too little space: refused, names the older backup, deletes nothing" || fail "space"
rm -r "${B:?}"; rm "$T/s/df"
echo short > "$T/pw"; bb make; [ $? != 0 ] && grep -q "too short" "$T/out" && [ -z "$(last)" ] && pass "a short passphrase: refused" || fail "short passphrase"; echo "correct horse battery" > "$T/pw"
# a program that changes after it was saved is not "OK"; a run that is killed leaves no finished folder
printf '#!/bin/sh\n[ "$1" = -dq ] && echo other > %s/r/usr/bin/prog\nexec /usr/bin/zstd "$@"\n' "$T" > "$T/s/zstd"; chmod 755 "$T/s/zstd"
run "$T/bb2" make; [ $? != 0 ] && [ -z "$(last)" ] && grep -q "should not differ" "$T/out" && pass "a program differs from the board: not called finished" || fail "changed program"
printf '#!/bin/sh\nn=$(cat %s/n 2>/dev/null || echo 0); echo $((n+1)) > %s/n; [ $n = 3 ] && { kill -9 $(cat %s/run.pid); exit 1; }\nexec /usr/bin/zstd "$@"\n' "$T" "$T" "$B" > "$T/s/zstd"
run "$T/bb2" make; [ $? != 0 ] && [ -z "$(last)" ] && grep -q "NOT finished" "$T/out" && pass "cut off in the middle: no finished folder, and it says so" || fail "cut off"

chmod 4755 "$T/r/usr/bin/prog"   # writing to it took that away
bb make; rc=$?; D=$(last); [ $rc = 0 ] && [ -n "$D" ] && grep -q "RESULT: OK" "$T/out" && pass "make" || fail "make: exit $rc"
! ls -d "$B"/*.part > /dev/null 2>&1 && pass "  the halves of the runs before are gone" || fail "  halves"
C=$T/copy; cp -r "$D" "$C"
! grep -raq -e TOPSECRET -e "correct horse" "$D" && ! grep -q "correct horse" "$T/out" "$B/log" && pass "  no secret and no passphrase is readable in it" || fail "  secrets"
[ "$(stat -c %a "$D")" = 700 ] && [ -z "$(find "$D" -type f -perm /077)" ] && pass "  only the owner may read it" || fail "  modes"
grep -q sketch "$D/sketch/ossc_matrix.ino.elf-zsk.bin" && [ -e "$D/sketch/flash-sketch-only" ] && [ -e "$D/README.txt" ] && pass "  the microcontroller's program and the instructions lie next to it" || fail "  sketch"
run bash "$C/board-backup" check "$C"; [ $? = 0 ] && grep -q "RESULT: OK" "$T/out" && pass "check, with the tool from the copy" || fail "check"
mkdir "$T/x"; "$T/bb" cat "$C" rootfs 2>/dev/null | tar --xattrs --acls -xpf - -C "$T/x"; stat -c '%a %h %n' "$T"/{r,x}/usr/bin/prog "$T/x/etc/rustino/ap.toml" > "$T/modes"; ls -d "$T/x/var/tmp/"* >> "$T/modes" 2>&1
diff -r --no-dereference -x board-backup "$T/r" "$T/x" > "$T/out" && [ "$(stat -c %a "$T/x/usr/bin/prog" "$T/x/etc/rustino/ap.toml" | xargs)" = "4755 600" ] && [ "$(stat -c %h "$T/x/usr/bin/hard")" = 2 ] && [ ! -e "$T/x/var/tmp/board-backup" ] && pass "  what comes out is what was there, with modes and links, without the backup itself" || { cat "$T/modes" >> "$T/out"; fail "  content"; }
"$T/bb" cat "$C" firmware 2>/dev/null | cmp - <(head -c 3072000 "$T/disk") > "$T/out" 2>&1 && [ "$("$T/bb" cat "$C" boot1)" = b1 ] && pass "  the firmware too" || fail "  firmware"
echo "wrong horse battery" > "$T/pw"; bb check "$C"; [ $? != 0 ] && grep -q "wrong passphrase" "$T/out" && pass "a wrong passphrase: says so" || fail "wrong passphrase"; echo "correct horse battery" > "$T/pw"
printf X | dd of="$C/home.tar.zst.enc" bs=1 seek=100 conv=notrunc 2>/dev/null; bb check "$C" --sums; [ $? != 0 ] && grep -q damaged "$T/out" && pass "one byte changed: says so" || fail "one byte"
cp "$D/home.tar.zst.enc" "$C/"; head -c 900 "$D/rootfs.tar.zst.enc" > "$C/rootfs.tar.zst.enc"; bb check "$C" --sums; [ $? != 0 ] && pass "a copy that broke off: says so" || fail "broken copy"
cp "$D/rootfs.tar.zst.enc" "$C/"; rm "$C/efi.count"; bb check "$C" --sums; [ $? != 0 ] && pass "a missing file: says so" || fail "missing file"
bb check "$D" --sums; [ $? = 0 ] && pass "the untouched one is fine" || fail "untouched"
echo "== $FAILS failure(s)"; exit "$FAILS"
