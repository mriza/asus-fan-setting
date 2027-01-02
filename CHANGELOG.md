# Changelog

All notable changes to `asus-fan-setting` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.10.0] - 2027-01-02

### Added
- **Native `.deb` and `.rpm` system-wide packages (5-asset GitHub Release):**
  - Added checked-in packaging metadata under `packaging/deb/` (`control.in`, `preinst`, `postinst`, `prerm`, `postrm`, `sudoers`) and `packaging/rpm/` (`asus-fan-setting.spec`, `sudoers`) with zero tracked `.sh` or `.py` files.
  - Updated `.github/workflows/ci.yml` and `.github/workflows/release.yml` to validate sudoers with `visudo -cf`, build and inspect `.deb` (`dpkg-deb`, `dpkg-shlibdeps`) and `.rpm` (`rpmbuild`, `AutoReq: yes`), and publish 5 assets: `asus-fan-setting_0.10.0_amd64.deb`, `asus-fan-setting-0.10.0-1.x86_64.rpm`, `asus-fan-setting-v0.10.0-linux-x86_64.tar.gz`, `asusfanctl-linux-x86_64`, and `SHA256SUMS.txt`.
  - Flatpak is explicitly excluded and documented as unsupported because its sandbox cannot write `/sys/class/hwmon`, manage root systemd units, or elevate via `sudo`.
- **Multi-user hardware authorization & read-only mode:**
  - Added `InstallOrigin`, `classify_install_origin`, `current_install_origin`, `is_authorized_for_hardware`, `can_control_hardware`, `render_package_sudoers`, and `render_manual_sudoers` in `crates/asus-fan-core/src/installer.rs`.
  - Automatically creates the `asusfan` system group so admins can grant non-admin users fan and battery control via `sudo usermod -aG asusfan <username>`.
  - Users outside `sudo`, `wheel`, and `asusfan` (with `uid != 0`) open `asusfangui` in read-only mode: live telemetry remains visible, write controls are disabled, and a banner explains how to join the `asusfan` group.
- **Upfront `README.md` TL;DR:**
  - Added `## TL;DR — Quick Install & Update` directly below the hero screenshot with copy-paste commands for Debian/Ubuntu (`.deb`), Fedora/RHEL/openSUSE (`.rpm` + `zypper` note), and manual/other distros (`.tar.gz` / standalone `asusfanctl-linux-x86_64`), plus non-admin group and Flatpak notes.

### Changed
- **System-wide binary, desktop, and icon layout:**
  - `.deb`/`.rpm` install to `/usr/bin/asusfanctl`, `/usr/bin/asusfangui`, `/usr/lib/systemd/system/asus-fan-{boot,wake,watch}.service`, `/usr/share/applications/asusfangui.desktop`, and `/usr/share/icons/hicolor/128x128/apps/asusfangui.png`.
  - Manual `.tar.gz` installs move `asusfangui` system-wide to `/opt/asus-fan-ctl/bin/asusfangui` symlinked at `/usr/local/bin/asusfangui` (with `/usr/local/share/applications/asusfangui.desktop` and `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png`), sharing `/var/lib/asus-fan-ctl/` state and keeping per-user preferences in `~/.config/asusfangui/settings.json`.
- **Origin-aware GUI and update behavior:**
  - `asusfangui` resolves executable, icon, and `sudo -n` CLI paths from `InstallOrigin` (canonicalized to handle symlinks and merged-`/usr`).
  - System package installs hide `[Update Now]` and show `apt`/`dnf`/`zypper` upgrade instructions in the update modal.
- **Documentation refresh:**
  - Updated `README.md`, `SECURITY.md`, `CONTRIBUTING.md`, and `CHANGELOG.md` for `v0.10.0` (0.10.x support, system-wide paths, 18 vs 19 sudoers allowlists, `InstallOrigin` guards, read-only mode, and packaging checks).

### Security & Fixed
- **18 vs 19 wildcard-free sudoers split:**
  - `.deb`/`.rpm` packages and `%asusfan` receive exactly **18** base commands (no `self-update`, no `--state-dir`, no `install`/`uninstall`/`internal-*`).
  - Only manual `.tar.gz` admin groups (`%sudo`/`%wheel`, or validated fallback invoking user when neither exists) receive the **19th** `self-update` entry.
- **`InstallOrigin` `self-update` guard:**
  - `asusfanctl self-update` refuses to run when executing from `/usr/bin/asusfanctl` (`SystemPackage`).
- **Bidirectional dual-install conflict guards:**
  - `asusfanctl install` and `uninstall` refuse when `/usr/bin/asusfanctl` exists.
  - `.deb` `preinst` and `.rpm` `%pre` (`$1 -eq 1`) refuse when `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, or `/usr/local/bin/asus-fan-ctl` exists, instructing users to back up `/var/lib/asus-fan-ctl` and run `sudo /usr/local/bin/asusfanctl uninstall`.
- **RPM `%preun` upgrade ordering fix:**
  - Guarded `.rpm` `%preun` with `[ "$1" -eq 0 ]` so package upgrades (where new `%post` runs before old `%preun`) do not stop `asus-fan-watch.service`.
  - RPM spec installs `/etc/sudoers.d/asusfanctl` with `%attr(0440,root,root)` and without `%config(noreplace)` so security policy updates always apply.
- **Autostart migration TOCTOU fix:**
  - Hardened autostart desktop file migration in `installer.rs` and added test coverage for `target_user = None` install flows.

### Upgrade & Migration Notes
- **`v0.9.0 → v0.10.0` via in-app `[Update Now]` (manual `.tar.gz`):** `v0.10.0` removes `~/.local/bin/asusfangui` immediately without leaving a compatibility symlink, preserves `~/.config/asusfangui/settings.json`, and rewrites `~/.config/autostart/asusfangui.desktop` to `/usr/local/bin/asusfangui --minimized` with `Icon=asusfangui`. Relaunch the app **once manually** from your application menu or `/usr/local/bin/asusfangui`; subsequent `v0.10.0+` updates relaunch automatically.
- **Switching from manual `.tar.gz` to `.deb`/`.rpm`:** Back up `/var/lib/asus-fan-ctl` if you want to keep saved profiles or the battery charge limit, run `sudo /usr/local/bin/asusfanctl uninstall`, remove any leftover `~/.local/` files if `uninstall` was not run from your desktop user session, then install the `.deb` or `.rpm` package.

## [0.9.0] - 2026-12-29

### Added
- **Battery Charge Limit (`Settings → General`):**
  - Added a 40–100% slider with an adjacent explicit **Apply** button and visible applying/success/error feedback. It discovers Linux battery devices exposing `charge_control_end_threshold`, verifies the written value, and supports 100% as the disabled/default limit.
  - Added `asusfanctl battery-limit-status` and `asusfanctl set-battery-limit` (bounded decimal percentage via stdin only) returning `ok`, `supported_batteries`, `current_threshold`, and `saved_threshold` JSON.
  - Persists the validated threshold in `/var/lib/asus-fan-ctl/battery_charge_limit` and reapplies it on boot and wake via the existing sync services without failing fan synchronization on unsupported or corrupt state.
  - Extended the exact wildcard-free `/etc/sudoers.d/asusfanctl` allowlist from 17 to 19 fixed entries and updated README, SECURITY.md, and CONTRIBUTING.md accordingly.
  - Added an optional copy-paste one-shot download/verify/install shell snippet in `README.md` while keeping zero `.sh`/`.py` files in the repository and release tarballs.

## [0.8.10] - 2026-12-28

### Security & Fixed
- Fixed privilege-dropped helper subprocesses to set supplementary groups, GID, and UID in the correct order, restoring user-space uninstall cleanup.
- Added Rust in-process gzip/tar extraction, UTF-8 path checks, private extraction mode, noexec mount rejection, regular-file payload validation, and absolute system tool resolution.
- Added exact release workflow guards and reconciled active docs and updater fixtures to v0.8.10.

## [0.8.8] - 2026-12-28

### Security & Fixed
- Hardened release tarball validation with Rust gzip/tar prevalidation, rejecting traversal, symlinks, hardlinks, devices, FIFOs, duplicate paths, oversized payloads, and stale extraction destinations.
- Added regular-file and executable-mode validation for installer payload binaries and exact `0644` validation for units, templates, and icon assets.
- Removed privileged `PATH` fallback for system and desktop tools, using only explicit standard absolute paths.
- Added workflow and packaging guards for required tarball payload files and the exact v0.8.8 three-asset release format.

## [0.8.0] - 2026-12-28

### Added
- **0%-GPU split-process tray architecture (`asusfangui` Host + `--ui-window` GPUI child):**
  - Added `crates/asusfangui/src/host.rs` — lightweight Host/Tray process (`asusfangui` default and `--minimized`) owning single-instance D-Bus (`io.github.mriza.AsusFanSwitcher`), native SNI/DBusMenu tray, lightweight sysfs telemetry, tray quick-mode dispatch (`TrayCommand::SelectMode`), 10-second `WatcherLost` grace reopen, and on-demand GPUI child lifecycle with zero `gpui`/`gpui_platform` initialization while minimized in the tray.
  - Added `crates/asusfangui/src/ipc.rs` — bounded `16 KiB` (`MAX_IPC_LINE_BYTES = 16 * 1024`) newline-delimited JSON stdio IPC (`InitialView`, `HostToUi`, `UiToHost`, `HostIpcBridge`, `parse_ui_window_arg`).
- **Pure-Rust `asusfanctl install`, `asusfanctl uninstall`, and tarball `self-update`:**
  - Added `crates/asus-fan-core/src/installer.rs` (`run_install`, `run_uninstall`, `TargetUser` resolution, `WatchRestartGuard`, `write_user_file_from_reader`, `remove_user_artifacts_in_home`, and full legacy v1–v7 cleanup including `/opt/asus-fan-ctl/uninstall.sh`, `asus-fan-ctl.service`, `/etc/sudoers.d/rog-fan-*`, and `asus-rog.png`).
  - Added `asusfanctl install` (`--version`, `--payload-dir`, `--from-updater`), `asusfanctl uninstall`, and hidden privilege-dropped helpers (`internal-write-user-file`, `internal-remove-user-artifacts`) in `crates/asusfanctl/src/lib.rs`.
  - Moved brand-asset PNG pixel verification (`brand_assets_match_asus_corporate_blue_spec`) into `crates/asusfangui/tests/gui_state_tests.rs` using `png 0.18` (zero Python).

### Changed
- **Two-mode `asusfangui` lifecycle (`main.rs`, `app.rs`, `settings/general_tab.rs`):**
  - `asusfangui` runs in 0%-GPU Host/Tray mode by default and spawns `asusfangui --ui-window=<main|settings|logs|updates>` on demand; closing the UI child while `minimize_to_tray` is enabled and a tray host is connected exits the GPUI process cleanly to release 100% of GPU/VRAM/UI heap, while closing with `!minimize_to_tray` or no tray host exits the Host cleanly too.
- **Pure-Rust release & update pipeline (`updater.rs`, `.github/workflows/release.yml`, `.github/workflows/ci.yml`):**
  - Replaced `install.sh` download/handoff in `crates/asus-fan-core/src/updater.rs` (`extract_verified_tarball`, `download_and_extract_release_payload`, `run_self_update_via_installer`) with HTTPS (`rustls`) tarball download, `SHA256SUMS.txt` verification, `tar -xzf --no-same-owner`, and `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>`.
  - Updated `.github/workflows/release.yml` to ship 3 pure-Rust assets (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`, standalone `asusfanctl-linux-x86_64`, and `SHA256SUMS.txt`) and `.github/workflows/ci.yml` to enforce `test -z "$(git ls-files '*.sh' '*.py')"`.
  - Bumped workspace version to `0.8.0` (`Cargo.toml`, `Cargo.lock`, `mutate.rs`, `cli_tests.rs`) and updated `mutate.rs` / `verify/ledger.tsv` (`13` mutations, `survived=0`).
- **One-time manual upgrade note (`v0.7.0 → v0.8.0`):** Because `v0.7.0` looks for the removed `install.sh` asset, upgrading from `v0.7.0` to `v0.8.0` requires a one-time manual `sudo ./asusfanctl-linux-x86_64 install` (or `sudo ./target/release/asusfanctl install` from a local build); automatic in-app `Update Now` resumes in pure Rust for `v0.8.0 → v0.9.0+`.

### Security & Fixed
- **Privilege-dropped `$HOME` helpers & preflight checks:** `run_install` validates user-space paths for symlinks before mutating system paths, enforces `0755` on `/opt/asus-fan-ctl`, `/opt/asus-fan-ctl/bin`, and `/opt/asus-fan-ctl/bin/asusfanctl`, and drops privileges via `CommandExt::uid`/`gid` + `libc::setgroups(0, null)` for all `${target_home}` writes, removals, and desktop/icon cache updates; `run_uninstall` cleans user artifacts before deleting `/opt/asus-fan-ctl/` (and cleans system artifacts with a warning when invoked as root without `SUDO_USER`/`TARGET_USER`).
- **Hardened `Update Now` & IPC lifecycle:** The UI child executes `sudo -n /usr/local/bin/asusfanctl self-update` while Host stays alive, sending `UiToHost::PrepareForUpdate` only when `status == "updated"` and waiting for `HostToUi::UpdateReady`; `host.rs` guards child events by ID and exits cleanly if a tray-less respawn fails.
- **Sudoers & privilege boundaries preserved:** `/etc/sudoers.d/asusfanctl` remains unchanged at the fixed 17-entry wildcard-free allowlist (`install`, `uninstall`, and internal helpers are not sudoers entries), `euid == 0` disables `cwd` payload fallback, and `ASUS_FAN_TEST_ROOT` is honored only when `euid != 0`.
- **Operational note:** `self-update` executes the extracted `asusfanctl` binary from a private `0700` temp directory in `/tmp`, so `/tmp` must not be mounted `noexec`.

### Removed
- Deleted `install.sh`, `uninstall.sh`, and the `python3 -c` zlib pixel-check helper in `crates/asus-fan-core/tests/packaging_tests.rs` (zero `.sh`/`.py` files and zero `python3`/`bash`/`curl` invocations across the repository).

## [0.7.0] - 2026-12-27

### Added
- **Live `Follow System`, `Light`, and `Dark` theme modes (ASUS Corporate Blue `#00539B` ambience):**
  - Added `crates/asusfangui/src/theme.rs` (`ResolvedTheme`, `resolve_theme`, and 34 Light/Dark semantic tokens in `ThemePalette`) and `crates/asusfangui/src/widgets.rs` (`button_primary`, `button_secondary`, `button_danger`, `stepper_button`) powered by GPUI `0.3`'s native XDG Desktop Portal `WindowAppearance` events with zero new Cargo crates.
  - Separated `text_on_accent` (`#FFFFFF`) from body text so primary/danger buttons, active tabs/pills, checkboxes, and selected curve handles stay high-contrast in both themes.
  - Added backward-compatible `theme` (`#[serde(default)]`, `SETTINGS_SCHEMA_VERSION = 1`) to `GuiSettings` in `settings.json` and an **Appearance** card with live system-theme status hint in `Settings → General`.
- **Unified ASUS Corporate Blue (`#00539B`) brand assets:**
  - Added `assets/asus-icon.png` (`128×128` 8-bit RGBA squircle `#00539B` with centered `#FFFFFF` ASUS wordmark and transparent corners) for the desktop launcher, window icon, and system tray.
  - Added `assets/asus-logotype.png` (`256×56` 8-bit RGBA `#00539B` wordmark with transparent surroundings) for the main window header (`[ASUS] Fan Curve Switcher v0.7.0`).
- Added `root_prefix` symlink-safety integration test (`packaging_tests.rs`) and `O_NONBLOCK` FIFO rejection test (`settings/curves_tab.rs`).

### Changed
- **Modularized oversized GUI modules:**
  - Replaced monolithic `settings_view.rs` with `crates/asusfangui/src/settings/{mod.rs, general_tab.rs, curves_tab.rs, curve_canvas_view.rs}`.
  - Extracted `backend.rs`, `theme.rs`, `widgets.rs`, `tray_menu.rs`, and `update_modal_view.rs`.
- **Deduplication & hot-path I/O reductions:**
  - Extracted `crates/asus-fan-core/src/command.rs` and `fs_util.rs` (`parse_pwm_channel`, `FileLockGuard`, `atomic_write_0644`), moved `factory_reference_polyline` to `curve_canvas.rs`, and merged `DryRunActionPayload` in `asusfanctl/src/lib.rs`.
  - Consolidated fan RPM reads into a single `read_fan_sensors` pass in `controller.rs::status()`, CPU+iGPU reads into a single `/sys/class/hwmon` scan in `sensors.rs`, and RFC 3339 parsing into one pass in `event_log.rs::format_timestamp_local`.
  - Replaced per-frame `event_log.file_stamp()` syscalls in `logs_view.rs` with `cached_log_stamp`, and added a `curves_revision` guard in `settings/mod.rs` to skip cloning `StatusPayload` on unchanged telemetry ticks.
- Updated `install.sh` and `.github/workflows/release.yml` to stage and install `assets/asus-icon.png` (keeping legacy `asus-rog.png` cleanup in `uninstall.sh`).
- Updated `mutate.rs` and `verify/ledger.tsv` to `0.7.0` covering all 7 new source files (`13` mutations, `survived=0`).

### Security & Fixed
- **Privilege drop in `install.sh` for `${target_home}`:** streamed `asusfangui`, `assets/asus-icon.png`, and rendered `asusfangui.desktop` over stdin into unprivileged `run_as_target_user` (`runuser`/`sudo -u "$target_user"`), removed all root `chown` calls inside `${target_home}`, and added unprivileged `hicolor` mtime touch + `kbuildsycoca6`/`kbuildsycoca5 --noincremental` refresh for KDE Plasma icon updates.
- Replaced 11 ad-hoc `mpsc` polling loops with disconnect-safe `spawn_blocking_task` / `await_blocking_task` in `backend.rs` so worker panics or disconnects deterministically clear `busy`, `saving`, `clearing`, and `UpdateModalState::Checking`/`Updating`.
- Hardened profile import (`read_import_file_bounded`) with `O_NONBLOCK` + `fstat` regular-file verification before reading to prevent FIFO hangs.
- Hardened `command.rs` (`MAX_CLI_OUTPUT_BYTES = 64 KiB`, lossy UTF-8 decoding, `mpsc::sync_channel` + `recv_timeout`) so truncated multi-byte UTF-8 is preserved and exited parents with grandchild stdout FDs cannot hang past timeout.
- Hardened `tray.rs` & `main.rs`: `NameOwnerChanged` stream termination triggers `WatcherLost`, `--minimized` startup retries transient SNI registration errors until deadline, `TrayHandle::shutdown` is bounded to `500 ms`, early `--minimized`-aware `probe_or_present_existing_instance` runs before `FanSwitcherApp::new`, and `icon_theme_path` checks `.is_dir()`.
- Hardened `watcher.rs` (interruptible `1s..=30s` reconnect backoff reset only after healthy uptime, max coalesce deadline `(debounce * 4).min(2s)`, `pid > 0` guard in `terminate_child`), `state.rs::clear_active_state` (propagates non-`NotFound` errors), `curve_editor::format_save_profile_feedback` (rejects `"ok": false`), and `app.rs::apply_telemetry_into` (syncs external CLI changes without clobbering unapplied GUI selections).

### Removed
- Deleted legacy `assets/asus-rog.png`, monolithic `crates/asusfangui/src/settings_view.rs`, and dead helpers (`app::MODE_OPTIONS`, `app::build_curve_preview_rows`, `logs_model::format_timestamp_short`).

## [0.6.2] - 2026-12-26

### Added
- **KDE & GNOME System Tray indicator (`StatusNotifierItem` + `DBusMenu`):**
  - Added in-process D-Bus system tray backend (`crates/asusfangui/src/tray.rs`) and pure state/tooltip/menu/ARGB32 icon helpers (`crates/asusfangui/src/tray_model.rs`) running on a dedicated `"asusfan-tray"` thread.
  - Promoted already-cached `zbus 5` (`async-io`), `futures-lite 2`, and `png 0.18` in `crates/asusfangui/Cargo.toml` with zero new transitive crates in `Cargo.lock` and zero new native C libraries.
  - Added live tooltip and DBusMenu quick mode switching, Settings, Logs, Open Switcher (with left-click toggling Show/Hide), and Quit actions, plus `NameOwnerChanged` watcher tracking and a 10-second watcher-lost grace reopen so the app never strands an invisible orphan process.
- **Single-instance ownership & `--minimized` startup:**
  - Owned `io.github.mriza.AsusFanSwitcher` on the session bus; launching a second `asusfangui` instance activates the existing window and exits `0`.
  - Added `--minimized` flag with a 5-second startup wait for `StatusNotifierWatcher` (showing the main window automatically if no tray host is available).
  - Updated `main.rs` to use `QuitMode::Explicit` with a persistent `Entity<FanSwitcherApp>` and thin `MainWindowView` wrapper so the app stays alive across hide/show cycles and releases `io.github.mriza.AsusFanSwitcher` via `tray.shutdown()` before `spawn_detached_self()` during in-app updates.
- **System Tray & Startup settings and optional XDG autostart:**
  - Added backward-compatible defaulted `minimize_to_tray` (`true`) and `start_minimized` (`false`) fields to `GuiSettings` (`settings.json` files from `v0.5.0` migrate seamlessly).
  - Added `"System Tray & Startup"` card in `Settings → General` with 2 toggles for minimize-to-tray on close and start minimized on login (XDG autostart) (`crates/asusfangui/src/autostart.rs` atomically writes/removes `~/.config/autostart/asusfangui.desktop` with `--minimized`).
  - Updated `uninstall.sh` to remove `${TARGET_HOME}/.config/autostart/asusfangui.desktop`.

### Changed
- **3-button Check for Updates modal:**
  - Opening the modal immediately checks GitHub Releases (`Checking`), showing **`[Check Update]`** (disabled) and **`[Cancel]`** (enabled), guarded by an `update_check_gen` counter so stale responses after canceling cannot overwrite newer state.
  - When an update is `Available`, displays **`[Check Update]`**, **`[Update Now]`**, and **`[Close]`** (all enabled), allowing re-checks directly from `Available`.
  - `UpToDate`, `Ahead`, and `Error` show **`[Check Update]`** and **`[Close]`** without `[Update Now]`; `Updating` shows a non-dismissible progress card.
- Extended `100x` verification (`mutate.rs` bumps temp workspace to `0.6.2` and adds `autostart.rs`, `tray.rs`, and `tray_model.rs` to `GUI_WAIVER_FILES`; 13 mutations, `survived=0`).

### Fixed
- Pinned main-window feedback notifications in the bottom footer bar alongside `[Apply]` and `[Close]` so success/error messages are never clipped by scrolling.
- Added immediate `busy = false` tray snapshot sync, safe XDG `Exec=` quoting in autostart entries, atomic autostart-before-settings persistence in `Settings → General`, immediate `"System tray host"` badge updates on watcher/disconnect events, and `DBusMenu` `out_args`/`EventGroup` error-ID polish.

## [0.5.0] - 2026-12-25

### Added
- **Interactive 2D vector curve canvas (`Settings → Fan Curves`, Approach A):**
  - Replaced the static 8-row curve table with a ROG-Control-Center-style interactive `gpui::canvas` plot showing the shaded forbidden **Factory Default** safety floor, reference overlays, and draggable control points (`curve_canvas.rs` + `CurveEditorDraft::set_point_clamped`).
  - Added a 1-row precision fine-tune bar directly beneath the canvas for exact temperature and fan speed percentage adjustments (monotonic and factory-floor clamped; no Graph/Table toggle).
- **Validated JSON export/import for `User 1` and `User 2`:**
  - Added `ExportedProfile` schema (`asus-fan-setting-profile`, version `1`, `MAX_IMPORT_FILE_BYTES = 65_536`) in `asus-fan-core::curves` with strict format/version, channel matching, monotonicity, and interpolated factory-floor validation (`serialize_profile_export`, `parse_and_validate_profile_import`).
  - Added **Import…** and **Export…** buttons in `Settings → Fan Curves`. Imports load strictly into the editable draft (never auto-applied to `/var/lib/asus-fan-ctl` or `hwmon` until **Save** is clicked) and guard against stale state or factory-curve changes while the dialog is open.
- **Logs polish & `clear-logs` CLI subcommand:**
  - Formatted event timestamps in local time (`format_timestamp_local` / `format_timestamp_with_offset`).
  - Added **Copy** (formatted clipboard export of filtered entries) and **Clear** (in-window confirmation dialog backed by `asusfanctl clear-logs` and `EventLog::clear()`).
  - Added `/usr/local/bin/asusfanctl clear-logs` as the **17th** fixed wildcard-free entry in `/etc/sudoers.d/asusfanctl`.
- **Read-only background watcher status badge:**
  - Added `ServiceState`, `parse_systemd_active_state`, and `read_watch_service_state` in `asus-fan-core::watcher`, surfaced as a read-only `Active`/`Inactive`/`Failed`/`Unknown` badge for `asus-fan-watch.service` in `Settings → General`.
- **`EventLog` UTF-8 self-healing:**
  - `EventLog::read_recent` skips corrupt non-UTF-8 lines while returning valid surrounding entries, and `EventLog::try_append` heals non-UTF-8 corruption cleanly on the next write. `Clear` remains enabled whenever `events.log` is non-empty on disk.

### Changed
- `SettingsView` now clears/reloads its `CurveEditorDraft` automatically when `initialized` changes or the `Factory Default` curve fingerprint changes, and distinguishes `saved_and_applied` vs. `saved` feedback after saving custom profiles.
- Fixed `asusfanctl --dry-run self-update` to short-circuit with `status: "dry_run"` right after privilege validation without touching the network, running `install.sh`, or writing to `events.log`.
- Extended `100x` verification (`check_properties.rs` asserts `parse_and_validate_profile_import` rejects curves below the factory floor; `mutate.rs` bumps temp workspace to `0.5.0`, adds `curve_canvas.rs` to `GUI_WAIVER_FILES`, adds `import-floor-validation-bypassed` mutation — 13 total mutations, `survived=0`).

## [0.4.0] - 2026-12-25

### Added
- **Compact 3-mode `asusfangui` redesign (`500×440`):**
  - Replaced the single crowded window with a clean 3-mode selector (`Factory Default`, `Auto`, `Manual` + profile dropdown) sharing state with single-instance **Settings** (`660×600`) and **Logs** (`640×480`) secondary GPUI windows.
- **Settings window & persistent user preferences (`~/.config/asusfangui/settings.json`):**
  - **General** tab configures live telemetry polling interval (default `2 s`, presets `1`/`2`/`3`/`5`/`10` s, clamped `1..=30` s) via `Arc<AtomicU64>` without requiring a restart.
  - **Fan Curves** tab previews all profiles and edits/saves custom `User 1` and `User 2` profiles.
- **Custom user profiles (`user1`, `user2`) with strict factory-floor validation:**
  - Extended `USER_MODES` to 7 modes (`factory`, `auto`, `quiet`, `balanced`, `performance`, `user1`, `user2`), backward-compatible with legacy `v0.2`/`v0.3.0` `profiles.json` (synthesizes `user1 = balanced`, `user2 = performance` in memory).
  - Strictly rejects any point below the interpolated `Factory Default` PWM floor in both `asusfangui` and `asusfanctl save-profile` (`min_allowed_pct_for_pwm` ceiling-clamps initial/reset editor drafts so they remain immediately valid).
- **Bounded persistent backend event log (`events.log`) & Logs window:**
  - Added `asus-fan-core::event_log::EventLog` storing up to `300` JSONL entries under a dedicated `.events.lock` file, with best-effort writes (never failing fan operations) and `--dry-run` suppression.
  - Added deduplicated watcher error logging (one `Error` per failure episode until sync succeeds) and `asusfanctl logs [--limit N]` + `asusfanctl sync --source <cli|boot|wake|watch>`.
- **Headless custom-profile CLI & hardened sudoers:**
  - Added `asusfanctl save-profile user1|user2` reading bounded JSON from stdin (`MAX_PROFILE_STDIN_BYTES = 65_536`), exiting `2` on malformed/oversized CLI input and `1` on domain violations.
  - Added fixed, wildcard-free `/etc/sudoers.d/asusfanctl` entries for `save-profile user1` and `save-profile user2`.

### Changed
- Updated `systemd/asus-fan-boot.service` and `systemd/asus-fan-wake.service` to pass `--source boot` / `--source wake` to `asusfanctl sync`.
- Extended `100x` formal verification (`check_properties.rs` covers all 7 `USER_MODES`, strict factory-floor rejection, and `EventLog` cap/`dry_run` checks; `mutate.rs` kills 12 planted defects with `survived=0` and covers all new modules in `verify/ledger.tsv`).

## [0.3.0] - 2026-12-25

### Added
- **Full Rust dual-binary workspace (`asus-fan-core`, `asusfanctl`, `asusfangui`):**
  - `asusfanctl` headless CLI and systemd daemon with zero GUI, graphics, or OpenSSL shared library dependencies (`rustls` + `libc` only).
  - `asusfangui` native **GPUI `0.3`** desktop application installed in user-space (`~/.local/`) with live 2-second in-process telemetry polling (no subprocess spawn per poll).
- **In-app Check for Updates (`Tools → Check for Updates…`):**
  - Checks GitHub Releases via HTTPS (`rustls`) with strict host/redirect validation (`github.com` / `*.githubusercontent.com`), mandatory SHA-256 verification of the release's standalone `install.sh` against `SHA256SUMS.txt`, explicit restart confirmation modal, and handoff to `install.sh --from-updater` followed by clean detached restart.
- **Distro-independent 3-asset GitHub Releases (`ubuntu-22.04`, `glibc 2.35+`):**
  - `asus-fan-setting-<tag>-linux-x86_64.tar.gz` (without `install.sh`), standalone `install.sh`, and `SHA256SUMS.txt` covering both.
  - Automated GitHub Actions `ci.yml` and tag-triggered `release.yml` workflows (`make_latest: true` for stable tags).
- **Hardened privilege separation & updater safety:**
  - Explicit `/etc/sudoers.d/asusfanctl` subcommand allowlist (validated with `visudo -cf` before moving into place; blocks `--state-dir`).
  - Runtime `euid == 0 && non-root SUDO_USER` guard rejecting `--state-dir` and stripping `ASUS_FAN_*` override environment variables under `sudo`.
  - Bounded `curl` timeouts (`--connect-timeout 15 --max-time 30|180`) and `--proto-redir '=https'` in `install.sh`.
  - `install.sh` copies `uninstall.sh` to `/opt/asus-fan-ctl/uninstall.sh` (`0755`) for easy removal after `curl | bash` installs.
- **Repository documentation & templates:** `CHANGELOG.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, GitHub issue templates, and PR template.

### Changed
- `install.sh` is now completely distro-independent (no `dnf`, `apt`, `pacman`, `zypper`, or `python3`/`PySide6` required), safe when piped via `curl ... | bash`, validates sudoers before replacing binaries, and uses atomic same-directory temp write + `chmod` + `mv -f`.
- `uninstall.sh` stops active watcher services before running `reset`, avoids broken `exec sudo bash "$0"` on piped stdin, and removes all current and legacy v1/v2 systemd units (including `*.wants` symlinks), sudoers rules, binaries, desktop entries, icons, and state directories.
- Ported the `100x` formal BFS property checker (`crates/asus-fan-core/examples/check_properties.rs`) and isolated mutation runner (`verify/mutate.py`, 11 planted defects, `survived=0`) to Rust.

### Removed
- Removed legacy Python/PySide6 implementation (`asus_fan/`, `bin/`, `desktop/asus-fan-switcher.desktop`, `tests/`, `verify/check_properties.py`) after achieving parity and passing all verification gates.

## [0.2.0] - 2026-12-21

### Added
- Universal dynamic support for 1-, 2-, and 3-fan ASUS laptops (`ZenBook`, `VivoBook`, `TUF`, `ProArt`, `ROG`).
- Live CPU/iGPU/battery-safe NVIDIA dGPU temperature monitoring and per-fan RPM display.
- Bundled 128×128 custom PNG application icon (`assets/asus-rog.png`) and systemwide desktop menu shortcut.
- Complete English translation of code, comments, UI, tests, and documentation.
- State-aware upgrade handling in `install.sh`, MIT `LICENSE`, and `CONTRIBUTING.md`.

### Fixed
- Escaped Qt mnemonic in `Balanced — Manual lock (cool && smooth)`.
- Held state lock across initialization check and config read in the watcher.

## [0.1.0] - 2026-12-15

### Added
- Initial `asus-fan-setting` dynamic `hwmon` fan curve controller with `Factory Default`, `Quiet`, `Balanced`, and `Performance` profiles, read-only system Power Mode tracking (KDE `Power Save → Quiet`), atomic JSON state storage, systemd boot/wake/watch persistence, PySide6 GUI, and `100x` verification suite.
