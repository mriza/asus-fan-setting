# v0.5.0 Interactive Curve Canvas, Export/Import & Polish Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the static 8-row curve table in `Settings → Fan Curves` with a ROG-Control-Center-style interactive 2D vector curve canvas + 1-row precision fine-tune bar (Approach A), add validated JSON export/import for `User 1`/`User 2`, and ship the Logs, Settings, CLI, and `EventLog` polish items for `v0.5.0`.

**Architecture:** Pure domain additions live in `asus-fan-core` (`EventLog` UTF-8 self-healing, `clear()`, local timestamp formatting, read-only `ServiceState`, and `ExportedProfile` JSON schema/validation). `asusfanctl` exposes `clear-logs` (17th fixed sudoers entry) and fixes `--dry-run self-update` short-circuiting after privilege validation. `asusfangui` keeps all canvas math, drag clamping, import/export conversion, and clipboard formatting in pure testable modules (`curve_canvas.rs`, `curve_editor.rs`, `logs_model.rs`) while `settings_view.rs` and `logs_view.rs` wire built-in `gpui 0.3.0` canvas, path, and clipboard APIs.

**Tech Stack:** Rust (2021 edition), `gpui 0.3.0`, `chrono 0.4`, `serde`, `serde_json`, `tempfile`, `libc`, `clap`, Bash (`install.sh` / `uninstall.sh`).

**Spec:** [docs/superpowers/specs/2026-12-25-v050-curve-canvas-export-polish-design.md](../specs/2026-12-25-v050-curve-canvas-export-polish-design.md)

## Global Constraints

- **Zero new crate dependencies** in any `Cargo.toml` (reuse `gpui 0.3.0`, `chrono 0.4`, `serde`, `serde_json`, `tempfile`, `libc`).
- **100% English** for all code, comments, UI text, tests, docs, and commit messages.
- **Headless `asusfanctl`:** zero GUI, graphics, or OpenSSL linkage (verified by `ldd target/release/asusfanctl`).
- **Preserve all security & hardware invariants:** strictly read-only system Power Mode, battery-safe NVIDIA dGPU check, immutable `factory_default.json`, zero-wildcard fixed `/etc/sudoers.d/asusfanctl` allowlist (17 entries total including `/usr/local/bin/asusfanctl clear-logs`), `euid == 0 && non-root SUDO_USER` boundary, HTTPS/GitHub redirect allowlist + SHA-256 verification before `install.sh --from-updater`, zero Python files, tags `v0.3.0`/`v0.4.0` untouched.
- **Draft-only import:** never auto-apply or write an imported JSON profile to `/var/lib/asus-fan-ctl` or hwmon before the user clicks `Save`.
- **Approach A strictly:** interactive 2D curve canvas + 1-row precision fine-tune bar directly below the canvas; no Graph/Table toggle.
- **Full local verification suite** (installed locally): `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `check_properties`, `mutate` (`survived=0`), `cargo build --release --workspace`, `ldd target/release/asusfanctl`, `bash -n install.sh uninstall.sh`.

## Review Focus

1. **Non-UTF-8 corruption in `events.log` before the next append:** `EventLog::read_recent` must still return valid surrounding entries, `EventLog::append` must heal the file cleanly, and `LogsView` must keep `Clear` enabled whenever the file on disk has `len > 0` even if 0 entries parse — pinned in Task 1 (`event_log_tests.rs`) and Task 4 (`gui_state_tests.rs` `can_clear_logs`).
2. **Dragging point `idx` rightwards where `factory_floor_pct(new_t) > pts[idx + 1].1`:** `CurveEditorDraft::set_point_clamped` must return `false` and leave `(old_t, old_p)` unchanged rather than creating an unrecoverable monotonic/floor conflict — pinned in Task 4 (`gui_state_tests.rs`).
3. **Hostile or boundary-rounding JSON imports:** imports exceeding `65_536` bytes, having wrong `format`/`version`, extra/missing channels, or any PWM below the interpolated factory floor must be rejected before touching the draft; valid PWM imports where banker's rounding drops `pct_to_pwm(pct)` 1 PWM below `floor_pwm` must lift rounded `%` by `+1` — pinned in Task 2 (`curves_power_tests.rs`) and Task 4 (`gui_state_tests.rs`).
4. **`asusfanctl --dry-run self-update` privilege boundary:** invoking as non-root or as root without a non-root `SUDO_USER` must still fail with `PrivilegeError` (exit code 2); an authorized `--dry-run` call must short-circuit with `status: "dry_run"` without touching the network, running `install.sh`, or writing to `events.log` — pinned in Task 3 (`cli_tests.rs`).
5. **External `Reset` + `Setup` while `SettingsView` is open on `User 1`/`User 2`:** `SettingsView` must clear `draft` when `initialized` flips `true → false` and automatically initialize/reload `draft` when `initialized` flips `false → true` or `factory_curves_fingerprint` changes so edits never use stale factory floors — pinned in Task 4 (`factory_curves_fingerprint` unit test) and wired in Task 5 (`cx.observe`).

---

## File Map

| File | Responsibility |
|---|---|
| `crates/asus-fan-core/src/event_log.rs` | Modify: UTF-8 self-healing in `try_append` & `read_recent`, `clear()`, `format_timestamp_with_offset()`, `format_timestamp_local()` |
| `crates/asus-fan-core/src/watcher.rs` | Modify: `ServiceState`, `parse_systemd_active_state()`, `read_watch_service_state()` |
| `crates/asus-fan-core/src/curves.rs` | Modify: `EXPORT_FORMAT_ID`, `EXPORT_FORMAT_VERSION`, `MAX_IMPORT_FILE_BYTES`, `ExportedProfile`, `serialize_profile_export()`, `parse_and_validate_profile_import()` |
| `crates/asusfanctl/src/lib.rs` | Modify: `Commands::ClearLogs`, `ClearLogsPayload`, `--dry-run self-update` short-circuit |
| `install.sh` | Modify: add `/usr/local/bin/asusfanctl clear-logs` as 17th fixed sudoers entry |
| `crates/asusfangui/src/curve_canvas.rs` | Create: pure coordinate math, hit-testing, and forbidden-floor polygon builder |
| `crates/asusfangui/src/lib.rs` | Modify: expose `pub mod curve_canvas;` |
| `crates/asusfangui/src/curve_editor.rs` | Modify: `factory_points()`, `set_point_clamped()`, `from_imported_curves()`, `to_export_payload()`, `format_save_profile_feedback()`, `factory_curves_fingerprint()` |
| `crates/asusfangui/src/logs_model.rs` | Modify: `format_entries_for_copy()`, `can_clear_logs()` |
| `crates/asusfangui/src/app.rs` | Modify: change `run_privileged_cmd` visibility to `pub(crate)` |
| `crates/asusfangui/src/settings_view.rs` | Modify: interactive `gpui::canvas` curve view, 2D drag, 1-row precision bar, `Import…`/`Export…`, async `ServiceState` badge, `saved_and_applied`/`saved` feedback, auto-refresh on `initialized`/factory change |
| `crates/asusfangui/src/logs_view.rs` | Modify: `format_timestamp_local`, `Copy`, `Clear` with in-window confirmation |
| `crates/asus-fan-core/examples/check_properties.rs` | Modify: add `parse_and_validate_profile_import` below-factory invariant check |
| `crates/asus-fan-core/examples/mutate.rs` | Modify: version `0.5.0`, add `curve_canvas.rs` to `GUI_WAIVER_FILES`, add `import-floor-validation-bypassed` mutation |
| `Cargo.toml`, `README.md`, `CHANGELOG.md`, `verify/ledger.tsv`, `verify/red/*` | Modify/Regenerate: bump workspace to `0.5.0`, sync docs, refresh verification ledger |

---

### Task 1: Core `EventLog` UTF-8 Self-Healing, `clear()`, Local Timestamps & `ServiceState`

**Files:**
- Modify: `crates/asus-fan-core/src/event_log.rs`
- Modify: `crates/asus-fan-core/src/watcher.rs`
- Test: `crates/asus-fan-core/tests/event_log_tests.rs`
- Test: `crates/asus-fan-core/tests/controller_watcher_tests.rs`

**Interfaces:**
- Consumes: `chrono::{DateTime, FixedOffset, Local, TimeZone}`, `tempfile::NamedTempFile`, existing `EventLog::acquire_lock`, `terminate_child`, `AsusFanError`.
- Produces:
  - `EventLog::clear(&self) -> Result<(), AsusFanError>`
  - `event_log::format_timestamp_with_offset(rfc3339: &str, offset: FixedOffset) -> String`
  - `event_log::format_timestamp_local(rfc3339: &str) -> String`
  - `watcher::ServiceState { Active, Inactive, Failed, Unknown }`
  - `watcher::parse_systemd_active_state(raw: &str) -> ServiceState`
  - `watcher::read_watch_service_state() -> ServiceState`

- [ ] **Step 1: Write failing tests in `event_log_tests.rs` and `controller_watcher_tests.rs`**

In `crates/asus-fan-core/tests/event_log_tests.rs`:
- `non_utf8_bytes_do_not_block_append_or_hide_valid_entries`: seed `events.log` with raw bytes containing a valid JSONL entry, invalid UTF-8 bytes (`b"\xff\xfe\n"`), and a second valid JSONL entry. Assert `read_recent(10)` returns both valid entries before any append; call `append(...)`; assert `read_recent(10)` returns 3 entries (newest first) and `fs::read_to_string(log.log_file())` now succeeds (file healed).
- `clear_empties_log_preserves_0644_and_updates_stamp`: append 2 entries, record `stamp_before = log.file_stamp().unwrap()`, call `log.clear().unwrap()`, assert `read_recent(10).is_empty()`, file bytes are empty, permissions are `0o644`, `log.lock_file().exists()`, and `log.file_stamp().unwrap().1 == 0` (different from `stamp_before.1`).
- `format_timestamp_with_offset_handles_offsets_rollover_and_invalid`:
  - `format_timestamp_with_offset("2026-12-31T20:30:05Z", FixedOffset::east_opt(7 * 3600).unwrap()) == "2027-01-01 03:30:05"`
  - `format_timestamp_with_offset("2026-01-01T02:10:00Z", FixedOffset::west_opt(5 * 3600).unwrap()) == "2025-12-31 21:10:00"`
  - `format_timestamp_with_offset("not-a-timestamp", FixedOffset::east_opt(0).unwrap()) == "not-a-timestamp"`
- `format_timestamp_local_formats_valid_rfc3339_and_passes_through_invalid`: valid `"2026-12-25T14:00:00Z"` has length 19 with `YYYY-MM-DD HH:MM:SS` shape; invalid `"bad"` returns `"bad"`.

In `crates/asus-fan-core/tests/controller_watcher_tests.rs`:
- `parse_systemd_active_state_maps_all_states`: assert `"active"` → `Active`, `"  ACTIVE\n"` → `Active`, `"inactive"` → `Inactive`, `"deactivating"` → `Inactive`, `"failed"` → `Failed`, `"activating"` / `"unknown"` / `""` → `Unknown`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p asus-fan-core --test event_log_tests --test controller_watcher_tests`
Expected: FAIL with missing `clear`, `format_timestamp_with_offset`, `format_timestamp_local`, `ServiceState`, `parse_systemd_active_state`.

- [ ] **Step 3: Implement changes in `event_log.rs` and `watcher.rs`**

In `crates/asus-fan-core/src/event_log.rs`:
- In both `try_append` and `read_recent`, replace `fs::read_to_string(self.log_file())` with `fs::read(self.log_file())` + `String::from_utf8_lossy(&bytes)` (keep `NotFound` handling in `try_append`).
- Remove redundant `!line.trim().is_empty()` before `serde_json::from_str::<LogEntry>(line).is_ok()` in `try_append`.
- Extract or share an atomic `0o644` write helper via `NamedTempFile::new_in(&self.state_dir)` + `write_all` + `flush` + `sync_all` + `set_permissions(0o644)` + `persist(self.log_file())`.
- Implement `pub fn clear(&self) -> Result<(), AsusFanError>` acquiring `self.acquire_lock()?` and atomically writing `b""` (mapping `io::Error` to `AsusFanError::Io`).
- Implement `pub fn format_timestamp_with_offset(rfc3339: &str, offset: FixedOffset) -> String` and `pub fn format_timestamp_local(rfc3339: &str) -> String` (delegating to `format_timestamp_with_offset` using `chrono::Local.offset_from_utc_datetime(&dt.naive_utc()).fix()` so historical DST instants render with their own offset).

In `crates/asus-fan-core/src/watcher.rs`:
- Add `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum ServiceState { Active, Inactive, Failed, Unknown }`.
- Implement `pub fn parse_systemd_active_state(raw: &str) -> ServiceState` (trim + ASCII lowercase match).
- Implement `pub fn read_watch_service_state() -> ServiceState` running `systemctl is-active asus-fan-watch.service` with `stdin(Stdio::null())`, piped stdout, `stderr(Stdio::null())`, a 1s polling deadline using `try_wait()` + `terminate_child(&mut child)` on timeout, returning `Unknown` on spawn error, timeout, or read failure.

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p asus-fan-core --test event_log_tests --test controller_watcher_tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -- crates/asus-fan-core/src/event_log.rs crates/asus-fan-core/src/watcher.rs crates/asus-fan-core/tests/event_log_tests.rs crates/asus-fan-core/tests/controller_watcher_tests.rs
git commit -m "feat(core): add EventLog UTF-8 self-healing, clear, local timestamps, and ServiceState"
```

---

### Task 2: Core JSON Profile Export/Import (`asus-fan-core/src/curves.rs`)

**Files:**
- Modify: `crates/asus-fan-core/src/curves.rs`
- Test: `crates/asus-fan-core/tests/curves_power_tests.rs`

**Interfaces:**
- Consumes: `crate::hwmon::sort_channel_names`, `validate_curve`, `validate_curve_above_factory`, `ChannelCurves`, `AsusFanError`, `serde::{Deserialize, Serialize}`, `serde_json`.
- Produces:
  - `curves::EXPORT_FORMAT_ID: &str = "asus-fan-setting-profile"`
  - `curves::EXPORT_FORMAT_VERSION: u32 = 1`
  - `curves::MAX_IMPORT_FILE_BYTES: usize = 65_536`
  - `curves::ExportedProfile { pub format: String, pub version: u32, pub name: String, pub channels: Vec<String>, pub curves: ChannelCurves }`
  - `curves::serialize_profile_export(name: &str, channels: &[String], curves: &ChannelCurves) -> Result<Vec<u8>, AsusFanError>`
  - `curves::parse_and_validate_profile_import(bytes: &[u8], expected_channels: &[String], factory_curves: &ChannelCurves) -> Result<ExportedProfile, AsusFanError>`

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/curves_power_tests.rs`**

- `export_import_round_trip_for_1_2_3_fans`: for 1-fan (`pwm1`), 2-fan (`pwm1`,`pwm2`), and 3-fan (`pwm1`,`pwm2`,`pwm3`) factory curves, generate `balanced` via `generate_custom_profiles`, call `serialize_profile_export("user1", &channels, &curves)`, parse JSON to confirm `format == EXPORT_FORMAT_ID` and `version == 1`, then call `parse_and_validate_profile_import` and assert returned `channels` order and normalized `curves` match exactly.
- `import_rejects_oversized_wrong_format_version_channels_and_invalid_curves`:
  - `vec![b' '; MAX_IMPORT_FILE_BYTES + 1]` → `Err(AsusFanError::InvalidCurve(_))`
  - wrong `format` string → `Err(AsusFanError::InvalidCurve(_))`
  - `version: 2` → `Err(AsusFanError::InvalidCurve(_))`
  - missing channel or extra channel (`pwm3` when expecting `["pwm1","pwm2"]`) → `Err(AsusFanError::InvalidCurve(_))`
  - `profile.channels` mismatching `profile.curves.keys()` → `Err(AsusFanError::InvalidCurve(_))`
  - non-monotonic temperature/PWM → `Err(AsusFanError::InvalidCurve(_))`
  - single point 1 PWM below `factory_curves` → `Err(AsusFanError::InvalidCurve(_))`
  - invalid JSON bytes → `Err(AsusFanError::InvalidCurve(_))`

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p asus-fan-core --test curves_power_tests`
Expected: FAIL with missing `ExportedProfile`, `serialize_profile_export`, `parse_and_validate_profile_import`.

- [ ] **Step 3: Implement export/import constants, struct, and helpers in `crates/asus-fan-core/src/curves.rs`**

- Add `EXPORT_FORMAT_ID`, `EXPORT_FORMAT_VERSION`, `MAX_IMPORT_FILE_BYTES`, and `#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)] pub struct ExportedProfile`.
- `serialize_profile_export`: validate `channels` is non-empty, verify each channel exists in `curves` and passes `validate_curve`, serialize pretty JSON via `serde_json::to_vec_pretty`.
- `parse_and_validate_profile_import`: reject `bytes.len() > MAX_IMPORT_FILE_BYTES`, deserialize `ExportedProfile` (map parse error to `AsusFanError::InvalidCurve`), verify `format` and `version`, normalize/compare sorted channel sets across `expected_channels`, `profile.channels`, and `profile.curves.keys()` via `sort_channel_names`, validate every channel with `validate_curve_above_factory(&profile.curves[ch], &factory_curves[ch])`, and return `ExportedProfile` with `channels` in `expected_channels` order.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test -p asus-fan-core --test curves_power_tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -- crates/asus-fan-core/src/curves.rs crates/asus-fan-core/tests/curves_power_tests.rs
git commit -m "feat(core): add validated JSON export/import schema for custom fan profiles"
```

---

### Task 3: CLI `clear-logs`, `--dry-run self-update` Short-Circuit & 17th Sudoers Entry

**Files:**
- Modify: `crates/asusfanctl/src/lib.rs`
- Modify: `install.sh`
- Test: `crates/asusfanctl/tests/cli_tests.rs`
- Test: `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: `EventLog::clear()` (Task 1), `enforce_sudo_privilege_boundary`.
- Produces:
  - CLI command `asusfanctl clear-logs` emitting `{"ok":true,"action":"clear-logs","status":"dry_run"|"cleared","dry_run":bool}`
  - CLI command `asusfanctl --dry-run self-update` (authorized root + non-root `SUDO_USER`) emitting `{"ok":true,"action":"self-update","status":"dry_run","dry_run":true}`
  - `/etc/sudoers.d/asusfanctl` fixed allowlist with 17 entries including `/usr/local/bin/asusfanctl clear-logs` (0 wildcards)

- [ ] **Step 1: Write failing tests in `cli_tests.rs` and update `expected_sudoers` in `packaging_tests.rs`**

In `crates/asusfanctl/tests/cli_tests.rs`:
- `clear_logs_dry_run_preserves_entries_and_real_run_empties_file`: seed `events.log` via `EventLog::new(&state_dir).append(...)`; invoke `asusfanctl --dry-run --state-dir <dir> clear-logs`, assert exit `0`, JSON `status == "dry_run"`, `dry_run == true`, and log still has 1 entry; invoke without `--dry-run`, assert exit `0`, JSON `status == "cleared"`, `dry_run == false`, and `events.log` is empty (0 bytes, no self-logged entry).
- `clear_logs_rejects_state_dir_under_sudo`: call `run_with(["asusfanctl", "--state-dir", "/tmp/x", "clear-logs"], 0, Some("alice"))`, assert exit code `2`.
- `self_update_dry_run_enforces_privilege_and_short_circuits_without_network`:
  - `run_with(["asusfanctl", "--dry-run", "self-update"], 1000, None)` → exit `2`
  - `run_with(["asusfanctl", "--dry-run", "self-update"], 0, Some("root"))` → exit `2`
  - `run_with(["asusfanctl", "--dry-run", "self-update"], 0, None)` → exit `2`
  - Assert authorized `dry_run = true` (`euid = 0, sudo_user = Some("alice")`) emits `DryRunSelfUpdatePayload { ok: true, action: "self-update", status: "dry_run", dry_run: true }` and returns `Ok(())` without invoking `run_self_update_via_installer`, touching the network, or writing to `events.log` (verify via a focused `#[cfg(test)]` unit test inside `crates/asusfanctl/src/lib.rs` calling a small pure/injectable `self_update_dry_run_payload` or `execute_self_update` helper so `euid = 0` is exercised directly in tests).

In `crates/asus-fan-core/tests/packaging_tests.rs`:
- Update `expected_sudoers` to include `/usr/local/bin/asusfanctl clear-logs` right before `/usr/local/bin/asusfanctl sync`, and assert the comma-separated command list length is `17` with no `*` and no `--state-dir`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p asusfanctl --test cli_tests && cargo test -p asus-fan-core --test packaging_tests`
Expected: FAIL with unrecognized subcommand `clear-logs` and sudoers mismatch (16 vs 17 entries).

- [ ] **Step 3: Implement `Commands::ClearLogs`, `--dry-run self-update` short-circuit, and sudoers entry**

In `crates/asusfanctl/src/lib.rs`:
- Add `ClearLogs` variant to `Commands`.
- Add `ClearLogsPayload<'a>` (`ok`, `action`, `status`, `dry_run`) and `DryRunSelfUpdatePayload<'a>` (`ok`, `action`, `status`, `dry_run`).
- Handle `Commands::ClearLogs`: if `dry_run`, print `status: "dry_run", dry_run: true`; else call `controller.event_log().clear()?` and print `status: "cleared", dry_run: false`.
- Handle `Commands::SelfUpdate`: keep `euid != 0` and non-root `SUDO_USER` validation first; immediately after, if `dry_run`, print `DryRunSelfUpdatePayload { ok: true, action: "self-update", status: "dry_run", dry_run: true }` and return `Ok(())` without calling `run_self_update_via_installer` or appending to `events.log`.

In `install.sh`:
- In `install_sudoers_rule`, insert `/usr/local/bin/asusfanctl clear-logs, ` right before `/usr/local/bin/asusfanctl sync, ` (total 17 fixed entries, zero wildcards).

- [ ] **Step 4: Run tests and shell syntax check**

Run: `cargo test -p asusfanctl --test cli_tests && cargo test -p asus-fan-core --test packaging_tests && bash -n install.sh uninstall.sh`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -- crates/asusfanctl/src/lib.rs crates/asusfanctl/tests/cli_tests.rs install.sh crates/asus-fan-core/tests/packaging_tests.rs
git commit -m "feat(cli): add clear-logs subcommand, fix self-update dry-run, and add 17th sudoers entry"
```

---

### Task 4: Pure GUI Models — `curve_canvas.rs`, `curve_editor.rs` & `logs_model.rs`

**Files:**
- Create: `crates/asusfangui/src/curve_canvas.rs`
- Modify: `crates/asusfangui/src/lib.rs`
- Modify: `crates/asusfangui/src/curve_editor.rs`
- Modify: `crates/asusfangui/src/logs_model.rs`
- Test: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::controller::ActionPayload`, `asus_fan_core::curves::{ChannelCurves, serialize_profile_export, validate_curve_above_factory, pwm_to_pct, pct_to_pwm, interpolate_pwm, min_allowed_pct_for_pwm}`, `asus_fan_core::event_log::{LogEntry, LogLevel}`.
- Produces:
  - `curve_canvas::{TEMP_MIN, TEMP_MAX, PCT_MIN, PCT_MAX, PLOT_PAD_LEFT, PLOT_PAD_RIGHT, PLOT_PAD_TOP, PLOT_PAD_BOTTOM, HIT_RADIUS_PX, PlotRect, compute_plot_rect, data_to_plot, plot_to_data, hit_test_point, forbidden_floor_polygon}`
  - `curve_editor::CurveEditorDraft::{factory_points, set_point_clamped, from_imported_curves, to_export_payload}`
  - `curve_editor::{format_save_profile_feedback, factory_curves_fingerprint}`
  - `logs_model::{format_entries_for_copy, can_clear_logs}`

- [ ] **Step 1: Write failing tests in `crates/asusfangui/tests/gui_state_tests.rs`**

- `curve_canvas_coordinate_transforms_hit_test_and_forbidden_polygon`:
  - `compute_plot_rect(10.0, 20.0, 596.0, 250.0)` applies padding `(40, 16, 14, 26)` → width `540.0`, height `210.0`; degenerate size clamps width/height to `>= 1.0`.
  - `data_to_plot` maps `(0, 0)` to bottom-left and `(105, 100)` to top-right; `plot_to_data` round-trips corners/midpoints and clamps out-of-bounds pixels to `0..=105` / `0..=100`.
  - `hit_test_point` hits inside `HIT_RADIUS_PX = 14.0`, misses outside, picks closest point, and tie-breaks to lowest index.
  - `forbidden_floor_polygon` starts at bottom-left `(x, y + h)`, traces `(0, start_pwm_pct)` through factory points to `(105, end_pwm_pct)`, and closes at bottom-right `(x + w, y + h)`.
- `set_point_clamped_enforces_monotonic_temp_and_sloped_factory_floor`:
  - Dragging temperature clamps to `[prev_t..=next_t]`.
  - Dragging along a rising factory slope computes the floor at `new_t` (not `old_t`) and lifts `pct` cleanly to remain valid.
  - When dragging rightwards makes `factory_floor_pct(new_t) > pts[idx + 1].1`, `set_point_clamped` returns `false` and leaves `(old_t, old_p)` unchanged (no stuck invalid state).
- `from_imported_curves_rejects_below_factory_and_handles_rounding_lift`:
  - Below-factory PWM import returns `Err`.
  - Exact valid PWM import succeeds and guarantees `pct_to_pwm(pct) >= floor_pwm` for every point (even where `pwm_to_pct(floor_pwm)` would round down 1 PWM below `floor_pwm`, lifting `%` by `+1`).
  - `to_export_payload` produces valid bytes accepted by `asus_fan_core::curves::parse_and_validate_profile_import`.
- `save_profile_feedback_and_factory_fingerprint`:
  - `format_save_profile_feedback("User 1", r#"{"ok":true,"status":"saved_and_applied"}"#)` contains `"applied"`.
  - `format_save_profile_feedback("User 1", r#"{"ok":true,"status":"saved"}"#)` contains `"not currently active"`.
  - `format_save_profile_feedback("User 1", "non-json")` returns safe fallback `"Saved User 1 curve successfully."`.
  - `factory_curves_fingerprint` changes when any factory `(temp_c, pwm)` point changes and stays `None` when uninitialized/missing.
- `logs_model_copy_formatter_and_clear_enable_guard`:
  - `format_entries_for_copy(&[], |s| s.to_string()) == ""`.
  - Formatting 2 entries produces `<ts> [<LEVEL>] <source> <action>: <message>` joined by `\n` using the supplied timestamp callback.
  - `can_clear_logs(true, None, false) == false`, `can_clear_logs(true, Some(0), false) == false`, `can_clear_logs(true, Some(42), false) == true` (corrupted non-empty file stays clearable), `can_clear_logs(false, Some(42), true) == false`.

- [ ] **Step 2: Run tests to verify they fail**

Run: `cargo test -p asusfangui --test gui_state_tests`
Expected: FAIL with missing `curve_canvas` module and missing helper functions.

- [ ] **Step 3: Implement `curve_canvas.rs`, export in `lib.rs`, extend `curve_editor.rs` & `logs_model.rs`**

- `crates/asusfangui/src/curve_canvas.rs`: implement constants (`TEMP_MIN = 0.0`, `TEMP_MAX = 105.0`, `PCT_MIN = 0.0`, `PCT_MAX = 100.0`, `PLOT_PAD_LEFT = 40.0`, `PLOT_PAD_RIGHT = 16.0`, `PLOT_PAD_TOP = 14.0`, `PLOT_PAD_BOTTOM = 26.0`, `HIT_RADIUS_PX = 14.0`), `PlotRect`, `compute_plot_rect`, `data_to_plot`, `plot_to_data`, `hit_test_point`, and `forbidden_floor_polygon`.
- `crates/asusfangui/src/lib.rs`: add `pub mod curve_canvas;`.
- `crates/asusfangui/src/curve_editor.rs`:
  - `pub fn factory_points(&self, channel: &str) -> Option<&[(i32, i32)]>` (returns cached `(temp_c, pwm)` points).
  - `pub fn set_point_clamped(&mut self, channel: &str, idx: usize, target_temp: i32, target_pct: i32) -> bool` (monotonic temp clamp, floor at `new_t`, returns `false` unchanged if `floor_pct > max_p`).
  - `pub fn from_imported_curves(imported: &ChannelCurves, status: &StatusPayload) -> Result<Self, String>` (strict `validate_curve_above_factory` per channel, `pwm_to_pct` with `+1%` lift if `pct_to_pwm(pct) < floor_pwm`).
  - `pub fn to_export_payload(&self, profile_name: &str, status: &StatusPayload) -> Result<Vec<u8>, String>` (delegates to `to_pwm_curves` + `serialize_profile_export`).
  - `pub fn format_save_profile_feedback(profile_label: &str, stdout: &str) -> String`.
  - `pub fn factory_curves_fingerprint(status: &StatusPayload) -> Option<BTreeMap<String, Vec<(i32, i32)>>>`.
- `crates/asusfangui/src/logs_model.rs`:
  - `pub fn format_entries_for_copy(entries: &[&LogEntry], fmt_ts: impl Fn(&str) -> String) -> String`.
  - `pub fn can_clear_logs(entries_empty: bool, file_len: Option<u64>, clearing: bool) -> bool` (`!clearing && (!entries_empty || file_len.is_some_and(|n| n > 0))`).

- [ ] **Step 4: Run tests to verify they pass**

Run: `cargo test -p asusfangui --test gui_state_tests`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add -- crates/asusfangui/src/curve_canvas.rs crates/asusfangui/src/lib.rs crates/asusfangui/src/curve_editor.rs crates/asusfangui/src/logs_model.rs crates/asusfangui/tests/gui_state_tests.rs
git commit -m "feat(gui): add curve_canvas math, drag/import/export draft helpers, and log copy/clear models"
```

---

### Task 5: Interactive Curve Canvas, Export/Import & Polish in `SettingsView` and `LogsView`

**Files:**
- Modify: `crates/asusfangui/src/app.rs`
- Modify: `crates/asusfangui/src/settings_view.rs`
- Modify: `crates/asusfangui/src/logs_view.rs`

**Interfaces:**
- Consumes: Task 1 (`EventLog::file_stamp`, `format_timestamp_local`, `ServiceState`, `read_watch_service_state`), Task 2 (`MAX_IMPORT_FILE_BYTES`, `parse_and_validate_profile_import`), Task 3 (`asusfanctl clear-logs`), Task 4 (`curve_canvas::*`, `CurveEditorDraft::*`, `format_save_profile_feedback`, `factory_curves_fingerprint`, `format_entries_for_copy`, `can_clear_logs`).
- Produces: complete `v0.5.0` interactive `SettingsView` and polished `LogsView`.

- [ ] **Step 1: Expose `pub(crate) fn run_privileged_cmd` in `crates/asusfangui/src/app.rs`**

Change `fn run_privileged_cmd` to `pub(crate) fn run_privileged_cmd` so `LogsView` can dispatch `run_privileged_cmd(&["clear-logs"])`.

- [ ] **Step 2: Upgrade `crates/asusfangui/src/settings_view.rs` to Approach A interactive curve canvas + Export/Import + Polish**

- Add fields on `SettingsView`:
  - `selected_point_idx: usize` (default `0`, reset/clamped on profile/channel switch)
  - `dragging_point: Option<usize>` (cleared on mouse up / mouse up out / profile or channel switch)
  - `last_plot_rect: Rc<Cell<Option<PlotRect>>>` (updated inside `gpui::canvas` prepaint/paint)
  - `watch_service_state: Option<ServiceState>` (queried asynchronously on open via `thread::spawn(|| read_watch_service_state())`)
  - `last_initialized: bool` and `last_factory_fingerprint: Option<BTreeMap<String, Vec<(i32, i32)>>>`
- Inside `cx.observe(&app, ...)` (using a proper `|this, app, cx|` closure):
  - When `initialized` flips `false → true`, create `this.draft` if editing `user1`/`user2`.
  - When `initialized` flips `true → false`, clear `this.draft`, `this.dragging_point`, and `this.curve_save_status`.
  - When `factory_curves_fingerprint(&status)` changes while `initialized` stays `true`, reload `this.draft` from the new `status` (if editing `user1`/`user2`), clear `this.dragging_point`, and set `curve_save_status = Some((false, "Factory Default curve changed; draft reloaded.".into()))`.
- In `General` tab: add a read-only `Background Watcher Service (read-only)` card showing `asus-fan-watch.service` and colored status pill (`Active` green, `Inactive` muted, `Failed` red, `Unknown` amber, or `Checking…` while loading).
- In `Fan Curves` tab:
  - Replace both `render_readonly_curve_table` and the 8-row editable table in `render_editable_curve_editor` with a single vector canvas card (`w_full()`, `h(px(250.0))`) using `gpui::canvas` + `PathBuilder::stroke` / `PathBuilder::fill` + `Window::paint_path`:
    - Horizontal gridlines at `0%, 25%, 50%, 75%, 100%` and vertical gridlines at `0°C, 20°C, 40°C, 60°C, 80°C, 100°C` with subtle labels (`TEXT_MUTED`).
    - When viewing any non-`factory` profile: red-tinted closed forbidden-floor polygon (`forbidden_floor_polygon`) + dashed Factory Default reference polyline.
    - Translucent blue fill below active curve + `2.5px` stroke (`BG_BTN_PRIMARY`/`TEXT_ACCENT`, or `TEXT_MUTED` for `factory`).
    - Hairline crosshair through `selected_point_idx`.
    - 8 circular handles (`10px` diameter normal, `14px` selected/dragging, red if violating).
    - Wire `on_mouse_down(MouseButton::Left)`, `on_mouse_move`, `on_mouse_up(MouseButton::Left)`, and `on_mouse_up_out(MouseButton::Left)` using `last_plot_rect` + `hit_test_point` + `plot_to_data` + `draft.set_point_clamped`.
  - Compact legend strip above/inside canvas card (`active profile` + `Factory Default (min floor)` when non-factory).
  - 1-row precision fine-tune bar directly below canvas: `‹ Prev`, `Pt #N`, `Next ›`, read-only `Temp / Speed / PWM` (or editable `Temp -/+`, `Speed -5/-1/+1/+5`, `Floor ≥ XX%` for `user1`/`user2`), plus inline red violation line showing violating point number if any.
  - On `user1`/`user2`, add `Import…` and `Export…` secondary buttons above the canvas (keeping unified bottom footer unchanged):
    - `Export…`: `draft.to_export_payload` → `cx.prompt_for_new_path` → write bytes on background thread, silent no-op on cancel.
    - `Import…`: `cx.prompt_for_paths` (`files: true, directories: false, multiple: false`) → check file size `<= MAX_IMPORT_FILE_BYTES` before reading → `parse_and_validate_profile_import` → `CurveEditorDraft::from_imported_curves` → replace `self.draft` only (never auto-save/apply) with `"Imported into draft. Review and click Save to apply."`.
- In `save_draft`: pass `Ok(stdout)` into `format_save_profile_feedback(display, &stdout)`.

- [ ] **Step 3: Upgrade `crates/asusfangui/src/logs_view.rs`**

- Switch row timestamp display from `format_timestamp_short` to `asus_fan_core::event_log::format_timestamp_local(&entry.timestamp)` (remove unused import; clean up `format_timestamp_short` if unused or keep tested).
- Add fields `confirming_clear: bool`, `clearing: bool`, `status_msg: Option<(bool, String)>`.
- Add footer **Copy** button (`btn-logs-copy`, disabled when `filtered.is_empty()`): formats via `format_entries_for_copy(&filtered, format_timestamp_local)` and calls `cx.write_to_clipboard(ClipboardItem::new_string(text))`, setting `status_msg`.
- Add footer **Clear** button (`btn-logs-clear`, enabled per `can_clear_logs(entries_snapshot.is_empty(), file_len, self.clearing)` where `file_len = app.event_log.file_stamp().map(|(_, len)| len)`): toggles `confirming_clear = true` to show inline confirmation bar/overlay (`Cancel` + danger `Clear Logs`). Confirming spawns `run_privileged_cmd(&["clear-logs"])` on a background thread, then calls `app.refresh_logs(cx)` and updates `status_msg`.

- [ ] **Step 4: Run formatting, clippy, and workspace tests**

Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace`
Expected: PASS with 0 warnings and 0 formatting diffs.

- [ ] **Step 5: Commit**

```bash
git add -- crates/asusfangui/src/app.rs crates/asusfangui/src/settings_view.rs crates/asusfangui/src/logs_view.rs crates/asusfangui/src/logs_model.rs
git commit -m "feat(gui): implement interactive curve canvas, JSON import/export, and Settings/Logs polish"
```

---

### Task 6: `100x` Verification, Mutation Coverage, Version Bump `0.5.0` & Docs Sync

**Files:**
- Modify: `crates/asus-fan-core/examples/check_properties.rs`
- Modify: `crates/asus-fan-core/examples/mutate.rs`
- Modify: `Cargo.toml`
- Modify: `README.md`
- Modify: `CHANGELOG.md`
- Regenerate: `verify/ledger.tsv`, `verify/red/*`

**Interfaces:**
- Consumes: all changes from Tasks 1–5.
- Produces: verified `v0.5.0` release candidate ready for manual testing / tagging.

- [ ] **Step 1: Add import floor invariant to `check_properties.rs` and update `mutate.rs`**

- In `crates/asus-fan-core/examples/check_properties.rs`: add a `core-invariants` check serializing a curve dropped 1 PWM below `FACTORY_PWM1` and asserting `parse_and_validate_profile_import` rejects it.
- In `crates/asus-fan-core/examples/mutate.rs`:
  - Bump `TEMP_WORKSPACE_CARGO_TOML` version from `"0.4.0"` to `"0.5.0"`.
  - Add `"crates/asusfangui/src/curve_canvas.rs"` to `GUI_WAIVER_FILES`.
  - Add mutation `import-floor-validation-bypassed` (property `core-invariants`, file `crates/asus-fan-core/src/curves.rs`, replacing the `validate_curve_above_factory(&profile.curves[ch], &factory_curves[ch])` call in `parse_and_validate_profile_import` with `validate_curve(&profile.curves[ch])`).
  - Update `core-invariants` ledger description to mention JSON import floor validation, UTF-8 self-healing `EventLog`, and `ServiceState`.

- [ ] **Step 2: Bump workspace version to `0.5.0` and update `README.md` & `CHANGELOG.md`**

- Update `[workspace.package] version = "0.5.0"` in `Cargo.toml`.
- Update `README.md` to document the interactive curve canvas (drag + 1-row precision bar), `User 1`/`User 2` JSON Export/Import, local timestamps + Copy/Clear Logs (17-entry sudoers allowlist), read-only `asus-fan-watch.service` status badge, and Stage 2 (`v0.6.0` System Tray) note.
- Add `## [0.5.0] - 2026-12-25` section to `CHANGELOG.md`.

- [ ] **Step 3: Run the full local verification gate**

Run:
```bash
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && cargo run --release -p asus-fan-core --example check_properties && cargo run --release -p asus-fan-core --example mutate && cargo build --release --workspace && ldd target/release/asusfanctl && bash -n install.sh uninstall.sh
```
Expected:
- `fmt`: 0 diffs
- `clippy`: 0 warnings
- `test`: all workspace tests pass
- `check_properties`: all invariants pass
- `mutate`: `survived=0` (all mutations killed including `import-floor-validation-bypassed`)
- `ldd target/release/asusfanctl`: no `libX11`, `libwayland`, `libvulkan`, `libEGL`, `libgtk`, `libssl`, `libcrypto` linkage
- `bash -n`: exit 0

- [ ] **Step 4: Commit verification, version bump, and docs**

```bash
git add -- Cargo.toml Cargo.lock README.md CHANGELOG.md crates/asus-fan-core/examples/check_properties.rs crates/asus-fan-core/examples/mutate.rs verify/ledger.tsv verify/red
git commit -m "chore(release): bump v0.5.0, add import mutation check, and sync docs"
```
