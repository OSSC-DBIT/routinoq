# UNO Q benchmark suite (reusable template)

This is one fixed methodology for every stack we measure: `stock-baseline`, `rust-option-a`, `rust-hybrid`,
`rust-option-b-uart` and `rust-option-b-spi`. Each invocation produces one immutable run with a provenance
manifest. Runs of a stack are aggregated, and stacks are compared with bootstrap confidence intervals.

```
benchmarks/
  suite/                 harness (this folder)
    run.sh               Mac-side runner: build, deploy, run on board, pull, analyse
    board/run_board.py   board-side orchestrator (stdlib Python, runs as `arduino`)
    board/py/stock_bench.py   stock-Python twin of the Rust harness commands
    analyze.py           per-run summary (summary.json / summary.md)
    aggregate.py         multi-run aggregation (aggregate.json / aggregate.md)
    compare.py           before/after comparison (comparison.json / comparison.md)
    suitelib.py          shared loaders and statistics
    tools/               one-off, auditable helpers (e.g. run-01 manifest reconstruction)
  results/<stack>/<date>/<run-id>/   immutable runs (read-only once collected)
  results/<stack>/<date>/aggregate.{json,md}
```

## Protocol (do this for every stack)

1. **Freeze the board state** and record it in the report. That means the image, App Lab app state, and anything
   that is not stock. All runs of one stack must share it: `aggregate.py` refuses to merge runs whose manifests
   differ in strict fields.
2. **Make three independent runs**, each starting with the thermal cooldown gate:
   ```sh
   for r in run-01 run-02 run-03; do
     benchmarks/suite/run.sh --stack <stack> --run-id $r --date <YYYY-MM-DD>
   done
   ```
   The default phases are `snapshot,footprint,coldstart,ipc,compute,ipcload`. Add `mcu` only as a separate 3-run
   block (see "MCU block" below).
3. **Aggregate:** `python3 benchmarks/suite/aggregate.py benchmarks/results/<stack>/<date>`
4. **Compare against the baseline:**
   ```sh
   python3 benchmarks/suite/compare.py \
     --before benchmarks/results/stock-baseline/2026-12-06 \
     --after  benchmarks/results/<stack>/<date> \
     [--map python/docker=rust/host]
   ```
   Same caller keys are compared by default. `--map` also compares the stock Python app path against a Rust
   caller on the new stack.
5. **Use a pilot first** when the harness changed: `run.sh … --run-id pilot-NN --pilot`. Pilots are never
   aggregated.

## What a run records

| File | Content |
|---|---|
| `manifest.json` | Run identity and provenance (field list below) |
| `lat.csv.gz` | Per-iteration latency: `impl,env,cond,test,size,trial,iter,ns,status` (IPC idle and loaded; MCU if run) |
| `compute.csv.gz` | Per-batch edge-workload time, same columns |
| `coldstart.csv.gz` | Per-launch time, same columns |
| `meta.jsonl` | One summary per client run: n, errors, wall, client CPU, peak RSS (VmHWM), request/result sizes, MCU state |
| `runs.jsonl` | Orchestrator log per client run: router CPU delta, temps and clocks before and after; plus cooldown and load events |
| `snapshot.json`, `footprint.json` | System snapshot; services and idle-client memory and CPU |
| `summary.json`, `summary.md`, `mcu_histogram.csv` | `analyze.py` output |

`manifest.json` holds:
- **Identity:** `schema_version`, stack, run id, date, pilot flag, status, start and finish times.
- **What ran:** phases, the exact iteration `config`, and the board CLI.
- **Board facts:** model, kernel, OS, BUILD_ID, glibc, boot time, governors, running services, router command
  line and version, App Lab apps, Docker image ID.
- **Binaries:** board-side SHA-256s.
- **Thermal:** start, peak (2 s sampler, with the zone) and end temperatures, the abort limit, and every cooldown
  gate (start temperature, wait, reached).
- **Clocks:** per-core frequencies at start and end, and per-phase durations.
- **Mac provenance:** CLI, git HEAD and dirty flag, a SHA-256 over all harness and crate sources, the `unoq-agent`
  SHA-256, and the rustc, cargo-zigbuild and zig versions.

## Fixed methodology (do not change between stacks without bumping `SCHEMA_VERSION`)

- **Iteration counts** are in `run_board.py:config()`:
  - IPC: 5000 sequential calls (2000 at 64 KiB) after 100 warm-up, × 3 trials × 3 callers; throughput 4000 calls
    with 32 in flight.
  - Compute: 300 batches after 10 warm-up, × 3 trials.
  - Cold start: 30 launches (exec) / 15 (run), × 3 trials.
  - MCU: 2000 after 100 warm-up, × 3 trials.
- **Callers:** `python/docker` (App Lab's `arduino.app_utils.Bridge` in the App Lab image, with App Lab's user,
  group and socket), `rust/docker` (same container), `rust/host`. Caller order rotates every trial.
- **Echo provider:** a separate `unoq-agent echo-serve` process, the same for all callers.
- **Edge workload:** identical in Rust and Python. It must reproduce 10 anomalies, checksum 200225.321434 and
  90,040 MessagePack bytes; `analyze.py` reports these.
- **Load (`ipcload`, loaded `mcu`):** `unoq-agent burn --threads 4` (FP plus 4 MiB-per-thread streaming). It
  self-stops at 80 °C and is checked before every client run. Afterwards the harness confirms it is stopped with
  no leftovers.
- **Thermal cooldown gate:** before the run and before `compute`, `ipcload` and `mcu`. It waits until every zone
  is ≤ 46 °C, capped at 180 s (`--cooldown-max-c`, `--cooldown-max-secs`). The outcome is recorded, not enforced.
- **Statistics:**
  - Percentiles are nearest-rank.
  - Aggregation reports per-run p50/p99, across-run mean ± SD, min–max, median of medians, CV %, and pooled
    p50/p90/p95/p99/p99.9/max with error counts.
  - `HIGH_VARIANCE` means CV > 5 % on p50, throughput or compute, or > 10 % on p99.
  - Comparisons use a hierarchical bootstrap (runs, then samples; B = 500; ≤ 2000 samples per run) for 95 % CIs
    on p50 and p99 speed-ups and deltas.

## Safety contract on the board

| Does | Never does |
|---|---|
| Reads `/proc`, `/sys`, `systemctl show/list-units`, `docker ps/stats/inspect`, `arduino-app-cli app list` | Writes, erases or flashes the STM32, uploads sketches, or runs OpenOCD |
| Writes only under `~/rustino-bench/` | Edits, stops or restarts a systemd unit; starts or stops App Lab apps |
| Starts one temporary container from the present App Lab image, removed at the end | Pulls images or installs packages |
| Calls `$/version`, its own echo method, and (MCU phase) only the read-only `get_state` | Opens `/dev/ttyHS1` or uses `adb` |

## MCU block (separate dataset)

The stock `suryagrid-edge` sketch is packaged `WAIT_FOR_APP`, so its methods exist only while the App Lab app
runs. MCU measurements are therefore a **separate 3-run block** with the app-running state recorded in its
manifests, for example `--stack stock-baseline-mcu --phases mcu`. Never mix it into the stopped-app dataset.

## Known limits

- PSS of root-owned daemons needs sudo; RSS and systemd `MemoryCurrent` are reported instead.
- The stock `schedutil` governor stays on, so latency ratios include DVFS effects. `compare.md` prints post-run
  clocks per caller. An equal-clock comparison needs a fixed governor (root).
- Router CPU per call comes from `/proc` deltas at 10 ms tick resolution.
- **Run 1 of `stock-baseline/2026-12-06`** predates the template, and its manifest is reconstructed
  (`tools/reconstruct_run01_manifest.py`). It has no cooldown gates, it spans two boots, and its compute phase
  was re-run.
