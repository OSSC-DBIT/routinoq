#!/usr/bin/env bash
# UNO Q benchmark suite runner (Mac side). One immutable run per invocation.
#
#   benchmarks/suite/run.sh --stack <label> --run-id <run-NN> [--date YYYY-MM-DD]
#                           [--phases snapshot,footprint,coldstart,ipc,compute,ipcload[,mcu]]
#                           [--cooldown-max-c 46] [--cooldown-max-secs 180] [--pilot]
#
# Results: benchmarks/results/<stack>/<date>/<run-id>/ (refuses to overwrite an existing run).
# Board-side writes: ~/rustino-bench only (binary, scripts, results) + one temporary container.
# Env: BOARD (default arduino@172.19.47.158).
set -euo pipefail

BOARD="${BOARD:-arduino@172.19.47.158}"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
SSH=(ssh -o BatchMode=yes -o ConnectTimeout=10 "$BOARD")
CLI=("$0" "$@")

STACK="" RUN_ID="" DATE="$(date +%F)" PILOT=""
PHASES="snapshot,footprint,coldstart,ipc,compute,ipcload"
COOL_C=46 COOL_S=180
while [ $# -gt 0 ]; do
  case "$1" in
    --stack) STACK="$2"; shift 2 ;;
    --run-id) RUN_ID="$2"; shift 2 ;;
    --date) DATE="$2"; shift 2 ;;
    --phases) PHASES="$2"; shift 2 ;;
    --cooldown-max-c) COOL_C="$2"; shift 2 ;;
    --cooldown-max-secs) COOL_S="$2"; shift 2 ;;
    --pilot) PILOT="--pilot"; shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
for v in "$STACK" "$RUN_ID" "$DATE"; do
  [[ "$v" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "missing or bad --stack/--run-id/--date: '$v'" >&2; exit 2; }
done
[[ "$PHASES" =~ ^[a-z,]+$ ]] || { echo "bad --phases" >&2; exit 2; }
[[ "$COOL_C" =~ ^[0-9]+(\.[0-9]+)?$ && "$COOL_S" =~ ^[0-9]+$ ]] || { echo "bad cooldown values" >&2; exit 2; }

OUT="$ROOT/benchmarks/results/$STACK/$DATE/$RUN_ID"
if [ -e "$OUT" ]; then echo "refusing to overwrite existing run: $OUT" >&2; exit 3; fi
REMOTE="rustino-bench/results/$STACK/$DATE/$RUN_ID"
if "${SSH[@]}" "test -e ~/$REMOTE"; then echo "refusing: board already has ~/$REMOTE" >&2; exit 3; fi

echo "== build (cargo-zigbuild, glibc 2.28)"
(cd "$ROOT" && cargo zigbuild --release -p unoq-agent --target aarch64-unknown-linux-gnu.2.28)
BIN="$ROOT/target/aarch64-unknown-linux-gnu/release/unoq-agent"

echo "== provenance"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
python3 -I - "$ROOT" "$BIN" "$STAGE/provenance.json" "${CLI[@]}" <<'PY'
import hashlib, json, subprocess, sys, datetime, pathlib
root, binp, out, cli = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4:]
def sh(*a):
    r = subprocess.run(a, cwd=root, capture_output=True, text=True)
    return r.stdout.strip() if r.returncode == 0 else None
def sha(p): return hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
files = sorted([*root.glob("benchmarks/suite/**/*.py"), *root.glob("benchmarks/suite/*.sh"),
                *root.glob("crates/**/*.rs"), *root.glob("crates/*/Cargo.toml"), root / "Cargo.toml", root / "Cargo.lock"])
tree = hashlib.sha256()
for f in files:
    if "__pycache__" not in str(f):
        tree.update(str(f.relative_to(root)).encode()); tree.update(sha(f).encode())
head = sh("git", "rev-parse", "HEAD")
json.dump({
    "mac_time": datetime.datetime.now().astimezone().isoformat(),
    "cli": cli,
    "git_head": head or "none (no commits)",
    "git_dirty": (sh("git", "status", "--porcelain") != "") if sh("git", "rev-parse", "--git-dir") else None,
    "harness_tree_sha256": tree.hexdigest(),
    "harness_files": len(files),
    "unoq_agent_sha256": sha(binp),
    "rustc": sh("rustc", "--version"),
    "cargo_zigbuild": sh("cargo", "zigbuild", "-V") or sh("cargo-zigbuild", "--version"),
    "zig": sh("zig", "version"),
}, open(out, "w"), indent=2)
PY

echo "== deploy to $BOARD:~/rustino-bench"
"${SSH[@]}" 'mkdir -p ~/rustino-bench/bin ~/rustino-bench/py ~/rustino-bench/results ~/rustino-bench/staging'
scp -q -o BatchMode=yes "$BIN" "$BOARD:rustino-bench/bin/unoq-agent"
scp -q -o BatchMode=yes "$HERE/board/run_board.py" "$BOARD:rustino-bench/run_board.py"
scp -q -o BatchMode=yes "$HERE/board/py/stock_bench.py" "$BOARD:rustino-bench/py/stock_bench.py"
PROV="rustino-bench/staging/$STACK-$DATE-$RUN_ID-provenance.json"
scp -q -o BatchMode=yes "$STAGE/provenance.json" "$BOARD:$PROV"

echo "== run on board (detached; survives an SSH drop)"
LOG="rustino-bench/staging/$STACK-$DATE-$RUN_ID.log"
PID=$("${SSH[@]}" "cd ~/rustino-bench && setsid nohup python3 run_board.py $PILOT --stack $STACK --run-id $RUN_ID \
      --date $DATE --phases $PHASES --cooldown-max-c $COOL_C --cooldown-max-secs $COOL_S --provenance ~/$PROV \
      > ~/$LOG 2>&1 < /dev/null & echo \$!")
echo "board pid $PID"
"${SSH[@]}" "while kill -0 $PID 2>/dev/null; do sleep 5; done; cat ~/$LOG"

echo "== pull results -> $OUT"
mkdir -p "$OUT"
scp -q -r -o BatchMode=yes "$BOARD:$REMOTE/." "$OUT/"
scp -q -o BatchMode=yes "$BOARD:$LOG" "$OUT/run.log"
for f in lat.csv compute.csv coldstart.csv; do
  [ -f "$OUT/$f" ] && gzip -9 "$OUT/$f"
done
python3 -I "$HERE/analyze.py" "$OUT" > /dev/null
chmod -R a-w "$OUT"   # immutable once collected
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); print("status:", m["status"], "| peak", m["thermal"]["peak_mc"]/1000, "C | cooldowns", [(c["gate"], c["waited_s"], c["reached"]) for c in m["thermal"]["cooldowns"]])' "$OUT/manifest.json"
echo "== done: $OUT"
