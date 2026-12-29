# Battery Charge Limit Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add an Apply-driven 40–100% battery charge threshold slider to Settings and retain its value across boot and wake without TLP.

**Architecture:** The core library discovers and reads/writes standard power-supply sysfs threshold attributes and stores the selected value in the existing root-owned state directory. A fixed `asusfanctl` interface exposes status and accepts a validated threshold via stdin; existing boot/wake sync reapplies the saved threshold. The Settings UI queries status asynchronously and applies only when the user presses Apply.

**Tech Stack:** Rust workspace, GPUI, serde/serde_json, Linux power-supply sysfs, systemd, existing sudoers allowlist.

**Spec:** `docs/superpowers/specs/2026-12-29-battery-charge-limit-design.md`

## Global Constraints

- A 40–100% slider selects a value; the adjacent Apply button performs the write. A value of 100% restores the default/no-limit behavior.
- Discover supported batteries by enumerating power-supply devices exposing `charge_control_end_threshold`; do not hard-code ASUS model names or `BAT0`.
- Persist the validated percentage in root-owned state under the existing application state directory.
- The CLI accepts the percentage through bounded stdin rather than a sysfs path or unrestricted command argument.
- Extend the exact sudoers allowlist with the fixed CLI command; do not add wildcard command arguments.
- Reapply the saved value during existing `sync --source boot` and `sync --source wake` flows.
- If no saved limit exists, leave firmware behavior unchanged; a battery-limit failure must not prevent fan sync.
- Use no new runtime dependency; retain the existing background-task pattern for privileged work.

## Review Focus

- No compatible sysfs attribute: show unsupported in Settings and keep fan boot/wake sync successful; test missing and empty power-supply roots.
- Invalid or out-of-range stdin threshold: reject it before any write or persistence; test malformed, 39, and 101.
- Multiple compatible batteries with mixed current values: report the mixed state without presenting one battery's value as universal; test two battery entries.
- One battery write or read-back fails after another succeeds: report failure and do not save the new configured threshold; test a partial-apply failure.
- Missing or corrupt root-owned saved threshold: treat it as no usable saved limit, leave firmware behavior unchanged at boot/wake, and do not crash; test absent, malformed, and out-of-range state.

---

### Task 1: Core threshold discovery, I/O, and persisted state

**Files:**
- Create: `crates/asus-fan-core/src/battery.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`
- Modify: `crates/asus-fan-core/src/state.rs`
- Test: `crates/asus-fan-core/tests/battery_tests.rs`

**Interfaces:**
- `battery::MIN_BATTERY_CHARGE_LIMIT: u8 = 40`
- `battery::MAX_BATTERY_CHARGE_LIMIT: u8 = 100`
- `battery::BatteryChargeStatus { supported_batteries: usize, current_threshold: Option<u8> }`; `current_threshold` is `Some(value)` only when every discovered battery reports that same value. `FanController` combines this with `StateStore` to add `saved_threshold` to the CLI response.
- `battery::read_charge_status(power_supply_root: &Path) -> Result<BatteryChargeStatus, AsusFanError>`
- `battery::apply_charge_limit(power_supply_root: &Path, threshold: u8) -> Result<BatteryChargeStatus, AsusFanError>`
- Add `StateStore::battery_charge_limit_file() -> PathBuf`, `StateStore::load_battery_charge_limit() -> Result<Option<u8>, AsusFanError>`, and `StateStore::save_battery_charge_limit(threshold: u8) -> Result<(), AsusFanError>`; reject values outside 40–100.
- Add `power_supply_root: PathBuf` to `FanController`, defaulting to `/sys/class/power_supply`, and `FanController::with_power_supply_root(root: impl Into<PathBuf>) -> Self` for isolated tests.
- Discover every child with a `charge_control_end_threshold` attribute, independent of `BAT0` naming. A status read with no compatible devices returns `supported_batteries = 0`; applying with no compatible devices returns an error. After writes, read back all values; return an error if a write fails or values do not match.

- [ ] **Step 1: Write failing tests** for supported/unsupported discovery, matching and mixed battery values, threshold application/read-back, invalid thresholds, partial write failure, and missing/valid/corrupt persisted state.
- [ ] **Step 2: Run `cargo test -p asus-fan-core --test battery_tests`** and verify the new tests fail because the module/API is not implemented.
- [ ] **Step 3: Implement the battery sysfs module and `StateStore` persistence API** using injected filesystem roots for tests and the existing atomic-write utilities for saved state.
- [ ] **Step 4: Run `cargo test -p asus-fan-core --test battery_tests`**; all must pass, including rejection before filesystem mutation for out-of-range input.

### Task 2: Privileged CLI and boot/wake restoration

**Files:**
- Modify: `crates/asus-fan-core/src/controller.rs`
- Modify: `crates/asusfanctl/src/lib.rs`
- Modify: `crates/asus-fan-core/src/installer.rs`
- Test: integration tests in `crates/asus-fan-core/tests/controller_watcher_tests.rs`
- Test: unit tests in `crates/asusfanctl/src/lib.rs`
- Test: integration tests in `crates/asusfanctl/tests/cli_tests.rs`
- Test: unit tests in `crates/asus-fan-core/src/installer.rs`
- Test: installer integration tests in `crates/asusfanctl/tests/packaging_tests.rs`

**Interfaces:**
- Add fixed CLI commands `battery-limit-status` and `set-battery-limit`. The latter accepts no threshold argument and reads one bounded decimal percentage from stdin.
- Both commands return `BatteryLimitPayload { ok: bool, supported_batteries: usize, current_threshold: Option<u8>, saved_threshold: Option<u8> }` JSON, defined in `crates/asusfanctl/src/lib.rs` and serialized from `FanController` results.
- Add `FanController::battery_charge_status() -> Result<BatteryChargeStatus, AsusFanError>` and `FanController::set_battery_charge_limit(threshold: u8) -> Result<BatteryChargeStatus, AsusFanError>`; the controller combines live sysfs status and saved state.
- Add exactly two fixed sudoers entries for the new commands; preserve wildcard-free argument matching.

- [ ] **Step 1: Write failing tests** for status JSON, stdin parsing and bounds (39, 40, 100, 101, malformed and oversized input), persistence only after a verified apply, exact sudoers command entries, and no wildcard arguments.
- [ ] **Step 2: Run the targeted CLI/controller/installer tests** and verify the new cases fail before implementation.
- [ ] **Step 3: Implement the two CLI commands and controller methods.** Status must include live and saved values; setting must validate before touching sysfs and save only after a successful verified write.
- [ ] **Step 4: Restore the configured threshold from `sync_inner` for `boot` and `wake`.** If no saved value exists, do nothing. If battery threshold restoration fails or is unsupported, log it but do not fail the existing fan sync.
- [ ] **Step 5: Extend the exact sudoers allowlist and installer assertions** for the status command and stdin-only set command; update expected entry count from 17 to 19.
- [ ] **Step 6: Run targeted core and CLI tests** and verify all pass, including that a battery restore error does not turn a successful fan sync into failure.

### Task 3: Settings slider and Apply flow

**Files:**
- Modify: `crates/asusfangui/src/settings/mod.rs`
- Modify: `crates/asusfangui/src/settings/general_tab.rs`
- Create: `crates/asusfangui/src/settings/battery_limit.rs`
- Test: `crates/asusfangui/src/settings/battery_limit.rs` unit tests

**Interfaces:**
- Add Settings view state for live support/status, selected slider value, apply-in-progress, and result feedback.
- Define `BatteryLimitResponse { ok: bool, supported_batteries: usize, current_threshold: Option<u8>, saved_threshold: Option<u8> }` and `parse_battery_limit_response(raw: &str) -> Result<BatteryLimitResponse, String>` in `settings/battery_limit.rs`.
- Query `battery-limit-status` asynchronously when Settings opens.
- Apply the selected integer by calling `run_privileged_cmd_with_stdin(&["set-battery-limit"], threshold.to_string().as_bytes())` asynchronously; update status only from the command result.
- Initial slider value is the saved threshold, otherwise the current uniform threshold, otherwise 100.
- In `settings/battery_limit.rs`, add `slider_threshold_from_position(x: f32, width: f32) -> u8`, mapping and clamping the track to integer values 40–100.

- [ ] **Step 1: Write failing tests** for initial value precedence, position-to-value mapping at both slider ends and midpoint, clamping to 40–100, value 100 disabling the limit, unavailable-device state, and status/error parsing without claiming a failed apply succeeded.
- [ ] **Step 2: Run the focused GUI tests** and verify the new cases fail.
- [ ] **Step 3: Add a Battery Charge Limit card** to General with a 40–100 integer slider, current selected percentage, and adjacent Apply button. Implement track click/drag and release handling; slider movement changes only the draft value, Apply alone performs privileged work.
- [ ] **Step 4: Run the initial status query and Apply operation on background workers.** Disable Apply while busy; show supported/current state, unsupported state, success, or the backend error. Preserve the draft on failure.
- [ ] **Step 5: Run the focused GUI tests and `cargo check -p asusfangui`**; verify existing General settings behavior remains unchanged.

### Task 4: End-to-end verification and user-facing docs

**Files:**
- Modify: `README.md`
- Modify: `CHANGELOG.md`
- Test: workspace test suite and packaging tests

- [ ] **Step 1: Document** the Linux sysfs requirement, 40–100% slider, Apply behavior, reboot/wake persistence, and unsupported-device behavior in README and changelog.
- [ ] **Step 2: Run `cargo fmt --all -- --check`** and fix formatting if needed.
- [ ] **Step 3: Run `cargo test --workspace`** and verify the complete suite passes.
- [ ] **Step 4: Run `cargo clippy --workspace --all-targets -- -D warnings`** and resolve any findings caused by this feature.
- [ ] **Step 5: Review `git diff --check` and the final diff** for exact sudoers entries, no TLP dependency, no hard-coded battery name, and correct service boot/wake restoration semantics.
