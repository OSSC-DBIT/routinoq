# Research pack (2026-12-06)

The research phase that started this project, kept as written. The router it led to is described in
[`../OSSC-ROUTER.md`](../OSSC-ROUTER.md).

Research for migrating Arduino UNO Q development (Qualcomm QRB2210 Linux side and STM32U585 MCU side) from
C/C++ and Python to Rust. Researched 2026-12-06 from primary sources (Arduino docs and repos, Zephyr, Embassy,
probe-rs, crates.io, community repos). **Nothing was run on a board**: "works" always means "a source says it
works". Claims carry VERIFIED / UNVERIFIED / CONTRADICTED tags.

## Start here

1. `Rust on Arduino UNO Q.md`: the synthesized answer and the revised, gated phase plan.
2. `07-open-questions.md`: decisions needed before any code (Option A vs B, App Lab, adb vs ssh, and others).
3. `06-claims-vs-findings.md`: every claim in the original PDF checked, with corrections.

## Files

| File | What it covers |
|---|---|
| `00-original-plan.md` | Faithful transcription of the original PDF plan (not corrected) |
| `01-hardware-and-stock-stack.md` | Board specs, pin ownership, MPU-MCU wiring, Debian access, stock Zephyr firmware, arduino-router, systemd services |
| `02-linux-side-rust.md` | Phase 1: cross-compiling from an Apple Silicon Mac (cargo-zigbuild), deploy loop, crates, release profile, systemd |
| `03-mcu-rust-and-flashing.md` | Phase 2: Embassy on STM32U585, probe-rs linuxgpiod / OpenOCD flashing, defmt, restoring stock firmware |
| `04-rpc-link.md` | Phase 3: MessagePack-RPC, Option A (stock router from Rust) vs Option B (own UART/SPI link), shared `no_std` crate |
| `05-community-projects.md` | unoq-rust, DragonWing-rs, arduino-libraries-rust, unoq-starter-rs, the `arduino-router` crate, others |
| `06-claims-vs-findings.md` | PDF claim-by-claim verdicts |
| `07-open-questions.md` | Decisions and board facts to measure |
| `08-sources.md` | All source URLs, grouped, with failed fetches noted |
| `09-phase1-results.md` | **Phase 1 results**: measured board specs, Rust agent build/deploy, router latency/throughput benchmark |
| `../../crates/unoq-proto` | `#![no_std]` MessagePack-RPC framing (rmp without default features, heapless), shared by Linux and MCU |
| `../../crates/unoq-agent` | tokio client for `/var/run/arduino-router.sock`: `version` and `bench` commands, plus a mock-router test |
| `10-stock-baseline-report.md` | **Stock baseline ("Before")**: footprint, IPC, compute, cold start, flash usage, MCU link budget; MCU round trip blocked (see §5) |
| `../../benchmarks/` | Reproducible harness (`run.sh`), raw CSV/JSON results |
| `../../results/` | Raw benchmark and measurement output |
| `backup/` | Private factory backup (MCU flash dump, official OS image): kept off the repository |
| `notes/Rust on Arduino UNO Q/` | Raw researcher notes behind everything above |

## The five things that change the plan

1. The stock bridge link is a **UART** (STM32 LPUART1 to `/dev/ttyHS1`, 115200 baud), not SPI. SPI3 is wired but
   only community frameworks use it.
2. Flashing Rust onto the MCU **erases Arduino's Zephyr loader**, which Option A depends on, and restoring it is
   inconsistently documented. Choose Option A or B before the first flash, and rehearse the restore.
3. The Linux side can move to Rust today with App Lab still working: cargo-zigbuild on the Mac, scp/ssh, and the
   `arduino-router` crate (0.1.4, pin it exactly) as a client of the stock socket `/var/run/arduino-router.sock`.
4. probe-rs can flash over the board's GPIO (linuxgpiod driver), but the only reported working setup (unoq-rust)
   uses an unreleased probe-rs build. OpenOCD on the board is Arduino's own known-good path.
5. Tooling: zig 0.17.1, cargo-zigbuild 0.24.1 and the `aarch64-unknown-linux-gnu` target are installed
   (2026-12-06). docker, cross and probe-rs are not installed.

## Safety rules for this work

- Every adb command passes `-s <serial>`; community scripts call bare `adb` and must be wrapped or fixed.
- adb device `<board-serial>` **is this UNO Q** (confirmed 2026-12-06 from the Mac's USB list: "UNO Q - OSSC", Arduino
  VID 0x2341). On 2026-12-06 the user approved adb access to it for the backup only. Anything beyond that, and
  above all flashing, needs fresh approval.
