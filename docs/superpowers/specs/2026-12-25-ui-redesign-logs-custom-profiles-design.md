# Design Specification: `asus-fan-setting` v0.4.0 (Compact 3-Mode UI, Settings & Logs Windows, Custom User Profiles, Backend Event Log)

- **Date:** 2026-12-25
- **Target Version:** `v0.4.0` (builds on the `v0.3.0` pure-Rust dual-binary workspace)
- **Target Platform & Hardware:** `x86_64` Linux (systemd-based distributions) on ASUS laptops supporting `asus-nb-wmi` / `asus_custom_fan_curve` (1, 2, or 3+ fan channels)
- **Methodology:** `obra/superpowers` (brainstorm → design → plan → TDD → review) + `DeadInternetStudios/100x-engineer-skill` (exhaustive properties + mutation proofs + `verify/ledger.tsv`)

---

## 1. Intent & Why

In `v0.3.0`, the main GPUI window displays all 5 modes plus the 8-point Curve Preview table inline, making the daily switcher window tall (`760px`) even though most users only pick a mode and glance at live temperatures/RPMs. At the same time, three practical gaps exist:

1. **No visibility into background errors or warnings:** `asus-fan-watch.service`, `asus-fan-boot.service`, `asus-fan-wake.service`, and CLI commands only write errors to stderr/journald, so users cannot inspect profile-change history or background issues from inside the GUI.
2. **Fixed telemetry polling rate:** Users cannot adjust the GUI's temperature and fan-RPM refresh cadence (hardcoded at 2 seconds).
3. **No custom user fan curves:** Users cannot customize fan curves (`user1`, `user2`) without editing JSON files manually.

`v0.4.0` streamlines the main window to a compact 3-mode switcher (`Factory Default`, `Auto`, and `Manual` with a profile dropdown), moves Curve Preview into a dedicated **Settings** window alongside polling-interval configuration and a safe `User 1` / `User 2` curve editor, and adds a persistent bounded backend event log surfaced in a dedicated **Logs** window with an inline warning/error badge on the main window.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Compact 3-mode main window (`500×440`, fixed):**
   - Keep live telemetry (CPU temp/RPM, GPU temp/RPM, optional Mid RPM, `hwmon` path, read-only system Power Mode, active effective profile).
   - Remove the inline Curve Preview table from the main window.
   - Replace the 5 radio buttons with 3 radio modes: **Factory Default**, **Auto**, and **Manual** (with a dropdown selecting from `Quiet`, `Balanced`, `Performance`, `User 1 (Custom)`, and `User 2 (Custom)`).
   - Show a clickable inline badge (`⚠ Warning · View Logs` / `⚠ Error · View Logs`) inside the telemetry card when the latest backend log entry has level `warn` or `error`.
2. **Persistent bounded backend event log (`events.log`) & Logs window (`640×480`):**
   - Store up to `300` entries as JSON Lines in `/var/lib/asus-fan-ctl/events.log` (`0644`, readable by unprivileged GUI without `sudo`, written atomically under a dedicated lock file `.events.lock`).
   - Log only profile-change actions (`setup`, `set-mode`, `sync` when applied, `reset`, `save-profile`, `self-update`) and backend `warn`/`error` events (including `watch` drift/D-Bus warnings).
   - Expose a dedicated single-instance **Logs** window with quick filters (`All`, `Warnings & Errors`, `Profile Changes`), newest-first ordering, `Refresh`, and `Close`.
3. **Settings window (`660×600`) with 2 tabs (`General` and `Fan Curves`):**
   - **`General` tab:** Configure GUI telemetry polling interval (`1s`–`30s`, quick presets `1s`, `2s`, `3s`, `5s`, `10s`, default `2s`), persisted in user-space `$XDG_CONFIG_HOME/asusfangui/settings.json` (fallback `~/.config/asusfangui/settings.json`) and applied live without restarting.
   - **`Fan Curves` tab:** Display read-only Curve Preview tables for built-in profiles (`Factory`, `Quiet`, `Balanced`, `Performance`) and an interactive stepper editor for editable custom profiles (`User 1`, `User 2`), with dynamic channel tabs (`CPU (pwm1)`, `GPU (pwm2)`, `Mid (pwm3)`, ...).
4. **Safe custom user profiles (`user1`, `user2`) with strict factory-floor enforcement:**
   - Seed `user1` from `balanced` and `user2` from `performance` during `setup` (and synthesize them in memory when loading legacy `v0.2`/`v0.3.0` `profiles.json` files lacking `user1`/`user2`).
   - Enforce strict validation in **both** GUI and backend (`asusfanctl save-profile user1|user2`): every point must be within bounds, monotonic in temperature and PWM, and **greater than or equal to the interpolated `Factory Default` curve** at that temperature. Saving values below `Factory Default` is rejected (never silently auto-lifted).
   - Persist `user1` and `user2` in `/var/lib/asus-fan-ctl/profiles.json` so root `boot`/`wake`/`watch` services enforce them reliably without trusting user-writable home paths.
5. **Preserve all `v0.3.0` invariants, security boundaries, and pure-Rust status:**
   - Zero Python files anywhere in the repository; all code, comments, UI text, tests, and docs in English.
   - Clean uninstall (`uninstall.sh`) removes `/var/lib/asus-fan-ctl/` (including `events.log` and `.events.lock`) and `~/.config/asusfangui/`.

### Non-Goals
- No drag-and-drop graphical curve canvas (steppers prevent typos and keep GPUI layout deterministic).
- No change to `asus-fan-watch.service` polling interval from the GUI Settings window (the polling setting governs the GUI's live telemetry refresh interval).
- No user-defined arbitrary profile names or more than 2 custom slots (`user1`, `user2`).
- No log export dialog, log search bar, or system tray icon.
- No `.deb`, `.rpm`, or Flatpak packaging; keep the 3-asset GitHub Releases + `install.sh` distribution model.

### Anti-Goals (Absolute Failures)
1. **NEVER log periodic temperature/RPM polls or no-op watcher ticks** (prevents log churn and SSD wear).
2. **NEVER allow saving `user1` or `user2` points below the interpolated `Factory Default` curve** (enforced strictly in both GUI and `asusfanctl save-profile`).
3. **NEVER let an event-log I/O failure abort or corrupt a fan-curve operation.** Logging is best-effort and degrades to stderr warnings on failure.
4. **NEVER add wildcards or path flags to `/etc/sudoers.d/asusfanctl`.** `save-profile` must accept strictly fixed profile arguments (`user1` or `user2`) and read bounded JSON from stdin.
5. **NEVER modify or force system Power Mode.** System Power Mode remains strictly read-only.
6. **NEVER wake a runtime-suspended NVIDIA dGPU.** Check PCI `runtime_status` before invoking `nvidia-smi`.
7. **NEVER link Vulkan, Wayland, X11, Fontconfig, FreeType, XCB, or OpenSSL (`libssl`) into `asusfanctl`.**
8. **NEVER delete or overwrite `factory_default.json`** during normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`, `save-profile`, `self-update`, `install.sh` upgrades).
9. **NEVER persist `/sys/class/hwmon/hwmonN` paths statically across reboots.**
10. **NEVER write to `events.log` or user/system state files when `--dry-run` is active.**

---

## 3. Approaches Considered

### 3.1 Window Layout & Navigation Architecture

| Option | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Option 1: Compact Main Window + Single-Instance Secondary GPUI Windows** | Main window shrinks to `500×440`; `Settings` (`660×600`) and `Logs` (`640×480`) open as separate single-instance GPUI windows tied to the main window's lifecycle. | (+) Main window stays compact and fast; 8-point curve editor and logs have generous space without cramped scrolling; Logs window can sit side-by-side while toggling profiles. (-) Requires tracking optional child window handles in GPUI and closing them when the main window closes. | **Chosen** |
| **Option 2: Fixed Larger Single Window with In-Window Overlays** | Keep one window sized up to `560×640` and render Settings/Logs as scrim overlays (same pattern as Reset/Update modals). | (+) Simplest window lifecycle. (-) Forces the main window to stay oversized and mostly empty during normal daily use, or squeezes the 8-point editor into a narrow scrollable modal. | Rejected |
| **Option 3: Compact Single Window with Programmatic Resize** | Start at `500×440` and resize to `660×600` when opening Settings/Logs, shrinking back on close. | (+) Single window. (-) Programmatic resize of fixed-size windows can jump or be blocked by Wayland/KDE KWin window rules. | Rejected |

### 3.2 Custom Profile Storage & `sudoers` Write Path

| Option | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Option A: Store in `/var/lib/asus-fan-ctl/profiles.json` via `asusfanctl save-profile user1\|user2` (stdin JSON)** | Root-owned `profiles.json` holds all profiles including `user1` and `user2`. GUI pipes validated JSON (max 64 KiB) to `sudo -n /usr/local/bin/asusfanctl save-profile user1\|user2`. | (+) Zero wildcards in sudoers; root `boot`/`wake`/`watch` services safely enforce `user1`/`user2` without trusting user-writable files; backend enforces factory floor. (-) Adds 4 explicit sudoers entries (`set-mode user1`, `set-mode user2`, `save-profile user1`, `save-profile user2`). | **Chosen** |
| **Option B: Store `user1`/`user2` in `~/.config/asusfangui/`** | GUI edits JSON directly without `sudo`. | (-) Root services cannot safely read or trust user-writable home directories; breaks persistence across boot/wake before login. | Rejected |

### 3.3 Backend Event Log Storage

| Option | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Option A: Bounded JSONL `/var/lib/asus-fan-ctl/events.log` (`0644`, max 300 entries)** | Dedicated file written atomically under `.events.lock` with world-readable `0644` permissions; GUI reads it directly without `sudo`. | (+) Captures CLI, `boot`, `wake`, `watch`, and `self-update` events uniformly; zero `systemd-journal` group setup; zero polling noise; bounded disk usage. (-) Requires a tiny dedicated lock/rotation helper (~100 lines) in `asus-fan-core`. | **Chosen** |
| **Option B: Query `journalctl` from GUI** | Shell out to `journalctl -u asus-fan-*`. | (-) Misses direct `asusfanctl` CLI actions; fails for non-`systemd-journal` users; mixes unrelated systemd noise. | Rejected |

---

## 4. Detailed Backend Specification (`asus-fan-core` & `asusfanctl`)

### 4.1 Profiles & User Modes

In `crates/asus-fan-core/src/curves.rs`:

```rust
pub const PROFILE_NAMES: [&str; 6] = [
    "factory", "quiet", "balanced", "performance", "user1", "user2",
];
pub const BUILTIN_CUSTOM_PROFILES: [&str; 3] = ["quiet", "balanced", "performance"];
pub const EDITABLE_PROFILE_NAMES: [&str; 2] = ["user1", "user2"];
pub const ALL_CUSTOM_PROFILE_NAMES: [&str; 5] = [
    "quiet", "balanced", "performance", "user1", "user2",
];
```

In `crates/asus-fan-core/src/power_mode.rs`:

```rust
pub const USER_MODES: [&str; 7] = [
    "factory", "auto", "quiet", "balanced", "performance", "user1", "user2",
];
pub const MANUAL_PROFILE_NAMES: [&str; 5] = [
    "quiet", "balanced", "performance", "user1", "user2",
];
pub const SYSTEM_POWER_MODES: [&str; 3] = ["quiet", "balanced", "performance"];
```

- `resolve_target_profile(user_mode, system_power_mode)`:
  - `"factory"` → `"factory"`
  - `"auto"` → `normalize_power_mode(Some(system_power_mode))` (`"quiet"`, `"balanced"`, or `"performance"`)
  - `"quiet" | "balanced" | "performance" | "user1" | "user2"` → `user_mode`
  - Anything else → `Err(AsusFanError::InvalidMode(...))`
- `generate_custom_profiles(factory_curves)`:
  - Generates `quiet`, `balanced`, `performance` (with existing auto-lift floor logic).
  - Seeds `user1` as an exact clone of `balanced` and `user2` as an exact clone of `performance` across all detected `pwm<N>` channels.
- **Backward compatibility (`StateStore::load_profiles` & `save_profiles`):**
  - `save_profiles` validates and persists all 5 entries in `ALL_CUSTOM_PROFILE_NAMES` (`quiet`, `balanced`, `performance`, `user1`, `user2`) with matching channel sets across profiles.
  - `load_profiles` requires the 3 `BUILTIN_CUSTOM_PROFILES` (`quiet`, `balanced`, `performance`). If `user1` is absent (legacy `v0.2`/`v0.3.0` `profiles.json`), it synthesizes `user1 = balanced.clone()` in memory. If `user2` is absent, it synthesizes `user2 = performance.clone()` in memory. If either is present, it validates its curves and channel set strictly.
  - Existing `v0.2`/`v0.3.0` users therefore upgrade seamlessly without re-running `setup`.

### 4.2 Strict Factory-Floor Validation & Percentage Conversion

In `crates/asus-fan-core/src/curves.rs`:

1. **`validate_curve_above_factory(candidate: &[(i32, i32)], factory_curve: &[(i32, i32)]) -> Result<Vec<(i32, i32)>, AsusFanError>`**
   - Validates `factory_curve` via `validate_curve(factory_curve)?`.
   - Validates `candidate` via `validate_curve(candidate)?` (exact `8` points, `temp_c` in `0..=105`, `pwm` in `0..=255`, non-decreasing in both temperature and PWM).
   - For each `(idx, &(t, p))` in `candidate.iter().enumerate()`:
     - Computes `let floor_pwm = interpolate_pwm(factory_curve, t)?;`.
     - If `p < floor_pwm`, returns `Err(AsusFanError::InvalidCurve(format!("Point #{} ({t}°C) PWM {p} is below Factory Default floor {floor_pwm}", idx + 1)))`.
   - Never silently lifts `p`; strict rejection is required.

2. **`min_allowed_pct_for_pwm(floor_pwm: i32) -> i32`**
   - Clamps `floor_pwm` to `0..=255`.
   - Returns the smallest integer `pct` in `0..=100` such that `(pct * 255 + 50) / 100 >= clamped_floor`.
   - Prevents off-by-one mismatches where `pwm_to_pct(floor_pwm)` rounds down by 1% and produces a PWM 1–2 counts below `floor_pwm` on save.

### 4.3 Persistent Backend Event Log (`crates/asus-fan-core/src/event_log.rs`)

- **Path:** `<state_dir>/events.log` (default `/var/lib/asus-fan-ctl/events.log`).
- **Format:** UTF-8 JSON Lines (one compact JSON object per line, trailing `\n`), file mode `0644`.
- **Retention cap:** `MAX_LOG_ENTRIES = 300`. When appending, read existing valid lines, push the new entry, keep the last `300` entries, and write atomically via `NamedTempFile` in `<state_dir>` + `flush` + `sync_all` + `chmod 0644` + `persist`.
- **Locking:** Dedicated `<state_dir>/.events.lock` advisory `flock` (`0644`, `truncate(false)`) — intentionally separate from `state_store.locked()` (`.lock`) so event logging can never deadlock if called while the state lock is held.
- **Schema:**
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "lowercase")]
  pub enum LogLevel {
      Info,
      Warn,
      Error,
  }

  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  pub struct LogEntry {
      pub timestamp: String, // RFC 3339 UTC
      pub level: LogLevel,
      pub source: String,    // "cli" | "boot" | "wake" | "watch" | "gui" | "updater"
      pub action: String,    // "setup" | "set-mode" | "sync" | "reset" | "save-profile" | "self-update" | "watch"
      pub message: String,
  }
  ```
- **API:**
  - `EventLog::new(state_dir: impl Into<PathBuf>) -> Self`
  - `EventLog::log_file(&self) -> PathBuf`
  - `EventLog::append(&self, level: LogLevel, source: &str, action: &str, message: impl Into<String>)` — best-effort (prints warning to stderr on I/O failure, never returns `Err` to callers).
  - `EventLog::read_recent(&self, limit: usize) -> Vec<LogEntry>` — reads `events.log` without acquiring any lock (safe for unprivileged readers), skips malformed lines silently, returns at most `limit` entries ordered **newest-first**.
  - `EventLog::file_stamp(&self) -> Option<(SystemTime, u64)>` — returns `(mtime, len)` so the GUI telemetry loop skips re-parsing when unchanged.
- **Exact logging rules:**
  - **Never** log during `dry_run`.
  - `setup`: `Info` on success (include `hwmon` path & channel count); `Error` on failure.
  - `set-mode`: `Info` on success (`mode=<m>, effective=<p>, power_mode=<sys>`); `Error` on failure.
  - `sync`: `Info` **only** when `status == "applied"` (include `source`, `mode`, `effective`); `Error` on failure; **never** log `skipped_uninitialized`.
  - `reset`: `Info` on success; `Error` on failure.
  - `save-profile`: `Info` on success (include profile name, channel count, and whether live `hwmon` was reapplied); `Error` on failure (including factory-floor rejections).
  - `self-update`: `Info` when updated (`updated_from -> updated_to`); `Error` on failure.
  - `watch`: **single** `Error` entry (`source: "watch"`, `action: "sync"`) on initial/periodic sync failure (deduplicated once per failure episode until a subsequent sync succeeds, so a persistent error never floods or rotates out `events.log`); `Warn` (`source: "watch"`, `action: "watch"`) only when `gdbus` is present and **all** attempted D-Bus monitor commands fail or exit unexpectedly while running (absent `gdbus` or falling back from the primary bus name to `net.hadess.PowerProfiles` does not warn); **never** log periodic no-drift polls, temperatures, or RPMs.
  - `status`, `check-update`, `logs`: **never** log.

### 4.4 `FanController` Changes (`crates/asus-fan-core/src/controller.rs`)

- Holds `event_log: EventLog` (initialized from `state_store` path) and `log_source: String` (default `"cli"`).
- Add builder `pub fn with_log_source(mut self, source: impl Into<String>) -> Self`.
- Provide an internal/watcher-friendly `sync_with_error_logging(&self, log_errors: bool)` (or equivalent internal helper) so `FanWatcher::run()` can deduplicate repeated identical sync errors (`last_error: Option<String>`) instead of emitting duplicate `error`/`warn` entries every `poll_ms` tick.
- Build `EventLog::new` from the state directory inside `FanController::new(state_store, dry_run)` (before moving `state_store`) and expose `pub fn event_log(&self) -> &EventLog`.
- Add `pub fn save_custom_profile(&self, profile_name: &str, curves: &ChannelCurves) -> Result<ActionPayload, AsusFanError>`:
  1. Reject any `profile_name` not in `EDITABLE_PROFILE_NAMES` (`user1`, `user2`) with `InvalidMode` (log `Error` if `!dry_run`).
  2. Acquire `state_store.locked()`.
  3. Require `state_store.is_initialized()` (else `NotInitialized`).
  4. Load `factory_default.json` and `profiles.json`.
  5. Determine expected channel set: `!factory.channels.is_empty()` else sorted keys of `factory.curves`.
  6. Require `curves` keys match expected channels exactly (no missing or extra channels; else `InvalidCurve`).
  7. For each channel, validate via `validate_curve_above_factory(&curves[ch], &factory.curves[ch])?`.
  8. Build updated `ProfileCurves` clone inserting validated `curves` under `profile_name`.
  9. Load `config.json`. If `cfg.mode == profile_name`, discover `hwmon` and call `apply_profile_to_device(&device, profile_name, &factory.curves, Some(&updated_profiles))?` **strictly before** saving `profiles.json` (preserving hardware-first atomicity). If `cfg.mode != profile_name`, skip hardware write (so saving an inactive custom profile succeeds even if `hwmon` is temporarily unavailable).
  10. If `!self.dry_run`, call `self.state_store.save_profiles(&updated_profiles)?`.
  11. Log `Info` (if `!self.dry_run`) and return `ActionPayload { ok: true, action: "save-profile", status: Some(if applied_live { "saved_and_applied" } else { "saved" }), mode: Some(cfg.mode), effective_profile: Some(profile_name), hwmon_path, dry_run }`.
  12. On any error in steps 2–10, log `Error` (if `!self.dry_run`) and return the error.
- `status(with_curves)`: when `with_curves == true`, include all 6 profiles (`factory`, `quiet`, `balanced`, `performance`, `user1`, `user2`) in `StatusPayload.curves`.

### 4.5 CLI, Daemon, `systemd`, and `sudoers` Changes

In `crates/asusfanctl/src/lib.rs`:
- `SetMode { mode }`: accepts `factory`, `auto`, `quiet`, `balanced`, `performance`, `user1`, `user2`.
- `Sync { #[arg(long, default_value = "cli")] source: String }`: validates `source` is one of `"cli" | "boot" | "wake" | "watch"` (else exit `2` `InvalidArguments`), passes `.with_log_source(source)`. Note: `sudoers` keeps `/usr/local/bin/asusfanctl sync` without flags (defaulting to `"cli"`).
- `SaveProfile { profile: String }`:
  - Rejects anything outside `user1 | user2` with exit `2` (`InvalidMode`).
  - Reads stdin up to `65_536` bytes (`MAX_PROFILE_STDIN_BYTES`); rejects larger input with exit `2` (`InvalidArguments`).
  - Parses JSON `BTreeMap<String, Vec<(i32, i32)>>` (accepts array-of-pairs `[[temp_c, pwm], ...]`); rejects malformed JSON with exit `2` (`InvalidArguments`).
  - Calls `controller.save_custom_profile(&profile, &curves)` (domain failures like below-factory, non-monotonic, or channel mismatch keep the existing `InvalidCurve` exit code `1`) and prints `ActionPayload` JSON.
- `Logs { #[arg(long, default_value_t = 200)] limit: usize }`:
  - Clamps `limit` to `1..=500`.
  - Reads `EventLog::read_recent(limit)` without acquiring any write lock.
  - Prints `{ "ok": true, "entries": [...] }` (newest-first).
- `Watch`: passes `.with_log_source("watch")` to `FanController` so drift/power-mode syncs are tagged `source: "watch"`, deduplicates repeated identical sync failures (emitting a single `Error` with `action: "sync"` per failure episode and clearing on the next successful sync), and logs a single `Warn` (`action: "watch"`) only if `gdbus` is present and all attempted D-Bus monitor commands fail or exit unexpectedly while running.
- `SelfUpdate`: logs `Info` on `"updated"` and `Error` on failure with `source: "updater"`.

In `systemd/`:
- `systemd/asus-fan-boot.service`: `ExecStart=/usr/local/bin/asusfanctl sync --source boot`
- `systemd/asus-fan-wake.service`: `ExecStart=/usr/local/bin/asusfanctl sync --source wake`
- `systemd/asus-fan-watch.service`: unchanged (`ExecStart=/usr/local/bin/asusfanctl watch`)

In `install.sh` (`install_sudoers_rule`):
- Exact fixed allowlist (0 wildcards, no `--state-dir`):
  - `/usr/local/bin/asusfanctl status`
  - `/usr/local/bin/asusfanctl status --with-curves`
  - `/usr/local/bin/asusfanctl setup`
  - `/usr/local/bin/asusfanctl set-mode factory`
  - `/usr/local/bin/asusfanctl set-mode auto`
  - `/usr/local/bin/asusfanctl set-mode quiet`
  - `/usr/local/bin/asusfanctl set-mode balanced`
  - `/usr/local/bin/asusfanctl set-mode performance`
  - `/usr/local/bin/asusfanctl set-mode user1`
  - `/usr/local/bin/asusfanctl set-mode user2`
  - `/usr/local/bin/asusfanctl save-profile user1`
  - `/usr/local/bin/asusfanctl save-profile user2`
  - `/usr/local/bin/asusfanctl sync`
  - `/usr/local/bin/asusfanctl reset`
  - `/usr/local/bin/asusfanctl check-update`
  - `/usr/local/bin/asusfanctl self-update`

In `uninstall.sh`:
- Existing `rm -rf "$STATE_DIR"` already removes `events.log` and `.events.lock`.
- Additionally remove `"${TARGET_HOME}/.config/asusfangui"` when cleaning user artifacts (keeping `~/.config` parent intact).

**Note on `state_dir` override for `asusfanctl` logging:** Since `EventLog::new` uses the exact same `state_dir` passed to `FanController::new(StateStore::new(state_dir), dry_run)`, tests using `--state-dir <tmp>` automatically isolate `events.log` and `.events.lock`. Under `sudo`, `--state-dir` and `ASUS_FAN_*` remain strictly rejected/stripped as in `v0.3.0`.

---

## 5. Detailed Frontend & UX Specification (`asusfangui`)

### 5.1 User Settings Persistence (`crates/asusfangui/src/settings_store.rs`)

- Path resolution:
  1. `$XDG_CONFIG_HOME/asusfangui/settings.json` (if `XDG_CONFIG_HOME` is non-empty and absolute)
  2. Otherwise `$HOME/.config/asusfangui/settings.json`
- Schema:
  ```json
  {
    "version": 1,
    "poll_interval_secs": 2
  }
  ```
- Constants: `DEFAULT_POLL_INTERVAL_SECS: u64 = 2`, `MIN_POLL_INTERVAL_SECS: u64 = 1`, `MAX_POLL_INTERVAL_SECS: u64 = 30`, `POLL_PRESETS: [u64; 5] = [1, 2, 3, 5, 10]`.
- Load clamps `poll_interval_secs` into `1..=30` and falls back silently to default on missing/corrupt JSON.
- Save writes atomically (same-dir temp file + `flush` + `sync_all` + `0644` + rename).
- Shared `Arc<AtomicU64>` holds the live polling interval in seconds; the telemetry background thread reads it during its `100ms` sleep loop so changing the interval takes effect immediately without restarting the app or respawning the thread.

### 5.2 Window Architecture & Lifecycle

Three GPUI windows share the `Entity<FanSwitcherApp>` state so telemetry, curves, and logs stay synchronized with zero duplicate polling threads:

1. **Main Window** (`500×440`, `min 500×360`, fixed non-resizable, `app_id: "asusfangui"`).
2. **Settings Window** (`660×600`, fixed non-resizable, title `"Settings — ASUS Fan Curve Switcher"`), single-instance (`settings_window: Option<WindowHandle<SettingsView>>`). Clicking `Tools → Settings…` focuses the existing window if open, or creates it.
3. **Logs Window** (`640×480`, fixed non-resizable, title `"Event Logs — ASUS Fan Curve Switcher"`), single-instance (`logs_window: Option<WindowHandle<LogsView>>`). Clicking `Tools → View Logs…` or the warning/error badge focuses the existing window if open (and updates filter when opened from the badge), or creates it.
- Closing the **Main Window** closes any open `Settings` or `Logs` window and calls `cx.quit()`.
- Closing `Settings` or `Logs` clears its `Option<WindowHandle<...>>` and keeps the Main Window running.
- Pressing `Esc` in `Settings` or `Logs` closes only that secondary window (without closing the Main Window). Pressing `Esc` in the Main Window dismisses open overlays (`Tools` menu, Manual dropdown, Reset modal, Update modal) first, then closes the Main Window.

### 5.3 Main Window Layout (`500×440`)

```text
┌───────────────────────────────────────────────────────────┐
│ [icon] ASUS Fan Curve Switcher v0.4.0          [Tools ▾]  │
├───────────────────────────────────────────────────────────┤
│  hwmon: /sys/class/hwmon/hwmon8                           │
│  Power Mode: Balanced (system, read-only)                 │
│  Active Curve: user1            [⚠ Warning · View Logs]   │
│  ───────────────────────────────────────────────────────  │
│  CPU: 68.4°C  |  4200 RPM                                 │
│  GPU: Sleeping (iGPU 47.0°C)  |  2800 RPM                 │
├───────────────────────────────────────────────────────────┤
│  Fan Control Mode:                                        │
│  ( ) Factory Default — Original hardware fan curve        │
│  ( ) Auto — Follow system Power Mode (Power Save → Quiet) │
│  (•) Manual — Lock a selected fan profile                 │
│      Profile:  [ User 1 (Custom)                     ▾ ]  │
│                (Quiet / Balanced / Performance /          │
│                 User 1 (Custom) / User 2 (Custom))        │
├───────────────────────────────────────────────────────────┤
│  Mode 'user1' applied successfully.       [Apply] [Close] │
└───────────────────────────────────────────────────────────┘
```

- **Menu `Tools ▾`** (root-level `deferred` dropdown, `stop_propagation` on `mouse_down`):
  1. `Settings…`
  2. `View Logs…`
  3. `Refresh Status`
  4. `Check for Updates…`
  5. *(separator)*
  6. `Reset to Factory Default` (red, disabled when uninitialized or busy)
- **Inline Log Badge** in the telemetry card:
  - Inspects the **newest** entry in `log_entries`.
  - If `LogLevel::Warn`: amber badge `⚠ Warning · View Logs`.
  - If `LogLevel::Error`: red badge `⚠ Error · View Logs`.
  - If `LogLevel::Info` or empty: badge is hidden.
  - Clicking opens `LogsWindow` pre-filtered to `Warnings & Errors`.
- **3-Mode Selection Model:**
  - `MainModeChoice`: `Factory`, `Auto`, `Manual`.
  - `selected_manual_profile`: `"quiet" | "balanced" | "performance" | "user1" | "user2"` (defaults to `"balanced"` if current active mode is `"factory"` or `"auto"`, or tracks the active manual profile when initialized with one).
  - Mapping from persisted `user_mode` to UI state:
    - `"factory"` → `MainModeChoice::Factory`
    - `"auto"` → `MainModeChoice::Auto`
    - `"quiet" | "balanced" | "performance" | "user1" | "user2"` → `MainModeChoice::Manual` with `selected_manual_profile = user_mode`.
  - Effective CLI argument on `Apply`: `Factory` → `"factory"`, `Auto` → `"auto"`, `Manual` → `selected_manual_profile`.
  - Dropdown sits indented directly under `Manual`; clicking outside closes it (same `deferred` + `stop_propagation` pattern as `Tools ▾`). Disabled/dimmed when `Factory` or `Auto` is selected.
- **Background telemetry & log-change polling:**
  - Existing telemetry thread also compares `event_log.file_stamp()` against the last seen `(mtime, len)`. When changed, it reads `event_log.read_recent(300)` and sends the fresh entries over the channel alongside `StatusPayload`.
  - On receipt, `FanSwitcherApp` updates `log_entries` and notifies any open `LogsView` handle.

### 5.4 Settings Window Layout (`660×600`, 2 Tabs)

**Tab 1: `General`**
```text
┌─────────────────────────────────────────────────────────────┐
│ Settings                                            [Close] │
│ [ General ]  [ Fan Curves ]                                 │
├─────────────────────────────────────────────────────────────┤
│  Telemetry Polling Interval                                 │
│  Controls how often CPU/GPU temperatures and fan RPMs       │
│  refresh in this window (does not affect backend daemon).   │
│                                                             │
│  Quick presets:  [1s]  [2s]  [3s]  [5s]  [10s]              │
│  Custom:         [-]   2 s   [+]      (range: 1s – 30s)     │
│                                                             │
│  ─────────────────────────────────────────────────────────  │
│  Status                                                     │
│  Settings file: ~/.config/asusfangui/settings.json          │
│  Backend log:   /var/lib/asus-fan-ctl/events.log            │
│  Saved immediately when changed.                            │
└─────────────────────────────────────────────────────────────┘
```
- Clicking a preset or `-`/`+` immediately updates `poll_interval_secs` (clamped `1..=30`), updates the shared `Arc<AtomicU64>`, writes `settings.json` atomically, and shows inline confirmation or error if writing fails.

**Tab 2: `Fan Curves`**
```text
┌─────────────────────────────────────────────────────────────┐
│ Settings                                            [Close] │
│ [ General ]  [ Fan Curves ]                                 │
├─────────────────────────────────────────────────────────────┤
│  Profile: [Factory] [Quiet] [Balanced] [Perf.] [User 1 ✎] [User 2 ✎] │
│  Fan:     [CPU (pwm1)]  [GPU (pwm2)]  [Mid (pwm3)]          │
│                                                             │
│  Point │   Temp (°C)    │     Fan Speed (%)    │ Factory Min│
│  ──────┼────────────────┼──────────────────────┼────────────│
│    1   │ [-]  30°C  [+] │ [-5][-1] 20% [+1][+5]│   >= 15%   │
│    2   │ [-]  45°C  [+] │ [-5][-1] 28% [+1][+5]│   >= 24%   │
│   ...  │      ...       │         ...          │    ...     │
│    8   │ [-]  85°C  [+] │ [-5][-1] 100%[+1][+5]│   >= 90%   │
│                                                             │
│  [Reset to Balanced]           [Discard]  [Save User 1]     │
└─────────────────────────────────────────────────────────────┘
```
- **Built-in profiles (`Factory`, `Quiet`, `Balanced`, `Performance`):** Read-only Curve Preview table (showing Temp, Speed %, and for custom profiles also Factory Min). Footer buttons hidden.
- **Editable profiles (`User 1`, `User 2`):**
  - Editing works on an in-memory draft (`draft_user1`, `draft_user2`: `BTreeMap<String, Vec<(i32, i32)>>` storing `(temp_c, pct)` per channel).
  - **Initial/reset percentage quantization (builder-check settlement):** When populating `draft_user1`/`draft_user2` from backend curves or via `Reset to Balanced` / `Reset to Performance`, compute each point's percentage as `pct.max(min_allowed_pct_for_pwm(interpolate_pwm(factory_curve, temp_c)?))` so a freshly loaded draft on a hot factory curve (where `pct_to_pwm(pwm_to_pct(p)) < p`) is always immediately valid and saveable without opening in a red error state. Built-in profile generation (`generate_custom_profiles`) stays unchanged.
  - **Dynamic channel tabs** match `status.channels` (1, 2, 3, or more fans — `CPU (pwm1)`, `GPU (pwm2)`, `Mid (pwm3)`, `PWM4 (pwm4)`).
  - **Temperature steppers (`-` / `+`, step 1°C):** Bounded strictly within `[prev_temp_or_0 ..= next_temp_or_105]` so temperatures remain monotonic. When a point's temperature changes, its `Factory Min` column recalculates dynamically via `min_allowed_pct_for_pwm(interpolate_pwm(factory_curve, temp_c))`.
  - **Speed steppers (`-5`, `-1`, `+1`, `+5`):** Bounded within `[prev_pct_or_0 ..= next_pct_or_100]`, with `-1`/`-5` clamped so they cannot step below `max(prev_pct, factory_min_pct)` directly; if a temperature change moves `factory_min_pct` above the current `pct`, that row is highlighted in red with an inline validation message (`Below Factory Default floor (min XX%)`) and the `Save` button is disabled until corrected.
  - **Reset seed button:** `Reset to Balanced` (for `User 1`) or `Reset to Performance` (for `User 2`) copies that built-in profile into the draft (all channels) without saving until the user clicks `Save`.
  - **`Discard` button:** Reverts draft back to the last persisted backend curves.
  - **`Save User 1` / `Save User 2` button:** Converts each channel's `(temp_c, pct)` points to `(temp_c, pct_to_pwm(pct))`, verifies every channel against `validate_curve_above_factory` locally, then spawns a background thread executing `sudo -n /usr/local/bin/asusfanctl save-profile user1|user2` with the serialized JSON piped to stdin. On success, refreshes `FanSwitcherApp` status/curves and displays inline feedback (`User 1 saved and applied.` or `User 1 saved.`).
  - When uninitialized (`!status.initialized`), the `Fan Curves` tab displays a friendly message directing the user to run Setup from the main window first.

### 5.5 Logs Window Layout (`640×480`)

```text
┌─────────────────────────────────────────────────────────────┐
│ Event Logs                                [Refresh] [Close] │
│ Filter: [ All ]  [ Warnings & Errors ]  [ Profile Changes ] │
├─────────────────────────────────────────────────────────────┤
│  2026-12-25 12:40:12  [WARN]  [watch]  sync                 │
│  Initial watcher sync failed: hwmon not detected            │
│  ─────────────────────────────────────────────────────────  │
│  2026-12-25 12:35:04  [INFO]  [cli]    set-mode             │
│  mode=user1, effective=user1, power_mode=balanced           │
│  ─────────────────────────────────────────────────────────  │
│  2026-12-25 12:20:00  [INFO]  [boot]   sync                 │
│  mode=balanced, effective=balanced, power_mode=balanced     │
└─────────────────────────────────────────────────────────────┘
```
- **Filters:**
  - `All`: every entry.
  - `Warnings & Errors`: `level == Warn || level == Error`.
  - `Profile Changes`: `matches!(action, "setup" | "set-mode" | "sync" | "reset" | "save-profile" | "self-update") && level == Info` (or all profile actions — specifically `All` includes everything, `Warnings & Errors` filters `Warn | Error`, `Profile Changes` filters `setup | set-mode | sync | reset | save-profile | self-update`).
- Displays timestamps formatted concisely in local/UTC `YYYY-MM-DD HH:MM:SS` (derived cleanly from RFC 3339), color-coded level pill (`INFO` blue/muted, `WARN` amber, `ERROR` red), source pill, action name, and full wrapped message.
- Empty state displays `"No log entries match the selected filter."` (or `"No events recorded yet."`).
- `Refresh` forces an immediate read of `events.log` directly (no `sudo`).

---

## 6. Verification Strategy (`100x` + TDD)

1. **Core unit & integration tests (`crates/asus-fan-core/tests/`):**
   - `curves_power_tests.rs`: 7 `USER_MODES`, 6 `PROFILE_NAMES`, `user1`/`user2` seeded from `balanced`/`performance`, `validate_curve_above_factory` (exact floor allowed, 1 PWM below rejected, non-monotonic rejected, duplicate-temp floor checked), `min_allowed_pct_for_pwm` round-trip (`pct_to_pwm(min_pct) >= floor` and `pct_to_pwm(min_pct - 1) < floor` when `min_pct > 0`).
   - `sensors_state_tests.rs`: `load_profiles` backward-compatible synthesis of `user1`/`user2` from legacy `v0.3.0` `profiles.json`; `EventLog` atomic append, `0644` mode, 300-entry rotation cap, newest-first `read_recent`, malformed line tolerance, and `file_stamp` change detection.
   - `controller_watcher_tests.rs`: `save_custom_profile` rejects built-in names, rejects below-factory curves, writes hardware before saving when active, skips hardware write when inactive, logs profile changes & errors, never logs during `dry_run`, never logs `skipped_uninitialized`.
   - `packaging_tests.rs`: updated `sudoers` assertion (includes `set-mode user1/2` and `save-profile user1/2`, zero wildcards, no `--state-dir`), `systemd` unit `--source boot|wake` check, and `uninstall.sh` removes `~/.config/asusfangui`.
2. **CLI tests (`crates/asusfanctl/tests/cli_tests.rs`):**
   - `save-profile user1` round-trip via stdin JSON (valid accepted, below-factory rejected, oversized stdin > 64 KiB rejected, built-in profile rejected with exit `2`).
   - `sync --source boot` records `source: "boot"` in `events.log`; invalid `--source` exits `2`.
   - `logs --limit` outputs valid newest-first JSON read-only.
3. **GUI pure-state tests (`crates/asusfangui/tests/gui_state_tests.rs`):**
   - `settings_store` default, atomic save/load, and clamping (`0` → `1`, `99` → `30`, corrupt JSON → `2`).
   - 3-mode mapping (`Factory`/`Auto`/`Manual` + dropdown profile round-trip).
   - Latest-log badge helper (`None`, `Info` hidden, `Warn`, `Error`).
   - Log filtering (`All`, `Warnings & Errors`, `Profile Changes`).
   - Curve editor draft state: temp monotonic bounds, speed floor clamping, red validation error on floor violation, reset seed to `balanced`/`performance`, discard revert, and PWM round-trip validation.
4. **Property checker & mutation proofs (`check_properties.rs` & `mutate.rs`):**
   - Extend BFS transition coverage across all 7 `USER_MODES` (`factory`, `auto`, `quiet`, `balanced`, `performance`, `user1`, `user2`).
   - Add core invariant check verifying `validate_curve_above_factory` rejects below-factory curves and `EventLog` stays bounded and skips `dry_run` writes.
   - Add mutation(s) proving the property checker catches a broken factory-floor check (`survived=0` in `verify/ledger.tsv`).
5. **CI & linkage guards:**
   - `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `check_properties`, `mutate`, `cargo build --release --workspace`, `ldd target/release/asusfanctl` (no GUI/graphics/OpenSSL), `bash -n install.sh uninstall.sh`.

---

## 7. What Is Left to the Builder

- **Design calls settled during builder check (for user awareness):**
  1. Watcher sync failures emit **one** `Error` (`source: "watch"`, `action: "sync"`) deduplicated per failure episode instead of duplicate `Error`+`Warn` entries every 2s tick, protecting the 300-entry `events.log` from flood rotation.
  2. Initial/reset `User 1`/`User 2` draft percentages ceiling-clamp to `min_allowed_pct_for_pwm(factory_floor_pwm)` so freshly opened drafts on hot factory curves are immediately saveable without changing built-in `generate_custom_profiles` output.
  3. Absent `gdbus` or fallback from the first D-Bus bus name to `net.hadess.PowerProfiles` does **not** emit a `Warn`; only all attempted monitor commands failing/exiting while running emits a single `Warn`.
  4. `InvalidCurve` stays exit `1` globally; malformed JSON or oversized stdin (`> 65_536` bytes) in `save-profile` return CLI input exit `2` (`InvalidArguments`).
- Exact color hex adjustments, padding, font weights, and visual spacing inside `crates/asusfangui/src/` (keeping the existing dark slate palette and clear contrast for amber warnings / red errors / disabled states).
- Internal module layout within `crates/asusfangui/src/` (e.g., `settings_store.rs`, `curve_editor.rs`, `settings_view.rs`, `logs_view.rs`).
- Exact wording of minor helper captions and empty-state strings (keeping all text in English).
- Refactoring shared `sudo -n` command runner helpers in `asusfangui` to support optional stdin piping cleanly.
- Keeping `Cargo.toml` workspace version at `0.4.0` when cutting the `v0.4.0` release (do not bump until ready to release if doing incremental PRs, or bump as the final task of the `v0.4.0` implementation plan).
