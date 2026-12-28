# Minor Review Findings Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the deferred minor findings before continuing v0.8.0 work.

**Architecture:** Add focused Rust and workflow assertions first, then make the smallest implementation changes needed. Keep existing behavior and dependencies unchanged.

**Tech Stack:** Rust, systemd, GitHub Actions YAML

**Spec:** User-provided deferred findings; no full design spec is required for this small change.

## Global Constraints

- Preserve the 17-entry sudoers allowlist and privilege boundaries.
- Preserve tarball SHA-256 verification and the 0700 extraction directory.
- Keep the repository free of `.sh` and `.py` files.
- Do not alter the migration command in `README.md`.

## Review Focus

- Extracted updater binary must be a regular non-symlink file.
- Release tarball packaging guard must reject shell and Python files, including nested paths.
- Install must leave the canonical `asus-fan-watch.service` active and verify post-install state in tests.
- Piped stdin detection must distinguish FIFO/pipe from regular files and `/dev/null` in `--ui-window` startup.
- README migration command remains valid for direct sudo and supported privilege-dropping flows.

---

### Task 1: Protect extracted updater binary with a regular-file test

**Files:**
- Modify: `crates/asus-fan-core/src/updater.rs`
- Test: existing/updater tests in `crates/asus-fan-core/tests` or `#[cfg(test)]` in `updater.rs`

- [ ] **Step 1: Write a failing unit test for symlink extraction metadata**

Add a test that creates a directory, a regular file, and a symlink, then asserts that only the regular file passes a helper named `is_regular_extracted_file`.

- [ ] **Step 2: Run the test and verify it fails**

Run: `cargo test -p asus-fan-core updater::tests::is_regular_extracted_file`
Expected: FAIL because the helper does not exist.

- [ ] **Step 3: Implement `is_regular_extracted_file(path: &Path) -> bool`**

Use `symlink_metadata` and require `metadata.file_type().is_file()`; add an explicit test that symlinks are rejected.

- [ ] **Step 4: Replace the existing `is_ok_and` check in `run_self_update_via_installer`**

- [ ] **Step 5: Run focused and package tests**

Run: `cargo test -p asus-fan-core updater::tests::is_regular_extracted_file`
Expected: PASS.

Run: `cargo test -p asus-fan-core`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/asus-fan-core/src/updater.rs
git commit -m "fix(updater): reject symlinks in extracted installer binary"
```

### Task 2: Tighten release tarball guard

**Files:**
- Modify: `.github/workflows/release.yml`

- [ ] **Step 1: Strengthen the tarball filename guard**

Change the existing grep to reject `.sh`, `.py`, and nested filenames ending in these extensions:

```yaml
if tar -tzf "dist/${TARBALL}" | grep -Eq '(^|/)[^/]+\.(sh|py)$'; then
```

- [ ] **Step 2: Validate YAML structure**

Run: `ruby -e 'require "yaml"; YAML.load_file(".github/workflows/release.yml")'`
Expected: PASS (YAML may report aliases warning only).

- [ ] **Step 3: Commit**

```bash
git add .github/workflows/release.yml
git commit -m "ci(release): reject Python and shell files in tarball"
```

### Task 3: Add install-side service assertion

**Files:**
- Modify: `crates/asus-fan-core/tests/packaging_tests.rs`
- Modify: `crates/asus-fan-core/src/installer.rs` only if tests expose an implementation gap

- [ ] **Step 1: Add an install-stage test fixture**

Extend packaging tests to create the canonical `etc/systemd/system/asus-fan-watch.service` path in the test root and call the install path only with existing test-safe helpers if available.

- [ ] **Step 2: Assert canonical service existence after install**

For the install fixture, assert `asus-fan-watch.service` exists and legacy `asus-fan-ctl.service` does not remain.

- [ ] **Step 3: Run the focused packaging test and verify result**

Run: `cargo test -p asus-fan-core --test packaging_tests`
Expected: PASS or a focused failure identifying missing install test coverage.

- [ ] **Step 4: Commit**

```bash
git add crates/asus-fan-core/tests/packaging_tests.rs crates/asus-fan-core/src/installer.rs
git commit -m "test(packaging): verify watch service during install"
```

### Task 4: Verify and, if needed, fix non-UTF-8/absolute-path host behavior

**Files:**
- Modify: `crates/asus-fan-core/src/installer.rs`
- Test: `crates/asus-fan-core/src/installer.rs` unit tests or packaging tests

- [ ] **Step 1: Inventory existing path and argument implementations**

Confirm `find_program`, `run_systemctl`, `run_user_tool_best_effort`, `render_desktop_entry`, and `run_install_preflights_home_symlinks_before_mutating_system_paths` already use `OsStr` or need tightening.

- [ ] **Step 2: Add failing tests for absolute system tool resolution and non-UTF-8 arguments**

Add tests proving candidates like `/usr/bin/systemctl` are selected and non-UTF-8 `OsString` arguments are passed intact.

- [ ] **Step 3: Implement only missing argument/path handling**

Use absolute standard paths and `OsStr` throughout command construction; strengthen the symlink preflight test to assert the exact `PrivilegeError` or `UpdateFailed` variant already used by the project.

- [ ] **Step 4: Run installer tests**

Run: `cargo test -p asus-fan-core installer`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/asus-fan-core/src/installer.rs
git commit -m "fix(installer): harden system paths and os arguments"
```

### Task 5: Verify FIFO detection and remove duplicated GPU/controller helpers

**Files:**
- Modify: `crates/asusfangui/src/main.rs`
- Modify: `crates/asusfangui/src/tray_model.rs` or `host.rs`
- Test: `crates/asusfangui/src/main.rs` unit tests and existing tray/host tests

- [ ] **Step 1: Add failing test for stdin kind helper**

Expose a pure helper for mode detection and test FIFO true, regular file false, and char device false.

- [ ] **Step 2: Run the focused test and verify it fails or exposes the gap**

Run: `cargo test -p asusfangui stdin`
Expected: FAIL if helper is missing or test is not wired.

- [ ] **Step 3: Implement or retain `stdin_is_pipe` using `S_IFIFO`**

If a helper is missing, implement it; no `isatty`-only fallback. Preserve `/dev/null` as non-pipe behavior.

- [ ] **Step 4: Deduplicate `format_gpu_label` and `create_controller` through shared `tray_model` helpers**

Keep host and app consuming `create_controller` and `format_gpu_temp`; remove only local duplicate implementations if any.

- [ ] **Step 5: Run GUI tests**

Run: `cargo test -p asusfangui && cargo clippy -p asusfangui --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add crates/asusfangui/src/main.rs crates/asusfangui/src/host.rs crates/asusfangui/src/app.rs crates/asusfangui/src/tray_model.rs
git commit -m "fix(gui): verify pipe detection and shared tray helpers"
