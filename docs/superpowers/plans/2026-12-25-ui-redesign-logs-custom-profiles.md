# `asus-fan-setting` v0.4.0 (Compact 3-Mode UI, Settings & Logs Windows, Custom User Profiles, Backend Event Log) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `v0.4.0`: a compact 3-mode main window (`Factory Default`, `Auto`, `Manual` + profile dropdown), single-instance **Settings** (`General` polling interval + `Fan Curves` preview & `User 1`/`User 2` editor) and **Logs** windows, a bounded persistent backend event log (`events.log`), and strict factory-floor validation for custom profiles (`user1`, `user2`).

**Architecture:** Extend `asus-fan-core` with `user1`/`user2` profile support (backward-compatible with `v0.2`/`v0.3.0` `profiles.json`), strict factory-floor validation, a dedicated-lock bounded JSONL `EventLog`, `FanController::save_custom_profile`, and deduplicated watcher error logging. Expose `save-profile user1|user2` (stdin JSON, fixed sudoers entries), `logs`, and `sync --source` in headless `asusfanctl`. Redesign `asusfangui` into a compact `500×440` main window sharing `Entity<FanSwitcherApp>` with single-instance `Settings` (`660×600`) and `Logs` (`640×480`) secondary GPUI windows.

**Tech Stack:** Rust (edition 2021, workspace `0.4.0`), `serde`, `serde_json`, `thiserror`, `libc`, `chrono`, `sha2`, `tempfile`, `clap` (derive), `gpui 0.3` + `gpui_platform 0.3`, Bash (`install.sh`/`uninstall.sh`), `systemd`, GitHub Actions (`ubuntu-22.04`).

**Spec:** [docs/superpowers/specs/2026-12-25-ui-redesign-logs-custom-profiles-design.md](../specs/2026-12-25-ui-redesign-logs-custom-profiles-design.md)

## Global Constraints

- Target version is `0.4.0` (`[workspace.package] version = "0.4.0"`).
- All repository files, code, comments, UI copy, tests, docs, and commit messages must be in **English**.
- Zero Python files anywhere in the repository.
- `asusfanctl` must NEVER link `vulkan`, `wayland`, `xcb`, `x11`, `xkbcommon`, `fontconfig`, `freetype`, or `libssl` (verified via `ldd`).
- System Power Mode (`platform_profile`, `tuned-adm`, `powerprofilesctl`, KDE Power Save) is **strictly read-only**.
- Never wake a runtime-suspended NVIDIA dGPU (`power/runtime_status == "suspended"` must skip `nvidia-smi`).
- Never persist `/sys/class/hwmon/hwmonN` paths statically; always re-detect dynamically.
- Never delete or overwrite `factory_default.json` during normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`, `save-profile`, `self-update`, `install.sh` upgrades).
- Never allow saving `user1` or `user2` points below the interpolated `Factory Default` curve (strict rejection in both GUI and `asusfanctl save-profile`, never silent auto-lift).
- Never log periodic temperature/RPM polls or no-op watcher ticks; never let event-log I/O failures abort fan operations; never write `events.log` or state files when `--dry-run` is active.
- `/etc/sudoers.d/asusfanctl` contains strictly fixed subcommand entries (0 wildcards, no `--state-dir`); `asusfanctl` continues rejecting `--state-dir` and stripping `ASUS_FAN_*` env vars when `euid == 0` with non-root `SUDO_USER`.
- `rustfmt` and `clippy` are not installed locally (CI enforces `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` on `ubuntu-22.04`). Write every new/edited `.rs` file in canonical `rustfmt` default style (max 100 chars, sorted grouped imports, trailing commas on multiline constructs) and Clippy-clean idioms.

## Review Focus

1. **Upgrading from `v0.3.0` with legacy `profiles.json` lacking `user1`/`user2`:** `StateStore::load_profiles` must synthesize `user1 = balanced` and `user2 = performance` in memory without failing or requiring re-setup. *(Pinned by test in Task 1.)*
2. **Hot factory curve PWM-to-percent rounding (`pct_to_pwm(pwm_to_pct(p)) < p`, e.g., `pwm = 195` → `76%` = `194`):** `min_allowed_pct_for_pwm(195)` returns `77`, and initial/reset `User 1`/`User 2` editor drafts ceiling-clamp each point to `min_allowed_pct_for_pwm(factory_pwm)` so freshly opened drafts are immediately valid and saveable. *(Pinned by tests in Tasks 1 & 5.)*
3. **Persistent `hwmon` error under `asus-fan-watch.service`:** Failed ticks emit **one** `Error` (`source: "watch"`, `action: "sync"`) per failure episode (deduplicated until a sync succeeds) so 2-second polling never wipes out the 300-entry `events.log`; absent `gdbus` or fallback from the primary bus name never emits a `Warn`. *(Pinned by tests in Task 3.)*
4. **Malformed or oversized (`> 65_536` bytes) stdin JSON vs below-factory curve in `asusfanctl save-profile`:** CLI input errors exit `2` (`InvalidArguments`); domain violations (below-factory, non-monotonic, channel mismatch) exit `1` (`InvalidCurve`) and log an `Error`, leaving `profiles.json` and `hwmon` untouched. *(Pinned by tests in Tasks 3 & 4.)*
5. **Multi-window lifecycle and live polling update in `asusfangui`:** Closing or pressing `Esc` in `Settings` or `Logs` keeps the main window open; closing the main window closes child windows and quits; changing polling interval updates the running telemetry thread's `Arc<AtomicU64>` without restart. *(Pinned by tests in Tasks 5 & 6.)*

---

## File Map

- **Modify:** `crates/asus-fan-core/src/curves.rs`, `power_mode.rs`, `state.rs`, `controller.rs`, `watcher.rs`, `lib.rs`
- **Create:** `crates/asus-fan-core/src/event_log.rs`, `crates/asus-fan-core/tests/event_log_tests.rs`
- **Modify:** `crates/asus-fan-core/tests/{curves_power_tests,sensors_state_tests,controller_watcher_tests,packaging_tests}.rs`
- **Modify:** `crates/asus-fan-core/examples/{check_properties,mutate}.rs`, `verify/red/*.txt`, `verify/ledger.tsv`
- **Modify:** `crates/asusfanctl/src/lib.rs`, `crates/asusfanctl/tests/cli_tests.rs`
- **Modify:** `systemd/asus-fan-{boot,wake}.service`, `install.sh`, `uninstall.sh`
- **Create:** `crates/asusfangui/src/{settings_store,curve_editor,logs_model,settings_view,logs_view}.rs`
- **Modify:** `crates/asusfangui/Cargo.toml`, `crates/asusfangui/src/{lib,app,views,main}.rs`, `crates/asusfangui/tests/gui_state_tests.rs`
- **Modify:** `Cargo.toml`, `Cargo.lock`, `README.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, `SECURITY.md`

---

### Task 1: Custom User Profiles (`user1`, `user2`), Strict Factory-Floor Validation & Backward-Compatible `StateStore`

**Files:**
- Modify: `crates/asus-fan-core/src/curves.rs`
- Modify: `crates/asus-fan-core/src/power_mode.rs`
- Modify: `crates/asus-fan-core/src/state.rs`
- Modify: `crates/asus-fan-core/src/controller.rs` (update `CUSTOM_PROFILE_NAMES` import/usage to `ALL_CUSTOM_PROFILE_NAMES` so crate compiles)
- Test: `crates/asus-fan-core/tests/curves_power_tests.rs`
- Test: `crates/asus-fan-core/tests/sensors_state_tests.rs`

**Interfaces:**
- Produces in `asus_fan_core::curves`:
  - `pub const PROFILE_NAMES: [&str; 6] = ["factory", "quiet", "balanced", "performance", "user1", "user2"];`
  - `pub const BUILTIN_CUSTOM_PROFILES: [&str; 3] = ["quiet", "balanced", "performance"];`
  - `pub const EDITABLE_PROFILE_NAMES: [&str; 2] = ["user1", "user2"];`
  - `pub const ALL_CUSTOM_PROFILE_NAMES: [&str; 5] = ["quiet", "balanced", "performance", "user1", "user2"];`
  - `pub fn validate_curve_above_factory(candidate: &[(i32, i32)], factory_curve: &[(i32, i32)]) -> Result<Vec<(i32, i32)>, AsusFanError>`
  - `pub fn min_allowed_pct_for_pwm(floor_pwm: i32) -> i32`
- Produces in `asus_fan_core::power_mode`:
  - `pub const USER_MODES: [&str; 7] = ["factory", "auto", "quiet", "balanced", "performance", "user1", "user2"];`
  - `pub const MANUAL_PROFILE_NAMES: [&str; 5] = ["quiet", "balanced", "performance", "user1", "user2"];`

- [ ] **Step 1: Write failing tests in `curves_power_tests.rs` and `sensors_state_tests.rs`**
  - Update existing constant assertions in `curves_power_tests.rs` for 6 `PROFILE_NAMES`, 7 `USER_MODES`, `BUILTIN_CUSTOM_PROFILES`, `EDITABLE_PROFILE_NAMES`, `ALL_CUSTOM_PROFILE_NAMES`, and `MANUAL_PROFILE_NAMES`.
  - Add `generate_custom_profiles_seeds_user1_and_user2`: verifies `user1 == balanced` and `user2 == performance` across 1-, 2-, and 3-fan fixtures.
  - Add `validate_curve_above_factory_enforces_strict_floor`: exact factory curve succeeds; 1 PWM below at any point returns `Err(AsusFanError::InvalidCurve(_))` mentioning the point index and floor; non-monotonic candidate fails; duplicate-temp factory curve uses highest PWM at exact temp.
  - Add `min_allowed_pct_for_pwm_avoids_rounding_drop`: tests every `floor in 0..=255` verifying `pct_to_pwm(min_pct) >= floor` and (when `min_pct > 0`) `pct_to_pwm(min_pct - 1) < floor`; explicitly asserts `min_allowed_pct_for_pwm(195) == 77` and `min_allowed_pct_for_pwm(210) == 83`.
  - Add `resolve_target_profile_supports_user1_and_user2`: verifies `"user1" -> "user1"` and `"user2" -> "user2"` across all 3 system power modes.
  - Add `state_loads_legacy_v03_profiles_without_user_slots` in `sensors_state_tests.rs`: writes a `profiles.json` containing only `quiet`/`balanced`/`performance`, calls `load_profiles()`, verifies `user1 == balanced` and `user2 == performance` synthesized in memory; also tests that a present invalid `user1` fails validation and a channel mismatch in `user2` fails validation.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test curves_power_tests --test sensors_state_tests`
  - Expected: FAIL (new constants and functions undefined).

- [ ] **Step 3: Implement changes in `curves.rs`, `power_mode.rs`, `state.rs`, and `controller.rs` constant rename**
  - Replace `CUSTOM_PROFILE_NAMES` in `curves.rs` with `BUILTIN_CUSTOM_PROFILES`, `EDITABLE_PROFILE_NAMES`, and `ALL_CUSTOM_PROFILE_NAMES`.
  - In `generate_custom_profiles`, insert `user1 = balanced.clone()` and `user2 = performance.clone()`.
  - Implement `validate_curve_above_factory` (validating both curves with `validate_curve`, then rejecting `p < interpolate_pwm(factory_curve, t)?` with clear point-numbered message) and `min_allowed_pct_for_pwm` (clamp `0..=255`, find first `pct in 0..=100` where `(pct * 255 + 50) / 100 >= clamped`).
  - Update `USER_MODES` and add `MANUAL_PROFILE_NAMES` in `power_mode.rs`.
  - Update `StateStore::save_profiles` to require and persist all 5 `ALL_CUSTOM_PROFILE_NAMES` with matching channels.
  - Update `StateStore::load_profiles` to require the 3 `BUILTIN_CUSTOM_PROFILES`, validate `user1`/`user2` strictly if present (matching channels + `parse_curve_value`), and synthesize `user1 = balanced.clone()` / `user2 = performance.clone()` if absent.
  - Update `controller.rs` import/loop from `CUSTOM_PROFILE_NAMES` to `ALL_CUSTOM_PROFILE_NAMES`.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test curves_power_tests --test sensors_state_tests`
  - Expected: PASS (all tests green).

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core/src/curves.rs crates/asus-fan-core/src/power_mode.rs crates/asus-fan-core/src/state.rs crates/asus-fan-core/src/controller.rs crates/asus-fan-core/tests/curves_power_tests.rs crates/asus-fan-core/tests/sensors_state_tests.rs && git commit -m "feat(core): add user1/user2 profiles, factory-floor validation, and legacy load compat"`

---

### Task 2: Persistent Bounded Backend Event Log (`asus-fan-core::event_log`)

**Files:**
- Create: `crates/asus-fan-core/src/event_log.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`
- Test: `crates/asus-fan-core/tests/event_log_tests.rs`

**Interfaces:**
- Produces in `asus_fan_core::event_log`:
  - `pub const MAX_LOG_ENTRIES: usize = 300;`
  - `pub enum LogLevel { Info, Warn, Error }` (`#[serde(rename_all = "lowercase")]`, derives `Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize`)
  - `pub struct LogEntry { pub timestamp: String, pub level: LogLevel, pub source: String, pub action: String, pub message: String }`
  - `#[derive(Debug, Clone)] pub struct EventLog`
    - `pub fn new(state_dir: impl Into<PathBuf>) -> Self`
    - `pub fn log_file(&self) -> PathBuf` (`<state_dir>/events.log`)
    - `pub fn lock_file(&self) -> PathBuf` (`<state_dir>/.events.lock`)
    - `pub fn append(&self, level: LogLevel, source: &str, action: &str, message: impl Into<String>)` (best-effort; prints warning to stderr on I/O failure, never panics or returns `Err`)
    - `pub fn read_recent(&self, limit: usize) -> Vec<LogEntry>` (lock-free, skips malformed lines, returns newest-first capped at `limit`)
    - `pub fn file_stamp(&self) -> Option<(std::time::SystemTime, u64)>` (`(mtime, len)`)

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/event_log_tests.rs`**
  - `append_and_read_recent_orders_newest_first_and_sets_0644`: appends `Info`, `Warn`, `Error`, checks `read_recent(10)` order, RFC 3339 timestamp parses via `chrono::DateTime::parse_from_rfc3339`, file mode `& 0o777 == 0o644`.
  - `append_rotates_at_max_log_entries`: appends `MAX_LOG_ENTRIES + 25` entries, verifies `read_recent(500).len() == MAX_LOG_ENTRIES` and oldest 25 entries were dropped.
  - `read_recent_skips_malformed_lines_and_handles_missing_file`: missing file returns empty `Vec`; interleaved corrupt JSON lines are ignored without error.
  - `file_stamp_changes_on_append`: verifies `None` before first write, `Some(_)` after write, and changes when another entry is appended.
  - `concurrent_appends_under_events_lock_preserve_all_entries`: spawns 6 threads appending 10 entries each; verifies all 60 entries are present and valid JSONL.
  - `append_on_unwritable_path_degrades_gracefully`: points `EventLog` at a regular file used as parent dir and verifies `append` returns without panicking.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test event_log_tests`
  - Expected: FAIL (`event_log` module missing).

- [ ] **Step 3: Implement `crates/asus-fan-core/src/event_log.rs` and export `pub mod event_log;` in `lib.rs`**
  - Use dedicated `.events.lock` advisory `flock` (`OpenOptions` with `.create(true).read(true).write(true).truncate(false).mode(0o644)`), separate from `StateStore`'s `.lock`.
  - Write `events.log` atomically via `NamedTempFile::new_in(&self.state_dir)` + `flush` + `sync_all` + `set_permissions(0o644)` + `persist`.
  - Format timestamps with `chrono::Utc::now().to_rfc3339()`.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test event_log_tests`
  - Expected: PASS (all 6 tests).

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core/src/event_log.rs crates/asus-fan-core/src/lib.rs crates/asus-fan-core/tests/event_log_tests.rs && git commit -m "feat(core): add bounded atomic backend EventLog"`

---

### Task 3: `FanController::save_custom_profile`, Event Logging & `FanWatcher` Deduplication

**Files:**
- Modify: `crates/asus-fan-core/src/controller.rs`
- Modify: `crates/asus-fan-core/src/watcher.rs`
- Test: `crates/asus-fan-core/tests/controller_watcher_tests.rs`

**Interfaces:**
- Consumes: `EventLog`, `LogLevel`, `LogEntry` from Task 2; `EDITABLE_PROFILE_NAMES`, `ALL_CUSTOM_PROFILE_NAMES`, `validate_curve_above_factory` from Task 1.
- Produces on `FanController`:
  - `pub fn with_log_source(mut self, source: impl Into<String>) -> Self`
  - `pub fn event_log(&self) -> &EventLog`
  - `pub fn save_custom_profile(&self, profile_name: &str, curves: &ChannelCurves) -> Result<ActionPayload, AsusFanError>`
  - `pub(crate) fn sync_with_error_logging(&self, log_errors: bool) -> Result<ActionPayload, AsusFanError>` (used by `FanWatcher::run()` for failure-episode deduplication)
- Behavior on `FanWatcher`:
  - `check_and_sync_if_needed_quiet(&self, last_power_mode: Option<&str>, log_errors: bool)` (internal helper or flag) called by `FanWatcher::run()` with `log_errors: false`, tracking `last_sync_error: Option<String>` so a persistent failure logs **one** `Error` (`source: "watch"`, `action: "sync"`) per failure episode and clears on the next successful sync.
  - D-Bus listener logs **one** `Warn` (`source: "watch"`, `action: "watch"`) only when `gdbus` is present (or custom `dbus_cmd` configured) and all attempted monitor commands fail to spawn or exit unexpectedly while `!stop.load(Ordering::Acquire)`. Absent `gdbus` or fallback from the first bus name to `net.hadess.PowerProfiles` emits **no** `Warn`.

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/controller_watcher_tests.rs`**
  - `save_custom_profile_validates_floor_channels_and_active_apply`:
    - Rejects `"balanced"` (`InvalidMode`), rejects missing/extra channel (`InvalidCurve`), rejects 1 PWM below factory (`InvalidCurve`, logs `Error`, leaves `profiles.json` and `hwmon` unchanged).
    - When `user1` is **inactive** (`config.mode == "balanced"`), succeeds even with a failing `hwmon_discoverer`, returns `status == Some("saved")`, persists `profiles.json`, logs `Info`.
    - When `user1` is **active**, writes `hwmon` strictly before saving `profiles.json` (verifies hwmon write failure leaves `profiles.json` unchanged and logs `Error`), and returns `status == Some("saved_and_applied")` on success.
  - `controller_logs_profile_changes_skips_status_skipped_uninit_and_dry_run`:
    - `status(true)` writes no log entries and returns all 6 profiles (`factory`, `quiet`, `balanced`, `performance`, `user1`, `user2`).
    - `sync()` when uninitialized returns `skipped_uninitialized` and writes no log entries.
    - `dry_run = true` on `setup`, `set_mode`, `save_custom_profile`, `sync`, `reset` writes zero log entries.
    - Real `setup`, `set_mode`, `sync` (applied), `reset` each append one `Info` entry with accurate `source` and `action`.
  - `watcher_deduplicates_persistent_sync_errors_per_episode`:
    - Starts `FanWatcher::run()` with a failing `hwmon_discoverer` over multiple poll ticks, verifies `events.log` contains exactly **1** `Error` (`source: "watch"`, `action: "sync"`) instead of flooding every tick, and recovers to log cleanly once the discoverer succeeds again.
  - `watcher_dbus_warn_rules`:
    - Missing `gdbus` / `with_dbus_cmd(None)` logs **0** `Warn` entries.
    - Two-command fallback where first exits immediately and second stays running logs **0** `Warn` entries.
    - All attempted commands exiting unexpectedly while `!stop` logs **1** `Warn` (`source: "watch"`, `action: "watch"`).

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test controller_watcher_tests`
  - Expected: FAIL (`with_log_source`, `event_log`, `save_custom_profile` missing).

- [ ] **Step 3: Implement controller logging, `save_custom_profile`, and watcher deduplication**
  - In `controller.rs`: initialize `event_log = EventLog::new(state_store.factory_file().parent().unwrap_or_else(|| Path::new(".")))` (or helper `state_store` path passed via `state_store.factory_file().parent()`), add `log_source: String` (default `"cli"`), `with_log_source`, `event_log`, `save_custom_profile`, and `sync_with_error_logging`. Emit `Info`/`Error` on `setup`, `set_mode`, `sync` (only when applied or failed), `save_custom_profile`, and `reset` when `!self.dry_run`. Note: `status(true)` emits all 6 profiles via `ALL_CUSTOM_PROFILE_NAMES`.
  - In `watcher.rs`: add `last_sync_error: Option<String>` deduplication in `FanWatcher::run()` using `sync_with_error_logging(false)` (logging a single `Error` with `source: "watch"`, `action: "sync"` on transition into a new error string, resetting on `Ok`), and track whether any D-Bus command remained healthy before emitting a single `Warn` (`source: "watch"`, `action: "watch"`). Wait: ensure `check_and_sync_if_needed` still works cleanly for unit tests and uses `sync_with_error_logging(false)` when called from `run()`.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test controller_watcher_tests`
  - Expected: PASS (all tests green).

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core/src/controller.rs crates/asus-fan-core/src/watcher.rs crates/asus-fan-core/tests/controller_watcher_tests.rs && git commit -m "feat(core): add save_custom_profile, event logging, and watcher error dedup"`

---

### Task 4: Headless CLI (`asusfanctl`), `systemd` Units, `install.sh` Sudoers & `uninstall.sh` Cleanup

**Files:**
- Modify: `crates/asusfanctl/src/lib.rs`
- Modify: `systemd/asus-fan-boot.service`
- Modify: `systemd/asus-fan-wake.service`
- Modify: `install.sh`
- Modify: `uninstall.sh`
- Test: `crates/asusfanctl/tests/cli_tests.rs`
- Test: `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: `FanController::{with_log_source, event_log, save_custom_profile}`, `EventLog::read_recent`, `LogLevel`, `EDITABLE_PROFILE_NAMES` from Tasks 1–3.
- Produces CLI subcommands in `asusfanctl`:
  - `asusfanctl set-mode <factory|auto|quiet|balanced|performance|user1|user2>`
  - `asusfanctl save-profile <user1|user2>` (reads stdin up to `MAX_PROFILE_STDIN_BYTES = 65_536` bytes as JSON `BTreeMap<String, Vec<(i32, i32)>>`; invalid profile → exit `2` `InvalidMode`; oversize or malformed JSON → exit `2` `InvalidArguments`; domain failure → exit `1` `InvalidCurve`)
  - `asusfanctl logs [--limit N]` (default `200`, clamped `1..=500`; prints `{"ok": true, "entries": [...]}` newest-first, read-only without write lock)
  - `asusfanctl sync [--source <cli|boot|wake|watch>]` (default `"cli"`; invalid source → exit `2` `InvalidArguments`)
  - `asusfanctl watch` (uses `.with_log_source("watch")`)
  - `asusfanctl self-update` (logs `Info` on `"updated"` and `Error` on failure with `source: "updater"`, skipping logging when `--dry-run`)
- Produces updated `/etc/sudoers.d/asusfanctl` allowlist (16 fixed entries, 0 wildcards): adds `set-mode user1`, `set-mode user2`, `save-profile user1`, `save-profile user2`.

- [ ] **Step 1: Write failing tests in `crates/asusfanctl/tests/cli_tests.rs` and `crates/asus-fan-core/tests/packaging_tests.rs`**
  - In `cli_tests.rs`:
    - `cli_save_profile_valid_and_error_contracts`: valid `user1` JSON via stdin returns exit `0` + `ok: true`; built-in `"balanced"` returns exit `2` (`InvalidMode`); malformed JSON returns exit `2` (`InvalidArguments`); stdin `> 65_536` bytes returns exit `2` (`InvalidArguments`); valid JSON 1 PWM below factory returns exit `1` (`InvalidCurve`) and appends an `Error` entry to `events.log`.
    - `cli_sync_source_and_logs_command`: `sync --source boot` writes `source: "boot"` into `events.log`; `sync --source bogus` returns exit `2` (`InvalidArguments`); `logs --limit 5` returns `{"ok": true, "entries": [...]}` newest-first.
    - `cli_set_mode_user1_and_user2_roundtrip`: sets `user1` and `user2` and checks `status --with-curves` reports all 6 profiles.
  - In `packaging_tests.rs`:
    - Update `systemd_units_point_to_asusfanctl_only` to expect `--source boot` in `asus-fan-boot.service` and `--source wake` in `asus-fan-wake.service`.
    - Update `expected_sudoers` in `from_updater_verifies_sha256_before_stopping_watch_and_restarts_on_mid_replace_failure` to include `set-mode user1`, `set-mode user2`, `save-profile user1`, `save-profile user2` (0 wildcards, no `--state-dir`).
    - Update `uninstall_sh_resets_factory_and_removes_all_artifacts` to seed and assert removal of `.config/asusfangui/settings.json` and `var/lib/asus-fan-ctl/events.log`.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asusfanctl --test cli_tests && cargo test -p asus-fan-core --test packaging_tests`
  - Expected: FAIL (new CLI subcommands, unit flags, sudoers rule, and uninstall cleanup missing).

- [ ] **Step 3: Implement CLI subcommands, systemd updates, `install.sh` sudoers, and `uninstall.sh` cleanup**
  - Implement `SaveProfile`, `Logs`, `Sync { source }`, `watch` source tag, and `self-update` event logging in `crates/asusfanctl/src/lib.rs` (use `io::stdin().lock().take((MAX_PROFILE_STDIN_BYTES + 1) as u64).read_to_end(&mut buf)` to enforce the `65_536`-byte cap safely).
  - Update `systemd/asus-fan-boot.service` and `systemd/asus-fan-wake.service`.
  - Update `rule=` in `install.sh::install_sudoers_rule`.
  - Add `rm -rf "${TARGET_HOME}/.config/asusfangui"` inside the user cleanup block of `uninstall.sh`.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asusfanctl --test cli_tests && cargo test -p asus-fan-core --test packaging_tests && bash -n install.sh uninstall.sh`
  - Expected: PASS (all tests green, bash syntax clean).

- [ ] **Step 5: Commit**
  - Run: `git add crates/asusfanctl/src/lib.rs crates/asusfanctl/tests/cli_tests.rs systemd/asus-fan-boot.service systemd/asus-fan-wake.service install.sh uninstall.sh crates/asus-fan-core/tests/packaging_tests.rs && git commit -m "feat(cli,pkg): add save-profile, logs, sync --source, sudoers entries, and config cleanup"`

---

### Task 5: GUI Pure Models & State (`settings_store`, `curve_editor`, `logs_model`, `MainModeChoice`)

**Files:**
- Create: `crates/asusfangui/src/settings_store.rs`
- Create: `crates/asusfangui/src/curve_editor.rs`
- Create: `crates/asusfangui/src/logs_model.rs`
- Modify: `crates/asusfangui/Cargo.toml` (add `serde = { version = "1", features = ["derive"] }`, already in workspace `Cargo.lock`)
- Modify: `crates/asusfangui/src/lib.rs`
- Modify: `crates/asusfangui/src/app.rs` (pure mode enum, `MANUAL_PROFILE_OPTIONS`, `run_privileged_cmd_with_stdin`, shared `Arc<AtomicU64>` poll interval plumbing — keep existing UI rendering compiling until Task 6 swaps windows)
- Test: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Produces in `asusfangui::settings_store`:
  - `pub const DEFAULT_POLL_INTERVAL_SECS: u64 = 2;`
  - `pub const MIN_POLL_INTERVAL_SECS: u64 = 1;`
  - `pub const MAX_POLL_INTERVAL_SECS: u64 = 30;`
  - `pub const POLL_PRESETS: [u64; 5] = [1, 2, 3, 5, 10];`
  - `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct GuiSettings { pub version: u32, pub poll_interval_secs: u64 }`
  - `pub fn resolve_settings_path() -> Option<PathBuf>` (`$XDG_CONFIG_HOME` if non-empty & absolute, else `$HOME/.config/asusfangui/settings.json`)
  - `pub fn load_settings(path: &Path) -> GuiSettings` (missing/corrupt → default `2`, clamps `1..=30`)
  - `pub fn save_settings(path: &Path, settings: &GuiSettings) -> std::io::Result<()>` (atomic temp + `flush` + `sync_all` + `0644` + rename, clamps `1..=30`)
- Produces in `asusfangui::curve_editor`:
  - `#[derive(Debug, Clone, PartialEq, Eq)] pub struct CurveEditorDraft { ... }`
    - `pub fn from_status(profile: &str, status: &StatusPayload) -> Option<Self>` (ceiling-clamps each point's `pct` to `min_allowed_pct_for_pwm(interpolate_pwm(factory_curve, temp_c))`)
    - `pub fn reset_from_builtin(&mut self, builtin_profile: &str, status: &StatusPayload) -> bool` (same ceiling clamp)
    - `pub fn channels(&self) -> &[String]`
    - `pub fn points(&self, channel: &str) -> Option<&[(i32, i32)]>` (pairs of `(temp_c, pct)`)
    - `pub fn factory_floor_pct(&self, channel: &str, idx: usize) -> Option<i32>`
    - `pub fn row_violation(&self, channel: &str, idx: usize) -> Option<String>`
    - `pub fn has_any_violation(&self) -> bool`
    - `pub fn step_temp(&mut self, channel: &str, idx: usize, delta: i32)` (clamped within monotonic `[prev_or_0..=next_or_105]`)
    - `pub fn step_pct(&mut self, channel: &str, idx: usize, delta: i32)` (positive steps clamped to `next_or_100`; negative steps clamped at `max(prev_or_0, factory_floor_pct)`)
    - `pub fn to_pwm_curves(&self, status: &StatusPayload) -> Result<ChannelCurves, String>` (validates every channel with `validate_curve_above_factory`)
- Produces in `asusfangui::logs_model`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum LogFilter { All, WarningsAndErrors, ProfileChanges }`
  - `pub fn filter_entries<'a>(entries: &'a [LogEntry], filter: LogFilter) -> Vec<&'a LogEntry>`
  - `pub fn latest_alert_level(entries: &[LogEntry]) -> Option<LogLevel>` (`Warn` or `Error` only, inspects `entries.first()`)
  - `pub fn format_timestamp_short(rfc3339: &str) -> String` (`YYYY-MM-DD HH:MM:SS`)
- Produces in `asusfangui::app`:
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum MainModeChoice { Factory, Auto, Manual }`
  - `pub const MANUAL_PROFILE_OPTIONS: [(&str, &str); 5]` (`quiet` → `"Quiet"`, `balanced` → `"Balanced"`, `performance` → `"Performance"`, `user1` → `"User 1 (Custom)"`, `user2` → `"User 2 (Custom)"`)
  - `pub fn split_user_mode(user_mode: Option<&str>, current_manual: &str) -> (MainModeChoice, String)`
  - `pub fn effective_cli_mode(choice: MainModeChoice, manual_profile: &str) -> String`
  - `pub fn manual_profile_label(id: &str) -> &'static str`

- [ ] **Step 1: Write failing unit tests in `crates/asusfangui/tests/gui_state_tests.rs`**
  - `settings_store_default_clamp_and_atomic_roundtrip`: missing file → `2`; corrupt JSON → `2`; `0` → `1`; `99` → `30`; save & reload preserves `5` with mode `0644`.
  - `curve_editor_ceiling_clamps_hot_factory_and_validates_floor`: fixture with hot factory point `(58, 195)` produces `pct == 77` (not `76`), `has_any_violation() == false`, `to_pwm_curves()` succeeds; raising temp of a lower point so `factory_floor_pct` exceeds current `pct` sets `row_violation` and makes `to_pwm_curves()` return `Err(_)`; negative `step_pct` stops at `max(prev_pct, factory_floor_pct)`; `step_temp` respects monotonic neighbors; `reset_from_builtin` restores seed cleanly.
  - `logs_model_filters_alert_badge_and_timestamp`: tests `All`, `WarningsAndErrors`, `ProfileChanges`, `latest_alert_level` (`None` on empty or `Info`, `Some(Warn)`, `Some(Error)`), and `format_timestamp_short("2026-12-25T12:40:12.123456+00:00") == "2026-12-25 12:40:12"` (plus graceful passthrough on malformed input).
  - `three_mode_mapping_roundtrips_all_seven_modes`: verifies `split_user_mode` and `effective_cli_mode` for `"factory"`, `"auto"`, `"quiet"`, `"balanced"`, `"performance"`, `"user1"`, `"user2"`.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asusfangui --test gui_state_tests`
  - Expected: FAIL (new modules/items missing).

- [ ] **Step 3: Implement `settings_store.rs`, `curve_editor.rs`, `logs_model.rs`, exports in `lib.rs`, and pure helpers in `app.rs`**
  - Add `serde = { version = "1", features = ["derive"] }` to `crates/asusfangui/Cargo.toml` (already in workspace `Cargo.lock`; do not add `chrono` or `tempfile` to `asusfangui`).
  - Implement atomic temp-file write in `settings_store.rs` using `std::fs` + `std::os::unix::fs::PermissionsExt` (zero new crate deps, keeping `tempfile` out of `asusfangui`).
  - Keep existing `views.rs` compiling cleanly during this task.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asusfangui --test gui_state_tests`
  - Expected: PASS (all tests green).

- [ ] **Step 5: Commit**
  - Run: `git add crates/asusfangui && git commit -m "feat(gui): add settings store, curve editor draft, logs model, and 3-mode helpers"`

---

### Task 6: GPUI Multi-Window Redesign — Compact Main Window, Settings Window & Logs Window

**Files:**
- Create: `crates/asusfangui/src/settings_view.rs`
- Create: `crates/asusfangui/src/logs_view.rs`
- Modify: `crates/asusfangui/src/lib.rs`
- Modify: `crates/asusfangui/src/app.rs`
- Modify: `crates/asusfangui/src/views.rs`
- Modify: `crates/asusfangui/src/main.rs`
- Modify: `crates/asusfangui/tests/gui_state_tests.rs` (update `window_dimensions_fit_initialized_view` for compact `500×440`, `min 500×360`, Settings `660×600`, Logs `640×480`)

**Interfaces:**
- Consumes: `settings_store`, `curve_editor`, `logs_model`, `MainModeChoice`, `MANUAL_PROFILE_OPTIONS` from Task 5; `EventLog`, `LogEntry`, `LogLevel` from Task 2.
- Produces:
  - Main window constants: `WINDOW_WIDTH_PX = 500.0`, `WINDOW_INITIAL_HEIGHT_PX = 440.0`, `WINDOW_MIN_HEIGHT_PX = 360.0`
  - Settings window constants: `SETTINGS_WINDOW_WIDTH_PX = 660.0`, `SETTINGS_WINDOW_HEIGHT_PX = 600.0`
  - Logs window constants: `LOGS_WINDOW_WIDTH_PX = 640.0`, `LOGS_WINDOW_HEIGHT_PX = 480.0`
  - Single-instance handles on `FanSwitcherApp`: `settings_window: Option<WindowHandle<SettingsView>>`, `logs_window: Option<WindowHandle<LogsView>>`
  - Shared `poll_interval_secs: Arc<AtomicU64>` updated live when `General` tab changes polling interval (telemetry thread reads it inside its `100ms` sleep loop without respawn)
  - Background poller checks `event_log.file_stamp()` and refreshes `log_entries` only when changed, notifying both `FanSwitcherApp` and any open `LogsView`
  - `run_privileged_cmd_with_stdin(args: &[&str], stdin_json: &[u8]) -> Result<String, String>` for `save-profile user1|user2`

- [ ] **Step 1: Implement `settings_view.rs` (`SettingsView`) and `logs_view.rs` (`LogsView`)**
  - `SettingsView`: 2 tabs (`General`, `Fan Curves`).
    - `General`: quick preset buttons (`1s`, `2s`, `3s`, `5s`, `10s`), `-`/`+` stepper (`1..=30s`), live save status, read-only paths (`settings.json` and `events.log`).
    - `Fan Curves`: profile pills (`Factory`, `Quiet`, `Balanced`, `Performance`, `User 1 ✎`, `User 2 ✎`), dynamic channel tabs (`CPU (pwm1)`, `GPU (pwm2)`, `Mid (pwm3)`, ...), read-only preview table for built-in profiles, interactive stepper editor (`Temp -/+`, `Speed -5/-1/+1/+5`, `Factory Min` column, red row highlight + inline error message + disabled `Save` on violation, `Reset to Balanced` / `Reset to Performance`, `Discard`, `Save User 1` / `Save User 2`) for `user1`/`user2`. Uninitialized state shows a clear prompt to run Setup in the main window first.
    - Pressing `Esc` closes only `SettingsWindow`.
  - `LogsView`: filter pills (`All`, `Warnings & Errors`, `Profile Changes`), newest-first scrollable list with short timestamp, color-coded level pill (`INFO`/`WARN`/`ERROR`), source pill, action, wrapped message, empty-state copy, `Refresh` (direct lock-free `EventLog::read_recent(300)`), and `Close`. Pressing `Esc` closes only `LogsWindow`.

- [ ] **Step 2: Refactor `app.rs`, `views.rs`, `main.rs`, and `lib.rs` for compact 3-mode layout & window lifecycle**
  - `Tools ▾` dropdown order: `Settings…`, `View Logs…`, `Refresh Status`, `Check for Updates…`, separator, `Reset to Factory Default`.
  - Telemetry card renders inline clickable `⚠ Warning · View Logs` (amber) or `⚠ Error · View Logs` (red) badge when `latest_alert_level(&self.log_entries)` is `Some(Warn | Error)`; clicking opens/focuses `LogsWindow` pre-filtered to `WarningsAndErrors`.
  - Remove inline Curve Preview table from `views.rs`.
  - Replace 5 mode radios with 3 radios (`Factory Default`, `Auto`, `Manual`) plus indented `Profile` dropdown (`deferred` root-level popup with `stop_propagation` on `mouse_down`, disabled/dimmed when `Factory` or `Auto` is selected).
  - Closing Main Window closes any open `SettingsWindow` and `LogsWindow` handles and calls `cx.quit()`.
  - Opening `Settings…` / `View Logs…` focuses existing handle if still valid, otherwise opens a new window and clears the handle on close.
  - Update `window_dimensions_fit_initialized_view` in `gui_state_tests.rs`.

- [ ] **Step 3: Build, test, and verify headless `asusfanctl` linkage**
  - Run: `cargo test --workspace && cargo build --release --workspace && ldd target/release/asusfanctl`
  - Expected: All tests PASS; release build succeeds with 0 warnings; `ldd` shows zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl`.

- [ ] **Step 4: Commit**
  - Run: `git add crates/asusfangui && git commit -m "feat(gui): redesign compact 3-mode window with Settings and Logs windows"`

---

### Task 7: `100x` Verification Updates, Version Bump (`0.4.0`) & Documentation Sync

**Files:**
- Modify: `crates/asus-fan-core/examples/check_properties.rs`
- Modify: `crates/asus-fan-core/examples/mutate.rs`
- Regenerate: `verify/red/*.txt`, `verify/ledger.tsv`
- Modify: `Cargo.toml`, `Cargo.lock`
- Modify: `crates/asusfanctl/tests/cli_tests.rs` (update `"0.3.0"` assertions to `"0.4.0"`)
- Modify: `README.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, `SECURITY.md`

**Interfaces:**
- Ensures `check_properties.rs` exhaustively covers all 7 `USER_MODES`, verifies `validate_curve_above_factory` rejects below-factory curves, and verifies `EventLog` caps at `300` entries and skips `dry_run` writes.
- Ensures `mutate.rs` updates `TEMP_WORKSPACE_CARGO_TOML` to `0.4.0`, updates `drop-auto-user-mode` target to match the 7-element `USER_MODES`, adds a mutation breaking `validate_curve_above_factory` (`p < floor_pwm` → `false && p < floor_pwm`), lists every new `.rs` file (`event_log.rs`, `settings_store.rs`, `curve_editor.rs`, `logs_model.rs`, `settings_view.rs`, `logs_view.rs`) in `CORE_ADAPTER_FILES`/`GUI_WAIVER_FILES`, and proves `survived=0`.

- [ ] **Step 1: Update `check_properties.rs` and `mutate.rs`**
  - Update `expected_user_modes` in `check_properties.rs` to all 7 `USER_MODES`.
  - Add strict factory-floor rejection check (`validate_curve_above_factory` rejects 1 PWM below floor) and `EventLog` `dry_run`/cap check inside `core-invariants`.
  - Update `mutate.rs` targets, add `factory-floor-validation-bypassed` mutation, bump `TEMP_WORKSPACE_CARGO_TOML` version to `0.4.0`, and include all new `.rs` files in `verify/ledger.tsv` coverage lists.

- [ ] **Step 2: Bump workspace version to `0.4.0` and update tests & docs**
  - Set `version = "0.4.0"` in workspace root `Cargo.toml` and update version assertions in `crates/asusfanctl/tests/cli_tests.rs` (and `updater_tests.rs` / `gui_state_tests.rs` only where representing current version; keep semver test cases valid).
  - Update `README.md` (3-mode UI, Settings & Logs windows, `user1`/`user2`, `save-profile`, `logs`, `events.log`, `~/.config/asusfangui/`), `CONTRIBUTING.md` (new modules/files), `SECURITY.md` (`0.4.x` supported, `save-profile` stdin/sudoers & `events.log`), and `CHANGELOG.md` (`0.4.0` section).

- [ ] **Step 3: Run full verification suite**
  - Run:
    1. `git ls-files '*.py'` (must be empty)
    2. `RUSTFLAGS="-D warnings" cargo test --workspace --all-targets`
    3. `cargo run --quiet -p asus-fan-core --example check_properties` (6/6 PASS)
    4. `cargo run --quiet -p asus-fan-core --example mutate` (`Mutation summary: killed=12, survived=0`)
    5. `cargo build --release --workspace`
    6. `ldd target/release/asusfanctl` (no GUI/graphics/OpenSSL libs)
    7. `bash -n install.sh uninstall.sh`
  - Expected: All 7 checks pass cleanly.

- [ ] **Step 4: Commit**
  - Run: `git add Cargo.toml Cargo.lock crates/ verify/ README.md CONTRIBUTING.md CHANGELOG.md SECURITY.md && git commit -m "chore(release,verify): bump v0.4.0, extend 100x proofs, and update docs"`
