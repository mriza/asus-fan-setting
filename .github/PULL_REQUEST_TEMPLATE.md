## Summary
Describe what this PR changes and why.

## Related Issues
Closes #

## Verification Checklist
- [ ] Followed TDD for new logic or bug fixes.
- [ ] `cargo fmt --all -- --check` passes (or noted if `rustfmt` unavailable locally).
- [ ] `cargo clippy --workspace --all-targets -- -D warnings` passes (or noted if unavailable locally).
- [ ] `cargo test --workspace` passes.
- [ ] `cargo run --quiet -p asus-fan-core --example check_properties` passes all 6 exhaustive properties.
- [ ] `cargo run --quiet -p asus-fan-core --example mutate` kills all planted defects (`survived=0`) and keeps `verify/ledger.tsv` synced (if `crates/asus-fan-core` changed).
- [ ] `ldd target/release/asusfanctl` shows no GUI, graphics, or OpenSSL libraries.
- [ ] `test -z "$(git ls-files '*.sh' '*.py')"` passes (zero `.sh`/`.py` files; zero `python3`/`bash`/`curl` in code or tests; zero `gpui` imports in `crates/asusfangui/src/host.rs`).
- [ ] Code, comments, UI text, tests, and docs are in English.
- [ ] Preserves all design invariants (read-only Power Mode, battery-safe NVIDIA dGPU polling, dynamic `hwmon`, immutable `factory_default.json`, strict `sudoers` allowlist & updater verification).
