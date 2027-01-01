# go.sh SCENARIO...: stop whatever runs, then these one after the other, detached; logs in log/
cd "$(dirname "$0")"; mkdir -p log
for p in $(pgrep -f "bash (s[0-9a-z]*|run)\.sh") $(pgrep -f "^/bin/bash ./lab") $(pgrep -f "drive.py"); do kill -9 $p 2>/dev/null; done; sleep .3; ./lab off; ./lab end 2>/dev/null
printf 'for s in "$@"; do bash $s.sh > log/$s.log 2>&1 < /dev/null; done; echo finished > log/done\n' > run.sh; rm -f log/done; for s in "$@"; do rm -f log/$s.log; done
setsid nohup bash run.sh "$@" > /dev/null 2>&1 < /dev/null &
