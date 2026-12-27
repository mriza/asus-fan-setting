# v0.7.0 Design Specification: ASUS Corporate Blue Brand Assets, Live Theme Support, and Codebase Hardening

- **Status:** Draft (pending user approval)
- **Target Version:** `v0.7.0` (workspace bump from `0.6.2`)
- **Date:** 2026-12-27
- **Repository:** `asus-fan-setting` (`crates/asus-fan-core`, `crates/asusfanctl`, `crates/asusfangui`)

---

## 1. Intent & Why

This milestone addresses three goals in one cohesive release:

1. **Security, reliability, and maintainability hardening:** A full-repository audit identified several concrete risks—including root-owned writes/`chown` inside `$HOME` during `install.sh --from-updater`, 11 duplicated one-shot `mpsc` polling loops that permanently wedge UI lock flags if a worker thread panics/disconnects, an unguarded FIFO `open()` during curve import, a session D-Bus disconnect leaving the app hidden with no tray, unbounded CLI subprocess reads/joins on timeout, redundant sysfs/metadata I/O on hot paths, and four oversized GUI modules (`settings_view.rs` at 2,520 lines, `app.rs` at 1,459, `views.rs` at 1,010, and `tray.rs` at 971).
2. **Live `Follow System` / `Light` / `Dark` theming:** Add selectable appearance modes across every GPUI window (Main Switcher, Settings + interactive 2D curve canvas, Logs) using GPUI 0.3.0's built-in XDG Desktop Portal `WindowAppearance` events on Wayland and X11, styled with a subtle ASUS Corporate Blue (`#00539B`) ambience.
3. **Unified ASUS Corporate Blue brand assets:** Replace the legacy ROG icon (`assets/asus-rog.png`) with universal ASUS brand assets derived from the user-provided `512×512` RGBA ASUS wordmark (`512×106` non-transparent bounds):
   - **In-window header logotype (`assets/asus-logotype.png`):** `#00539B` ASUS wordmark with transparent surroundings.
   - **Application & tray icon (`assets/asus-icon.png`):** `#00539B` squircle background with centered white `#FFFFFF` ASUS wordmark and transparent outer corners.

The user explicitly chose **ASUS Corporate Blue (`#00539B`)** uniformly across both brand assets and as the tonal ambience for both Light and Dark themes.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- Fix every High- and Medium-impact security, reliability, and hot-path performance finding from the codebase audit.
- Split the four largest GUI files into focused, maintainable modules without changing external CLI, D-Bus, or file format contracts.
- Remove dead legacy helpers (`MODE_OPTIONS`, `build_curve_preview_rows`, `format_timestamp_short`) and deduplicate shared utilities across crates.
- Provide persistent, live-reactive `Follow System` (default), `Light`, and `Dark` theme modes across all windows, styled with ASUS Corporate Blue (`#00539B`) ambience and zero new crate dependencies.
- Replace `assets/asus-rog.png` with `assets/asus-icon.png` and `assets/asus-logotype.png` across the GUI header, window icon, desktop launcher, system tray, `install.sh`, `.github/workflows/release.yml`, and packaging tests.

### Non-Goals
- No new hardware control features, fan curve algorithms, or privileged CLI subcommands (sudoers stays at the exact 17 fixed entries).
- No custom user color pickers, accent selectors, or external theme JSON files.
- No new third-party Cargo crates (`Cargo.lock` remains unchanged; `libc 0.2` is already a dependency of both `asus-fan-core` and `asusfangui`).
- No Python scripts committed in the repository (any one-off PNG asset generator runs outside the repo in the scratch directory).

### Anti-Goals
- Breaking backward compatibility with existing `settings.json`, `config.json`, `profiles.json`, `factory_default.json`, or `events.log`.
- Introducing unreadable dark-on-accent buttons, active pills, checkboxes, or low-contrast curve overlays in Light or Dark mode.
- Performing root-owned file writes, directory creation, or `chown` calls inside `${target_home}` in `install.sh`.
- Introducing GUI, D-Bus, graphics, or OpenSSL linkage into `asusfanctl`, or modifying historical git tags (`v0.3.0`, `v0.4.0`, `v0.5.0`, `v0.6.2`).

---

## 3. Constraints & Preserved Invariants

- **Workspace version:** Bump `0.6.2` → `0.7.0` in root `Cargo.toml` (release CI enforces tag == workspace version).
- **Headless CLI:** `asusfanctl` must remain free of GUI, D-Bus, graphics, and OpenSSL linkage (verified by `ldd target/release/asusfanctl` in CI and locally).
- **Security & hardware invariants:**
  - Strictly read-only system Power Mode monitoring.
  - Battery-safe NVIDIA dGPU sensing (do not wake suspended dGPU).
  - Immutable `factory_default.json` floor enforcement.
  - Exact 17-entry wildcard-free `sudoers` allowlist for `/usr/local/bin/asusfanctl`.
  - `euid == 0 && non-root SUDO_USER` boundary for `self-update`.
  - HTTPS/GitHub redirect allowlist and SHA-256 verification before invoking `install.sh --from-updater`.
- **Legacy cleanup:** `uninstall.sh` continues removing legacy `asus-rog.png`, `asusfangui.png`, `asus-fan-switcher.png`, and `autostart/asusfangui.desktop`.
- **Language:** All repository source code, comments, UI copy, tests, docs, workflows, and commit messages remain 100% English.
- **Zero new Cargo crates:** `Cargo.toml` dependencies and `Cargo.lock` remain unchanged.

---

## 4. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **A. Integrated Harden + Modularize + Live ASUS-Blue Theme + Brand Assets** | Perform core/installer hardening, GUI module splits, `ThemeMode`/`ThemePalette` theming, and `#00539B` brand assets in one cohesive `v0.7.0` release. | Larger single milestone, but modularizing `views.rs`/`settings_view.rs` touches the exact same 232 color call sites as theming—doing them together avoids touching those lines twice and ships fixes for the `install.sh` symlink risk and wedge-prone `mpsc` loops immediately. | **Selected** |
| **B. Theme & Icons First, Defer Refactoring** | Layer `ThemePalette` and new PNGs directly onto the existing 2,520-line `settings_view.rs` and leave audit findings for `v0.8.0`. | Faster initial diff, but worsens monolith size, guarantees double churn later, and ships a release while known root-in-`$HOME` and UI-wedge bugs remain open. | Rejected |
| **C. Adopt External GPUI Theme/Component Crate (e.g. `gpui-component`)** | Pull in a third-party UI/theme framework for tokens and widgets. | Adds a large transitive dependency tree, increases compile time and release binary size, and conflicts with the repo's minimal architecture when GPUI 0.3.0 already exposes native `window.appearance()` + `window.observe_window_appearance`. | Rejected |

---

## 5. Detailed Design

### 5.1 Unified ASUS Corporate Blue (`#00539B`) Brand Assets & Packaging

- **Source wordmark:** User-uploaded `512×512` 8-bit RGBA PNG at `/home/mriza/.gemini/antigravity/brain/3d3f9de1-4404-42e9-b7a9-e513a290b1c3/.user_uploaded/media_1798372007802_e5ee7621.png` (exists outside the repo; read-only workspace sandboxes do not mount `.gemini/`), whose non-transparent bounding box is `(0, 203, 512, 309)` (`512×106`, aspect ratio ~`4.83:1`). The implementation step generates and commits the two PNGs below from this source before removing `assets/asus-rog.png`.
- **Generated assets** (created by a one-off script outside the repo in scratch space using 4× supersampling and Lanczos downsampling; zero Python files committed to the repo):
  1. **`assets/asus-icon.png` (`128×128` 8-bit RGBA):**
     - Rendered at `512×512` and downsampled to `128×128`.
     - Squircle superellipse (`|x/a|^5 + |y/a|^5 <= 1`) centered with a `6px` transparent margin on all four sides at `128px` scale (`116×116` squircle body), filled solid `#00539B`, fully transparent outside.
     - Centered `#FFFFFF` ASUS wordmark scaled to `96px` wide (`~20px` tall at `128px` scale) with preserved anti-aliased alpha for crisp legibility at both `128×128` launcher size and `22×22` KDE/GNOME tray size.
  2. **`assets/asus-logotype.png` (`256×56` 8-bit RGBA):**
     - Tight crop of the wordmark with `2px` transparent padding on all sides, recolored to solid `#00539B` RGB with preserved anti-aliased alpha and fully transparent surroundings.
- **Asset replacement:**
  - Delete `assets/asus-rog.png`.
  - In `crates/asusfangui/src/app.rs`, replace `BUNDLED_ICON_PNG` to embed `../../../assets/asus-icon.png` and add `BUNDLED_LOGOTYPE_PNG` embedding `../../../assets/asus-logotype.png` (decoded once alongside `app_icon` into `Arc<Image>`).
- **Main window top bar (`views.rs`):**
  - Replace the `22×22` square icon + `"ASUS Fan Curve Switcher"` text with:
    `img(ImageSource::Image(self.app_logotype.clone())).w(px(74.0)).h(px(16.0))` (transparent surroundings, no background box/pill) followed by `"Fan Curve Switcher"` and `v{APP_VERSION}`.
  - Keep OS window titles unchanged: `"ASUS Fan Curve Switcher"`, `"Settings — ASUS Fan Curve Switcher"`, and `"Logs — ASUS Fan Curve Switcher"`.
- **Packaging & installer updates:**
  - Update `install.sh` (`verify_payload_dir`, `find_local_payload`, `run_privileged_install`), `.github/workflows/release.yml`, and `crates/asus-fan-core/tests/packaging_tests.rs` to require/stage/install `assets/asus-icon.png` to `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png`.
  - Leave `uninstall.sh` removing legacy `asus-rog.png` (alongside `asusfangui.png`, `asus-fan-switcher.png`, and `autostart/asusfangui.desktop`).

### 5.2 Live Theme Architecture (`ThemeMode`, `ThemePalette`, `theme.rs`)

#### Persistent setting (`settings_store.rs`)
Add `ThemeMode` with `#[serde(default)]` on `GuiSettings` while keeping `SETTINGS_SCHEMA_VERSION = 1` for seamless backward compatibility with existing `settings.json` files:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}
```

`GuiSettings` gains:
```rust
#[serde(default)]
pub theme: ThemeMode,
```

`save_settings` preserves `theme`. Existing files missing `"theme"` deserialize cleanly to `ThemeMode::System`.

#### Resolution & Palette (`crates/asusfangui/src/theme.rs`)
- `pub enum ResolvedTheme { Light, Dark }`
- `pub fn resolve_theme(mode: ThemeMode, appearance: WindowAppearance) -> ResolvedTheme`:
  - `ThemeMode::Light` → `ResolvedTheme::Light`
  - `ThemeMode::Dark` → `ResolvedTheme::Dark`
  - `ThemeMode::System` → `Dark` for `WindowAppearance::{Dark, VibrantDark}`, `Light` for `WindowAppearance::{Light, VibrantLight}`.
- `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub struct ThemePalette` stores all semantic tokens as `u32` hex colors (RGB `0xRRGGBB` for opaque tokens, RGBA `0xRRGGBBAA` for translucent scrim/canvas tokens). Crucially, `text_on_accent` is separated from `text_primary` so primary/danger buttons, active tabs, selected pills, checked checkboxes, and selected canvas handles remain white-on-filled-color in Light mode.

| Token | ASUS Blue Ambience Light | ASUS Midnight Blue Ambience Dark |
|---|---|---|
| `bg_root` | `0xf3f6fa` | `0x101722` |
| `bg_card` | `0xffffff` | `0x182232` |
| `bg_card_alt` | `0xebf1f8` | `0x131c29` |
| `bg_menu` | `0xffffff` | `0x1c283b` |
| `bg_hover` | `0xe1ebf5` | `0x233249` |
| `bg_btn_secondary` | `0xe8eff7` | `0x212f45` |
| `bg_btn_primary` | `0x00539b` | `0x00539b` |
| `bg_btn_primary_hover` | `0x0066bd` | `0x0a6bc2` |
| `bg_btn_danger` | `0xb91c1c` | `0xb91c1c` |
| `bg_btn_danger_hover` | `0xdc2626` | `0xdc2626` |
| `bg_warn_box` | `0xfef3c7` | `0x2d2314` |
| `bg_error_row` | `0xfee2e2` | `0x341a21` |
| `border_subtle` | `0xcbd7e6` | `0x2a3b55` |
| `border_warn` | `0xd97706` | `0x92621a` |
| `border_error` | `0xdc2626` | `0xb91c1c` |
| `text_primary` | `0x0f1e33` | `0xeef4fb` |
| `text_secondary` | `0x354a66` | `0xb9c8dc` |
| `text_muted` | `0x5c718c` | `0x7f95b2` |
| `text_accent` | `0x00539b` | `0x5aa9f5` |
| `text_on_accent` | `0xffffff` | `0xffffff` |
| `text_warn` | `0xb45309` | `0xfbbf24` |
| `text_success` | `0x15803d` | `0x4ade80` |
| `text_error` | `0xb91c1c` | `0xf87171` |
| `overlay_scrim` | `0x0f1e3380` | `0x000000b8` |
| `canvas_active_stroke` | `0x00539b` | `0x3b93eb` |
| `canvas_handle_fill` | `0x00539b` | `0x00539b` |
| `canvas_handle_selected_ring` | `0x0f1e33` | `0xeef4fb` |
| `canvas_forbidden_fill` | `0xdc26261f` | `0xb91c1c33` |
| `canvas_factory_dash` | `0xdc2626b8` | `0xf87171b3` |
| `canvas_active_fill` | `0x00539b28` | `0x00539b4d` |
| `canvas_factory_fill` | `0x5c718c24` | `0x7f95b224` |
| `canvas_crosshair_active` | `0x00539b55` | `0x5aa9f555` |
| `canvas_crosshair_factory` | `0x5c718c55` | `0x7f95b255` |
| `canvas_gridline` | `0x94a8c266` | `0x31466699` |

#### Live Appearance Reactivity & Settings UI
- Each window root view (`MainWindowView`, `SettingsView`, `LogsView`) registers `window.observe_window_appearance(cx, |_, _, cx| cx.notify()).detach()` in `new(..., window: &mut Window, cx: &mut Context<Self>)`.
- Each `render` resolves `let palette = ThemePalette::for_mode(theme_mode, window.appearance());` and passes `palette` down to child render helpers and shared widgets (`widgets.rs`, `update_modal_view.rs`, `settings/curve_canvas_view.rs`).
- **All 232 existing `rgb`/`rgba` call sites** across `views.rs`, `settings_view.rs`, and `logs_view.rs` migrate to `ThemePalette`; zero hardcoded palette constants remain outside `theme.rs`.
- **Settings → General** gains an **Appearance** card above or below the Telemetry Polling Interval card with 3 segmented buttons: `Follow System`, `Light`, `Dark`. When `Follow System` is selected, show a subtle hint (`Following system theme (Light)` or `Following system theme (Dark)`). Clicking a button updates `FanSwitcherApp.settings.theme`, persists atomically via `save_settings`, and notifies all open windows immediately. Matching the existing `apply_poll_interval` and `persist_minimize_to_tray` pattern (`settings_view.rs`), if `settings.json` cannot be resolved or `save_settings` fails, the newly selected theme **stays active in memory** for immediate feedback and an inline error/warning banner is displayed (`"Updated in memory only ..."` or the I/O error) so the user knows it was not persisted to disk. *(Design call: matches existing Settings General persistence behavior.)*

### 5.3 Security & Reliability Hardening

1. **`install.sh` privilege drop for all `${target_home}` operations:**
   - Add `run_as_target_user`: when `EUID -eq 0`, execute via `runuser -u "$target_user" -- ...` (falling back to `sudo -u "$target_user" -- ...` if `runuser` is unavailable); when `EUID -ne 0`, run directly.
   - Stream `asusfangui`, `assets/asus-icon.png`, and rendered `asusfangui.desktop` over stdin from the root-owned `WORK_DIR` into an unprivileged atomic-write helper (`install_user_file_from_stdin`) running as `$target_user` (so `WORK_DIR` stays `0700` and never needs relaxed permissions).
   - Remove the root `chown` and `chown -R` block on `${target_home}/.local*` completely.
   - Run `update-desktop-database` and `gtk-update-icon-cache` for `${target_home}` via `run_as_target_user`.
   - Zero root writes, `mkdir`, `mv`, or `chown` occur inside `${target_home}`.

2. **Unified disconnect-safe blocking task helper (`crates/asusfangui/src/backend.rs`):**
   - Replace all 11 ad-hoc `mpsc::channel` + `cx.spawn` polling loops (`app.rs` ×6, `settings_view.rs` ×4, `logs_view.rs` ×1) with one shared helper `spawn_blocking_task<T: Send + 'static>(thread_name, cx, work)` returning a future/result `Result<T, WorkerDisconnected>` (using `std::thread::Builder::new().name(...).spawn(...)` and bounded polling inside `cx.spawn` until `Ok(val)` or `Err(TryRecvError::Disconnected)`).
   - On `Err(WorkerDisconnected)`, every caller deterministically clears lock flags (`busy = false`, `saving = false`, `clearing = false`, resets `"Checking…"` watch state, transitions `UpdateModalState::Checking`/`Updating` out of locked states) and surfaces a clear error message.

3. **FIFO-safe profile import (`crates/asusfangui/src/settings/curves_tab.rs`):**
   - Open the user-selected path on Unix with `OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&path)` before calling `file.metadata()?.is_file()`.
   - Reject non-regular files (FIFOs, sockets, device nodes, directories) without blocking, then read with `.take(MAX_IMPORT_FILE_BYTES + 1)`.

4. **Tray D-Bus disconnect & startup resilience (`crates/asusfangui/src/tray.rs`):**
   - In `watch_thread`, when the `NameOwnerChanged` stream ends (or errors) while `!shutdown.load(Ordering::Relaxed)`, emit `TrayEvent::WatcherChanged { has_owner: false }` (and notify the main tray loop if the session bus connection closed) so `available` drops to `false`, `FanSwitcherApp` receives `TrayCommand::WatcherLost`, and closing the main window never orphans an invisible process.
   - In the `--minimized` startup wait loop, retry transient `register_status_notifier_item` errors until `deadline` instead of breaking out on the first failure.
   - Bound `TrayHandle::shutdown` teardown wait (<= 500 ms join timeout via a completion channel) so app quit and self-update relaunch never stall indefinitely on a hung session bus.

5. **Unified bounded timeout CLI runner (`crates/asus-fan-core/src/command.rs`):**
   - Merge `power_mode::run_readonly_cli` and `sensors::default_nvidia_smi_runner` into one `pub(crate)` helper with `MAX_CLI_OUTPUT_BYTES: u64 = 64 * 1024` enforced via `stdout.take(MAX_CLI_OUTPUT_BYTES)`.
   - On timeout, kill and reap the child process (`child.kill()`, `child.wait()`) and **do not** unconditionally call `reader.join()` so a grandchild holding the stdout pipe FD cannot block `asusfanctl` or `asusfan-telemetry`.

6. **Early single-instance probe & `icon_theme_path` guard (`crates/asusfangui/src/main.rs`):**
   - Perform the lightweight D-Bus single-instance check (`probe_or_present_existing_instance`) **before** `cx.new(FanSwitcherApp::new)` so duplicate launches do not scan hwmon, read logs, decode PNGs, or spawn telemetry threads only to quit immediately.
   - Add `.filter(|d| d.is_dir())` when resolving `icon_theme_path` so uninstalled/dev runs do not advertise nonexistent directories over SNI/DBusMenu.

7. **Correctness & resilience fixes:**
   - `curve_editor::format_save_profile_feedback`: parse `"ok": bool` and return `Result<String, String>` so `{"ok": false, ...}` is never reported as success.
   - `watcher.rs`: wrap each `gdbus` monitor command in a reconnect loop with capped exponential backoff (`1s → 2s → 4s → ... → 30s`, interruptible by `stop`) so a transient `power-profiles-daemon` restart does not permanently kill event listening; add a max coalesce deadline `(self.debounce * 4).min(Duration::from_secs(2))` so continuous D-Bus traffic cannot starve `check_and_sync_if_needed_quiet`; guard `pid > 0` before calling `libc::kill` in `terminate_child`.
   - `state.rs::clear_active_state`: return `io::Result<()>` propagating non-`NotFound` `fs::remove_file` errors instead of silently discarding them with `let _ = ...`.
   - `app.rs::apply_telemetry`: also update `status.initialized`, `status.has_factory_default`, and `status.user_mode` (`status.effective_profile` is already updated), and sync `mode_choice` / `manual_profile` **only when `fresh.user_mode != prev_user_mode` or `fresh.initialized != prev_initialized`** so external CLI `set-mode`/`reset` updates flow into both tray checkmarks and main window radios without clobbering unapplied radio/dropdown picks made by the user during routine polls. *(Design call.)*

### 5.4 Hot-Path Performance, Deduplication & Modularization

- **Hot-path I/O reductions:**
  - `controller.rs::status()` + `hwmon.rs`: derive fan RPMs from the single `read_fan_sensors(&device)` pass instead of scanning fan sensors twice per poll.
  - `sensors.rs`: read CPU and iGPU temperatures in a single `/sys/class/hwmon` directory scan.
  - `event_log.rs::format_timestamp_local`: parse RFC 3339 once via a shared private `format_dt_with_offset` helper instead of double-parsing on every log row render.
  - `logs_view.rs`: reuse the cached log stamp/entries tracked by `FanSwitcherApp` instead of calling synchronous `fs::metadata` on every `render` frame.
  - `settings_view.rs` (`settings/mod.rs`): maintain a `curves_revision: u64` counter on `FanSwitcherApp` (incremented only when `curves` change) so `SettingsView` avoids cloning the full `StatusPayload` and recomputing `factory_curves_fingerprint` every 2s poll.
- **Deduplication:**
  - Move `factory_reference_polyline` (and shared `pwm_to_pct_f32`) to `curve_canvas.rs`; build `forbidden_floor_polygon` on top of it.
  - Merge identical `ClearLogsPayload` and `DryRunSelfUpdatePayload` structs in `crates/asusfanctl/src/lib.rs` into one shared struct.
  - Share a single `parse_pwm_channel` helper in `asus-fan-core` (replacing duplicates in `curves.rs`, `hwmon.rs`, `state.rs`).
  - Share `flock` guard and atomic `0o644` file write helper in `asus-fan-core` (replacing duplicates in `state.rs` and `event_log.rs`).
  - Reuse `widgets::button_danger` across `views.rs` and `logs_view.rs`.
  - Deduplicate `installed_gui_path().or_else(current_exe)` into `backend.rs`.
- **Dead legacy code removal:**
  - Delete `MODE_OPTIONS` and `build_curve_preview_rows` from `crates/asusfangui/src/app.rs` and `format_timestamp_short` from `crates/asusfangui/src/logs_model.rs`, updating/removing only the obsolete tests in `crates/asusfangui/tests/gui_state_tests.rs`.
- **Module splits:**
  - `crates/asusfangui/src/settings_view.rs` → `crates/asusfangui/src/settings/{mod.rs, general_tab.rs, curves_tab.rs, curve_canvas_view.rs}`
  - `crates/asusfangui/src/app.rs` → `crates/asusfangui/src/app.rs` + `crates/asusfangui/src/backend.rs`
  - `crates/asusfangui/src/views.rs` → `crates/asusfangui/src/views.rs` + `crates/asusfangui/src/theme.rs` + `crates/asusfangui/src/widgets.rs` + `crates/asusfangui/src/update_modal_view.rs`
  - `crates/asusfangui/src/tray.rs` → `crates/asusfangui/src/tray.rs` + `crates/asusfangui/src/tray_menu.rs`

---

## 6. Left to the Builder & Verification Expectations

The implementation plan may choose exact internal helper names, test fixture structure, and TDD task ordering within the constraints above. Every milestone task should land with focused unit/integration tests covering:
- `ThemeMode` serde defaults/round-trip and `resolve_theme` / `ThemePalette` contrast invariants (e.g., `text_on_accent != bg_btn_primary` and `bg_root` differs between Light and Dark).
- `assets/asus-icon.png` (`128×128` RGBA with transparent corners and `#00539B` squircle) and `assets/asus-logotype.png` (transparent surroundings, `#00539B` wordmark).
- `install.sh` privilege-drop behavior (verifying no root `chown` block remains and symlink safety under `root_prefix`).
- Disconnect handling in `spawn_blocking_task`, `O_NONBLOCK` FIFO rejection on import, `format_save_profile_feedback` `ok: false` handling, `command.rs` byte cap and non-blocking timeout, `watcher.rs` backoff/coalesce deadline, and `clear_active_state` error propagation.
- Packaging tests updated from `assets/asus-rog.png` to `assets/asus-icon.png`.

Full verification gate before merging `v0.7.0`:
- `cargo fmt --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- `cargo run --release --bin check_properties`
- `cargo run --release --bin mutate` (`survived=0`)
- `cargo build --release`
- `ldd target/release/asusfanctl` (no GUI/D-Bus/graphics/OpenSSL linkage)
- `bash -n install.sh uninstall.sh`
