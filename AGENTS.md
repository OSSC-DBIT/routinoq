# AGENTS.md: instructions for AI coding agents

This file tells AI agents (Claude Code, Codex, Copilot, ...) how to work on **routinoq**, the OSSC Router: a
Wi-Fi router on the Arduino UNO Q whose userspace is Rust. Read `docs/OSSC-ROUTER.md` first; it is the
end-to-end description and the source of truth.

## Build, test, lint

```sh
cargo test --workspace                                   # unit tests (host)
cargo clippy --workspace --all-targets -- -D warnings    # lint, must be clean
cargo zigbuild -p CRATE --release --target aarch64-unknown-linux-gnu.2.36   # board binaries
```

- Keep every change green: tests, clippy on the host **and** for aarch64 (see `docs/OSSC-ROUTER.md` §11 for the
  zig wrapper variables), release builds.
- Board behaviour is tested by the namespace suites in `system/tests/`, run on the board's real kernel,
  unprivileged: `bash system/tests/regress.sh DIR [SUITES]`. Every suite takes its binaries as positional
  arguments; pass them all (defaults point at old directories). Run long suites detached (`setsid nohup`):
  remote sessions drop.
- Rulesets are checked against golden files in `crates/rfw/tests/golden/`; regenerate only after reviewing the
  diff (`RFW_UPDATE_GOLDEN=1 cargo test -p rfw`).

## Code conventions

- Configs must stay backward compatible: every deployed config loads unchanged and behaves as before.
- Daemons run sandboxed (`DynamicUser`, `ProtectSystem=strict`, minimal capabilities); the admin page (`rweb`) is
  unprivileged and only queues changes, which root applies through `rweb apply` with checks and rollback.
- Secrets are files under `/etc/rustino/` (0600), passed with systemd `LoadCredential=`; redact them in `Debug`
  output and logs; never render them back to a page. See `.env.example`.
- Status files are contracts: `docs/status-files.md` (additive changes only).
- No `unsafe` unless unavoidable. Test fixtures that look like tokens must be built with `concat!` pieces (GitHub
  push protection rejects token-shaped literals).

## Safety rules on the real board

The board is a live router. These rules exist because each was learned the hard way.

- **Ask before any new kind of change on the board**: installs, removals, systemd units, kernel modules, MCU
  flashes. Never run `apt autoremove` (it would remove SSH and the MCU packages).
- **Never run bare `adb`.** Use ssh/scp.
- **MCU:** only `system/mcu-matrix/flash-sketch-only` (writes the sketch slot, verifies the loader read-only), and
  only with the maintainers' approval each time. Never write the loader, option bytes, or use `arduino-cli upload`.
  Never delete `/var/lib/arduino-unoq-config/bootloader_burned.flag`.
- **Firewall and WAN changes** roll back by themselves unless committed from a new session
  (`deploy firewall-commit`, `deploy wan-commit`): keep it that way.
- **Install a new `system/deploy` before using its new steps** (`install -m 0755 ~/bin/stage/deploy
  /usr/local/sbin/deploy && sync`).
- **Power cuts are normal here.** A file that was just written is only in memory for up to half a minute, and a cut
  then leaves it empty. In `system/deploy` install through `put` / `place` / `swap_in`, never `install` or `cp` straight onto
  the final name; anything copied by hand ends with `sync`.
- **The board has no RTC.** Anything time-triggered must tolerate the clock jumping at boot (a scheduled reboot once
  looped the board; `rweb-reboot.service` now refuses to run in the first 15 minutes after boot).
- **Never use a device (`/dev/null`, ...) as a copy target** as root; `cp -p` copies the mode onto it.
- **Never print secrets** (Wi-Fi passphrases, tokens, keys, `sudo.txt` values) in output, logs, commits or chat.

## Repository hygiene

- Never commit `backup/`, `target/`, `testdata-private/`, `sudo.txt`, `.env` or session exports
  (`.gitignore` covers them). Keep personal data (chat IDs, device MACs/names, serials) out of docs and results.
- After a change, update `docs/OSSC-ROUTER.md` (and the result files under `results/`) so the documentation
  matches what is deployed.
- Commits: only when asked. Authored by a maintainer; the project's convention is a
  `Co-authored-by: Mithun Gowda B <mithungowda.b7411@gmail.com>` trailer and **no AI co-author trailer**.
