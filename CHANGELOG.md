# Changelog

All notable changes to `asus-fan-setting` are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
