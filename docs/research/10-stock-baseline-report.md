# 10: Stock UNO Q baseline: footprint, IPC, compute and link budget ("Before" dataset)

**Date:** 2026-12-06. **Board:** UNO Q 4 GB (hostname `OSSC`), image `20261109-806`.
**Harness:** `benchmarks/stock-baseline/` (`run.sh`, see its README).
**Raw data:** `benchmarks/stock-baseline/results/2026-12-06/` (243,000 latency rows, 3,600 compute batches, 675
cold starts, JSON summaries).

## 1. Executive summary

1. **The Linux side of the stock stack is where the measurable cost is**, and replacing the Python client with
   Rust removes almost all of it. All numbers are on the same board, through the same Go router, in the same App
   Lab container:

   | Metric | Stock Python (App Lab Bridge) | Rust `unoq-agent` | Ratio |
   |---|---|---|---|
   | `$/version` round trip, p50 / p99 (stock `schedutil`) | 1,360 / 1,629 µs | 61 / 96 µs | 22× / 17× |
   | `$/version` p50 at high clock (see §4.4) | ≈560 µs (pilot trial starting at 2.0 GHz) | 61 µs | ≈7–9× |
   | `$/version` throughput (32 in flight) | 1,733 calls/s | 31,628 calls/s | 18× |
   | Client CPU per call (sequential) | 830 µs | 42 µs | 20× |
   | Connected idle client, RSS / PSS | 44.7 / 44.0 MB | 2.1 / 1.5 MB | 21× / 29× |
   | Cold start to first reply (`docker exec`) | 1.61 s | 0.19 s | 8.5× |
   | Edge workload per 10k-sample batch, p50 | 32.7 ms (pure) / 19.8 ms (NumPy) | 0.60 ms | 55× / 33× |
   | Edge workload peak RSS (VmHWM) | 13.2 MB / 29.7 MB | 2.6 MB | 5× / 11× |

2. **Docker adds no per-call cost.** Rust inside the same App Lab container is as fast as Rust on the host:
   `$/version` p50 61.3 vs 64.8 µs, compute 0.597 vs 0.598 ms. Containers do add start time (§3.3).
   - **What the Python gap is:** Python plus the `arduino.app_utils` Bridge, running **under the stock `schedutil`
     governor**.
   - **The governor amplifies it.** Python's sparse, multi-threaded call pattern leaves the cores at 614 MHz.
     Rust's tight loop drives them to 2.016 GHz (§4.4). At high clock the per-call gap is about 7–9×, not 22×.
   - **Cold start:** importing `arduino.app_utils` alone takes about 1.33 s of the 1.61 s Python start.
3. **The MPU → STM32 round trip could not be measured on the stock board, by design.**
   - The flashed sketch is packaged `WAIT_FOR_APP` (header flag 0x08). The loader holds it until App Lab starts
     the app, and `suryagrid-edge` is stopped.
   - So no MCU method exists until someone starts the app, which has MCU-side effects. This was confirmed after a
     cold power cycle (§5.2).
   - As you instructed, nothing was started or changed.
4. **The MCU link budget is therefore a calculation, not a measurement.** At the stock 115200 baud, a `get_state`
   exchange is 42–54 bytes on the UART, so 3.6–4.7 ms of pure wire time. That is about 3× the whole Python client
   overhead (1.26 ms) and about 60× the Rust router round trip (0.06 ms). The language on either end cannot fix
   this. Only a faster link can: a higher LPUART1 baud, or SPI3.
5. **Recommendation (detail in section 8):**
   - **Option A (Rust on Linux, stock router and sketch) delivers the measured ROI now, at zero MCU risk.**
   - MCU work (Hybrid or Option B) only pays off for workloads that call the MCU often or need low latency, and its
     main lever is link speed.
   - `suryagrid-edge` calls the MCU about once every 10 s, where none of this matters.
   - Measure the real MCU round trip (section 5) before committing to Hybrid or B.
6. **Under 4-thread CPU load (§4.5)**, p99 rises into milliseconds for both languages: Rust 3.2–3.4 ms, Python
   6.9 ms on `$/version`. Rust keeps about 2× on tails and 11–14× on the median. Taming tails needs scheduling
   priority or core affinity, not only a language change.
7. **Not delivered in this phase:**
   - every MPU → STM32 measurement (idle and loaded), and with it the latency-budget residual;
   - `stty -F /dev/ttyHS1`, replaced by the router's command line so the port was never opened.

## 2. Provenance: hardware, software, and what is not stock

| Item | Value (from `snapshot.json`) |
|---|---|
| SoC / CPU | Qualcomm QRB2210, 4× Kryo-V2 (Cortex-A53 class), 300 MHz–2.016 GHz, governor **`schedutil`** on all cores (stock, left unchanged). Clocks sampled around runs: 614 MHz–2.016 GHz |
| Memory | 3,755,708 kB (4 GB SKU), 1.8 GiB zram swap (unused) |
| OS | Debian 13.8, kernel `7.2.11-arduino1+ #1 SMP PREEMPT`, glibc 2.41-12+deb13u5 |
| Thermal | 10 zones, passive trip 90 °C, critical 110 °C. During the runs: 41.8 °C at start, peak 51.5 °C. No throttling |
| Router | `arduino-router` 0.11.0: `--serial-port /dev/ttyHS1 --serial-baudrate 115200` (read from its command line; `/dev/ttyHS1` was never opened) |
| Docker | 26.1.5+dfsg1. Image `ghcr.io/arduino/app-bricks/python-apps-base:0.13.2` (Python 3.13.18, glibc 2.41-12+deb13u4, `arduino_app_bricks` 0.13.2, `arduino-router-bridge` 0.5.1, `msgpack` 1.2.4, `numpy` 2.5.4) |
| STM32 | STM32U585 rev U, RDP 0, TZEN 0; sketch = `suryagrid-edge` (identified in the flash dump, section 6) |
| Rust | `unoq-agent` built with rustc 1.100.1, `cargo zigbuild --release`, LTO fat, codegen-units 1, glibc 2.28 floor |

**Not stock (recorded honestly):**
- **Group membership:** user `arduino` is in group `arduino-router` (added 2026-12-06 for Phase 1). App Lab
  containers get the same access through `group_add: 109`.
- **SSH key:** our key is in `~/.ssh/authorized_keys`.
- **Our files:** `~/bin/unoq-agent` and `~/rustino-bench/` exist.
- **SWD sessions (earlier on 2026-12-06, the backup phase).** Four read-only SWD sessions ran: a 64 KB test read,
  the double 2 MB dump, and two option-byte reads.
  - They used OpenOCD on the board, attached through GPIO.
  - The dump sessions halted the core, then issued `reset` (with a logged `reset-start failed` event).
  - The option-byte reads attached without any reset.
  - **None of them did Arduino's `flash_sketch.cfg` epilogue** (`reset halt; resume; mww 0xE000EDF0 0xA05F0000`).
    That epilogue clears DHCSR.C_DEBUGEN, which OpenOCD leaves set.
- **Board state:** the board was restarted after the dump, then **cold power-cycled by the user** (boot
  2026-12-06 17:25). The snapshot, footprint, cold-start, idle-IPC and compute runs ran before the power cycle;
  the loaded IPC run (§4.5) ran after it. `suryagrid-edge` was stopped throughout (no App Lab containers).
- **Re-run:** compute was re-run after a measurement fix (peak RSS now from `VmHWM`, see §5a).
  - First run (snapshot, footprint, cold start, IPC): `unoq-agent` sha256 `8b3205f6…806d`, `stock_bench.py`
    `8eb78101…861b`.
  - Compute re-run: `unoq-agent` `6701cccb…be8a`, `stock_bench.py` `a86b75b2…f166`.
  - The `maxrss_kb` field in this dataset's `lat`/`tput` meta lines is the inherited `ru_maxrss`, so ignore it.
    Footprints come from `/proc` (§3).

**Nothing in this phase:**
- wrote, erased or uploaded anything to the STM32;
- touched systemd units, installed packages or pulled images;
- used `adb`.

**Method:**
- **Callers.** Python ran in a temporary container built like App Lab's: `user 1000:1000`, `group_add 109`, the
  socket bind-mounted, no App Lab labels, `--network none`.
- **Order and trials.** Caller order rotated each trial, with 3 trials.
- **Percentiles.** Nearest-rank, trials pooled; n is given in each table.
- **Clock.** The stock `schedutil` governor was left on, so DVFS effects are part of the stock baseline.

## 3. Resource footprint (Workstream 1)

### 3.1 Stock services, idle (30 s window)

| Process | VmRSS | VmHWM | PSS | Threads | systemd MemoryCurrent (peak) | Idle CPU |
|---|---|---|---|---|---|---|
| `arduino-router` (Go, root) | 11.7 MB | 12.5 MB | not readable without sudo | 12 | 12.8 MB (15.1 MB) | 0.0 % |
| `arduino-app-cli` (uid 1000) | 42.9 MB | 48.5 MB | 42.9 MB | 9 | 49.8 MB (56.4 MB) | 0.0 % |
| `dockerd` (root) | 94.4 MB | 94.4 MB | not readable | 12 | 126.3 MB (128.0 MB) | 0.02 % |
| `containerd` (root) | 44.5 MB | 47.4 MB | not readable | 10 (20 tasks) | 68.3 MB (110.6 MB) | 0.43 % |

The App Lab infrastructure (router, app-cli, dockerd, containerd) holds **about 257 MB** (systemd `MemoryCurrent`)
before any app runs. `suryagrid-edge` was not running and was not started, because starting it calls `ready()`
and `set_status()` on the MCU. So no app container footprint is included.

### 3.2 A connected, idle Bridge client (after one `$/version`)

| Client | VmRSS | PSS | Anon / file RSS | Threads | Idle CPU | Container cgroup memory |
|---|---|---|---|---|---|---|
| Python `arduino.app_utils.Bridge` (container) | 44.7 MB | 44.0 MB | 25.6 / 19.0 MB | 6 | 0.0 % | 27.1 MiB |
| Rust `unoq-agent` (container) | 2.1 MB | 1.5 MB | 0.17 / 1.96 MB | 1 | 0.0 % | 0.9 MiB |
| Rust `unoq-agent` (host) | 2.1 MB | 0.8 MB | 0.17 / 1.96 MB | 1 | 0.0 % | - |

### 3.3 Cold start: launch to exit after the first `$/version` reply

One monotonic launcher (`unoq-agent launch`) times every variant. The page cache is warm.
**Not included:** App Lab's `/run.sh` provisioning (venv, requirements, ALSA and DSP setup).

| Variant | n | p50 | p99 | Note |
|---|---|---|---|---|
| Rust, host | 90 | **5.3 ms** | 6.8 ms | native process |
| Rust, `docker exec` (warm container) | 90 | 189.8 ms | 200.3 ms | control `docker exec true` = 183.3 ms, so Rust itself costs about 6.5 ms |
| Python, `docker exec` | 90 | **1,610 ms** | 1,636 ms | `python3 -c pass` = 273 ms; `import arduino.app_utils` alone = 1,600 ms |
| Rust, `docker run` (fresh container) | 45 | 810 ms | 856 ms | control `docker run true` = 813 ms |
| Python, `docker run` | 45 | **2,328 ms** | 2,379 ms | about 1.5 s over the container start |

## 4. Linux IPC through `arduino-router` (Workstream 2)

### 4.1 Sequential latency (1 in flight)

n = 15,000 per row (6,000 for 64 KiB). Times in µs.

| Caller | Test | min | mean | p50 | p90 | p95 | p99 | p99.9 | max | stdev | Hz | client CPU/call | router CPU/call |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Python (container) | `$/version` | 366.5 | 1,327.7 | 1,359.8 | 1,523.7 | 1,560.5 | 1,628.5 | 1,723.1 | 1,932.2 | 184.5 | 753 | 830 | 404 |
| Rust (container) | `$/version` | 48.5 | 62.9 | 61.3 | 65.5 | 69.1 | 95.9 | 156.4 | 597.9 | 9.9 | 15,912 | 42 | 56 |
| Rust (host) | `$/version` | 47.7 | 70.1 | 64.8 | 89.2 | 94.0 | 115.3 | 165.7 | 542.0 | 14.6 | 14,268 | 46 | 64 |
| Python | echo 16 B | 981.2 | 2,016.4 | 2,047.4 | 2,408.8 | 2,462.8 | 2,556.7 | 2,666.3 | 3,514.6 | 317.6 | 496 | 984 | 766 |
| Rust (container) | echo 16 B | 110.2 | 459.3 | 361.3 | 877.3 | 979.6 | 1,277.9 | 1,434.7 | 3,210.2 | 279.5 | 2,177 | 111 | 322 |
| Rust (host) | echo 16 B | 143.5 | 546.2 | 467.3 | 959.0 | 1,100.1 | 1,335.7 | 1,467.2 | 1,981.0 | 301.9 | 1,831 | 127 | 386 |
| Python | echo 64 B | 444.7 | 2,005.1 | 2,042.2 | 2,394.6 | 2,450.7 | 2,549.1 | 2,655.2 | 4,159.8 | 331.4 | 499 | 974 | 768 |
| Rust (container) | echo 64 B | 113.5 | 480.2 | 384.2 | 945.9 | 1,026.1 | 1,298.0 | 1,521.5 | 1,744.1 | 299.8 | 2,083 | 112 | 332 |
| Rust (host) | echo 64 B | 118.4 | 540.0 | 483.8 | 955.1 | 1,084.9 | 1,320.8 | 1,452.7 | 1,965.8 | 298.9 | 1,852 | 123 | 375 |
| Python | echo 256 B | 620.0 | 2,088.0 | 2,125.5 | 2,441.4 | 2,492.3 | 2,593.3 | 2,690.5 | 3,641.7 | 295.0 | 479 | 1,004 | 792 |
| Rust (container) | echo 256 B | 113.4 | 394.4 | 293.6 | 784.1 | 909.0 | 1,199.1 | 1,410.2 | 1,724.1 | 248.8 | 2,536 | 99 | 285 |
| Rust (host) | echo 256 B | 129.9 | 489.0 | 388.8 | 912.7 | 1,009.3 | 1,284.2 | 1,454.2 | 3,615.9 | 282.1 | 2,045 | 115 | 351 |
| Python | echo 4 KiB | 1,346.8 | 2,491.3 | 2,537.1 | 2,753.8 | 2,802.1 | 2,901.7 | 3,851.7 | 5,654.4 | 252.1 | 401 | 1,143 | 983 |
| Rust (container) | echo 4 KiB | 181.1 | 1,025.5 | 1,106.3 | 1,428.1 | 1,515.5 | 1,679.2 | 2,439.9 | 2,827.9 | 341.8 | 975 | 223 | 680 |
| Rust (host) | echo 4 KiB | 168.1 | 1,015.4 | 1,095.5 | 1,422.2 | 1,500.6 | 1,660.8 | 2,287.2 | 3,492.2 | 342.8 | 985 | 215 | 675 |
| Python | echo 64 KiB | 1,303.7 | 4,142.4 | 4,155.5 | 4,463.0 | 4,578.0 | 5,459.0 | 6,114.5 | 6,665.4 | 388.7 | 241 | 2,095 | 1,944 |
| Rust (container) | echo 64 KiB | 1,212.5 | 2,372.6 | 2,356.8 | 2,677.2 | 2,830.5 | 3,733.1 | 4,371.0 | 4,648.8 | 345.1 | 422 | 585 | 1,760 |
| Rust (host) | echo 64 KiB | 1,182.9 | 2,347.6 | 2,332.2 | 2,657.8 | 2,825.3 | 3,655.9 | 4,272.4 | 4,491.2 | 351.4 | 426 | 575 | 1,773 |

### 4.2 Throughput (32 calls in flight, one connection, 4,000 calls, median of 3 trials)

| Test | Python calls/s | Rust calls/s (container / host) | Python MB/s each way | Rust MB/s | Python client CPU/call | Rust client CPU/call |
|---|---|---|---|---|---|---|
| `$/version` | 1,733 | 31,628 / 31,834 | - | - | 622 µs | 30 / 29 µs |
| echo 16 B | 2,616 | 19,497 / 20,290 | 0.04 | 0.31 | 378 µs | 26 µs |
| echo 256 B | 2,403 | 18,417 / 19,432 | 0.62 | 4.7 / 5.0 | 434 µs | 28 µs |
| echo 4 KiB | 1,618 | 11,371 / 12,052 | 6.6 | 46.6 / 49.4 | 682 µs | 45 / 43 µs |
| echo 64 KiB | 704 | 1,760 / 1,788 | 46.1 | 115.4 / 117.2 | 1,609 µs | 337 / 318 µs |

There were 0 errors across all IPC runs.

### 4.3 How to read the IPC numbers

- **Echo path.** Every caller used the same echo provider: a separate `unoq-agent echo-serve` process. Each echo
  therefore crosses 3 processes and 4 socket hops, so the provider-side cost is identical for Python and Rust.
- **Echo latency spread.** Rust echo latency is bimodal: min about 110 µs, p50 about 290–480 µs. Phase 1 (`09`)
  measured 119 µs p50 with the provider inside the caller's process. The difference is consistent with
  cross-process wake-ups on a `schedutil` CPU whose clock varied from 614 MHz to 2 GHz. This is an inference, not
  verified. `09` and `10` echo numbers are not comparable.
- **Router CPU per call.** It is higher when Python drives the router: 404 vs 56–64 µs for `$/version`. These are
  `/proc` deltas at 10 ms tick resolution, over runs of 5,100 calls lasting several seconds. The cause is
  **unexplained**. One hypothesis: the Go runtime's per-wake-up cost when requests arrive about 1.3 ms apart rather
  than back to back. Confirming it needs a paced-Rust run (future work).

### 4.4 CPU frequency (DVFS) explains much of the Python/Rust ratio

Core clocks were sampled before and after every run (`runs.jsonl`):

| Run (`$/version`, full run) | Clocks before | Clocks after | Python p50: first 100 calls / the rest |
|---|---|---|---|
| Rust (host or container), 3 trials each | 614 MHz–1.8 GHz | **2,016 MHz** every time | - (Rust: 61–92 / 61–65 µs) |
| Python, 3 trials | 1.3–2.0 GHz | **614 MHz** every time | 980–1,160 / 1,299–1,421 µs |

The pilot's short Python runs gave 558–853 µs p50. The 558 µs run started at 2.016 GHz.

**Interpretation (inference; a fixed-clock run needs root):**
- `schedutil` sets clocks from utilisation. Rust's back-to-back calls keep a core busy, so the clock ramps to
  maximum.
- Python's work is spread across threads (caller, the Bridge reader thread, queue hand-off) with idle gaps between
  them, so the clock decays to 614 MHz. Each call then runs about 3× slower.
- **Both regimes are real.** The first is what a stock App Lab app sees today. The second (about 7–9× per call)
  is the language and library difference at equal clock.
- The higher router CPU per call under Python load (§4.3) fits the same explanation: the router's CPU time is
  spent at a lower clock.
- Compute runs are CPU-bound and run at full clock in both languages, so the compute ratios (§5a) are not
  affected.

### 4.5 Idle vs loaded: IPC under 4-thread CPU pressure

**Load:** `unoq-agent burn --threads 4` (FP math streaming over 4 MiB buffers per thread, i.e. all 4 cores, plus
memory-bus pressure), at the same nice level as the benchmark.
- Started at 57.1 °C and peaked at **70.3 °C**, under the 80 °C self-stop. The passive trip is 90 °C.
- Clocks were pinned at **2.016 GHz for every loaded run**.
- 54 runs, 0 errors. Stopped by SIGTERM, with no leftover processes.

Sequential latency, n = 15,000 per row (6,000 for 64 KiB), 3 trials pooled. Times in µs.

| Caller | Test | idle p50 | **loaded p50** | idle p99 | **loaded p99** | idle p99.9 | **loaded p99.9** | loaded max | loaded mean |
|---|---|---|---|---|---|---|---|---|---|
| Python | `$/version` | 1,359.8 | **1,078.7** | 1,628.5 | **6,858.8** | 1,723.1 | **9,512.6** | 10,907.6 | 1,613.6 |
| Rust (container) | `$/version` | 61.3 | **76.3** | 95.9 | **3,448.6** | 156.4 | **5,538.3** | 7,485.0 | 159.2 |
| Rust (host) | `$/version` | 64.8 | **96.7** | 115.3 | **3,188.4** | 165.7 | **5,691.0** | 10,002.2 | 265.4 |
| Python | echo 16 B | 2,047.4 | **1,450.2** | 2,556.7 | **8,242.3** | 2,666.3 | **10,721.2** | 12,392.4 | 2,226.5 |
| Rust (container) | echo 16 B | 361.3 | **285.0** | 1,277.9 | **5,583.1** | 1,434.7 | **8,391.0** | 10,340.3 | 663.2 |
| Rust (host) | echo 16 B | 467.3 | **556.5** | 1,335.7 | **5,581.4** | 1,467.2 | **8,124.1** | 13,049.5 | 852.8 |
| Python | echo 4 KiB | 2,537.1 | **2,058.8** | 2,901.7 | **9,050.2** | 3,851.7 | **11,534.4** | 13,188.2 | 2,955.7 |
| Rust (container) | echo 4 KiB | 1,106.3 | **666.2** | 1,679.2 | **6,342.1** | 2,439.9 | **9,354.6** | 13,296.1 | 1,111.8 |
| Python | echo 64 KiB | 4,155.5 | **5,034.2** | 5,459.0 | **13,549.2** | 6,114.5 | **17,211.7** | 27,060.4 | 5,715.6 |
| Rust (container) | echo 64 KiB | 2,356.8 | **2,533.9** | 3,733.1 | **10,183.9** | 4,371.0 | **14,425.3** | 20,720.1 | 3,565.8 |

The full loaded table (all sizes, p90/p95, stdev, Hz, CPU per call) is in `results/2026-12-06/summary.md`.

**What it shows:**
- **Tails explode for both languages under contention.** p99 rises from about 0.1 ms to about 3.2–3.4 ms for
  Rust, and from 1.6 to 6.9 ms for Python. That is consistent with CFS time-slicing against 4 equal-priority
  busy threads: a woken client or router waits for a slice.
- **Rust keeps about a 2× tail advantage.** On `$/version`: p99 3.2–3.4 vs 6.9 ms, p99.9 5.5–5.7 vs 9.5 ms. At the
  median it keeps 11–14×.
- **Python's median improves under load** (1,360 → 1,079 µs on `$/version`) because the load pins the clock at
  2 GHz (§4.4).
- **Language alone does not fix tail latency under AI/vision load.** Scheduling does, and that is not available to
  stock App Lab apps:
  - a raised priority (`nice`/`SCHED_FIFO`, which needs `CAP_SYS_NICE`);
  - core isolation/affinity for the client **and** for `arduino-router`.

  A Rust service on the host can be given these (systemd `CPUSchedulingPolicy=`, `CPUAffinity=`). That is a
  follow-up to measure.

## 5a. Edge workload (Workstream 2): MessagePack + rolling filter on 10,000 samples

**Workload.** It is identical in `harness.rs` (`process_batch`) and `stock_bench.py`. Each batch does:
1. **Input:** a deterministic synthetic sensor signal (LCG noise + 5·sin + a +25 spike every 997 samples).
2. **Pack:** `{"seq","ts0","dt_us","values":[10,000 × f64]}` as MessagePack (90,040 bytes).
3. **Unpack:** the same bytes back into values.
4. **Filter:** a 64-sample rolling mean and std, then a count of samples beyond 4σ.
5. **EMA:** α = 0.1, and a checksum of the EMA.

**Equivalence check.** All four implementations returned **10 anomalies, checksum 200225.321434 and
90,040 bytes** in every run, so the work done is identical. 300 batches after 10 warm-up batches, × 3 trials,
n = 900 per row. Times in µs. CPU % is process CPU time ÷ wall time. Peak RSS is the process's own `VmHWM`.

| Implementation | min | mean | p50 | p90 | p95 | p99 | p99.9 | max | stdev | batches/s | CPU % | peak RSS |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| CPython 3.13 pure (`msgpack` C ext) | 32,065 | 32,755 | 32,722 | 33,208 | 33,358 | 33,658 | 34,618 | 34,618 | 349 | 30.5 | 99.5 | 13.2 MB |
| CPython + NumPy 2.5 (vectorised rolling stats; EMA via `frompyfunc.accumulate`) | 18,948 | 19,875 | 19,847 | 20,274 | 20,447 | 20,869 | 24,658 | 24,658 | 395 | 50.3 | 98.2 | 29.7 MB |
| Rust release (container) | 530 | 593 | 597 | 678 | 706 | 787 | 964 | 964 | 60 | 1,686 | 98.4 | 2.6 MB |
| Rust release (host) | 530 | 598 | 598 | 675 | 697 | 744 | 863 | 863 | 54 | 1,674 | 98.6 | 2.6 MB |

Rust is **55× faster than pure CPython and 33× faster than NumPy** at p50, with 5× and 11× less peak memory.
The NumPy variant still runs its EMA through Python-level calls. A fully vectorised EMA (e.g. `scipy.signal.lfilter`)
would narrow the NumPy gap, but SciPy is not in the stock image.

## 5. MPU → STM32 round trip (Workstream 3): blocked, not measured

### 5.1 RPC map of the flashed sketch (from `backup/` only)

Source: `ArduinoApps/suryagrid-edge/sketch/sketch.ino`, from the `/home/arduino` archive. I confirmed that the
flashed sketch at 0x08100000 contains all five method names and the exact `get_state` format string.

| Method | Signature | Side effects |
|---|---|---|
| `get_state` | `() -> String` | **None**: returns a pre-built snapshot buffer (`"R%d D%d L%d C%u A%d X%d H%d T:%s"`) |
| `heartbeat` | `() -> bool` | Sets a flag that resets the link-lost timer and changes link LED 4 |
| `ready` | `() -> bool` | Enables LED-matrix drawing (after a 30 s guard) |
| `set_status` | `(int level, int code, bool attention) -> bool` | Alert state, RGB LED 3, matrix icon |
| `show_text` | `(String) -> bool` | Matrix text |

`get_state` was the only candidate. The harness was limited to one call in flight, with an abort after 5
consecutive failures.

### 5.2 Why it was not measured

The harness pre-check called `get_state` once. Both the Rust client and the stock Python `router_bridge` client
got back:

```
RpcError: method get_state not available (2)
```

**No client has registered `get_state` with the router on this boot**, so the STM32 sketch's
`Bridge.provide(...)` calls have not reached the router. The router does not log registrations. **There is no
evidence that `get_state` was registered at any time on 2026-12-06**, before or after the SWD sessions.
The pre-check evidence is in `results/2026-12-06/mcu_precheck.*`.

Facts we have:
- The router opened `/dev/ttyHS1` at boot (10:41:59), and its after-ready command (`gpioset … 70=1`) succeeded.
- `suryagrid-edge` is not running.

**Root cause, confirmed after a cold power cycle (2026-12-06 17:25 boot): the sketch is packaged to wait for
App Lab.**

- **Cold power cycle (by the user).** `get_state` still returns `method get_state not available (2)`. The matrix
  showed the stock infinity animation, then the heart (end) animation, then went blank.
- **The flashed sketch's header** (ELF identification bytes 7–15 at 0x08100000, from the local dump) reads
  `ver=1 len=95516 magic=0x2341 flags=0x08`, i.e. **`SKETCH_FLAG_WAIT_FOR_APP`**. The length matches the ELF
  exactly. App Lab builds with `startup-mode-app` → `zephyr-sketch-tool -wait_for_app`
  (ArduinoCore-zephyr `platform.txt`).
- **The loader** (ArduinoCore-zephyr `loader/main.c`, commit `ded29a9`):
  - It plays the boot animation until the MPU raises the "booted" GPIO, then plays the end animation and clears
    the matrix. That is exactly the sequence observed.
  - For a `WAIT_FOR_APP` sketch it then spins in `while (backup.wait_for_app_magic == 0) k_sleep(100 ms)`. The
    magic sits in STM32 backup SRAM.
  - Arduino's `flash_sketch.cfg` ends with `mww 0x40036400 0xCAFFEEEE`, which is consistent with App Lab releasing
    the loader this way when an app starts (inference: the address-to-variable mapping was not traced).
- **App Lab state:** `arduino-app-cli app list --format json` shows `user:suryagrid-edge` with status
  **`stopped`**, `app ps` lists nothing running, and `properties get default` reports "No default app set".

So, on a stock board with the app stopped, **the sketch never starts, and no MCU method can exist.** This is
designed stock behaviour, not a fault. The earlier candidates (our SWD sessions, a Bridge boot race) are not
needed to explain it; the SWD-session candidate was not tested further.

**Implication for the MCU benchmark.** Any MPU → STM32 measurement on the stock stack requires the app to be
started. That has side effects:
- App Lab may re-upload the sketch (an MCU write), and it writes the release magic (an SWD write to backup SRAM).
- `suryagrid-edge`'s Python then calls `ready`/`set_status`/`heartbeat`, which change the LEDs and matrix, and it
  serves its web app on port 8080.

The other route is a different sketch. **Both need your decision.** Starting `suryagrid-edge` and restarting
`arduino-router` were deliberately not done.

The MCU phase in the harness (idle plus loaded, 2,000 + 100 iterations × 3 trials × 3 callers, `burn` load at
4 threads with an 80 °C cutoff) was validated up to the pre-check. Once `get_state` answers, it runs with
`run.sh --phases mcu`. **The loaded-condition (`burn`) load was never started**, because the MCU phase stopped at
the pre-check.

## 6. Firmware footprint and MCU-side mechanics (Workstream 4, offline)

### 6.1 Flash usage (2 MB dump, ELF headers)

| Region | Content | Size |
|---|---|---|
| 0x08000000 | Zephyr core image ("loader") | **265,460 B** (259.2 KiB, last non-0xFF byte at 0x08040CF3) |
| 0x080F0000 | An older sketch: a relocatable LLEXT ELF with a zephyr-sketch-tool header (`ver=1 len=46956 magic=0x2341 flags=0x00`). `.text` 488 B, `.rodata` 42,452 B, `setup`/`loop`, none of `suryagrid-edge`'s methods. It sits at the address the board's older `/opt/openocd/bin/arduino-flash.sh` uses for sketches. **Not the boot animation:** the overlay puts the `bootanimation` partition at 0x080D0000, which is empty (0xFF), so the loader's built-in animation is used | 46,956 B |
| 0x08100000 | `suryagrid-edge` sketch, LLEXT ELF. `.text` 27,756 B, `.rodata` 1,672 B (+2,828 B noreloc), `.bss` 9,748 B, symtab/strtab 50.8 KB | 95,516 B (42,068 B allocatable) |
| 0x081C0000 | Storage partition | empty |
| **Total** | | **407,932 B = 398.4 KiB used; 1,649.6 KiB (80.5 %) free** |

### 6.2 What the stock MCU path does per call (source-read)

- **Arduino_RouterBridge 0.4.4 (`bridge.cpp`).** A Zephyr thread (priority 5, 4 KB stack) loops on `update()`.
  When no request is waiting it does `k_msleep(1)` and yields. So **every MCU call can wait up to about 1 ms
  (one tick) before the MCU even looks at it**. `get_state` is registered with `provide`, not `provide_safe`, so
  it runs on that Bridge thread.
- **Baud and framing.** `DEFAULT_SERIAL_BAUD` is 115200, and the sketch calls `Bridge.begin()` with no argument.
  The router is configured the same way (`--serial-baudrate 115200`). Framing is MessagePack-RPC with no length
  prefix.
- **IDs.** The router encodes ids compactly (`UseCompactInts`), numbered from 1 on the serial connection. They
  take 1, 3 or 5 bytes depending on how many calls the link has carried.

## 7. Latency budget for one stock `Bridge.call("get_state")`

These are means, because percentiles do not add. Rows marked **calculated** are not measured.

| # | Component | Stock Python | Rust client (Option A) | How obtained |
|---|---|---|---|---|
| 1 | Client library + MessagePack + socket (client side) | **≈1.26–1.56 ms** (≈0.4–0.5 ms at high clock) | ≈0 (baseline) | Measured: Python − Rust mean, same container. 1.26 ms on `$/version` (1,327.7 − 62.9 µs), 1.56 ms on echo 16 B. **Not verified at MCU call pacing** (about 6 ms apart), where DVFS may differ |
| 2 | Router Unix-socket round trip incl. Rust client | 0.063 ms | 0.063 ms | Measured: Rust `$/version` mean (container) |
| 2b | Router forwarding to another endpoint (extra hops, wake-ups) | ≈0.4 ms | ≈0.4 ms | Measured on Linux echo (Rust echo 16 B mean 459 µs − 63 µs). Indicative only: the MCU path writes to a tty instead |
| 3 | UART wire time, 115200 8N1 | 3.6–4.7 ms | 3.6–4.7 ms | **Calculated** (below) |
| 4 | MCU Bridge poll wait | 0–1 ms (≈0.5 average) | same | **Inferred** from `k_msleep(1)` |
| 5 | Residual: Linux tty/serial driver, router serial path, Zephyr UART driver, RPClite decode/encode, handler | unknown | unknown | Needs the MCU measurement (observed − 1 − 2 − 3) |
| | **Predicted total** (rows 1–4) | **≈5.4–7.4 ms + residual** | **≈4.1–6.2 ms + residual** | |

**UART bytes (calculated).**
- **Router → MCU:** `[0, id, "get_state", []]` is 1 + 1 + id + 10 + 1 = **14–18 B**.
- **MCU → router:** `[1, id, nil, str]` is 1 + 1 + id + 1 + (1 + 23…27) = **28–36 B**. The state string is
  23–27 characters with empty text, which is the state before Linux calls `ready()`.
- **Total and time:** 42–54 B × 10 bits / 115,200 bit/s = **3.65–4.69 ms**.
- **If `show_text` had set text:** up to 96 characters, so up to about 13 ms.

**What each lever can remove (calculated from the table):**

| Change | Saves per MCU call | Notes |
|---|---|---|
| Python → Rust client (Option A) | ≈1.26 ms (≈20 % of a ~6.5 ms call) | Also 20× less client CPU, 21× less RAM, 8.5× faster start (measured) |
| Go router → Rust router | ≤ ≈0.06–0.4 ms | Router hop is small; not worth it alone |
| MCU polling → interrupt-driven Embassy (Hybrid) | ≈0.5 ms average, ≤1 ms | Needs a Rust implementation of RouterBridge/RPClite; no project has one |
| 115200 → 1 Mbit/s LPUART1 | **≈3.2–4.2 ms** (wire 0.42–0.54 ms) | Largest single lever. Needs the router's `--serial-baudrate` (a service drop-in) **and** a rebuilt, re-uploaded sketch calling `Bridge.begin(baud)` (an MCU write). 1 Mbit/s on this link is **unverified** (one core comment only) |
| UART → SPI3 (`/dev/spidev0.0` exists, root-only) | wire ≈0.04–0.1 ms at 4–10 MHz (calc.) | Needs new drivers on both ends plus the RDY handshake; scheduling then dominates |

## 8. Recommendation

**What the data shows.**
- On the Linux side, the stock Python Bridge costs 1.3 ms and 0.8 ms of CPU per call.
- It holds 45 MB per app process and takes 1.6 s to start. Its compute is 33–55× slower on this A53.
- Rust removes this in every measured dimension, inside the same container and through the same router.
- This is **Option A**. It needs no MCU change and no service change; the group membership is the only board
  configuration involved.

**What the data cannot show yet.**
- The real MCU round trip.
- The 3.6–4.7 ms UART term is a calculation.
- If the residual (row 5) is small, link speed decides everything about MCU latency. That points first at the
  baud rate, then at Option B over 1 Mbit/s LPUART1 or SPI3, not at the MCU's language.
- The Hybrid option's own gain (removing the ≤1 ms poll) is small next to the wire time at 115200.

**ROI in order:**
1. **Option A now.** Port the Linux logic to Rust against the stock router. It brings the measured multipliers
   above, keeps App Lab, and carries zero MCU risk.
2. **Measure the MCU round trip** (unblock section 5), then decide.
3. **Only if a workload needs it,** raise the link speed (a router drop-in plus a rebuilt sketch, i.e. an MCU
   upload). Move to Option B
   (Rust both ends over fast LPUART1 or SPI3) if more is needed. A workload needs it if it calls the MCU more than
   about 100–150 times/s (the ceiling at 115200 is ≈1 / 6.5 ms) or needs under about 5 ms.
4. **Hybrid (Embassy plus stock router)** is mostly about safety and maintainability on the MCU, not speed. Its
   latency gain is at most about 1 ms per call.

**For `suryagrid-edge` specifically:**
- It calls the MCU about once every 10 s (`bridge_link.py`), so MCU latency is irrelevant to it.
- Its Linux side (forecast, optimiser, web API) is exactly the CPU-bound Python work where the 33–55× compute and
  memory gains apply.

## 9. Limits and follow-ups

- Workstream 3 needs the app started, or a different sketch (§5.2 decision). The MCU idle and loaded runs are
  ready in the harness: `run.sh --phases mcu`.
- PSS of root daemons needs sudo. RSS and `MemoryCurrent` are given instead.
- The cause of the router CPU per call is unexplained (§4.3). A paced-Rust run would test the wake-up hypothesis.
- The Python IPC client is App Lab's `arduino.app_utils.Bridge`. A raw `msgpack` + socket Python client would be
  faster than the stock library, but it is not what App Lab apps use.
- Absolute numbers include stock `schedutil` DVFS (§4.4). A `performance`-governor run (needs root) would give a
  lower bound and the equal-clock Python/Rust ratio.
- **Possible next steps (not run):**
  - A loaded IPC pass with the client and/or router at raised priority or pinned cores. This needs root for
    `arduino-router`.
  - The full MCU phase (`run.sh --phases mcu`), once `get_state` answers.
