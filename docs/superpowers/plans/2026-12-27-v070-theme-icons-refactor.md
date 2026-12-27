# v0.7.0 Theme, ASUS Brand Icons, and Codebase Hardening Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `v0.7.0` with unified ASUS Corporate Blue (`#00539B`) brand assets, live `Follow System` / `Light` / `Dark` GPUI theming, hardened installer/core/tray reliability, hot-path I/O reductions, dead-code removal, and focused GUI module splits.

**Architecture:** Harden `install.sh`, `asus-fan-core`, and `asusfanctl` first while bumping the workspace to `0.7.0` and replacing `assets/asus-rog.png` with generated `#00539B` brand assets. Then introduce `ThemeMode`/`ThemePalette`/`widgets` and `backend.rs`'s disconnect-safe async bridge, harden and split `tray.rs` + add early single-instance probing in `main.rs`, and migrate the Main, Update Modal, Logs, and modularized `settings/` views (including the interactive 2D curve canvas) onto live `WindowAppearance`-reactive theming.

**Tech Stack:** Rust (edition 2021, 3-crate workspace: `asus-fan-core`, `asusfanctl`, `asusfangui`), `gpui 0.3` (`gpui_platform` Wayland/X11 with XDG Desktop Portal `WindowAppearance`), `zbus 5` (`async-io`), `chrono 0.4`, `libc 0.2`, `png 0.18`, `serde`/`serde_json`, Bash (`install.sh`/`uninstall.sh`), GitHub Actions.

**Spec:** [docs/superpowers/specs/2026-12-27-v070-theme-icons-refactor-design.md](../specs/2026-12-27-v070-theme-icons-refactor-design.md)

## Global Constraints

- Workspace version bumps `0.6.2` → `0.7.0` in root `Cargo.toml` and `TEMP_WORKSPACE_CARGO_TOML` in `crates/asus-fan-core/examples/mutate.rs`.
- Zero new third-party Cargo crates (`Cargo.lock` and crate dependency lists remain unchanged; `libc 0.2` is already in both `asus-fan-core` and `asusfangui`).
- Zero Python files committed in the repository (one-off PNG generator lives strictly in `/home/mriza/.gemini/antigravity/brain/3d3f9de1-4404-42e9-b7a9-e513a290b1c3/scratch/generate_asus_icons.py`).
- All repository code, comments, UI copy, tests, docs, workflows, and commit messages are 100% English.
- `asusfanctl` remains strictly headless (zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl` linkage).
- Exact 17-entry wildcard-free `sudoers` allowlist for `/usr/local/bin/asusfanctl`; `euid == 0 && non-root SUDO_USER` boundary for `self-update`.
- Immutable `factory_default.json` floor enforcement; strictly read-only system Power Mode; battery-safe NVIDIA dGPU sensing.
- Backward-compatible `settings.json` (`SETTINGS_SCHEMA_VERSION = 1`); missing `"theme"` defaults to `ThemeMode::System`.
- `uninstall.sh` continues removing legacy `asus-rog.png`, `asusfangui.png`, `asus-fan-switcher.png`, and `autostart/asusfangui.desktop`.
- Do not move or overwrite historical tags (`v0.3.0`, `v0.4.0`, `v0.5.0`, `v0.6.2`).
- Preserve all `crates/asus-fan-core/examples/mutate.rs` source anchors verbatim—including `for target in [self.config_file(), self.profiles_file()] {` in `crates/asus-fan-core/src/state.rs`.

## Review Focus

1. **Symlink attack inside `$HOME` during `install.sh`:** When `install.sh` runs as `root` (`--from-updater`), writes/cache updates inside `${target_home}` must drop privileges via `run_as_target_user` with zero root `chown` calls — pinned by static & `root_prefix` packaging tests in **Task 1**.
2. **FIFO / named pipe selected in curve Import dialog:** Opening a FIFO with `File::open` before checking `is_file()` hangs the worker thread indefinitely; `read_import_file_bounded` must open with `O_NONBLOCK` first and reject non-regular files immediately — pinned by the `mkfifo` test in **Task 7**.
3. **Worker thread panic/disconnect during locked UI operations:** A panicking or dropped worker in `apply_mode`, `do_setup`, `confirm_reset`, `CheckLatest`, `RunSelfUpdate`, `save_draft`, or `confirm_clear` must deterministically release `busy`/`saving`/`clearing` or `UpdateModalState::Checking`/`Updating` and surface an error — pinned by the `await_blocking_task` disconnect test in **Task 4** and disconnect-recovery paths in **Tasks 4, 6, 7**.
4. **Legacy `v0.6.2` `settings.json` without `"theme"` & Light-mode contrast:** Existing configs must deserialize to `ThemeMode::System`, and filled accent/danger controls in Light mode must keep `text_on_accent == 0xffffff` on `#00539b` / `#b91c1c` — pinned by serde and `ThemePalette` invariant tests in **Task 3**.
5. **External CLI mode change vs. unapplied GUI selection:** Routine telemetry polls must refresh `status.initialized`, `status.has_factory_default`, `status.user_mode`, and tray checkmarks without clobbering an unapplied radio/dropdown choice, while syncing `mode_choice`/`manual_profile` whenever `user_mode` or `initialized` actually changes — pinned by unit tests in **Task 4**.

---

## File Structure

### Created
- `assets/asus-icon.png` — `128×128` 8-bit RGBA `#00539B` squircle with centered `#FFFFFF` ASUS wordmark and transparent corners.
- `assets/asus-logotype.png` — `256×56` 8-bit RGBA `#00539B` ASUS wordmark with transparent surroundings.
- `crates/asus-fan-core/src/command.rs` — Unified bounded-output, non-blocking-timeout CLI runner (`run_command_with_timeout`, `MAX_CLI_OUTPUT_BYTES`).
- `crates/asus-fan-core/src/fs_util.rs` — Shared `parse_pwm_channel`, `FileLockGuard`, `acquire_exclusive_lock`, and `atomic_write_0644`.
- `crates/asusfangui/src/theme.rs` — `ResolvedTheme`, `resolve_theme`, and `ThemePalette` (ASUS Blue Ambience Light + Midnight Blue Dark tokens).
- `crates/asusfangui/src/widgets.rs` — Themed shared button/stepper helpers (`button_primary`, `button_secondary`, `button_danger`, `stepper_button`).
- `crates/asusfangui/src/backend.rs` — Privileged CLI runner, executable/icon path helpers, detached relaunch, and disconnect-safe `spawn_blocking_task`/`await_blocking_task`.
- `crates/asusfangui/src/tray_menu.rs` — Extracted `DBusMenuIface`, `build_menu_layout_node`, `dbusmenu_entry_props`, and menu unit tests.
- `crates/asusfangui/src/update_modal_view.rs` — Extracted `render_update_modal` using `ThemePalette`.
- `crates/asusfangui/src/settings/mod.rs` — `SettingsView` state, appearance observation, `last_curves_revision` guard, and disconnect-safe task wiring.
- `crates/asusfangui/src/settings/general_tab.rs` — General tab including the new **Appearance** card (`Follow System` / `Light` / `Dark`).
- `crates/asusfangui/src/settings/curves_tab.rs` — Fan Curves tab with `O_NONBLOCK` FIFO-safe `read_import_file_bounded` and `Result`-aware save feedback.
- `crates/asusfangui/src/settings/curve_canvas_view.rs` — Interactive 2D curve canvas painter consuming `ThemePalette` canvas tokens.

### Modified
- `Cargo.toml`, `crates/asus-fan-core/examples/mutate.rs` — Bump workspace version `0.6.2` → `0.7.0`.
- `install.sh`, `.github/workflows/release.yml`, `crates/asus-fan-core/tests/packaging_tests.rs` — Switch to `assets/asus-icon.png` and drop privileges inside `${target_home}` via `run_as_target_user` / `install_user_file_from_stdin`.
- `crates/asus-fan-core/src/{lib.rs, power_mode.rs, sensors.rs, curves.rs, hwmon.rs, state.rs, event_log.rs, controller.rs, watcher.rs}` — Hardening, deduplication, and hot-path I/O fixes.
- `crates/asusfanctl/src/lib.rs` — Merge `ClearLogsPayload` and `DryRunSelfUpdatePayload` into `DryRunActionPayload<'a>`.
- `crates/asusfangui/src/{lib.rs, settings_store.rs, curve_editor.rs, curve_canvas.rs, logs_model.rs, app.rs, tray.rs, main.rs, views.rs, logs_view.rs}` — Theme support, brand assets, hardening, dead-code removal, and module splits.
- `crates/asusfangui/tests/gui_state_tests.rs`, `crates/asus-fan-core/tests/{sensors_state_tests.rs, controller_watcher_tests.rs, hwmon_tests.rs}` — Updated signatures/removed obsolete tests + new coverage.
- `README.md` — Document Light/Dark/Follow System theme and ASUS Corporate Blue brand assets.

### Deleted
- `assets/asus-rog.png` — Replaced by `assets/asus-icon.png` and `assets/asus-logotype.png`.
- `crates/asusfangui/src/settings_view.rs` — Replaced by `crates/asusfangui/src/settings/`.

---

### Task 1: ASUS Corporate Blue Brand Assets, `install.sh` Privilege Drop, Packaging & Version Bump (`0.7.0`)

**Files:**
- Create (outside repo): `/home/mriza/.gemini/antigravity/brain/3d3f9de1-4404-42e9-b7a9-e513a290b1c3/scratch/generate_asus_icons.py`
- Create: `assets/asus-icon.png`, `assets/asus-logotype.png`
- Delete: `assets/asus-rog.png`
- Modify: `Cargo.toml`, `crates/asus-fan-core/examples/mutate.rs`, `install.sh`, `.github/workflows/release.yml`, `crates/asusfangui/src/app.rs` (`BUNDLED_ICON_PNG` path only), `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: Source wordmark PNG at `/home/mriza/.gemini/antigravity/brain/3d3f9de1-4404-42e9-b7a9-e513a290b1c3/.user_uploaded/media_1798372007802_e5ee7621.png` (`512×512` RGBA, non-transparent bbox `(0, 203, 512, 309)`).
- Produces: `assets/asus-icon.png` (`128×128` 8-bit RGBA), `assets/asus-logotype.png` (`256×56` 8-bit RGBA), workspace version `0.7.0`, `install.sh` helpers `run_as_target_user` and `install_user_file_from_stdin`.

- [ ] **Step 1: Write failing asset & installer privilege-drop tests in `crates/asus-fan-core/tests/packaging_tests.rs`**

  Update existing `assets/asus-rog.png` stage copies in `packaging_tests.rs` to `assets/asus-icon.png`, and add:
  - `brand_assets_match_asus_corporate_blue_spec`: assert `!root.join("assets/asus-rog.png").exists()`, decode `assets/asus-icon.png` header/pixels (128×128 RGBA, corner pixel `(0, 0)` has `alpha == 0`, squircle edge sample e.g. `(12, 64)` equals `(0x00, 0x53, 0x9b, 255)`), decode `assets/asus-logotype.png` (256×56 RGBA, corner `(0, 0)` has `alpha == 0`, non-transparent pixels have RGB `#00539B`).
  - `install_sh_drops_privileges_for_home_and_removes_root_chown`: read `install.sh` and assert it contains `run_as_target_user` and `install_user_file_from_stdin`, references `assets/asus-icon.png` (not `assets/asus-rog.png`), and does NOT contain `chown -R "${target_user}` or `chown "${target_user}` on `${target_home}/.local`.
  - Verify `uninstall.sh` still references `asus-rog.png` (legacy cleanup preserved).

- [ ] **Step 2: Run packaging tests to confirm they fail**

  Run: `cargo test -p asus-fan-core --test packaging_tests`
  Expected: FAIL (`assets/asus-icon.png` missing, `assets/asus-rog.png` still exists, `install.sh` still uses `chown` and `assets/asus-rog.png`).

- [ ] **Step 3: Generate `assets/asus-icon.png` and `assets/asus-logotype.png` via scratch script and delete `assets/asus-rog.png`**

  Write and run `/home/mriza/.gemini/antigravity/brain/3d3f9de1-4404-42e9-b7a9-e513a290b1c3/scratch/generate_asus_icons.py` using Pillow (installed v12.3.0):
  - `asus-icon.png`: 4× supersampled `512×512` RGBA canvas → squircle superellipse `|x/a|^5 + |y/a|^5 <= 1` with `6px` margin at `128px` scale (`a = 232px` at `512px`, `116×116` at `128px`) filled solid `(0x00, 0x53, 0x9B, 255)`, transparent outside → centered `#FFFFFF` wordmark scaled to `384px` wide (`96px` at `128px`) preserving source alpha → `Image.LANCZOS` resize to `128×128`.
  - `asus-logotype.png`: crop source to `im.getbbox()`, resize proportionally to fit `252×52` with `Image.LANCZOS`, paste centered onto `256×56` transparent canvas (`2px` padding), set RGB of all pixels to `(0x00, 0x53, 0x9B)` keeping alpha channel intact.
  - Delete `assets/asus-rog.png` with `rm assets/asus-rog.png`.

- [ ] **Step 4: Update `install.sh`, `.github/workflows/release.yml`, `Cargo.toml`, `mutate.rs`, and `BUNDLED_ICON_PNG`**

  - `install.sh`:
    - Replace `assets/asus-rog.png` with `assets/asus-icon.png` in `verify_payload_dir`, `find_local_payload`, and `run_privileged_install`.
    - Add `run_as_target_user <target_user> <cmd> [args...]`: runs directly if `EUID -ne 0`; if `EUID -eq 0`, prefers `runuser -u "$target_user" -- "$@"`, falling back to `sudo -u "$target_user" -- "$@"`.
    - Add `install_user_file_from_stdin <target_user> <mode> <dst>`: pipes stdin through `run_as_target_user "$target_user" bash -c 'set -euo pipefail; mode="$1"; dst="$2"; dir="$(dirname "$dst")"; mkdir -p "$dir"; tmp="$(mktemp "${dir}/.tmp.XXXXXX")"; trap '\''rm -f "$tmp"'\'' EXIT; cat > "$tmp"; chmod "$mode" "$tmp"; mv -f "$tmp" "$dst"; trap - EXIT' _ "$mode" "$dst"`.
    - Replace the three `atomic_install_file`/`atomic_write_text` calls under `${target_home}` with stdin redirection into `install_user_file_from_stdin`.
    - Remove the `if [[ $EUID -eq 0 ]]; then ... chown -R ... chown ... fi` block on `${target_home}/.local*`.
    - Run `update-desktop-database` and `gtk-update-icon-cache` for `${target_home}` via `run_as_target_user "$target_user"`.
  - `.github/workflows/release.yml`: copy `assets/asus-icon.png` instead of `assets/asus-rog.png`.
  - `Cargo.toml` and `crates/asus-fan-core/examples/mutate.rs`: bump `0.6.2` → `0.7.0`.
  - `crates/asusfangui/src/app.rs`: change `BUNDLED_ICON_PNG` path to `../../../assets/asus-icon.png`.

- [ ] **Step 5: Verify tests and shell syntax pass**

  Run: `cargo test -p asus-fan-core --test packaging_tests && bash -n install.sh uninstall.sh`
  Expected: PASS (all packaging tests green, zero syntax errors).

- [ ] **Step 6: Commit**

  ```bash
  git add -- assets/ Cargo.toml crates/asus-fan-core/examples/mutate.rs install.sh .github/workflows/release.yml crates/asusfangui/src/app.rs crates/asus-fan-core/tests/packaging_tests.rs
  git commit -m "feat: add ASUS corporate blue brand assets, drop install.sh privileges in HOME, bump to v0.7.0"
  ```

---

### Task 2: `asus-fan-core` & `asusfanctl` Hardening, Deduplication & Hot-Path Optimization

**Files:**
- Create: `crates/asus-fan-core/src/command.rs`, `crates/asus-fan-core/src/fs_util.rs`
- Modify: `crates/asus-fan-core/src/{lib.rs, power_mode.rs, sensors.rs, curves.rs, hwmon.rs, state.rs, event_log.rs, controller.rs, watcher.rs}`, `crates/asusfanctl/src/lib.rs`
- Modify tests: `crates/asus-fan-core/tests/{sensors_state_tests.rs, controller_watcher_tests.rs, hwmon_tests.rs}`

**Interfaces:**
- Produces:
  - `command.rs`: `pub(crate) const MAX_CLI_OUTPUT_BYTES: u64 = 64 * 1024;`, `pub(crate) fn run_command_with_timeout(program: &str, args: &[&str], timeout: Duration, max_bytes: u64) -> Option<String>`.
  - `fs_util.rs`: `pub(crate) fn parse_pwm_channel(name: &str) -> Option<u32>`, `pub(crate) struct FileLockGuard`, `pub(crate) fn acquire_exclusive_lock(lock_path: &Path) -> io::Result<FileLockGuard>`, `pub(crate) fn atomic_write_0644(path: &Path, bytes: &[u8]) -> io::Result<()>`.
  - `hwmon.rs`: `pub fn fan_rpm_from_sensors(sensors: &[FanSensor]) -> BTreeMap<String, Option<i32>>` (with `read_fan_rpm` delegating to it).
  - `sensors.rs`: `pub fn read_cpu_and_igpu_temps(hwmon_root: &Path) -> (Option<f64>, Option<f64>)` (single `/sys/class/hwmon` scan; `read_cpu_temp_c` and `read_igpu_temp_c` remain public).
  - `state.rs`: `pub fn clear_active_state(&self) -> Result<(), AsusFanError>` (preserving verbatim anchor line `for target in [self.config_file(), self.profiles_file()] {`).
  - `asusfanctl/src/lib.rs`: unified `DryRunActionPayload<'a>` replacing `ClearLogsPayload` and `DryRunSelfUpdatePayload`.

- [ ] **Step 1: Write failing tests for Task 2 behaviors**

  - In `command.rs` (`#[cfg(test)]`):
    - `run_command_with_timeout_caps_output_at_max_bytes`: invoke `sh -c 'head -c 200000 /dev/zero | tr "\0" a'` with `max_bytes = 1024` and assert `out.len() == 1024`.
    - `run_command_with_timeout_does_not_hang_on_grandchild_fd`: invoke `sh -c 'sleep 10 & exit 0'` (or `sh -c '(sleep 5) & sleep 5'`) with `timeout = 100ms` and assert it returns `None` in `< 1s`.
  - In `crates/asus-fan-core/tests/sensors_state_tests.rs`:
    - Update `store.clear_active_state()` to `.expect("clear active state")`.
    - Add `clear_active_state_propagates_non_not_found_error`: replace `config.json` path with a non-empty directory and assert `clear_active_state()` returns `Err(_)`.
  - In `crates/asus-fan-core/tests/hwmon_tests.rs`:
    - Add `fan_rpm_from_sensors_maps_labels_and_channels_without_rescan`.
  - In `crates/asus-fan-core/tests/controller_watcher_tests.rs`:
    - Update `state_store.clear_active_state().unwrap()`.
    - Add `watcher_debounce_respects_max_coalesce_deadline`: feed continuous D-Bus events faster than `debounce` and verify sync runs within `(debounce * 4).min(Duration::from_secs(2))` plus small slack instead of starving.
    - Add `watcher_reconnect_backoff_caps_and_interrupts_on_stop`.
  - In `crates/asus-fan-core/src/event_log.rs` (`#[cfg(test)]`):
    - Verify `format_timestamp_with_offset` and `format_timestamp_local` preserve formatting after single-parse refactor.

- [ ] **Step 2: Run new tests to verify they fail**

  Run: `cargo test -p asus-fan-core`
  Expected: FAIL (missing `command` module, `clear_active_state` returns `()`, `fan_rpm_from_sensors` missing).

- [ ] **Step 3: Implement `command.rs`, `fs_util.rs`, and refactor core + `asusfanctl`**

  - `command.rs`: spawn child with `stdout(Stdio::piped())`, `stdin(Stdio::null())`, `stderr(Stdio::null())`; reader thread uses `stdout.take(max_bytes).read_to_string(&mut buf)`; on `Ok(Some(status))` join reader and return trimmed non-empty string if `status.success()`; on timeout or `Err(_)`, `let _ = child.kill(); let _ = child.wait(); return None;` (do NOT call `reader.join()`). Replace `power_mode::run_readonly_cli` and `sensors::default_nvidia_smi_runner` with `run_command_with_timeout(..., MAX_CLI_OUTPUT_BYTES)`.
  - `fs_util.rs`: extract shared `parse_pwm_channel`, `FileLockGuard` (wrapping `libc::flock`), `acquire_exclusive_lock`, and `atomic_write_0644`. Refactor `curves.rs`, `hwmon.rs`, `state.rs`, and `event_log.rs` to reuse them.
  - `hwmon.rs` & `controller.rs`: add `fan_rpm_from_sensors`, delegate `read_fan_rpm`, and in `controller.rs::status()` call `let fans = read_fan_sensors(&device); let fan_rpm = fan_rpm_from_sensors(&fans);`.
  - `sensors.rs`: implement single-scan `read_cpu_and_igpu_temps(hwmon_root)` and call it from `read_temperatures_with_runner`; keep `read_cpu_temp_c` and `read_igpu_temp_c` intact.
  - `event_log.rs`: factor private `format_dt_with_offset(dt: DateTime<FixedOffset>, offset: FixedOffset) -> String` so `format_timestamp_local` parses RFC 3339 exactly once.
  - `state.rs`: update `clear_active_state(&self) -> Result<(), AsusFanError>` to check `err.kind() != io::ErrorKind::NotFound` and return `Err(AsusFanError::Io(err))`, **keeping `for target in [self.config_file(), self.profiles_file()] {` verbatim** for `mutate.rs`. Propagate `?` in `controller.rs::reset`.
  - `watcher.rs`: wrap each `gdbus` monitor execution in a reconnect loop with interruptible exponential backoff (`1s → 2s → 4s → ... → 30s`, waking promptly on `stop`); track `first_pending: Option<Instant>` in the debounce loop so events coalesce up to `max_coalesce = (self.debounce * 4).min(Duration::from_secs(2))`; guard `let pid = child.id() as libc::pid_t; if pid > 0 { ... }` in `terminate_child`.
  - `crates/asusfanctl/src/lib.rs`: replace `ClearLogsPayload` and `DryRunSelfUpdatePayload` with `DryRunActionPayload<'a>`.
  - Export `mod command; mod fs_util;` in `crates/asus-fan-core/src/lib.rs`.

- [ ] **Step 4: Run core tests, CLI tests, property checker, and mutation suite**

  Run: `cargo test -p asus-fan-core -p asusfanctl && cargo run --quiet -p asus-fan-core --example check_properties && cargo run --quiet -p asus-fan-core --example mutate`
  Expected: PASS, `check_properties` green, `mutate` reports `survived=0`.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asus-fan-core/ crates/asusfanctl/ verify/
  git commit -m "refactor(core): harden subprocess runner, watcher, state reset, and deduplicate fs helpers"
  ```

---

### Task 3: Theme Model (`ThemeMode`, `ThemePalette`, `theme.rs`) & Shared Widgets (`widgets.rs`)

**Files:**
- Modify: `crates/asusfangui/src/settings_store.rs`, `crates/asusfangui/src/lib.rs`
- Create: `crates/asusfangui/src/theme.rs`, `crates/asusfangui/src/widgets.rs`
- Modify: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Produces:
  - `settings_store.rs`: `#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)] #[serde(rename_all = "lowercase")] pub enum ThemeMode { #[default] System, Light, Dark }`, `GuiSettings.theme: ThemeMode` (`#[serde(default)]`).
  - `theme.rs`: `pub enum ResolvedTheme { Light, Dark }`, `pub fn resolve_theme(mode: ThemeMode, appearance: WindowAppearance) -> ResolvedTheme`, `pub struct ThemePalette` with all 34 exact hex tokens from Spec §5.2 (`ThemePalette::light()`, `ThemePalette::dark()`, `ThemePalette::for_mode(mode, appearance)`).
  - `widgets.rs`:
    - `pub(crate) fn button_primary(id: &'static str, label: &'static str, enabled: bool, palette: &ThemePalette) -> gpui::Stateful<gpui::Div>`
    - `pub(crate) fn button_secondary(id: &'static str, label: &'static str, enabled: bool, palette: &ThemePalette) -> gpui::Stateful<gpui::Div>`
    - `pub(crate) fn button_danger(id: &'static str, label: &'static str, palette: &ThemePalette) -> gpui::Stateful<gpui::Div>`
    - `pub(crate) fn stepper_button(id: &'static str, label: &'static str, enabled: bool, palette: &ThemePalette) -> gpui::Stateful<gpui::Div>`

- [ ] **Step 1: Write failing tests for `ThemeMode`, `resolve_theme`, and `ThemePalette`**

  Add tests in `crates/asusfangui/tests/gui_state_tests.rs`:
  - `settings_without_theme_field_defaults_to_system_and_roundtrips`: load JSON `{"version":1,"poll_interval_secs":5}` → assert `theme == ThemeMode::System`; save & reload `Light`, `Dark`, `System`.
  - `resolve_theme_maps_all_modes_and_appearances`: check `System` + `{Light, VibrantLight}` → `Light`, `System` + `{Dark, VibrantDark}` → `Dark`, explicit `Light`/`Dark` override any `WindowAppearance`.
  - `theme_palettes_use_asus_corporate_blue_and_high_contrast_on_accent`: assert both palettes have `bg_btn_primary == 0x00539b`, `text_on_accent == 0xffffff`, `text_on_accent != bg_btn_primary`, `text_on_accent != bg_btn_danger`, `light.bg_root != dark.bg_root`, `light.text_primary != light.bg_root`, and `dark.text_primary != dark.bg_root`.

- [ ] **Step 2: Run tests to verify they fail**

  Run: `cargo test -p asusfangui --test gui_state_tests theme`
  Expected: FAIL (`ThemeMode`, `theme` module not defined).

- [ ] **Step 3: Implement `ThemeMode`, `theme.rs`, and `widgets.rs`**

  - Add `ThemeMode` and `#[serde(default)] pub theme: ThemeMode` to `GuiSettings` in `settings_store.rs`; preserve `theme` in `save_settings`.
  - Create `crates/asusfangui/src/theme.rs` with the exact 34 Light and Dark token values from Spec §5.2 (`bg_root: 0xf3f6fa` vs `0x101722`, `bg_btn_primary: 0x00539b`, `text_on_accent: 0xffffff`, etc.).
  - Create `crates/asusfangui/src/widgets.rs` implementing `button_primary`, `button_secondary`, `button_danger`, and `stepper_button` using `palette` (`text_on_accent` on `button_primary` and `button_danger`, `text_primary` on `button_secondary` and `stepper_button`).
  - Export `pub mod theme; pub mod widgets;` in `crates/asusfangui/src/lib.rs`.

- [ ] **Step 4: Run tests to verify they pass**

  Run: `cargo test -p asusfangui --test gui_state_tests`
  Expected: PASS.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asusfangui/src/settings_store.rs crates/asusfangui/src/theme.rs crates/asusfangui/src/widgets.rs crates/asusfangui/src/lib.rs crates/asusfangui/tests/gui_state_tests.rs
  git commit -m "feat(gui): add ThemeMode, ASUS blue ThemePalette, and themed shared widgets"
  ```

---

### Task 4: `backend.rs` Extraction, Disconnect-Safe Async Bridge, Telemetry Sync & Dead Code Cleanup

**Files:**
- Create: `crates/asusfangui/src/backend.rs`
- Modify: `crates/asusfangui/src/{lib.rs, app.rs, curve_editor.rs, logs_model.rs, settings_view.rs}` (temporary call-site update for `format_save_profile_feedback` in `settings_view.rs` so build stays green until Task 7)
- Modify: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Produces:
  - `backend.rs`:
    - Re-exported from `app.rs` for backward compatibility: `build_privileged_cmd`, `build_privileged_cmd_with_override`, `run_privileged_cmd`, `run_privileged_cmd_with_stdin`, `format_command_error`, `installed_gui_path`, `installed_icon_path`.
    - `pub fn resolve_gui_executable() -> Option<PathBuf>` (`installed_gui_path().or_else(|| env::current_exe().ok())`).
    - `pub fn spawn_detached_self(...)`.
    - `pub(crate) struct WorkerDisconnected;`
    - `pub(crate) fn spawn_blocking_task<T: Send + 'static>(thread_name: &'static str, work: impl FnOnce() -> T + Send + 'static) -> mpsc::Receiver<T>`
    - `pub(crate) async fn await_blocking_task<T: Send + 'static>(rx: mpsc::Receiver<T>, executor: &gpui::BackgroundExecutor, poll_interval: Duration) -> Result<T, WorkerDisconnected>`
  - `curve_editor.rs`: `pub fn format_save_profile_feedback(profile_label: &str, stdout: &str) -> Result<String, String>`.
  - `app.rs`:
    - `pub app_logotype: Arc<Image>` (from `../../../assets/asus-logotype.png`).
    - `pub theme_mode: ThemeMode`, `pub fn set_theme_mode(&mut self, mode: ThemeMode)`.
    - `pub curves_revision: u64` (incremented whenever `status.curves` changes).
    - `pub cached_log_stamp: Option<(SystemTime, u64)>` (refreshed in telemetry/refresh instead of `LogsView::render`).
    - `pub fn apply_telemetry_into(current: &mut StatusPayload, mode_choice: &mut MainModeChoice, manual_profile: &mut String, fresh: StatusPayload)` (pure helper extracted for unit testing!).
- Removed: `app::MODE_OPTIONS`, `app::build_curve_preview_rows`, `logs_model::format_timestamp_short`.

- [ ] **Step 1: Write failing unit tests for disconnect-safe bridge, `format_save_profile_feedback` `ok: false`, and telemetry sync**

  - In `crates/asusfangui/src/backend.rs` (`#[cfg(test)]`):
    - `spawn_blocking_task_disconnects_on_panic`: spawn a task that panics and assert polling `rx` observes `Err(TryRecvError::Disconnected)` (and returns `Err(WorkerDisconnected)` without hanging).
  - In `crates/asusfangui/tests/gui_state_tests.rs`:
    - Update `format_save_profile_feedback` tests to expect `Ok(...)` for `"ok": true` and non-JSON fallback, and assert `r#"{"ok":false,"message":"floor violation"}"#` returns `Err` containing `"floor violation"`.
    - Add `apply_telemetry_syncs_external_cli_change_without_clobbering_pending_choice`:
      1. Unapplied choice (`mode_choice = Manual`, `manual_profile = "performance"`) with unchanged `fresh.user_mode == current.user_mode` → `mode_choice`/`manual_profile` stay unchanged.
      2. External CLI change (`fresh.user_mode = Some("quiet")` != `current.user_mode`) → `status.user_mode` updated and `mode_choice`/`manual_profile` synced to `(Manual, "quiet")`.
      3. External reset (`fresh.initialized = false` != `current.initialized`) → `status.initialized == false`, `mode_choice` reset via `split_user_mode`.
    - Remove obsolete tests for deleted `MODE_OPTIONS`, `build_curve_preview_rows`, and `format_timestamp_short`.

- [ ] **Step 2: Run tests to verify they fail**

  Run: `cargo test -p asusfangui --test gui_state_tests`
  Expected: FAIL (`apply_telemetry_into` missing, `format_save_profile_feedback` returns `String`).

- [ ] **Step 3: Implement `backend.rs`, update `curve_editor.rs`, `app.rs`, `logs_model.rs`, and remove dead helpers**

  - Move privileged command, path, and detached relaunch helpers to `crates/asusfangui/src/backend.rs`; implement `spawn_blocking_task` + `await_blocking_task`. Export `pub mod backend;` in `lib.rs` and re-export the existing `pub` symbols in `app.rs`.
  - Update `format_save_profile_feedback` to inspect `"ok": bool` (returning `Err(message_or_default)` when `ok == Some(false)`). Update the single caller in `settings_view.rs` to handle `Ok(msg)` / `Err(msg)`.
  - In `app.rs`:
    - Add `BUNDLED_LOGOTYPE_PNG` (`../../../assets/asus-logotype.png`) and decode `app_logotype`.
    - Add `theme_mode` (initialized from `settings.theme`), `set_theme_mode(&mut self, mode: ThemeMode)`, `curves_revision`, and `cached_log_stamp`.
    - Convert all 6 ad-hoc `mpsc` polling loops (`refresh_status`, `do_setup`, `apply_mode`, `confirm_reset`, `CheckLatest`, `RunSelfUpdate`) to `spawn_blocking_task` + `await_blocking_task`. On `Err(WorkerDisconnected)`, clear `busy = false`, or transition `UpdateModalState::Checking`/`Updating` to an error state via `UpdateEvent` so the modal is never locked.
    - Refactor `apply_telemetry` to delegate to `apply_telemetry_into`.
    - Delete `MODE_OPTIONS` and `build_curve_preview_rows` from `app.rs`, and delete `format_timestamp_short` from `logs_model.rs`.

- [ ] **Step 4: Run tests to verify they pass**

  Run: `cargo test -p asusfangui`
  Expected: PASS.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asusfangui/
  git commit -m "refactor(gui): extract backend async bridge, sync external telemetry, and remove dead code"
  ```

---

### Task 5: Tray Modularization (`tray_menu.rs`), D-Bus Disconnect/Shutdown Resilience & Early Single-Instance Probe (`main.rs`)

**Files:**
- Create: `crates/asusfangui/src/tray_menu.rs`
- Modify: `crates/asusfangui/src/{lib.rs, tray.rs, main.rs}`

**Interfaces:**
- Produces:
  - `tray_menu.rs`: `pub(crate) struct DBusMenuIface`, `pub(crate) const MENU_OBJECT_PATH`, `pub(crate) fn build_menu_layout_node(...)`, `pub(crate) fn dbusmenu_entry_props(...)` (plus existing menu unit tests moved cleanly).
  - `tray.rs`: `pub fn probe_or_present_existing_instance() -> bool` (sends lightweight `Present` over session D-Bus to `SINGLE_INSTANCE_BUS_NAME`; returns `true` only if an existing instance answered).
  - `tray.rs`: `TrayHandle::shutdown(&self)` bounded to `<= 500ms` via completion channel `recv_timeout`.

- [ ] **Step 1: Write failing unit tests for disconnect handling and bounded shutdown**

  In `crates/asusfangui/src/tray.rs` (`#[cfg(test)]`):
  - `shutdown_bounds_wait_when_worker_is_stalled`: construct a `TrayHandle` with a sleeping mock worker (e.g., `sleep(5s)`), call `shutdown()`, and assert it returns in `< 1s`.
  - `watcher_stream_end_emits_unavailable_when_not_shutting_down`: extract the stream-exit decision into a pure helper `should_report_watcher_lost(shutting_down: bool) -> bool` and assert `true` when `!shutting_down` and `false` when `shutting_down`.

- [ ] **Step 2: Run tray tests to verify they fail**

  Run: `cargo test -p asusfangui --lib tray`
  Expected: FAIL (`should_report_watcher_lost` / bounded shutdown missing).

- [ ] **Step 3: Extract `tray_menu.rs`, harden `tray.rs`, and update `main.rs`**

  - Move `DBusMenuIface`, `MenuProps`, `MenuLayoutNode`, `MenuEventTuple`, `build_menu_layout_node`, `dbusmenu_entry_props`, and their unit tests into `crates/asusfangui/src/tray_menu.rs`; export `mod tray_menu;` in `lib.rs`.
  - In `tray.rs`:
    - Add `probe_or_present_existing_instance() -> bool` (blocking session bus call to `Present` with short timeout, returning `false` on missing bus or name-has-no-owner).
    - In `watch_thread`, when the `NameOwnerChanged` stream ends or errors while `should_report_watcher_lost(shutdown.load(Ordering::Relaxed))`, emit `TrayEvent::WatcherChanged { has_owner: false }` (and emit `TrayCommand::WatcherLost` / clear `available`).
    - In the `--minimized` startup wait loop, retry transient `register_status_notifier_item` errors until `deadline` instead of breaking out on the first error.
    - Replace unbounded `worker.thread.join()` in `TrayHandle::shutdown` with a `mpsc::channel::<()>()` completion signal awaited with `recv_timeout(Duration::from_millis(500))`.
  - In `main.rs`:
    - Call `if probe_or_present_existing_instance() { cx.quit(); return; }` **before** `cx.new(FanSwitcherApp::new)`.
    - Add `.filter(|d| d.is_dir())` when resolving `icon_theme_path`.

- [ ] **Step 4: Run tests to verify they pass**

  Run: `cargo test -p asusfangui`
  Expected: PASS.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asusfangui/src/tray_menu.rs crates/asusfangui/src/tray.rs crates/asusfangui/src/main.rs crates/asusfangui/src/lib.rs
  git commit -m "refactor(tray): split dbusmenu, handle D-Bus disconnects, bound shutdown, probe instance early"
  ```

---

### Task 6: Main Window, Update Modal & Logs Window Theming + Modularization (`views.rs`, `update_modal_view.rs`, `logs_view.rs`)

**Files:**
- Create: `crates/asusfangui/src/update_modal_view.rs`
- Modify: `crates/asusfangui/src/{lib.rs, views.rs, logs_view.rs, app.rs}`

**Interfaces:**
- Consumes: `theme::{ThemePalette}`, `widgets::{button_primary, button_secondary, button_danger}`, `backend::{spawn_blocking_task, await_blocking_task}`, `app.app_logotype`, `app.theme_mode`, `app.cached_log_stamp`.
- Produces:
  - `update_modal_view.rs`: `pub(crate) fn render_update_modal(app: &FanSwitcherApp, palette: &ThemePalette, cx: &mut Context<FanSwitcherApp>) -> impl IntoElement`.
  - `MainWindowView::new(app: Entity<FanSwitcherApp>, focus_handle: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self` (observes `window.observe_window_appearance`).
  - `LogsView::new(app: Entity<FanSwitcherApp>, initial_filter: LogFilter, focus_handle: FocusHandle, window: &mut Window, cx: &mut Context<Self>) -> Self` (observes `window.observe_window_appearance`).

- [ ] **Step 1: Extract `update_modal_view.rs` and migrate `views.rs` to `ThemePalette` + ASUS header logotype**

  - Move `render_update_modal` from `views.rs` to `crates/asusfangui/src/update_modal_view.rs` (taking `palette: &ThemePalette`, using `widgets::button_primary` / `button_secondary` and `palette.text_on_accent`). Export `mod update_modal_view;` in `lib.rs`.
  - Remove all 23 hardcoded palette constants and the 3 local button functions from `views.rs`.
  - In `MainWindowView::new`, register `window.observe_window_appearance(cx, |_, _, cx| cx.notify()).detach()`.
  - In `MainWindowView::render`, resolve `let palette = ThemePalette::for_mode(self.app.read(cx).theme_mode, window.appearance());` and migrate all color call sites to `palette` + `widgets::*`.
  - In `render_top_bar`, replace the `22×22` icon + `"ASUS Fan Curve Switcher"` with:
    `img(ImageSource::Image(self.app_logotype.clone())).w(px(74.0)).h(px(16.0))` + `"Fan Curve Switcher"` + `v{APP_VERSION}`.

- [ ] **Step 2: Migrate `logs_view.rs` to `ThemePalette`, `widgets::button_danger`, disconnect-safe clear, and cached log stamp**

  - Register `window.observe_window_appearance(cx, |_, _, cx| cx.notify()).detach()` in `LogsView::new`.
  - Migrate all 28 color sites to `palette` (`level_badge(level, palette)`), `widgets::button_secondary`, and `widgets::button_danger`. Use `palette.text_on_accent` for active filter pills and danger button text.
  - Replace `confirm_clear`'s ad-hoc `mpsc` loop with `spawn_blocking_task` + `await_blocking_task`, ensuring `Err(WorkerDisconnected)` resets `self.clearing = false` and sets an error `status_msg`.
  - Remove the synchronous `app.event_log.file_stamp()` call inside `LogsView::render`, reading `app.cached_log_stamp` instead.
  - Update `open_main_window` and `open_logs_window` in `app.rs` to pass `window` into `MainWindowView::new` / `LogsView::new`.

- [ ] **Step 3: Verify no hardcoded palette constants remain in `views.rs`, `update_modal_view.rs`, or `logs_view.rs` and run tests**

  Run: `cargo test -p asusfangui && ! grep -nE "const (BG_|BORDER_|TEXT_|OVERLAY_)" crates/asusfangui/src/views.rs crates/asusfangui/src/update_modal_view.rs crates/asusfangui/src/logs_view.rs`
  Expected: PASS and zero matches.

- [ ] **Step 4: Commit**

  ```bash
  git add -- crates/asusfangui/src/lib.rs crates/asusfangui/src/views.rs crates/asusfangui/src/update_modal_view.rs crates/asusfangui/src/logs_view.rs crates/asusfangui/src/app.rs
  git commit -m "feat(gui): theme main window, update modal, and logs view; add ASUS header logotype"
  ```

---

### Task 7: Settings Modularization (`settings/`), Appearance Picker, Curve Canvas Theming, FIFO-Safe Import & Final Verification

**Files:**
- Modify: `crates/asusfangui/src/curve_canvas.rs`, `crates/asusfangui/src/{lib.rs, app.rs}`, `README.md`
- Create: `crates/asusfangui/src/settings/{mod.rs, general_tab.rs, curves_tab.rs, curve_canvas_view.rs}`
- Delete: `crates/asusfangui/src/settings_view.rs`

**Interfaces:**
- Consumes: `theme::{ThemePalette, ResolvedTheme, resolve_theme}`, `widgets::*`, `backend::{spawn_blocking_task, await_blocking_task, resolve_gui_executable}`, `app.{curves_revision, theme_mode, set_theme_mode}`, `curve_editor::format_save_profile_feedback -> Result<String, String>`.
- Produces:
  - `curve_canvas.rs`: `pub fn factory_reference_polyline(plot: PlotRect, factory_pwm: &[(i32, i32)]) -> Vec<(f32, f32)>` (reusing shared `pwm_to_pct_f32`; `forbidden_floor_polygon` built on top of it).
  - `settings/mod.rs`: `pub struct SettingsView` with `new(..., window: &mut Window, cx: &mut Context<Self>)`.
  - `settings/general_tab.rs`: `pub(crate) fn persist_theme_mode(settings_path: Option<&Path>, settings: &GuiSettings) -> (bool, String)` (keeps in-memory theme on save error, matching `persist_minimize_to_tray`).
  - `settings/curves_tab.rs`: `pub(crate) fn read_import_file_bounded(path: &Path) -> Result<String, String>` (opens with `O_NONBLOCK` BEFORE `file.metadata()?.is_file()`, reads `.take(MAX_IMPORT_FILE_BYTES + 1)`).

- [ ] **Step 1: Write failing unit tests for `factory_reference_polyline`, `persist_theme_mode`, and FIFO-safe `read_import_file_bounded`**

  - In `crates/asusfangui/tests/gui_state_tests.rs` (or module tests in `curve_canvas.rs` / `settings/`):
    - `factory_reference_polyline_clamps_endpoints_to_0_and_105`.
    - `persist_theme_mode_preserves_other_settings_and_reports_missing_path`: assert `Ok` round-trips `ThemeMode::Dark` without changing `poll_interval_secs`/`minimize_to_tray`/`start_minimized`, and `None` path returns `(true, msg)` containing `"Updated in memory only"`.
    - `read_import_file_bounded_rejects_fifo_without_blocking`: create a FIFO with `libc::mkfifo` in a `TempDir`, call `read_import_file_bounded(&fifo_path)`, and assert it returns `Err(_)` immediately without blocking.

- [ ] **Step 2: Move `factory_reference_polyline` into `curve_canvas.rs` and create `crates/asusfangui/src/settings/`**

  - Move `factory_reference_polyline` (sharing `pwm_to_pct_f32`) into `curve_canvas.rs` and build `forbidden_floor_polygon` from it.
  - Split `settings_view.rs` into:
    - `settings/mod.rs`: state, `window.observe_window_appearance`, `last_curves_revision: u64` guard inside `cx.observe(&app)` so `StatusPayload` is only cloned and `factory_curves_fingerprint` recomputed when `app.curves_revision != self.last_curves_revision`, and all 4 async ops (watch service state, export, import, save draft) wired through `spawn_blocking_task` + `await_blocking_task` with deterministic disconnect recovery.
    - `settings/general_tab.rs`: add the **Appearance** card with 3 buttons (`Follow System`, `Light`, `Dark`) and live resolved hint (`Following system theme (Light)` or `Following system theme (Dark)`); migrate all General tab cards to `ThemePalette` (keeping `tray_host_badge` semantics/tests intact).
    - `settings/curves_tab.rs`: migrate profile pills, channel toggle, Import/Export (calling `read_import_file_bounded` with `OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK)`), fine-tune bar, and Save/Reset/Discard (handling `Ok`/`Err` from `format_save_profile_feedback`) to `ThemePalette` + `widgets::*`.
    - `settings/curve_canvas_view.rs`: remove all 7 hardcoded `COLOR_*` constants and paint grid, forbidden floor, dashed factory line, active curve stroke/fill, crosshairs, and handles strictly from `ThemePalette`.
  - Delete `crates/asusfangui/src/settings_view.rs`; switch `lib.rs` to `pub mod settings;` and update `app.rs` to `use crate::settings::SettingsView;` (passing `window` to `SettingsView::new`).
  - Update `README.md` with a brief note covering Light / Dark / Follow System theming and the ASUS Corporate Blue icon/logotype.

- [ ] **Step 3: Run full CI-parity verification gate**

  Run sequentially:
  1. `cargo fmt --all -- --check`
  2. `cargo clippy --workspace --all-targets -- -D warnings`
  3. `cargo test --workspace`
  4. `cargo run --quiet -p asus-fan-core --example check_properties`
  5. `cargo run --quiet -p asus-fan-core --example mutate` (confirm `survived=0`)
  6. `cargo build --release --workspace`
  7. `ldd target/release/asusfanctl` (confirm zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl`)
  8. `bash -n install.sh uninstall.sh`
  Expected: All 8 checks PASS with zero warnings, zero surviving mutations, and clean `asusfanctl` linkage.

- [ ] **Step 4: Commit**

  ```bash
  git add -- crates/asusfangui/ README.md
  git commit -m "feat(settings): modularize settings view, add live Appearance picker, theme canvas, and guard FIFO import"
  ```
