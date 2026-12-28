# v0.8.8 Audit Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Harden release updates, installer payload validation, privileged tool resolution, documentation, and CI for v0.8.8.

**Architecture:** Add test-first archive/payload validation in Rust, use a fresh private extraction directory, then keep installer and workflow behavior compatible with v0.8.0 architecture. Reconcile all repository metadata and user-facing docs to v0.8.8.

**Tech Stack:** Rust 2021, Cargo, SHA-256, gzip/tar crates, systemd, GitHub Actions

**Spec:** `docs/superpowers/specs/2026-12-28-audit-hardening-design.md`

## Global Constraints

- Preserve the exact 17-entry wildcard-free sudoers allowlist.
- Preserve SHA-256 verification before extraction.
- Keep the repository free of `.sh` and `.py` files.
- Use private `0700` temporary directories for downloads/extraction.
- Keep fan-state and curve validation behavior unchanged.
- Release tarball must contain exactly one top-level staging directory and no unsafe archive entry types.

## Review Focus

- Tar archive traversal, symlinks, hardlinks, devices, FIFOs, and absolute paths must be rejected before extraction.
- Stale/destination entries must not be mixed with a new payload.
- Required installer payload files must be regular non-symlink files with safe modes.
- Privileged system/user tools must resolve only explicit absolute paths.
- v0.8.8 docs/workflow/checksums must describe tarball + standalone CLI + SHA256SUMS exactly.
- Non-UTF-8 payload paths and duplicate/conflicting checksum entries must fail safely.

---

### Task 1: Bump workspace and release metadata to v0.8.8

**Files:**
- Modify: `Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `crates/**/Cargo.toml`
- Modify: `README.md`, `CHANGELOG.md`, `SECURITY.md`
- Modify: release/workflow/property fixtures containing v0.8.0 release examples

- [ ] **Step 1: Add failing version consistency test**

Add/update a test asserting workspace/app versions and release asset examples include `0.8.8` and no stale v0.8.0 release metadata remains in active paths.

- [ ] **Step 2: Run test and verify failure**

Run: `cargo test -p asus-fan-core`
Expected: FAIL on stale v0.8.0 metadata.

- [ ] **Step 3: Bump version**

Set workspace package version to `0.8.8` and regenerate/update `Cargo.lock` via `cargo check --workspace` or `cargo test --workspace`.

- [ ] **Step 4: Reconcile active docs**

Update README/CHANGELOG/SECURITY and active property examples to v0.8.8 while preserving historical changelog entries.

- [ ] **Step 5: Run version tests**

Run: `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock crates docs README.md CHANGELOG.md SECURITY.md
 git commit -m "chore(release): bump project to v0.8.8"
```

### Task 2: Prevalidate and isolate tarball extraction

**Files:**
- Modify: `crates/asus-fan-core/src/updater.rs`
- Modify: `crates/asus-fan-core/tests/updater_tests.rs`
- Modify: `crates/asus-fan-core/Cargo.toml`

- [ ] **Step 1: Add failing archive safety tests**

Test rejection of path traversal (`../`, absolute), symlinks, hardlinks, devices, FIFOs, unexpected top-level entries, oversized payloads, stale destination entries, missing required payload files, and duplicate conflicting checksum entries.

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test -p asus-fan-core --test updater_tests`
Expected: FAIL because unsafe archive validation does not exist.

- [ ] **Step 3: Add direct archive dependencies**

Add existing ecosystem crates `tar` and `flate2` directly to `asus-fan-core/Cargo.toml`; use them only for bounded archive parsing/extraction.

- [ ] **Step 4: Implement archive prevalidation**

Before extraction, validate gzip/tar entries: regular files/directories only, safe relative names, exactly one top-level directory, total payload bound, and no duplicate/conflicting paths.

- [ ] **Step 5: Implement fresh extraction directory**

Require an empty destination directory or extract under a newly created private 0700 temp subdirectory; never reuse stale contents.

- [ ] **Step 6: Run tests**

Run: `cargo test -p asus-fan-core --test updater_tests`
Expected: PASS.

- [ ] **Step 7: Commit**

```bash
git add crates/asus-fan-core/src/updater.rs crates/asus-fan-core/tests/updater_tests.rs crates/asus-fan-core/Cargo.toml Cargo.lock
 git commit -m "fix(updater): prevalidate and isolate release archives"
```

### Task 3: Strengthen extracted binary and payload validation

**Files:**
- Modify: `crates/asus-fan-core/src/updater.rs`
- Modify: `crates/asus-fan-core/src/installer.rs`
- Modify: `crates/asus-fan-core/tests/packaging_tests.rs`
- Modify: `crates/asusfanctl/tests/packaging_tests.rs`

- [ ] **Step 1: Add failing regular-file and mode tests**

Test regular non-symlink `asusfanctl`, `asusfangui`, systemd units, desktop template, and icon; reject directories, symlinks, missing mode executable, and unsafe mode bits.

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test -p asus-fan-core --test packaging_tests && cargo test -p asusfanctl --test packaging_tests`
Expected: FAIL on missing payload type/mode checks.

- [ ] **Step 3: Implement payload validation**

In `verify_payload_dir`, require `symlink_metadata`; regular file for all required entries; executable `0755` for binaries; `0644` or safer for units/template/icon. Reject setuid/setgid/sticky mode bits.

- [ ] **Step 4: Enforce extracted binary metadata**

Require extracted installer binary to be regular, non-symlink, owned by current user or root? and executable (`0o111`) before `Command::new`.

- [ ] **Step 5: Run tests**

Run: both packaging test commands plus `cargo test --workspace`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/asus-fan-core/src/updater.rs crates/asus-fan-core/src/installer.rs crates/asus-fan-core/tests/packaging_tests.rs crates/asusfanctl/tests/packaging_tests.rs
 git commit -m "fix(installer): validate payload files and modes"
```

### Task 4: Remove privileged PATH fallback

**Files:**
- Modify: `crates/asus-fan-core/src/installer.rs`
- Modify: `crates/asus-fan-core/src/updater.rs` only if shared tool resolution is needed
- Test: installer unit tests

- [ ] **Step 1: Add failing absolute-tool tests**

Test that privileged root execution never executes a `PATH` candidate and that all known tools map to explicit standard paths.

- [ ] **Step 2: Run tests and verify failure**

Run: `cargo test -p asus-fan-core installer::tests`
Expected: FAIL if fallback/PATH resolution remains.

- [ ] **Step 3: Implement absolute resolution**

Add `find_system_program` that returns only an explicit existing standard absolute path for privileged operations. Remove fallback to `PATH` in root paths. Keep a separate unprivileged PATH lookup if technically required for desktop refresh?

- [ ] **Step 4: Run tests**

Run: `cargo test -p asus-fan-core installer::tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/asus-fan-core/src/installer.rs
 git commit -m "fix(installer): prevent privileged PATH tool resolution"
```

### Task 5: Harden release workflow and consistency checks

**Files:**
- Modify: `.github/workflows/release.yml`
- Modify: `.github/workflows/ci.yml`
- Add: repository test for workflow/assets

- [ ] **Step 1: Add failing workflow consistency test**

Assert release workflow publishes exactly tarball, standalone `asusfanctl-linux-x86_64`, and `SHA256SUMS.txt`; no standalone install script; tarball guard rejects unsafe archive entry names/types through an independent local archive check.

- [ ] **Step 2: Run test and verify failure**

Run: `cargo test --workspace`
Expected: FAIL on any stale workflow metadata or missing guard.

- [ ] **Step 3: Implement workflow guards**

Strengthen release.yml/ci.yml to validate top-level directory, required files, no `.sh/.py`, and exact asset names.

- [ ] **Step 4: Run CI-equivalent checks**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add .github/workflows/release.yml .github/workflows/ci.yml crates
 git commit -m "ci(release): harden v0.8.8 release artifact guards"
```

### Task 6: Remove obsolete implementation/debt and reconcile docs

**Files:**
- Modify: `crates/asus-fan-core/src/updater.rs`
- Modify: `crates/asus-fan-core/examples/check_properties.rs`
- Modify: `crates/asus-fan-core/tests/updater_tests.rs`
- Modify: `README.md`, `CHANGELOG.md`, `SECURITY.md`
- Modify: `docs/superpowers/specs/...` and historical plans selectively

- [ ] **Step 1: Add failing stale-metadata test**

Assert active v0.8.8 code/docs no longer expose standalone `install.sh` updater APIs or stale v0.8.0 asset format.

- [ ] **Step 2: Run test and verify failure**

Run: `cargo test --workspace`
Expected: FAIL on stale active references.

- [ ] **Step 3: Remove or isolate obsolete API**

Remove `write_verified_install_script` and `INSTALL_SCRIPT_ASSET_NAME` if public API can be removed; otherwise mark deprecated and keep only legacy test coverage. Remove stale property examples and reconcile release asset references.

- [ ] **Step 4: Reconcile documentation**

Use one migration command in README, document exact standalone binary behavior, and state v0.8.8 manual/automatic upgrade boundaries consistently.

- [ ] **Step 5: Run full verification**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && cargo run --quiet -p asus-fan-core --example check_properties && cargo run --quiet -p asus-fan-core --example mutate`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add README.md CHANGELOG.md SECURITY.md crates docs
 git commit -m "docs: reconcile v0.8.8 audit hardening"
```
