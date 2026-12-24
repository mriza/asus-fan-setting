# `asus-fan-setting` v0.3.0 (Full Rust + GPUI Rewrite) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rewrite `asus-fan-setting` into a pure Rust 2-binary Cargo workspace (`asusfanctl` headless CLI/daemon + `asusfangui` native GPUI desktop GUI) distributed via 3 glibc-2.35-compatible GitHub Release assets (tarball without `install.sh`, standalone `install.sh`, and `SHA256SUMS.txt` covering both), distro-independent `install.sh` (manual or `curl | bash`), and an in-app Check for Updates modal that verifies the release's standalone `install.sh` and delegates the update to `install.sh --from-updater`.

**Architecture:** Three-crate Cargo workspace: `crates/asus-fan-core` holds all shared domain logic (dynamic multi-fan `hwmon`, 8-point curves + auto-lift, read-only Power Mode, battery-safe sensors, atomic JSON + `flock` state, controller, debounced D-Bus watcher, and `rustls`-based release updater). `crates/asusfanctl` compiles into a headless `root`-owned binary installed at `/opt/asus-fan-ctl/bin/asusfanctl` (symlinked at `/usr/local/bin/asusfanctl`) with zero graphics or OpenSSL linkage; `crates/asusfangui` compiles into a user-space GPUI 0.3 binary installed in `~/.local/bin/asusfangui` that reads live telemetry directly from `asus-fan-core` every 2 seconds and invokes `sudo -n /usr/local/bin/asusfanctl` only for privileged actions.

**Tech Stack:** Rust (edition 2021, workspace `0.3.0`), `serde`, `serde_json`, `thiserror`, `libc`, `chrono`, `ureq` (`rustls`), `sha2`, `semver`, `tempfile`, `clap` (derive), `gpui 0.3` + `gpui_platform 0.3` (`font-kit`, `wayland`, `x11`), `image`, Bash (`install.sh`/`uninstall.sh`), `systemd`, GitHub Actions (`ubuntu-22.04`).

**Spec:** [docs/superpowers/specs/2026-12-25-rust-gpui-rewrite-design.md](../specs/2026-12-25-rust-gpui-rewrite-design.md)

## Global Constraints

- Target version is `0.3.0` (`[workspace.package] version = "0.3.0"`, tag `v0.3.0`), superseding Python/PySide6 `v0.2`.
- All repository files, code, comments, UI copy, tests, docs, and commit messages must be in **English**.
- `asusfanctl` must NEVER link `vulkan`, `wayland`, `xcb`, `x11`, `xkbcommon`, `fontconfig`, `freetype`, or `libssl` (verified via `ldd`).
- System Power Mode (`platform_profile`, `tuned-adm`, `powerprofilesctl`, KDE Power Save) is **strictly read-only**.
- Never wake a runtime-suspended NVIDIA dGPU (`power/runtime_status == "suspended"` must skip `nvidia-smi`).
- Never persist `/sys/class/hwmon/hwmonN` paths statically; always re-detect dynamically.
- Never delete or overwrite `factory_default.json` during normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`, `self-update`, `install.sh` upgrades).
- Keep the existing `assets/asus-rog.png` 128×128 icon unchanged.
- Root binary lives strictly in `/opt/asus-fan-ctl/bin/asusfanctl` (+ symlink `/usr/local/bin/asusfanctl`); user GUI lives strictly in `~/.local/{bin/asusfangui,share/icons/hicolor/128x128/apps/asusfangui.png,share/applications/asusfangui.desktop}` with resolved absolute `Exec=`/`Icon=` paths.
- `/etc/sudoers.d/asusfanctl` uses an explicit subcommand allowlist (no `--state-dir`); `asusfanctl` also rejects `--state-dir` and ignores override env vars when `euid == 0` with a non-root `SUDO_USER`.
- `updater.rs` uses hardcoded GitHub endpoints (`https://api.github.com/repos/mriza/asus-fan-setting/releases/latest` and prefix `https://github.com/mriza/asus-fan-setting/releases/download/`), HTTPS-only redirects restricted to `github.com` or `*.githubusercontent.com` (max 5 redirects), and mandatory SHA-256 verification before extracting or executing `install.sh --from-updater`.
- No `.deb`, `.rpm`, or Flatpak packages; release workflow targets `ubuntu-22.04` (`glibc 2.35`), publishes **3 assets** (`asus-fan-setting-${TAG}-linux-x86_64.tar.gz` **without `install.sh`**, standalone `install.sh`, and `SHA256SUMS.txt` covering both), and sets `make_latest: true` only for stable (non-prerelease) tags.
- `gpui` and `gpui_platform` come strictly from official `crates.io` releases or official `https://github.com/zed-industries/gpui` pinned at a fixed tag/commit SHA (no unofficial third-party mirrors).
- Legacy Python files remain untouched until Task 9 passes parity and `100x` verification gates.

## Review Focus

1. **Piped `curl ... | bash` running as non-root:** When `$0` is `bash` (stdin pipe, not a file on disk), `install.sh` must NOT run `exec sudo bash "$0"`; it must download & SHA-256-verify the release tarball as the regular user into a temp dir, extract it, and invoke `sudo` only for privileged system install steps (with `TARGET_USER="$USER"`). *(Pinned by test in Task 8.)*
2. **`install.sh --from-updater` failing mid-replace after stopping `asus-fan-watch.service`:** Previous binaries and `/var/lib/asus-fan-ctl/` state must stay intact (atomic temp + `mv -f`), and the `ERR`/`EXIT` trap must attempt to restart `asus-fan-watch.service` so the laptop is never left without fan drift protection. *(Pinned by test in Task 8.)*
3. **Hostile or corrupted GitHub release download:** SHA-256 mismatch on `install.sh`, missing checksum entry, or HTTP redirect to a non-GitHub host must all fail cleanly in `asus-fan-core::updater` before any script executes or any service stops; `install.sh` must verify the tarball SHA-256 before extracting or stopping `asus-fan-watch.service`. *(Pinned by tests in Task 5 and Task 8.)*
4. **Privilege-escalation attempt via `sudo asusfanctl --state-dir /tmp/evil` or `ASUS_FAN_STATE_DIR`:** Both the `/etc/sudoers.d/asusfanctl` allowlist and the runtime `euid == 0 && non-root SUDO_USER` guard inside `asusfanctl` must reject `--state-dir` (exit `2`) and ignore test-override environment variables. *(Pinned by tests in Task 6 and Task 8.)*
5. **Hybrid-GPU laptop with runtime-suspended NVIDIA dGPU + legacy `v2` `factory_default.json` missing `"channels"`:** `read_dgpu_temp_c` must return `(None, "suspended")` without spawning `nvidia-smi`, and `StateStore::load_factory_default` must derive sorted `pwm<N>` keys cleanly without requiring re-setup. *(Pinned by tests in Task 3.)*

---

### Task 1: Cargo Workspace Scaffold & `asus-fan-core::{error, hwmon}`

**Files:**
- Create: `Cargo.toml`
- Create: `crates/asus-fan-core/Cargo.toml`
- Create: `crates/asus-fan-core/src/lib.rs`
- Create: `crates/asus-fan-core/src/error.rs`
- Create: `crates/asus-fan-core/src/hwmon.rs`
- Test: `crates/asus-fan-core/tests/hwmon_tests.rs`

**Interfaces:**
- Produces:
  - `asus_fan_core::APP_VERSION: &str = env!("CARGO_PKG_VERSION")` (`"0.3.0"`)
  - `asus_fan_core::error::AsusFanError` (variants: `HwmonNotFound(String)`, `InvalidCurve(String)`, `InvalidMode(String)`, `AlreadyInitialized(String)`, `NotInitialized(String)`, `FactoryResetRefused(String)`, `StateError(String)`, `PrivilegeError(String)`, `UpdateFailed(String)`, `Io(#[from] std::io::Error)`)
  - `asus_fan_core::hwmon::POINT_COUNT: usize = 8`
  - `asus_fan_core::hwmon::DEFAULT_CHANNELS: &[&str] = &["pwm1", "pwm2"]`
  - `asus_fan_core::hwmon::{HwmonDevice, FanSensor, discover_hwmon, detect_channels, sort_channel_names, read_channel_curve, read_enable, read_fan_sensors, read_fan_rpm, reset_channel_to_factory_buffer, write_channel_curve, read_text_safe, sorted_hwmon_dirs}`
  - Signatures:
    - `pub fn discover_hwmon(hwmon_root: &Path, env: &HashMap<String, String>) -> Result<HwmonDevice, AsusFanError>`
    - `pub fn detect_channels(dir: &Path) -> Vec<String>`
    - `pub fn sort_channel_names(channels: &[String]) -> Result<Vec<String>, AsusFanError>`
    - `pub fn read_channel_curve(device: &HwmonDevice, channel: &str) -> Result<Vec<(i32, i32)>, AsusFanError>`
    - `pub fn read_enable(device: &HwmonDevice, channel: &str) -> Result<i32, AsusFanError>`
    - `pub fn read_fan_sensors(device: &HwmonDevice) -> Vec<FanSensor>`
    - `pub fn read_fan_rpm(device: &HwmonDevice) -> BTreeMap<String, Option<i32>>` (always contains `"cpu"` and `"gpu"`, adds `"mid"`/`"fan<N>"` when present)
    - `pub fn reset_channel_to_factory_buffer(device: &HwmonDevice, channel: &str, dry_run: bool) -> Result<(), AsusFanError>`
    - `pub fn write_channel_curve(device: &HwmonDevice, channel: &str, points: &[(i32, i32)], enable: i32, dry_run: bool) -> Result<(), AsusFanError>`

- [ ] **Step 1: Scaffold workspace root `Cargo.toml` and `crates/asus-fan-core/Cargo.toml`**
  - Workspace root declares `members = ["crates/asus-fan-core"]` for now (Tasks 6 & 7 add `asusfanctl` and `asusfangui`), `[workspace.package]` `version = "0.3.0"`, `edition = "2021"`, `license = "MIT"`.
  - `asus-fan-core` dependencies: `serde`, `serde_json`, `thiserror`, `libc`, `chrono`, `ureq` (with `default-features = false` and pure-Rust `rustls` TLS + JSON features, avoiding OpenSSL), `sha2`, `semver`, `tempfile`. Hand-parse `pwm<N>`, `hwmon<N>`, and `fan<N>_input` without adding `regex`. (No `flate2`/`tar` needed since `install.sh` handles verified tarball extraction.)

- [ ] **Step 2: Write failing tests in `crates/asus-fan-core/tests/hwmon_tests.rs`**
  - Cover:
    - `discover_single_fan_zenbook`: detects 1 channel (`["pwm1"]`), `temp_scale == 1`.
    - `discover_two_fan_millidegree_scale`: detects `["pwm1", "pwm2"]`, `temp_scale == 1000`, reads/writes scaled values correctly.
    - `discover_three_fan_model_and_rpm_labels`: detects `["pwm1", "pwm2", "pwm3"]`, companion `name=asus` RPM dir, `cpu`/`gpu`/`mid` RPM values and `fan<N>_label` strings.
    - `discover_missing_returns_hwmon_not_found`: returns `Err(AsusFanError::HwmonNotFound(_))`.
    - `discover_uses_override_env_dir`: respects `ASUS_FAN_HWMON_DIR` and `ASUS_FAN_RPM_HWMON_DIR`.
    - `write_channel_curve_writes_all_16_points_before_enable`: verifies `pwm1_enable` is unchanged when `dry_run = true`, and rejects `enable` not in `{1, 2}` or `points.len() != 8`.
    - `reset_channel_to_factory_buffer_writes_3`: writes `"3\n"` to `pwm1_enable` and wraps write errors as `FactoryResetRefused`.

- [ ] **Step 3: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test hwmon_tests`
  - Expected: FAIL (modules not implemented yet).

- [ ] **Step 4: Implement `error.rs`, `hwmon.rs`, and `lib.rs` matching the exact `asus_fan/hwmon.py` semantics**
  - Sort `hwmon<N>` directories numerically before lexicographically; detect complete 8-point channels where `pwm<N>_enable` and all `pwm<N>_auto_point<1..8>_{temp,pwm}` exist; detect `temp_scale` (`< 1000` → `1`, else `1000`); write all 8 `(temp * temp_scale, pwm)` point files strictly before writing `pwm<N>_enable`.

- [ ] **Step 5: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test hwmon_tests`
  - Expected: PASS (all 7 tests).

- [ ] **Step 6: Commit**
  - Run: `git add Cargo.toml Cargo.lock crates/asus-fan-core && git commit -m "feat(core): scaffold Rust workspace and implement hwmon detection"`

---

### Task 2: `asus-fan-core::{curves, power_mode}`

**Files:**
- Create: `crates/asus-fan-core/src/curves.rs`
- Create: `crates/asus-fan-core/src/power_mode.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`
- Test: `crates/asus-fan-core/tests/curves_power_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::error::AsusFanError`, `asus_fan_core::hwmon::POINT_COUNT`
- Produces:
  - `asus_fan_core::curves::{PROFILE_NAMES, CUSTOM_PROFILE_NAMES, base_curve_for_channel, pct_to_pwm, pwm_to_pct, validate_curve, interpolate_pwm, generate_custom_profiles}`
    - `pub fn pct_to_pwm(pct: i32) -> Result<i32, AsusFanError>` (`(pct * 255 + 50) / 100`, strictly `0..=100`)
    - `pub fn pwm_to_pct(pwm: i32) -> Result<i32, AsusFanError>` (`(pwm * 100 + 127) / 255`, strictly `0..=255`)
    - `pub fn validate_curve(points: &[(i32, i32)]) -> Result<Vec<(i32, i32)>, AsusFanError>` (exact 8 points, monotonic non-decreasing `temp` in `0..=105`, monotonic non-decreasing `pwm` in `0..=255`)
    - `pub fn interpolate_pwm(curve: &[(i32, i32)], temp_c: i32) -> Result<i32, AsusFanError>` (linear interpolation clamped at endpoints, highest PWM on duplicate temp)
    - `pub fn generate_custom_profiles(factory_curves: &BTreeMap<String, Vec<(i32, i32)>>) -> Result<BTreeMap<String, BTreeMap<String, Vec<(i32, i32)>>>, AsusFanError>`
  - `asus_fan_core::power_mode::{USER_MODES, SYSTEM_POWER_MODES, normalize_power_mode, read_system_power_mode, resolve_target_profile, display_power_mode_label}`
    - `pub fn normalize_power_mode(raw: Option<&str>) -> &'static str`
    - `pub fn read_system_power_mode(env: &HashMap<String, String>, platform_profile_paths: Option<&[PathBuf]>) -> (String, String)`
    - `pub fn resolve_target_profile(user_mode: &str, system_power_mode: &str) -> Result<String, AsusFanError>`
    - `pub fn display_power_mode_label(mode: &str) -> &'static str`

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/curves_power_tests.rs`**
  - Verify exact rounding parity with Python across boundary values (`0, 12, 20, 38, 50, 78, 90, 100`% and `0, 51, 128, 255` PWM).
  - Verify all 8-point baseline tables for `quiet`, `balanced`, `performance` across `pwm1`, `pwm2`, `pwm3` match Spec Section 5.1 verbatim, and `pwm4` falls back to `pwm3`.
  - Verify auto-lift safety floor: when factory curve exceeds baseline at a point, `balanced` >= `factory` and `performance` >= `max(factory, balanced)` and both remain monotonic.
  - Verify `validate_curve` rejects wrong length, temp `< 0` or `> 105`, pwm `< 0` or `> 255`, non-monotonic temp, non-monotonic pwm.
  - Verify `generate_custom_profiles` works for 1-, 2-, and 3-fan maps and rejects empty map.
  - Verify `normalize_power_mode` maps `"power-saver"`, `"Power Save"`, `"low-power"`, `"quiet"` → `"quiet"`, `"balanced"`/unknown/empty → `"balanced"`, `"performance"`, `"turbo"`, `"overboost"` → `"performance"`.
  - Verify `read_system_power_mode` checks `ASUS_FAN_POWER_MODE`, `ASUS_FAN_PLATFORM_PROFILE_FILE`, sysfs candidate files, and returns `(mode, source)`.
  - Verify `resolve_target_profile` resolves `"auto"` via `system_power_mode`, locks manual modes, and rejects unknown modes with `InvalidMode`.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test curves_power_tests`
  - Expected: FAIL (modules missing).

- [ ] **Step 3: Implement `curves.rs` and `power_mode.rs` and export from `lib.rs`**
  - Match Python `interpolate_pwm` rounding (`round()` nearest-even or standard float rounding matching Python `asus_fan/curves.py`: `(p0 + ratio * (p1 - p0)).round()` — note test parity against exact values).
  - In `read_system_power_mode`, fallback CLI commands (`tuned-adm active`, `powerprofilesctl get`) use a 2s timeout and ignore spawn errors (strictly read-only).

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test curves_power_tests`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core && git commit -m "feat(core): implement curves generator and read-only power mode resolver"`

---

### Task 3: `asus-fan-core::{sensors, state}`

**Files:**
- Create: `crates/asus-fan-core/src/sensors.rs`
- Create: `crates/asus-fan-core/src/state.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`
- Test: `crates/asus-fan-core/tests/sensors_state_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::error::AsusFanError`, `asus_fan_core::hwmon::{read_text_safe, sorted_hwmon_dirs, sort_channel_names}`, `asus_fan_core::curves::{CUSTOM_PROFILE_NAMES, validate_curve}`, `asus_fan_core::power_mode::USER_MODES`
- Produces:
  - `asus_fan_core::sensors::{Temperatures, read_cpu_temp_c, read_igpu_temp_c, detect_nvidia_gpu_runtime_status, read_dgpu_temp_c, read_temperatures}`
    - `Temperatures { pub cpu_c: Option<f64>, pub igpu_c: Option<f64>, pub dgpu_c: Option<f64>, pub dgpu_state: String }` (derives `Serialize, Deserialize, Clone, Debug, PartialEq`)
    - `pub fn read_dgpu_temp_c<F>(pci_root: &Path, runner: F) -> (Option<f64>, String) where F: FnOnce() -> Option<String>`
    - `pub fn read_temperatures(hwmon_root: Option<&Path>, pci_root: Option<&Path>, env: &HashMap<String, String>) -> Temperatures`
  - `asus_fan_core::state::{DEFAULT_STATE_DIR, FactoryDefault, ProfilesState, ConfigState, StateStore, StateLockGuard}`
    - `StateStore::new(state_dir: impl Into<PathBuf>) -> Self`
    - `locked(&self) -> Result<StateLockGuard, AsusFanError>` (uses `libc::flock(fd, LOCK_EX)` and unlocks on `Drop`)
    - `has_factory_default(&self) -> bool`, `is_initialized(&self) -> bool`
    - `save_factory_default(&self, curves: &BTreeMap<String, Vec<(i32, i32)>>, temp_scale: i32, system_power_mode: &str) -> Result<FactoryDefault, AsusFanError>`
    - `load_factory_default(&self) -> Result<FactoryDefault, AsusFanError>`
    - `save_profiles(&self, profiles: &BTreeMap<String, BTreeMap<String, Vec<(i32, i32)>>>) -> Result<ProfilesState, AsusFanError>`
    - `load_profiles(&self) -> Result<ProfilesState, AsusFanError>`
    - `save_config(&self, mode: &str) -> Result<ConfigState, AsusFanError>`
    - `load_config(&self) -> Result<ConfigState, AsusFanError>`
    - `clear_active_state(&self)` (removes `config.json` and `profiles.json`, NEVER removes `factory_default.json`)

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/sensors_state_tests.rs`**
  - `sensors_cpu_priority_and_igpu_edge`: prefers `k10temp` (`Tctl`) > `coretemp` (`Package`) > `acpitz`, reads `amdgpu` (`edge`), converts millidegrees (`>= 200` divided by `1000.0`, rounded to 1 decimal).
  - `sensors_nvidia_suspended_never_invokes_runner`: *(Review Focus #5)* sets PCI `vendor = "0x10de"`, `class = "0x030000"`, `power/runtime_status = "suspended"`, asserts runner closure is called `0` times and returns `(None, "suspended")`.
  - `sensors_nvidia_active_parses_temp`: returns `(Some(45.0), "active")`.
  - `state_atomic_roundtrip_and_clear_preserves_factory`: verifies `factory_default.json`, `profiles.json`, `config.json` persist with mode `0644`, and `clear_active_state` removes `config.json` & `profiles.json` while keeping `factory_default.json`.
  - `state_loads_legacy_v2_factory_without_channels_field`: *(Review Focus #5)* writes a `v2` JSON file with `pwm1` and `pwm2` and no `"channels"` field; asserts `load_factory_default` populates `channels == ["pwm1", "pwm2"]`.
  - `state_supports_single_and_three_fan_and_rejects_mismatch`: validates channel consistency across `quiet`, `balanced`, `performance` and rejects invalid modes.
  - `state_lock_serializes_concurrent_threads`: verifies two threads acquiring `locked()` do not overlap critical sections.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test sensors_state_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `sensors.rs` and `state.rs` and export from `lib.rs`**
  - For atomic JSON writes: create `NamedTempFile::new_in(state_dir)`, write pretty JSON + trailing `\n`, call `as_file().sync_all()`, set permissions `0o644` (`std::os::unix::fs::PermissionsExt`), then `.persist(target)`.
  - For `FactoryDefault` JSON compatibility: serialize `pwm<N>` arrays as top-level JSON fields alongside `version`, `captured_at`, `temp_scale`, `system_power_mode_at_capture`, and `channels` (using `#[serde(flatten)]` or manual `serde_json::Map` so legacy Python `v2` files read identically).

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test sensors_state_tests`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core && git commit -m "feat(core): implement battery-safe sensors and atomic JSON state store"`

---

### Task 4: `asus-fan-core::{controller, watcher}`

**Files:**
- Create: `crates/asus-fan-core/src/controller.rs`
- Create: `crates/asus-fan-core/src/watcher.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`
- Test: `crates/asus-fan-core/tests/controller_watcher_tests.rs`

**Interfaces:**
- Consumes: `hwmon`, `curves`, `power_mode`, `sensors`, `state`, `error`
- Produces:
  - `asus_fan_core::controller::{FanController, CurvePointJson, StatusPayload, ActionPayload}`
    - `FanController::new(state_store: StateStore, dry_run: bool)` plus builder methods `with_hwmon_discoverer`, `with_power_mode_reader`, `with_temp_reader` (using `Arc<dyn Fn() -> ... + Send + Sync>`)
    - `setup(&self) -> Result<ActionPayload, AsusFanError>`
    - `set_mode(&self, mode: &str) -> Result<ActionPayload, AsusFanError>` (writes `hwmon` strictly before `save_config`)
    - `sync(&self) -> Result<ActionPayload, AsusFanError>` (returns `status: "skipped_uninitialized"` when uninitialized)
    - `status(&self, with_curves: bool) -> StatusPayload` (safe when `hwmon` is missing; includes `version`, `channels`, `fans`, `enable_states`, `fan_rpm`, `temperatures`, `pwm1_enable`, `pwm2_enable`, optional `hwmon_error`, optional `curves`)
    - `reset(&self) -> Result<ActionPayload, AsusFanError>` (restores `factory_default.json` + `enable=2`, clears active config/profiles, preserves `factory_default.json`)
  - `asus_fan_core::watcher::FanWatcher`
    - `FanWatcher::new(controller: FanController, debounce: Duration, poll_interval: Duration)`
    - `with_dbus_cmd(mut self, cmd: Option<Vec<String>>) -> Self`
    - `check_and_sync_if_needed(&self, last_power_mode: Option<&str>) -> Result<(String, bool), AsusFanError>`
    - `run_debounced_events<I>(&self, events: I, stop: Arc<AtomicBool>) -> Result<usize, AsusFanError> where I: Iterator<Item = String> + Send + 'static`
    - `run(&self, stop: Arc<AtomicBool>) -> Result<(), AsusFanError>` (initial sync, D-Bus `gdbus monitor` thread on `org.freedesktop.UPower.PowerProfiles` with fallback `net.hadess.PowerProfiles`, polling loop, clean child termination on stop)

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/controller_watcher_tests.rs`**
  - Full lifecycle test for 1-fan, 2-fan, and 3-fan fake sysfs trees: `status` (uninit) → `sync` (noop) → `setup` (resets dirty `enable==1` via `3`, captures factory, generates profiles, activates factory `enable==2`) → second `setup` raises `AlreadyInitialized` → `set_mode("auto")` follows KDE `power-saver`→`quiet` → `set_mode("performance")` locks performance while Power Mode stays `quiet` → `reset` restores factory and keeps `factory_default.json` → `set_mode`/`reset` when uninit raise `NotInitialized`.
  - Verify `set_mode` does NOT update `config.json` when `hwmon` write fails.
  - Verify `dry_run = true` writes neither `hwmon` nor state JSON files.
  - Verify `watcher::check_and_sync_if_needed` holds state lock across initialization check and config read, detects Power Mode transitions, and detects `pwm3_enable` drift on a 3-fan laptop.
  - Verify `watcher::run_debounced_events` coalesces a burst of 5 events inside the debounce window into 1 `sync`.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test controller_watcher_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `controller.rs` and `watcher.rs` and export from `lib.rs`**
  - Mirror exact JSON field names from `asus_fan/controller.py` plus `"version": APP_VERSION` in `StatusPayload`.
  - `FanWatcher::run` tolerates missing `gdbus` (falls back seamlessly to sysfs polling) and terminates child `gdbus` processes cleanly when `stop` flips `true`.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test controller_watcher_tests`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core && git commit -m "feat(core): implement FanController state machine and debounced FanWatcher"`

---

### Task 5: `asus-fan-core::updater` (Release Check, Verify, Safe Extract & `install.sh` Handoff)

**Files:**
- Create: `crates/asus-fan-core/src/updater.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`
- Test: `crates/asus-fan-core/tests/updater_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::APP_VERSION`, `asus_fan_core::error::AsusFanError`
- Produces:
  - Constants:
    - `GITHUB_LATEST_API_URL: &str = "https://api.github.com/repos/mriza/asus-fan-setting/releases/latest"`
    - `GITHUB_DOWNLOAD_PREFIX: &str = "https://github.com/mriza/asus-fan-setting/releases/download/"`
    - `INSTALL_SCRIPT_ASSET_NAME: &str = "install.sh"`
    - `RELEASE_ASSET_SUFFIX: &str = "-linux-x86_64.tar.gz"`
    - `CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt"`
  - Types: `UpdateRelation` (`Outdated`, `UpToDate`, `Ahead`), `ReleaseInfo`, `UpdateCheckResult`, `SelfUpdateResult` (all `Serialize, Deserialize, Clone, Debug, PartialEq`)
  - Functions:
    - `pub fn compare_versions(current: &str, latest_tag: &str) -> Result<UpdateRelation, AsusFanError>`
    - `pub fn validate_initial_download_url(url: &str) -> Result<(), AsusFanError>`
    - `pub fn validate_redirect_url(url: &str) -> Result<(), AsusFanError>` (must be `https://` and host `github.com` or ending in `.githubusercontent.com`)
    - `pub fn parse_sha256_for_asset(checksums_text: &str, asset_name: &str) -> Result<String, AsusFanError>`
    - `pub fn verify_sha256_bytes(data: &[u8], expected_hex: &str) -> Result<(), AsusFanError>`
    - `pub fn write_verified_install_script(script_bytes: &[u8], checksums_text: &str, dest_dir: &Path) -> Result<PathBuf, AsusFanError>` (verifies `install.sh` SHA-256 strictly before writing `dest_dir/install.sh` with mode `0o700`)
    - `pub fn check_latest_release(current_version: &str) -> Result<UpdateCheckResult, AsusFanError>`
    - `pub fn run_self_update_via_installer(current_version: &str, sudo_user: &str) -> Result<SelfUpdateResult, AsusFanError>` (checks latest release; returns idempotent no-op when `UpToDate`/`Ahead`; downloads standalone `install.sh` + `SHA256SUMS.txt` into `0700` `tempfile::TempDir`; verifies `install.sh` SHA-256 via `write_verified_install_script`; executes `TARGET_USER=<sudo_user> ASUS_FAN_VERSION=<latest_tag> bash <tmp>/install.sh --from-updater`; returns JSON result; cleans up temp dir on drop)

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/updater_tests.rs`**
  - `compare_versions_handles_v_prefix_and_all_relations`: `"0.3.0"` vs `"v0.3.1"` (`Outdated`), `"v0.3.0"` (`UpToDate`), `"v0.2.9"` (`Ahead`), invalid semver (`Err`).
  - `url_allowlist_rejects_http_and_foreign_hosts`: *(Review Focus #3)* rejects `http://...`, `https://evil.example/...`, and redirect host `evil.githubusercontent.com.attacker.com`; accepts `https://github.com/mriza/asus-fan-setting/releases/download/v0.3.1/install.sh` and redirect `https://objects.githubusercontent.com/...`.
  - `sha256_verification_rejects_mismatch_and_missing_entry`: *(Review Focus #3)* rejects altered bytes and missing filename line; accepts valid lowercase/uppercase 64-hex digest.
  - `write_verified_install_script_refuses_tampered_script_and_writes_0700_on_match`: *(Review Focus #3)* confirms tampered bytes return `Err(AsusFanError::UpdateFailed(_))` and leave no file in `dest_dir`, while matching SHA-256 writes `dest_dir/install.sh` with mode `0o700`.
  - `self_update_rejects_empty_or_root_sudo_user`: rejects `""` and `"root"` before any network call.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test updater_tests`
  - Expected: FAIL.

- [ ] **Step 3: Implement `updater.rs` and export from `lib.rs`**
  - Configure `ureq::Agent` with `redirects(0)` and perform manual redirect loop (max 5 hops) checking `validate_redirect_url` on every `Location` header!
  - Set `User-Agent: asusfangui/<APP_VERSION>`, `Accept: application/vnd.github+json`, 10s connect/read timeout for API metadata, `SHA256SUMS.txt`, and standalone `install.sh`.
  - Create temp dir with mode `0o700` before calling `write_verified_install_script`.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test updater_tests`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Run: `git add crates/asus-fan-core && git commit -m "feat(core): implement verified GitHub release updater and install.sh handoff"`

---

### Task 6: Headless CLI & Daemon Binary (`crates/asusfanctl`)

**Files:**
- Modify: `Cargo.toml` (add `"crates/asusfanctl"` to workspace members)
- Create: `crates/asusfanctl/Cargo.toml`
- Create: `crates/asusfanctl/src/main.rs`
- Test: `crates/asusfanctl/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::{APP_VERSION, controller::FanController, watcher::FanWatcher, state::{DEFAULT_STATE_DIR, StateStore}, updater::{check_latest_release, run_self_update_via_installer}, error::AsusFanError}`
- Produces: Binary `asusfanctl` supporting:
  - Global flags: `--dry-run`, `--state-dir <PATH>`, `--version` / `-V`
  - Subcommands: `status [--with-curves]`, `setup`, `set-mode <MODE>`, `sync`, `reset`, `watch [--debounce-ms 500] [--poll-ms 2000]`, `check-update`, `self-update`
  - Security helper: `enforce_sudo_privilege_boundary(euid: u32, sudo_user: Option<&str>, has_state_dir_flag: bool) -> Result<(), AsusFanError>`

- [ ] **Step 1: Write failing tests in `crates/asusfanctl/tests/cli_tests.rs`**
  - `cli_version_flag_outputs_0_3_0`: asserts `asusfanctl --version` contains `0.3.0`.
  - `cli_status_uninit_outputs_valid_json`: runs with `--state-dir <tmp>` and fake `ASUS_FAN_HWMON_DIR`, asserts exit `0` and JSON contains `"initialized": false`, `"version": "0.3.0"`, `"channels"`, `"temperatures"`.
  - `cli_full_lifecycle_json_roundtrip`: runs `setup`, `set-mode auto`, `set-mode performance`, `sync`, `status --with-curves`, `reset` against temp dir & fake `hwmon`.
  - `cli_invalid_mode_returns_exit_2_json_stderr`: asserts non-zero exit `2` and valid JSON error object on `stderr`.
  - `cli_sudo_guard_rejects_state_dir_and_ignores_env_overrides`: *(Review Focus #4)* unit-tests `enforce_sudo_privilege_boundary(0, Some("alice"), true)` returning `Err(AsusFanError::PrivilegeError(_))` and env sanitizer dropping `ASUS_FAN_*` override keys when invoked under `sudo`.
  - `cli_self_update_accepts_no_url_or_path_flags`: asserts `asusfanctl self-update --url http://evil` fails with exit `2`.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asusfanctl`
  - Expected: FAIL.

- [ ] **Step 3: Implement `crates/asusfanctl/src/main.rs`**
  - Register `SIGTERM` and `SIGINT` handler (via `libc::signal` writing an `AtomicBool`) so `asusfanctl watch` exits cleanly under `systemd stop`.
  - Print JSON to `stdout` on success; print `{"ok": false, "error": "<kind>", "message": "..."}` to `stderr` on error (`exit 2` for `InvalidMode`/`PrivilegeError`/clap arg errors, `exit 1` otherwise).

- [ ] **Step 4: Run tests and headless linkage check**
  - Run: `cargo test -p asusfanctl && cargo build --release -p asusfanctl && ldd target/release/asusfanctl`
  - Expected: All tests PASS; `ldd` shows NO `vulkan`, `wayland`, `xcb`, `x11`, `xkbcommon`, `fontconfig`, `freetype`, or `libssl`.

- [ ] **Step 5: Commit**
  - Run: `git add Cargo.toml Cargo.lock crates/asusfanctl && git commit -m "feat(cli): implement headless asusfanctl binary and privilege guards"`

---

### Task 7: Native GPUI Desktop Frontend (`crates/asusfangui`)

**Files:**
- Modify: `Cargo.toml` (add `"crates/asusfangui"` to workspace members)
- Create: `crates/asusfangui/Cargo.toml`
- Create: `crates/asusfangui/src/main.rs`
- Create: `crates/asusfangui/src/app.rs`
- Create: `crates/asusfangui/src/views.rs`
- Create: `crates/asusfangui/src/update_modal.rs`
- Test: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Consumes: `asus_fan_core::{APP_VERSION, controller::FanController, power_mode::{display_power_mode_label, resolve_target_profile}, state::StateStore, updater::{UpdateCheckResult, UpdateRelation, check_latest_release}}`
- Produces:
  - Binary `asusfangui` (fixed width `500px`, title `"ASUS Fan Curve Switcher"`, `Esc` closes window, bundled `assets/asus-rog.png` embedded or loaded from `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png`).
  - Pure testable view-model helpers in `app.rs` & `update_modal.rs`:
    - `format_gpu_temp(temps: &Temperatures) -> String`
    - `channel_header(channel: &str) -> String`
    - `build_curve_preview_rows(status: &StatusPayload, selected_mode: &str) -> (String, Vec<String>, Vec<Vec<String>>)`
    - `UpdateModalState` (`Hidden`, `Checking`, `UpToDate { current }`, `Ahead { current, latest }`, `Available { info }`, `Updating { target_version }`, `Error { message }`)
    - `build_privileged_cmd(args: &[&str]) -> Vec<String>` (uses `ASUS_FAN_CTL_CMD` override or `/usr/local/bin/asusfanctl` via `sudo -n`)
    - `spawn_detached_self()` (Unix `setsid` + null stdio spawning `~/.local/bin/asusfangui`, returning `Result<(), io::Error>`)

**Local environment note:** Compiling `asusfangui` locally on Fedora requires GPUI C headers (`fontconfig-devel`, `freetype-devel`, `libxkbcommon-devel`, `libxkbcommon-x11-devel`, `wayland-devel`, `libX11-devel`, `libxcb-devel`, `xcb-util-renderutil-devel`, `vulkan-loader-devel`). Install them only if absent on the build host; `ci.yml` and `release.yml` install the Ubuntu equivalents automatically.

- [ ] **Step 1: Verify `gpui 0.3` / `gpui_platform 0.3` dependency resolution**
  - Configure `crates/asusfangui/Cargo.toml` preferring official `crates.io` releases for `gpui = "0.3"` and `gpui_platform = { version = "0.3", features = ["font-kit", "wayland", "x11"] }`. If `gpui_platform 0.3` is not published officially on `crates.io`, pin both from `git = "https://github.com/zed-industries/gpui"` at an exact release tag/commit SHA (committed in `Cargo.lock`). Never use unofficial mirrors.

- [ ] **Step 2: Write failing unit tests in `crates/asusfangui/tests/gui_state_tests.rs`**
  - `format_gpu_temp_cases`: `dGPU + iGPU`, `dGPU only`, `suspended + iGPU` → `"Sleeping (iGPU ...)"`, `suspended only` → `"Sleeping"`, `iGPU only`, `N/A`.
  - `curve_preview_adapts_to_1_2_3_fans`: asserts headers and row values for `["pwm1"]`, `["pwm1", "pwm2"]`, and `["pwm1", "pwm2", "pwm3"]`, plus `"Balanced — Manual lock (cool & smooth)"` label (literal `&`, no doubled `&&`).
  - `update_modal_state_never_starts_update_before_confirm`: verifies transition `Hidden -> Checking -> Available` performs zero subprocess calls; only explicit `ConfirmUpdate` transitions to `Updating` and dispatches `["self-update"]`.
  - `build_privileged_cmd_uses_sudo_n_and_respects_override`.

- [ ] **Step 3: Run tests to verify failure**
  - Run: `cargo test -p asusfangui --test gui_state_tests`
  - Expected: FAIL.

- [ ] **Step 4: Implement `app.rs`, `views.rs`, `update_modal.rs`, and `main.rs`**
  - Background thread polls `FanController::status(false)` directly in-process every 2 seconds (no subprocess spawn) and sends `StatusPayload` over an async channel to refresh the GPUI view; stops cleanly on close.
  - Top bar / `Tools` menu: `Refresh Status`, `Check for Updates…`, `Reset to Factory Default` (enabled only when initialized), and subtle `v0.3.0` version label.
  - `UpdateModalState::Available` displays current → latest version, truncated release notes with release URL, explicit restart confirmation copy from Spec Section 5.4, and **`Update & Restart`** / **`Cancel`** buttons.
  - On `Update & Restart`: spawns background thread calling `sudo -n /usr/local/bin/asusfanctl self-update`; on `"status": "updated"`, calls `spawn_detached_self()` and then `cx.quit()`; on failure, stays open showing error with `Close` / `Retry`.
  - `Reset to Factory Default` opens an in-window confirmation modal before running `reset`.

- [ ] **Step 5: Run tests and release build**
  - Run: `cargo test -p asusfangui && cargo build --release -p asusfangui`
  - Expected: PASS (clean build, zero errors).

- [ ] **Step 6: Commit**
  - Run: `git add Cargo.toml Cargo.lock crates/asusfangui && git commit -m "feat(gui): implement native GPUI asusfangui frontend and update modal"`

---

### Task 8: Distro-Independent `install.sh`, `uninstall.sh`, `systemd/`, Desktop Template & Packaging Tests

**Files:**
- Modify: `systemd/asus-fan-boot.service`
- Modify: `systemd/asus-fan-wake.service`
- Modify: `systemd/asus-fan-watch.service`
- Create: `desktop/asusfangui.desktop.in`
- Modify: `install.sh`
- Modify: `uninstall.sh`
- Create: `tests/test_packaging.sh` (or Rust integration test `crates/asus-fan-core/tests/packaging_tests.rs` — use Rust test so it runs in `cargo test --workspace` with zero Python dependency!)

**Interfaces:**
- Consumes: `asusfanctl`, `asusfangui`, `assets/asus-rog.png`, `systemd/asus-fan-{boot,wake,watch}.service`, `desktop/asusfangui.desktop.in`
- Produces:
  - `systemd/*.service` pointing `ExecStart=/usr/local/bin/asusfanctl {sync|watch}`
  - `desktop/asusfangui.desktop.in` with `__EXEC__` and `__ICON__` placeholders replaced with resolved absolute `$TARGET_HOME/.local/...` paths
  - `install.sh` supporting 3 modes: local tarball, piped `curl | bash`, and `--from-updater`
  - `uninstall.sh` restoring factory defaults and removing root, user, and legacy Python v1/v2 artifacts

- [ ] **Step 1: Write failing packaging & script behavior tests in `crates/asus-fan-core/tests/packaging_tests.rs`**
  - Verify `bash -n install.sh` and `bash -n uninstall.sh` succeed and both scripts are executable.
  - Verify `systemd/*.service` all reference `/usr/local/bin/asusfanctl` (never `/usr/local/bin/asus-fan-ctl`).
  - Verify `desktop/asusfangui.desktop.in` contains `__EXEC__`, `__ICON__`, `Name=ASUS Fan Curve Switcher`, and ASUS keywords (`zenbook;vivobook;tuf;rog;zephyrus;`).
  - Verify `install.sh`:
    - *(Review Focus #1)* Does NOT run `exec sudo bash "$0"` when stdin is piped / non-root without local files; instead downloads & verifies SHA-256 tarball as the regular user into a temp dir, extracts, and calls `sudo` only for privileged system install steps (with `TARGET_USER="$USER"`).
    - *(Review Focus #2/#3)* Supports `--from-updater`, verifies the tarball SHA-256 against `SHA256SUMS.txt` before extracting or stopping `asus-fan-watch.service`, installs an `ERR` recovery trap that restarts `asus-fan-watch.service` on mid-replace failure, and replaces root/user files via atomic same-directory temp write + `chmod` + `mv -f`.
    - *(Review Focus #4)* Writes the exact explicit `NOPASSWD` allowlist in `/etc/sudoers.d/asusfanctl` (validated via `visudo -cf` on a temp file first) with zero `--state-dir` wildcard.
    - Cleans all legacy Python/PySide6 files (`/opt/asus-fan-ctl/asus_fan`, `/usr/local/bin/asus-fan-ctl`, `/usr/local/bin/asus-fan-switcher`, `/usr/local/bin/rog-fan-switcher`, `/etc/sudoers.d/asus-fan-ctl`, `/usr/share/applications/{asus,rog}-fan-switcher.desktop`) while preserving `/var/lib/asus-fan-ctl/` v2 JSON state and archiving legacy v1 `.env`.
    - Uses `getent passwd "$TARGET_USER"` to resolve `TARGET_HOME` for user-space `~/.local/` files.
  - Verify `uninstall.sh` runs `/usr/local/bin/asusfanctl reset || true`, cleans root files, user `$TARGET_HOME/.local/` files, and legacy artifacts.

- [ ] **Step 2: Run tests to verify failure**
  - Run: `cargo test -p asus-fan-core --test packaging_tests`
  - Expected: FAIL.

- [ ] **Step 3: Update `systemd/*.service`, create `desktop/asusfangui.desktop.in`, and rewrite `install.sh` & `uninstall.sh`**
  - Keep `install.sh` free of distro package managers (`dnf`/`apt`/`pacman`/`zypper`) and `python3` — use only `bash`, `curl`, `tar`, `sha256sum`, `sudo`, `getent`, `install`, `mv`, `visudo`, `systemctl`.
  - Support optional `ASUS_FAN_VERSION=vX.Y.Z` for pinning remote downloads.

- [ ] **Step 4: Run tests to verify pass**
  - Run: `cargo test -p asus-fan-core --test packaging_tests`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - Run: `git add systemd desktop/asusfangui.desktop.in install.sh uninstall.sh crates/asus-fan-core/tests/packaging_tests.rs && git commit -m "feat(packaging): add distro-independent install.sh, updater handoff, and systemd units"`

---

### Task 9: `100x` Formal Property Verification, Mutation Runner & Legacy Python Cleanup

**Files:**
- Create: `crates/asus-fan-core/examples/check_properties.rs` (accepts `--property <id>`)
- Modify: `verify/mutate.py` (update mutations to target Rust sources in `crates/` and invoke `cargo run --quiet -p asus-fan-core --example check_properties -- --property <id>`)
- Update (generated): `verify/red/*.txt`, `verify/ledger.tsv`
- Delete: `asus_fan/`, `bin/asus-fan-ctl`, `bin/asus-fan-switcher`, `desktop/asus-fan-switcher.desktop`, `tests/`, `verify/check_properties.py`

**Interfaces:**
- Consumes: `asus_fan_core::{controller, curves, hwmon, power_mode, state, updater}`
- Produces:
  - Exhaustive BFS property checker verifying all 6 property kinds (`state-domains`, `transition-coverage`, `strict-preconditions`, `pinned-postconditions`, `core-invariants`, `system-liveness`) + updater URL/checksum invariants across 1-fan, 2-fan, and 3-fan devices.
  - Regenerated `verify/red/*.txt` and `verify/ledger.tsv` with SHA-256 hashes covering the Rust source files.
  - Clean 100%-Rust repository (zero obsolete Python application/test files).

- [ ] **Step 1: Write `crates/asus-fan-core/examples/check_properties.rs`**
  - Mirror the 33-state / 429-transition BFS verification over real `FanController`, `StateStore`, `curves`, `power_mode`, and `updater` functions, checking all 6 property IDs plus `--property <id>` filter.
  - Include explicit checks for: 1/2/3-fan auto-lift floor, read-only Power Mode, KDE `power-saver` → `quiet`, `factory_default.json` immutability, HTTPS/host redirect allowlist, and SHA-256 gate.

- [ ] **Step 2: Run property checker green**
  - Run: `cargo run --quiet -p asus-fan-core --example check_properties`
  - Expected: 6/6 PASS (exit `0`).

- [ ] **Step 3: Update `verify/mutate.py` to mutate isolated copies of `crates/asus-fan-core` (with a standalone temp workspace `Cargo.toml` listing only `crates/asus-fan-core` plus copied `Cargo.lock`, sharing `CARGO_TARGET_DIR` for fast rebuilds) and run against Rust `check_properties`**
  - Keep at least 8 concrete single-defect mutations (matching the original 6 core invariants/liveness/preconditions/postconditions plus updater URL/checksum mutations), generate authentic failing traces in `verify/red/<property>.txt`, and write `verify/ledger.tsv` covering `crates/asus-fan-core/src/*.rs`, `crates/asusfanctl/src/main.rs`, and `crates/asusfangui/src/*.rs` (layout waiver).

- [ ] **Step 4: Run mutation suite and confirm 0 survivors**
  - Run: `python3 verify/mutate.py`
  - Expected: `killed=8, survived=0` (or more killed, strictly `survived=0`).

- [ ] **Step 5: Remove legacy Python files and verify zero dangling references**
  - Run: `git rm -r asus_fan bin desktop/asus-fan-switcher.desktop tests verify/check_properties.py`
  - Re-run: `cargo test --workspace` and `cargo run --quiet -p asus-fan-core --example check_properties` to confirm nothing depends on removed Python files.

- [ ] **Step 6: Commit**
  - Run: `git add -A && git commit -m "chore: port 100x property/mutation suite to Rust and remove legacy Python code"`

---

### Task 10: GitHub Actions CI & Release Workflows, Documentation & Final Audit

**Files:**
- Create: `.github/workflows/ci.yml`
- Create: `.github/workflows/release.yml`
- Modify: `README.md`
- Modify: `CONTRIBUTING.md`

**Interfaces:**
- Consumes: Entire Rust workspace, `install.sh`, `uninstall.sh`, `systemd/`, `desktop/asusfangui.desktop.in`, `assets/asus-rog.png`, `verify/mutate.py`
- Produces:
  - CI pipeline validating every push/PR to `main` on `ubuntu-22.04`
  - Release pipeline triggered on `v*` tag push building glibc-2.35-compatible `asus-fan-setting-${TAG}-linux-x86_64.tar.gz` + `SHA256SUMS.txt` and publishing to GitHub Releases (`make_latest: true` for stable tags, `prerelease: true` & `make_latest: false` for `-alpha`/`-beta`/`-rc`)
  - Updated `README.md` showing both manual `install.sh` download and one-line `curl -fsSL https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh | bash`, in-app `Check for Updates…`, v0.3.0 Rust + GPUI architecture, and testing instructions.

- [ ] **Step 1: Create `.github/workflows/ci.yml` and `.github/workflows/release.yml`**
  - Both run on `ubuntu-22.04` (`glibc 2.35`) with GPUI Linux build deps (`build-essential`, `pkg-config`, `clang`, `libfontconfig1-dev`, `libfreetype6-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libx11-xcb-dev`, `libxcb1-dev`, `libxcb-render0-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libvulkan1`, `mesa-vulkan-drivers`), `dtolnay/rust-toolchain@stable`, and `Swatinem/rust-cache@v2`.
  - `release.yml` enforces:
    - `GITHUB_REF_NAME` == `v<workspace.package.version>` from `Cargo.toml`
    - `cargo test --workspace` + `check_properties` + `python3 verify/mutate.py` (`survived=0`)
    - `cargo build --release --workspace`
    - `ldd target/release/asusfanctl` fails if output matches `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl`
    - Tarball staging dir `asus-fan-setting-${TAG}-linux-x86_64/` containing `asusfanctl`, `asusfangui`, `systemd/`, `desktop/asusfangui.desktop.in`, `assets/asus-rog.png`, `uninstall.sh`, `LICENSE`, `README.md` (**no `install.sh` inside the tarball**)
    - Copy standalone `install.sh` beside tarball and generate `SHA256SUMS.txt` covering **both** `asus-fan-setting-${TAG}-linux-x86_64.tar.gz` and `install.sh`
    - Release published with all 3 assets via `softprops/action-gh-release@v2` (or `gh release create`) setting `generate_release_notes: true`, `prerelease: <contains '-'>`, `make_latest: <not contains '-'>`.

- [ ] **Step 2: Update `README.md` and `CONTRIBUTING.md`**
  - Document side-by-side manual `install.sh` download (`https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh`) + one-line `curl -fsSL https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh | bash`.
  - Document `~/.local/` GUI layout vs `/opt/asus-fan-ctl/bin/asusfanctl` root layout, **Tools → Check for Updates…** (with restart confirmation & `install.sh --from-updater`), migration from Python v1/v2, and Fedora/Ubuntu GPUI build dependencies for contributors.

- [ ] **Step 3: Run full final verification suite**
  - Run: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && cargo run --quiet -p asus-fan-core --example check_properties && python3 verify/mutate.py && bash -n install.sh uninstall.sh`
  - Run headless linkage check: `ldd target/release/asusfanctl` (no GPU/GUI/OpenSSL libs).
  - Run live read-only check on host: `target/release/asusfanctl --dry-run --state-dir /tmp/asus-fan-v03-check status && rm -rf /tmp/asus-fan-v03-check`.
  - Audit English-only text across repo files and verify `verify/ledger.tsv` cross-references.

- [ ] **Step 4: Commit**
  - Run: `git add .github/workflows README.md CONTRIBUTING.md && git commit -m "ci,docs: add ubuntu-22.04 CI/release workflows and update v0.3.0 docs"`
