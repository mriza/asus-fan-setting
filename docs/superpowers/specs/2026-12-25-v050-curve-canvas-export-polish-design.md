# v0.5.0 Design Specification — Interactive Fan Curve Canvas, JSON Export/Import, and Polish

- **Status:** Draft (pending user approval)
- **Target Release:** `v0.5.0` (Stage 1 of 2; System Tray indicator for KDE/GNOME via SNI is deferred to `v0.6.0`)
- **Date:** 2026-12-25
- **New Crate Dependencies:** **None** (zero changes to `Cargo.toml` dependencies; reuses `gpui 0.3.0` built-ins, `chrono 0.4`, `serde`, `serde_json`, `tempfile`, and `libc`)

---

## 1. Intent & Why

After shipping `v0.4.0` (compact 3-mode main window, `Settings` and `Logs` windows, `user1`/`user2` custom profiles, and bounded backend `events.log`), both `install.sh` and `uninstall.sh` were manually verified on Fedora KDE. The next user-facing bottleneck is the `Fan Curves` tab inside `Settings`, which currently renders an 8-row numeric table for both read-only previews and custom curve editing. Users asked for a ROG-Control-Center-style graphical curve editor where points can be dragged directly, paired with practical polish items across Logs, Settings, CLI, and `EventLog`.

`v0.5.0` delivers this upgrade cleanly with zero new dependencies while preserving every security, hardware-safety, and headless-CLI invariant established in `v0.3.0` and `v0.4.0`.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Interactive 2D Curve Canvas (Approach A):** Replace the 8-row numeric table in `Settings → Fan Curves` with a ROG-Control-Center-style vector curve canvas rendered via `gpui::canvas` and `PathBuilder`, paired with a compact 1-row precision fine-tune bar directly below the canvas. No Graph/Table toggle.
2. **Direct Point Dragging:** Support 2D mouse dragging (`temp_c`, `pct`) on `User 1` and `User 2` points with live monotonic clamping and Factory Default floor enforcement, plus click-to-inspect on read-only built-in profiles (`Factory`, `Quiet`, `Balanced`, `Performance`).
3. **JSON Export/Import for Custom Profiles:** Allow exporting and importing `User 1`/`User 2` curves via XDG Desktop Portal file dialogs (`gpui::App::prompt_for_new_path` / `prompt_for_paths`). Imports load into the Settings draft only for review and require clicking `Save` to persist or apply.
4. **Logs Window Polish:** Display timestamps in the user's local timezone (with RFC 3339 preserved on disk), add **Copy** (clipboard plain-text export of the currently filtered entries), and add **Clear** (in-window confirmation calling a fixed privileged `asusfanctl clear-logs` command).
5. **Settings & Core Polish:**
   - Display a read-only `asus-fan-watch.service` status badge in `Settings → General` (queried asynchronously).
   - Distinguish `saved_and_applied` vs `saved` feedback after saving `User 1`/`User 2` (using the existing `ActionPayload.status` field returned by `asusfanctl save-profile`).
   - Auto-refresh the `SettingsView` curve draft when `initialized` transitions `false → true` or when the `factory` curve changes externally (e.g., after `Reset` + `Setup`).
   - Self-heal non-UTF-8 corruption in `EventLog::try_append` using `fs::read` + `String::from_utf8_lossy`.
   - Fix `asusfanctl --dry-run self-update` so it short-circuits cleanly after root and non-root `SUDO_USER` validation without touching the network or running `install.sh`.

### Non-Goals (`v0.6.0` / Deferred)
- System Tray / StatusNotifierItem (SNI) indicator for KDE Plasma and GNOME AppIndicator (explicitly scoped to Stage 2, `v0.6.0`).
- Live temperature dot / cursor overlay inside the Settings curve canvas.
- Adding new profiles beyond `factory`, `quiet`, `balanced`, `performance`, `user1`, and `user2`.
- Adding a Graph/Table view switcher in `Fan Curves`.
- Recapturing `assets/*.png` screenshots (may be done manually after implementation).
- Moving or modifying existing Git tags `v0.3.0` or `v0.4.0`.

### Anti-Goals (Must Never Happen)
- **Never** auto-apply or write an imported JSON profile to `/var/lib/asus-fan-ctl` or hwmon before the user clicks `Save`.
- **Never** allow a curve point below the interpolated `Factory Default` PWM floor to pass backend validation or be saved via UI or JSON import.
- **Never** allow corrupted/non-UTF-8 bytes in `events.log` to permanently block future `EventLog::append` calls.
- **Never** touch the network or invoke `install.sh` when `asusfanctl --dry-run self-update` is run.
- **Never** make `events.log` world-writable or add wildcards to `/etc/sudoers.d/asusfanctl`.
- **Never** regress `v0.4.0` invariants: headless `asusfanctl` (zero GUI/graphics/OpenSSL linkage), strictly read-only system Power Mode, battery-safe NVIDIA dGPU check, immutable `factory_default.json`, `euid == 0 && SUDO_USER` boundary, HTTPS/GitHub redirect allowlist + SHA-256 verification for self-update, and zero Python files.

---

## 3. Approaches Considered

| Decision | Chosen | Rejected & Why |
|---|---|---|
| Curve editor UX | **Approach A:** Full interactive 2D curve canvas + 1-row precision fine-tune bar (selected explicitly by user) | **Approach B:** Graph + Table toggle — adds redundant UI complexity and keeps the table users asked to replace. |
| File pickers & clipboard | Built-in `gpui 0.3.0` APIs (`prompt_for_paths`, `prompt_for_new_path`, `write_to_clipboard`) | Adding `rfd` / `arboard` crates — unnecessary new dependencies and extra Linux link surface. |
| Privileged Clear Logs | New `asusfanctl clear-logs` subcommand + 17th fixed entry in `/etc/sudoers.d/asusfanctl` | Making `events.log` world-writable — breaks the root-owned state security boundary. |
| Local timezone formatting | `asus_fan_core::event_log::format_timestamp_local` + deterministic `format_timestamp_with_offset` | Adding `chrono` to `crates/asusfangui/Cargo.toml` — duplicates an existing core dependency. |
| Self-update dry-run | Short-circuit inside `Commands::SelfUpdate` after privilege checks | Bypassing privilege checks on `--dry-run` — would mask `PrivilegeError` behavior tests. |

---

## 4. Detailed Backend & CLI Specification

### 4.1 `crates/asus-fan-core/src/event_log.rs`
1. **UTF-8 self-healing in `try_append` and `read_recent`:**
   - In both `try_append` and `read_recent`, replace `fs::read_to_string(self.log_file())` with `fs::read(self.log_file())` and convert via `String::from_utf8_lossy(&bytes)` *(minor builder-check refinement: prevents corrupted bytes from hiding valid entries in `LogsView` prior to the next append)*.
   - Drop the redundant `!line.trim().is_empty()` check before `serde_json::from_str::<LogEntry>(line).is_ok()` in `try_append` (empty/whitespace lines already fail JSON deserialization).
   - Valid JSONL lines before/after corrupted non-UTF-8 bytes are preserved in `try_append` and remain readable in `read_recent`; malformed lines are skipped on read and cleanly dropped on rewrite.
2. **Clear log API:**
   - Add `pub fn clear(&self) -> Result<(), AsusFanError>`:
     - Acquires `.events.lock` via `acquire_lock()`.
     - Atomically writes an empty payload (`b""`) with mode `0o644` via `NamedTempFile::new_in(&self.state_dir)` + `sync_all()` + `set_permissions(0o644)` + `persist(self.log_file())`.
     - Maps I/O errors to `AsusFanError::Io`.
   - `clear()` preserves `.events.lock` and file permissions (`0644`) so `asusfangui` can continue lock-free reads and `file_stamp()` immediately observes the new size/mtime.
3. **Local timezone formatting helpers:**
   - Add `pub fn format_timestamp_with_offset(rfc3339: &str, offset: chrono::FixedOffset) -> String`:
     - Parses `rfc3339` via `chrono::DateTime::parse_from_rfc3339(rfc3339)`.
     - On `Ok(dt)`, converts to `dt.with_timezone(&offset)` and formats as `"%Y-%m-%d %H:%M:%S"`.
     - On `Err(_)`, returns `rfc3339.to_string()` unchanged.
   - Add `pub fn format_timestamp_local(rfc3339: &str) -> String`:
     - Parses `rfc3339` via `chrono::DateTime::parse_from_rfc3339(rfc3339)` and delegates to `format_timestamp_with_offset` using the instant's own local offset (`chrono::TimeZone::offset_from_utc_datetime(&chrono::Local, &dt.naive_utc()).fix()`) so historical DST instants render accurately rather than using today's offset.
     - On `Err(_)`, returns `rfc3339.to_string()` unchanged.
   - Existing `events.log` format remains UTC RFC 3339 on disk; only display formatting changes.

### 4.2 `crates/asus-fan-core/src/watcher.rs`
1. Add read-only service health enum and helpers:
   ```rust
   #[derive(Debug, Clone, Copy, PartialEq, Eq)]
   pub enum ServiceState {
       Active,
       Inactive,
       Failed,
       Unknown,
   }

   pub fn parse_systemd_active_state(raw: &str) -> ServiceState
   pub fn read_watch_service_state() -> ServiceState
   ```
2. `parse_systemd_active_state` trims ASCII whitespace and compares case-insensitively:
   - `"active"` → `ServiceState::Active`
   - `"inactive"` | `"deactivating"` → `ServiceState::Inactive`
   - `"failed"` → `ServiceState::Failed`
   - anything else → `ServiceState::Unknown`
3. `read_watch_service_state()`:
   - Runs `systemctl is-active asus-fan-watch.service` with `stdin(Stdio::null())`, piped stdout, `stderr(Stdio::null())`.
   - Enforces a **1-second timeout** (polling `try_wait()` in short slices and calling `terminate_child(&mut child)` on timeout, reusing the existing helper in `watcher.rs`).
   - Returns `ServiceState::Unknown` if `systemctl` is missing, fails to spawn, times out, or produces unexpected output.
   - Strictly read-only: never starts, stops, restarts, or modifies systemd units.

### 4.3 `crates/asus-fan-core/src/curves.rs`
1. Constants:
   - `pub const EXPORT_FORMAT_ID: &str = "asus-fan-setting-profile";`
   - `pub const EXPORT_FORMAT_VERSION: u32 = 1;`
   - `pub const MAX_IMPORT_FILE_BYTES: usize = 65_536;`
2. Schema:
   ```rust
   #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
   pub struct ExportedProfile {
       pub format: String,
       pub version: u32,
       pub name: String,
       pub channels: Vec<String>,
       pub curves: ChannelCurves,
   }
   ```
   Each curve entry in `curves` maps a channel key (e.g. `"pwm1"`) to 8 `(temp_c, pwm)` pairs.
3. Helpers:
   - `pub fn serialize_profile_export(name: &str, channels: &[String], curves: &ChannelCurves) -> Result<Vec<u8>, AsusFanError>`:
     - Builds `ExportedProfile` with `format: EXPORT_FORMAT_ID.to_string()`, `version: EXPORT_FORMAT_VERSION`, `name: name.to_string()`, `channels: channels.to_vec()`, `curves: curves.clone()`.
     - Validates every channel in `channels` exists in `curves` and passes `validate_curve`.
     - Serializes pretty JSON via `serde_json::to_vec_pretty`.
   - `pub fn parse_and_validate_profile_import(bytes: &[u8], expected_channels: &[String], factory_curves: &ChannelCurves) -> Result<ExportedProfile, AsusFanError>`:
     - Rejects `bytes.len() > MAX_IMPORT_FILE_BYTES` with `AsusFanError::InvalidCurve`.
     - Deserializes `ExportedProfile` via `serde_json::from_slice`; maps parse errors to `AsusFanError::InvalidCurve`.
     - Verifies `profile.format == EXPORT_FORMAT_ID` and `profile.version == EXPORT_FORMAT_VERSION`.
     - Verifies exact channel set match between `profile.channels`, `profile.curves.keys()`, and `expected_channels` (no missing or extra channels; deterministic order check via sorted channel list).
     - Validates every channel via `validate_curve_above_factory(&profile.curves[ch], &factory_curves[ch])`.
     - Returns normalized `ExportedProfile` with `channels` in `expected_channels` order.

### 4.4 `crates/asusfanctl/src/lib.rs` & `install.sh`
1. **New `Commands::ClearLogs` subcommand (`clear-logs`):**
   - Payload:
     ```rust
     #[derive(Debug, Serialize)]
     struct ClearLogsPayload<'a> {
         ok: bool,
         action: &'a str,
         status: &'a str,
         dry_run: bool,
     }
     ```
   - When `dry_run` is `true`, returns `ClearLogsPayload { ok: true, action: "clear-logs", status: "dry_run", dry_run: true }` without modifying `events.log`.
   - Otherwise calls `controller.event_log().clear()?` and returns `ClearLogsPayload { ok: true, action: "clear-logs", status: "cleared", dry_run: false }`.
   - Note: `clear-logs` intentionally leaves the log empty rather than immediately writing a `"cleared"` info entry into the freshly emptied file.
   - `enforce_sudo_privilege_boundary` continues rejecting `--state-dir` when `euid == 0` with a non-root `SUDO_USER`.
2. **Fix `--dry-run self-update` short-circuit:**
   - Inside `Commands::SelfUpdate`, **after** confirming `euid == 0` and validating a non-root `SUDO_USER`:
     - If `dry_run` is `true`, print a JSON `SelfUpdateResult` payload with `status: "dry_run"` (or a minimal `DryRunSelfUpdate` JSON matching `ok: true, action: "self-update", status: "dry_run", dry_run: true`) and return `Ok(())` without calling `run_self_update_via_installer`, touching the network, or writing to `events.log`.
     - When `dry_run` is `false`, preserve existing behavior unchanged.
   - Note for builder: verify `SelfUpdateResult`'s existing fields in `crates/asus-fan-core/src/updater.rs` so the dry-run payload matches its exact schema or uses a dedicated payload consistent with `clear-logs`.
3. **`install.sh` sudoers allowlist:**
   - Append `/usr/local/bin/asusfanctl clear-logs` as the **17th fixed entry** in `install_sudoers_rule`.
   - Zero wildcards, no `--state-dir`, validated with `visudo -cf` before atomic replace.

---

## 5. Detailed Frontend & UX Specification (`asusfangui`)

### 5.1 Pure Math Module: `crates/asusfangui/src/curve_canvas.rs`
Keep all coordinate transforms and hit-testing pure and unit-testable (no GPUI window required):

- Axis ranges: `TEMP_MIN = 0.0`, `TEMP_MAX = 105.0` (°C); `PCT_MIN = 0.0`, `PCT_MAX = 100.0` (%).
- Plot padding inside canvas bounds: `PLOT_PAD_LEFT = 40.0`, `PLOT_PAD_RIGHT = 16.0`, `PLOT_PAD_TOP = 14.0`, `PLOT_PAD_BOTTOM = 26.0`.
- Hit-test radius: `HIT_RADIUS_PX = 14.0`.
- Types & functions:
  - `pub struct PlotRect { pub x: f32, pub y: f32, pub width: f32, pub height: f32 }`
  - `pub fn compute_plot_rect(origin_x: f32, origin_y: f32, width: f32, height: f32) -> PlotRect` (clamps width/height to `>= 1.0`).
  - `pub fn data_to_plot(plot: PlotRect, temp_c: i32, pct: i32) -> (f32, f32)` (maps `(0, 0)` to bottom-left `(x, y + height)` and `(105, 100)` to top-right `(x + width, y)`).
  - `pub fn plot_to_data(plot: PlotRect, px_x: f32, px_y: f32) -> (i32, i32)` (rounds to nearest integer and clamps to `0..=105` and `0..=100`).
  - `pub fn hit_test_point(plot: PlotRect, points: &[(i32, i32)], px_x: f32, px_y: f32, radius_px: f32) -> Option<usize>` (returns the closest point within `radius_px`; tie-breaks deterministically by lowest index).
  - `pub fn forbidden_floor_polygon(plot: PlotRect, factory_points: &[(i32, i32)]) -> Vec<(f32, f32)>` (builds closed polygon along the factory curve down to the plot bottom edge from `x=0°C` to `x=105°C`, clamped at endpoints to match `interpolate_pwm` endpoint behavior).

### 5.2 Draft Model Extensions: `crates/asusfangui/src/curve_editor.rs`
1. `pub fn set_point_clamped(&mut self, channel: &str, idx: usize, target_temp: i32, target_pct: i32) -> bool`:
   - Bounds-checks `channel` and `idx`.
   - Clamps `temp_c` monotonically to neighbor bounds:
     - `min_t = if idx == 0 { 0 } else { pts[idx - 1].0 }`
     - `max_t = if idx + 1 >= pts.len() { 105 } else { pts[idx + 1].0 }`
     - `new_t = target_temp.clamp(min_t, max_t)`
   - Computes the Factory Default floor at `new_t` (using `interpolate_pwm(factory, new_t)` → `min_allowed_pct_for_pwm`), not the old `temp_c`, so dragging left/right along a sloped factory curve never produces a stuck invalid state.
   - Clamps `pct` monotonically and at or above the floor:
     - `prev_p = if idx == 0 { 0 } else { pts[idx - 1].1 }`
     - `max_p = if idx + 1 >= pts.len() { 100 } else { pts[idx + 1].1 }`
     - `min_p = prev_p.max(floor_pct).min(max_p)`
     - `new_p = target_pct.clamp(min_p, max_p)`
     - **Edge case:** if `floor_pct > max_p` (e.g., dragging right under a ceiling set by point `idx + 1`), fall back to keeping the previous `(old_t, old_p)` unchanged and return `false` so dragging never creates an unrecoverable monotonic/floor conflict.
   - Updates `pts[idx] = (new_t, new_p)` and returns `true` if the point changed.
2. `pub fn from_imported_curves(imported: &ChannelCurves, status: &StatusPayload) -> Result<Self, String>`:
   - Validates `status.curves["factory"]` exists and contains every channel in `status.channels` (or `imported.keys()`).
   - Runs strict `validate_curve_above_factory` per channel (rejects below-factory or non-monotonic imports instead of silently clamping them).
   - Converts PWM values to rounded percentages via `pwm_to_pct`, then double-checks each point satisfies `pct_to_pwm(pct) >= floor_pwm` (lifting by +1% if banker's rounding would drop 1 PWM below the factory floor, returning `Err` only if impossible within `0..=100%`).
   - Returns `CurveEditorDraft` ready to replace `self.draft` (never mutates backend state).
3. `pub fn to_export_payload(&self, profile_name: &str, status: &StatusPayload) -> Result<Vec<u8>, String>`:
   - Reuses `to_pwm_curves(status)?` to guarantee exported JSON is strictly valid and above factory, then delegates to `asus_fan_core::curves::serialize_profile_export`.

### 5.3 Interactive Curve Canvas & Precision Bar (`crates/asusfangui/src/settings_view.rs`)
Replaces both `render_readonly_curve_table` and the 8-row editable table in `render_editable_curve_editor`:

1. **Canvas layout (`~596×250px`, full card width, `h(px(250.0))`):**
   - Rendered with `gpui::canvas` + `PathBuilder::stroke` / `PathBuilder::fill` + `Window::paint_path`.
   - Dark plot card (`BG_CARD` background, `BORDER_SUBTLE` 1px border, rounded corners).
   - Gridlines at Y = `0%, 25%, 50%, 75%, 100%` and X = `0°C, 20°C, 40°C, 60°C, 80°C, 100°C` with subtle axis labels (`TEXT_MUTED`, positioned cleanly in the padding gutter).
   - **Forbidden floor region** (shown when viewing any non-`factory` profile or editing `user1`/`user2`): closed polygon under the `Factory Default` curve filled with subtle red tint (e.g. `rgba(0xef444424)`), plus a dashed Factory Default reference polyline (drawn via short stroke segments in `TEXT_MUTED` / `BORDER_SUBTLE`).
   - **Active curve area fill:** translucent blue fill (`rgba(0x3b82f62e)`) beneath the curve down to 0%.
   - **Active curve stroke:** `2.5px` smooth polyline in `BG_BTN_PRIMARY` / `TEXT_ACCENT` (or `TEXT_MUTED` when viewing `Factory Default` directly).
   - **Crosshair:** subtle vertical + horizontal dashed/thin hairline lines through the currently selected point index (`selected_point_idx`).
   - **8 circular control handles:**
     - Normal point: `10px` diameter filled circle with subtle dark ring.
     - Selected/dragging point: `14px` diameter with bright highlight ring.
     - Violating point (defensive rendering if a draft ever enters an error state): red fill (`TEXT_ERROR`).
2. **Mouse interaction:**
   - Canvas tracks its last painted `PlotRect` (stored in a `Cell<Option<PlotRect>>` or `Rc<Cell<Option<PlotRect>>>` updated inside the `gpui::canvas` prepaint/paint callback).
   - `on_mouse_down(MouseButton::Left)`:
     - Converts window position to `PlotRect` hit test (`HIT_RADIUS_PX = 14.0`).
     - If a handle is hit: selects `selected_point_idx = idx`.
     - If on an editable profile (`user1`/`user2`) and `!self.saving`: sets `dragging_point = Some(idx)`.
     - On read-only built-in profiles (`factory`, `quiet`, `balanced`, `performance`): click selects the handle for inspection only (no drag).
   - `on_mouse_move`:
     - Only active when `dragging_point == Some(idx)` on an editable profile and `!self.saving`.
     - Maps cursor position via `plot_to_data(plot_rect, x, y)` and calls `draft.set_point_clamped(&channel, idx, target_t, target_p)`.
     - Clears stale `curve_save_status` and calls `cx.notify()`.
   - `on_mouse_up(MouseButton::Left)` and `on_mouse_up_out(MouseButton::Left)`:
     - Clears `dragging_point = None`.
   - Switching `selected_profile` or `selected_channel` resets `dragging_point = None` and preserves/clamps `selected_point_idx` to `0..len` (default `0`).
3. **1-row Precision Fine-Tune Bar directly below canvas:**
   - Shows `‹ Prev` / `Next ›` buttons to step `selected_point_idx` (`0..=7`), badge `Pt #N` (1-indexed).
   - For **read-only profiles**: displays `Temp: XX°C`, `Speed: YY%`, `PWM: ZZZ` (plus `Floor ≥ FF%` for non-factory profiles).
   - For **editable profiles (`user1`/`user2`)**:
     - `Temp` steppers: `−` / `XX°C` / `+` (reusing `step_temp`).
     - `Speed` steppers: `-5` / `-1` / `YY%` / `+1` / `+5` (reusing `step_pct`).
     - Read-only `Floor ≥ FF%` indicator (`TEXT_ERROR` if currently violating).
   - Directly beneath the 1-row bar: if the selected point (or any point) has a violation, display the concise inline red validation error line (including the violating point number if it is not the currently selected point, so users are never confused why `Save` is disabled).
4. **Compact Legend line** above or inside the top edge of the canvas card: active profile swatch + `Factory Default (min floor)` swatch when applicable.
5. **Export / Import buttons on `User 1` / `User 2`:**
   - Place `Import…` and `Export…` secondary buttons in the curve editor header row (next to the channel tabs or right-aligned above the canvas) so the unified footer bar remains uncluttered (`Reset to Balanced/Performance`, `Discard`, `Save User 1/2`, `Close`).
   - **Export…** (`on_click`):
     - Calls `draft.to_export_payload(&self.selected_profile, &status)`.
     - Calls `cx.prompt_for_new_path(default_dir, Some(&format!("{}-fan-curve.json", self.selected_profile)))` (default directory: user `$HOME` or `/tmp` fallback).
     - On `Ok(Ok(Some(path)))`, writes bytes via `fs::write` (on a background thread or directly since payload is `< 64 KiB`) and shows success/error feedback in `curve_save_status`.
     - Canceling the dialog (`Ok(Ok(None))`) is a silent no-op.
   - **Import…** (`on_click`):
     - Calls `cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Import Fan Curve JSON".into()) })`.
     - On `Ok(Ok(Some(paths)))` with first path:
       - Checks file metadata size (`<= MAX_IMPORT_FILE_BYTES`) before reading, reads bytes, calls `asus_fan_core::curves::parse_and_validate_profile_import`, and constructs `CurveEditorDraft::from_imported_curves`.
       - Replaces `self.draft` with the validated draft (stays in Settings draft only — never calls `save-profile` automatically) and shows `curve_save_status = Some((false, "Imported into draft. Review and click Save to apply.".into()))`.
       - On any validation/size/parse/channel/floor error, leaves the existing draft untouched and shows a clear red error in `curve_save_status`.

### 5.4 `SettingsView` Polish
1. **Read-only `asus-fan-watch.service` status badge in `General` tab:**
   - Add a compact row inside a `"Background Watcher Service (read-only)"` card (or inside `"File Locations"`) showing `asus-fan-watch.service` plus a colored status pill:
     - `Active` (`TEXT_SUCCESS`)
     - `Inactive` (`TEXT_MUTED`)
     - `Failed` (`TEXT_ERROR`)
     - `Unknown` (`TEXT_WARN`)
   - Queried asynchronously via `thread::spawn(|| read_watch_service_state())` when `SettingsView` opens (and optionally refreshed on switching back to `General` tab or clicking a tiny Refresh link — builder's choice).
   - Never blocks the UI thread during window open.
2. **Distinct `saved_and_applied` vs `saved` feedback:**
   - Parse stdout JSON of `save-profile` as `asus_fan_core::controller::ActionPayload` (or inspect `.status`).
   - If `status == Some("saved_and_applied")`: `"Saved User N and applied to hardware."`
   - If `status == Some("saved")`: `"Saved User N (not currently active — select it in Manual mode to apply)."`
   - Fallback if stdout cannot be parsed as `ActionPayload`: `"Saved User N curve successfully."`
3. **Auto-refresh draft on `initialized` transition or factory curve change:**
   - Inside `SettingsView`'s `cx.observe(&app, ...)` callback:
     - Track `last_initialized: bool` and a fingerprint/snapshot of `status.curves["factory"]` (e.g. `Option<BTreeMap<String, Vec<(i32, i32)>>>` of `(temp_c, pwm)` pairs).
     - When `initialized` transitions `false → true` and `is_editable_profile(&self.selected_profile)`, automatically initialize `self.draft`.
     - When `initialized` transitions `true → false` (after `Reset`), clear `self.draft = None`, `self.dragging_point = None`, and `self.curve_save_status = None`.
     - When `factory` curves change while editing (e.g. after `Reset` + `Setup` completing between renders), reload `self.draft` from the new `status`, reset `dragging_point = None`, and post an informational notice (`"Factory Default curve changed; draft reloaded."`) so the user never edits against stale floor values.

### 5.5 `LogsView` & `logs_model.rs` Polish
1. **Local timezone timestamps:**
   - Replace `format_timestamp_short` usage in `LogsView` with `asus_fan_core::event_log::format_timestamp_local(&entry.timestamp)`.
   - Keep `format_timestamp_short` only if still referenced by tests/helpers; otherwise remove unused dead code or switch tests to `format_timestamp_with_offset` + `format_timestamp_local`.
2. **Plain-text copy formatter in `logs_model.rs`:**
   - Add `pub fn format_entries_for_copy(entries: &[&LogEntry], fmt_ts: impl Fn(&str) -> String) -> String`:
     - Formats each filtered entry newest-first as one line:
       `<timestamp> [<LEVEL>] <source> <action>: <message>`
       (e.g. `2026-12-25 21:30:05 [INFO] cli set-mode: mode=balanced, effective=balanced, power_mode=balanced`), joined by `\n`.
     - Returns `String::new()` when `entries` is empty.
3. **Copy button (`LogsView`):**
   - Placed in the footer beside `Refresh` and `Close`.
   - Disabled when `filtered.is_empty()`.
   - Uses `cx.write_to_clipboard(ClipboardItem::new_string(text))` and sets a brief inline status message (`"Copied N entries."`).
4. **Clear button with in-window confirmation (`LogsView`):**
   - Placed in the footer (secondary/danger-tinted button, disabled only when `clearing` or when `events.log` has no parsed entries *and* `EventLog::new(&state_dir).file_stamp()` is `None` or reports `len == 0` *(minor builder-check refinement: lets users clear a file containing only corrupted/unparseable bytes)*).
   - Clicking `Clear` toggles `confirming_clear = true`, rendering a compact inline confirmation overlay/bar inside `LogsView` (`"Clear all backend event logs? This cannot be undone."` with `Cancel` and danger `Clear Logs` buttons) — matching existing `Reset` / `Update` modal styling.
   - Confirming spawns `run_privileged_cmd(&["clear-logs"])` on a background thread, then calls `app.refresh_logs(cx)` on completion and shows inline status (`"Cleared backend event log."` or formatted error).

---

## 6. Verification Strategy

Follow TDD and `100x` verification gates using the full local Fedora toolchain (`rustfmt 1.11.0` and `clippy 0.1.100` are installed locally):

1. **Unit & Integration Tests:**
   - `event_log_tests.rs`:
     - Non-UTF-8 bytes prepended/embedded in `events.log` do not block `append` or blind `read_recent`; valid JSONL entries remain visible and survive rewrite while corrupted bytes are healed.
     - `clear()` empties `events.log`, preserves `0644` permissions and `.events.lock`, and updates `file_stamp()`.
     - `format_timestamp_with_offset` handles positive/negative offsets, midnight/year rollover, and invalid strings verbatim.
     - `format_timestamp_local` outputs `YYYY-MM-DD HH:MM:SS` for valid RFC 3339 and returns invalid strings verbatim.
   - `watcher` tests:
     - `parse_systemd_active_state` covers `active`, `inactive`, `deactivating`, `failed`, whitespace, mixed case, and unknown strings.
   - `curves` export/import tests:
     - Round-trip `serialize_profile_export` → `parse_and_validate_profile_import` for 1-, 2-, and 3-fan curves.
     - Rejects > `MAX_IMPORT_FILE_BYTES`, wrong `format`, wrong `version`, missing/extra channels, non-monotonic points, and below-factory points.
   - `asusfanctl` CLI tests:
     - `clear-logs --dry-run` returns JSON `status: "dry_run"` and leaves `events.log` untouched.
     - `clear-logs` empties `events.log` and enforces `--state-dir` rejection under simulated `sudo` (`euid=0, SUDO_USER="alice"`).
     - `self-update --dry-run` enforces `euid == 0` and non-root `SUDO_USER`, returns `status: "dry_run"` JSON, and does not hit the network or execute any installer.
   - `asusfangui` pure module tests:
     - `curve_canvas`: `data_to_plot` / `plot_to_data` round-trip corners and midpoints, clamping outside plot rect, `hit_test_point` hit/miss/radius/tie-break, `forbidden_floor_polygon` closed endpoint coverage.
     - `curve_editor`: `set_point_clamped` monotonic temp clamping, sloped factory-floor clamping, edge case where floor > neighbor max returns `false` without corrupting draft, `from_imported_curves` strict rejection of below-factory imports, `to_export_payload` round-trip.
     - `logs_model`: `format_entries_for_copy` formatting, empty slice, and timestamp callback delegation.
     - `install.sh` check: verify sudoers line contains exactly 17 entries, includes `/usr/local/bin/asusfanctl clear-logs`, and contains zero wildcards.
2. **Exhaustive Property Check & Mutation Testing (`verify/`):**
   - Update `crates/asus-fan-core/examples/mutate.rs`:
     - Add `crates/asusfangui/src/curve_canvas.rs` to `GUI_WAIVER_FILES` (it is pure GUI coordinate math).
     - Add at least one new mutation covering the JSON import factory-floor check (e.g., bypassing `validate_curve_above_factory` in `parse_and_validate_profile_import`).
     - Refresh `verify/ledger.tsv` and `verify/red/<id>.txt`, proving `survived=0`.
   - Run `check_properties` to confirm all states/transitions hold.
3. **Full Local Verification Gate:**
   - `cargo fmt --all -- --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
   - `cargo run --release -p asus-fan-core --example check_properties`
   - `cargo run --release -p asus-fan-core --example mutate`
   - `cargo build --release --workspace`
   - Verify `ldd target/release/asusfanctl` has no GUI, graphics, or OpenSSL linkage.
   - `bash -n install.sh uninstall.sh`

---

## 7. What Is Left to the Builder

The builder may decide these implementation details freely without changing this design:
- Exact RGBA hex tweaks for gridlines, forbidden-floor red tint, and active-curve blue fill so contrast stays clean on the existing `BG_CARD` (`#22262e`) dark slate theme.
- Exact visual placement of the `Import…` / `Export…` buttons and legend swatch strip inside the `Fan Curves` card, provided they stay above the canvas and keep the bottom footer unchanged.
- Whether `asus-fan-watch.service` status in `Settings → General` refreshes only on window open or also when re-entering the `General` tab.
- Whether `format_timestamp_short` in `logs_model.rs` is deleted (if unused) or kept with a doc comment.
- Exact JSON shape of `self-update --dry-run` response (reusing `SelfUpdateResult` fields vs a dedicated `DryRunSelfUpdate` struct) as long as `ok: true`, `status: "dry_run"`, and `dry_run: true` are emitted consistently.
- Whether `EventLog::clear()` shares an internal atomic-write helper with `try_append()`.
- Workspace version bump (`0.4.0` → `0.5.0`) and `README.md` / `CHANGELOG.md` updates in the final task of the implementation plan.
