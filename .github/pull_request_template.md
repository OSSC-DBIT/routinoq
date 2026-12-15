## What and why

## How it was tested
- [ ] `cargo test --workspace`
- [ ] `cargo clippy --workspace --all-targets -- -D warnings`
- [ ] Board namespace suites (`system/tests/regress.sh`), if it touches router behaviour: which ones?

## Checklist
- [ ] Existing configs still load and behave the same
- [ ] Docs updated (`docs/OSSC-ROUTER.md`, crate README, `docs/status-files.md`) if behaviour changed
- [ ] No secrets, personal data or build output in the diff
