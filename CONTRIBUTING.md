# Contributing to routinoq

Thanks for helping build the OSSC Router. This project is run by the OpenSource Students Club, DBIT; contributions
from club members and anyone else are welcome. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Before you start

- Read [`docs/OSSC-ROUTER.md`](docs/OSSC-ROUTER.md): how the router is put together and deployed.
- For anything larger than a small fix, open an issue first so we can agree on the approach.
- Security problems: do **not** open a public issue, see [SECURITY.md](SECURITY.md).

## Development setup

- Rust stable (edition 2024, 1.85 or newer), with `clippy`.
- For board binaries: [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and zig.
- You do not need the hardware for most work: every daemon has host unit tests.

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo zigbuild -p rfw --release --target aarch64-unknown-linux-gnu.2.36   # example board build
```

## Making a change

1. Fork, then branch from `main` (`fix/...`, `feat/...`, `docs/...`).
2. Keep the change focused; add or update tests next to the code you change.
3. Keep existing configs working: a deployed `/etc/rustino/*.toml` must still load and behave the same.
4. Run the tests and clippy (CI runs both on every pull request).
5. If you have a board, run the relevant namespace suites: `bash system/tests/regress.sh DIR "rfw rweb ..."`
   (see `system/tests/` for each suite's arguments).
6. Update the docs (`docs/OSSC-ROUTER.md`, crate READMEs, `docs/status-files.md`) when behaviour changes.
7. Open a pull request describing what changed, why, and how you tested it.

## Style

- Rust: idiomatic, no `unsafe` unless unavoidable and explained; errors as clear messages for operators.
- Daemons: sandboxed systemd units, secrets only through root-only files and `LoadCredential=`, never logged.
- Commit messages: a short summary line, then what and why. Add `Co-authored-by:` trailers for co-authors.

## Hardware safety

If you work on a real UNO Q, read the safety rules in [AGENTS.md](AGENTS.md#safety-rules-on-the-real-board): they apply
to people too (no `apt autoremove`, MCU flashing only through `flash-sketch-only`, firewall changes with rollback).

## License

By contributing you agree that your contribution is licensed under the [GPL-3.0](LICENSE).
