#!/usr/bin/env bash
# backup-to-server-test: `system/server/backup-to-server` against a stand-in board (a folder, with ssh and sudo replaced), on any
# Linux with an ssh server, as a normal user.      bash backup-to-server-test.sh SCRIPT BOARD-BACKUP
set -uo pipefail
S=$(realpath "$1"); TOOL=$(realpath "$2")
T=$(mktemp -d) || exit 99; trap 'chmod -R u+w "${T:?}"; rm -r "${T:?}"' EXIT; FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); tail -7 "$T/out" | sed 's/^/      | /'; }
mkdir -p "$T"/{s,disk,home,board/{bin,r/{etc,usr,var/tmp},h,e}}; cp "$TOOL" "$T/board/bin/board-backup"
head -c 6000000 /dev/urandom > "$T/board/r/usr/prog"; echo key > "$T/board/h/key"; echo e > "$T/board/e/x"; head -c 400000 /dev/urandom > "$T/board/disk"; echo b > "$T/board/diskboot0"; echo b > "$T/board/diskboot1"
mkdir "$T/board/h/mcu-matrix"; echo tool > "$T/board/h/mcu-matrix/flash-sketch-only"
echo "correct horse battery" > "$T/pw"
cat > "$T/s/ssh" <<EOS
#!/bin/bash
while :; do case "\$1" in -o|-O) shift 2 ;; -t) shift ;; *) break ;; esac; done
shift; [ \$# = 0 ] && exit 0
echo "\$*" >> $T/cmds; cd $T/board
if [[ "\$*" == tail*rootfs.tar* ]] && [ "\$(cat $T/cuts 2>/dev/null || echo 0)" -gt 0 ]; then echo \$((\$(cat $T/cuts) - 1)) > $T/cuts; sh -c "\$*" | head -c 1500000; exit 255; fi
if [[ "\$*" == tail*rootfs.tar* ]] && [ -e $T/flip ]; then rm $T/flip; sh -c "\$*" | sed '1s/^S/X/'; exit 0; fi
if [[ "\$*" == tail*rootfs.tar* ]] && [ -e $T/killme ]; then rm $T/killme; sh -c "\$*" | head -c 1000000; sleep 0.3; kill -9 \$(cat $T/pid); exit 1; fi
exec sh -c "\$*"
EOS
cat > "$T/s/sudo" <<EOS
#!/bin/bash
if [[ "\$1" == bin/* ]]; then exec unshare -r env BB_OUT=$T/board/out BB_ROOT=$T/board/r BB_HOME=$T/board/h BB_EFI=$T/board/e BB_DISK=$T/board/disk BB_HEAD=500 BB_OWNER=0:0 BB_EXTRA=0 "\$@"; fi
echo "sudo \$1" >> $T/cmds; [ -e $T/nosudo ] && exit 1; chmod 700 $T/disk; "\$@"; r=\$?; chmod 500 $T/disk; exit \$r
EOS
printf '#!/bin/sh\n[ -e %s/unmounted ] && echo / || echo %s/disk\n' "$T" "$T" > "$T/s/findmnt"; chmod 755 "$T"/s/*
export BB_PASS_FILE=$T/pw BB_ITER=1000 BOARD=me@127.0.0.1 DISK=$T/disk BOARD_DIR=$T/board/out HOME=$T/home PAUSE=0.1 TRIES=2
go() { : > "$T/cmds"; PATH="$T/s:$PATH" bash "$S" "$@" > "$T/out" 2>&1 < /dev/null & echo $! > "$T/pid"; wait $! 2>/dev/null; }
D=$T/disk/routinoq-backup; done_() { ls "$D" 2>/dev/null | grep -vc part; }
same() { local d; for d in "$D"/2*; do diff -r "$d" "$T/board/out/$(basename "$d")" > /dev/null || return 1; done; }

: > "$T/unmounted"; go; [ $? != 0 ] && grep -q "not mounted" "$T/out" && [ -z "$(ls -A "$T/disk")" ] && pass "the big disk is not there: stops, writes nothing" || fail "unmounted"; rm "$T/unmounted"
chmod 500 "$T/disk"; : > "$T/nosudo"; go; [ $? != 0 ] && grep -q "could not create" "$T/out" && pass "no right to create the folder: says what to do" || fail "no sudo"; rm "$T/nosudo"
BOARD=me@240.0.0.1 go; [ $? != 0 ] && grep -q "Is it plugged into" "$T/out" && grep -q "STOPPED: no board" "$T/out" && pass "no board: waits, then says so" || fail "no board"
echo 3 > "$T/cuts"; go; rc=$?
[ $rc = 0 ] && grep -q "RESULT: OK" "$T/out" && [ "$(done_)" = 1 ] && same && pass "no backup on the board yet: makes one, copies it, opens it" || fail "first run: exit $rc"
[ "$(stat -c %a "$D")" = 700 ] && pass "  the folder was created with administrator rights, for this user only" || fail "  folder $(stat -c %a "$D")"
[ "$(grep -c 'connection broke' "$T/out")" = 3 ] && grep -q 'tail -c +1500001' "$T/cmds" && grep -q 'tail -c +4500001' "$T/cmds" && pass "  the connection broke three times: went on where it stopped" || fail "  broken connection: $(grep -c 'connection broke' "$T/out")"
! touch "$D"/2*/new 2>/dev/null && pass "  the finished backup cannot be changed by mistake" || fail "  writable"
go; [ $? = 0 ] && grep -q "here already" "$T/out" && ! grep -q '^tail' "$T/cmds" && pass "once more: copies nothing, checks it again" || fail "again"
sleep 1; : > "$T/killme"; go --new; k=$?; go; [ $k != 0 ] && [ $? = 0 ] && [ "$(done_)" = 2 ] && grep -q 'tail -c +1000001' "$T/cmds" && same && pass "killed while copying a new one: the next run goes on; the old one is still there" || fail "killed: $k, $(done_)"
sleep 1; : > "$T/flip"; go --new; rc=$?; [ $rc = 0 ] && grep -q "arrived damaged" "$T/out" && same && pass "a file arrives damaged: fetched again" || fail "damaged: exit $rc"
echo wrong-passphrase > "$T/pw"; go; [ $? != 0 ] && [ "$(grep -c 'wrong passphrase' "$T/out")" = 3 ] && grep -q STOPPED "$T/out" && pass "a wrong passphrase, three times: stops, keeps the copy" || fail "wrong passphrase"; echo "correct horse battery" > "$T/pw"
(exec 9> "$D/.lock"; flock 9; go; [ $? != 0 ] && grep -q "already in another window" "$T/out") && pass "a second one at the same time: refused" || fail "second one"
sleep 1; N=$T/board/out/$(date +%Y%m%d-%H%M%S); cp -r "$(ls -d "$T"/board/out/2* | tail -1)" "$N"; chmod -R u+w "$N"; echo "$(printf 'a%.0s' $(seq 64))  ./../../evil" >> "$N/SHA256SUMS"; go; [ $? != 0 ] && grep -q "looks wrong" "$T/out" && ! find "$T" -name evil | grep -q . && pass "a file name that leads out of the folder: refused" || fail "evil name"
! grep -q "correct horse" "$T/home/routinoq-backup.log" && [ -s "$T/home/routinoq-backup.log" ] && pass "the log has no passphrase" || fail "log"
echo "== $FAILS failure(s)"; exit "$FAILS"
