# v0.8.0 Design Specification: Split-Process 0%-GPU Tray Architecture & 100% Pure-Rust Installer/Uninstaller

- **Status:** Draft (pending user approval)
- **Target Version:** `v0.8.0` (workspace bump from `0.7.0`)
- **Date:** 2026-12-28
- **Repository:** `asus-fan-setting` (`crates/asus-fan-core`, `crates/asusfanctl`, `crates/asusfangui`)

---

## 1. Intent & Why

Two improvements motivate `v0.8.0`:

1. **Eliminate idle GPU/Vulkan overhead:** `asusfangui` spends ~99% of its lifetime minimized in the system tray. In `v0.7.0`, keeping the GPUI `0.3` runtime alive keeps a Vulkan/Wayland context and UI heap resident even while no window is open. Splitting `asusfangui` into a **0%-GPU Host/Tray process** (default / `--minimized`) and an **on-demand GPUI child process** (`--ui-window`) using a single binary drops idle tray footprint to ~4–8 MB RAM and 0% GPU while releasing 100% of GPU/VRAM/UI heap immediately when the last window closes.
2. **Eliminate all shell scripts and Python dependencies:** Remove `install.sh`, `uninstall.sh`, and the sole remaining `python3 -c` zlib call in `crates/asus-fan-core/tests/packaging_tests.rs`. Replace them with pure-Rust `asusfanctl install`, `asusfanctl uninstall`, and tarball-based `asusfanctl self-update`, while preserving unprivileged `$HOME` writes, zero root `chown`, and complete cleanup of all current and legacy v1/v2/v3–v7 artifacts.

All repository markdown documentation (`README.md`, `CHANGELOG.md`, `SECURITY.md`, `CONTRIBUTING.md`, `.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/bug_report.md`) will be refreshed to match `v0.8.0`.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
- Keep standby system tray memory at **~4–8 MB RAM with 0% GPU** and zero GPUI/Vulkan/Wayland/font-kit initialization.
- Exit the GPUI child process completely whenever all windows close while `minimize_to_tray` is active and a tray host is available, returning 100% of GPU/VRAM/UI heap to the OS.
- Preserve every `v0.7.0` UI feature, theme mode (`Follow System` / `Light` / `Dark`), ASUS Corporate Blue (`#00539B`) brand assets, tray menu actions, single-instance D-Bus ownership (`io.github.mriza.AsusFanSwitcher`), zero-orphan guarantees, and automatic in-app updates (for `v0.8.0 → v0.9.0+`).
- Replace `install.sh` and `uninstall.sh` with pure-Rust `asusfanctl install` and `asusfanctl uninstall` (zero `.sh` files, zero `.py` files, zero `python3` invocations in code or tests, zero `curl` dependency in `asusfanctl`).
- Guarantee unprivileged writes and cache refreshes inside `${target_home}` via `CommandExt::uid`/`gid` (zero root writes or `chown` calls in `$HOME`).
- Ensure `asusfanctl uninstall` deletes every current and legacy v1/v2/v3–v7 artifact (including `/opt/asus-fan-ctl/uninstall.sh`, `asus-rog.png`, legacy systemd units, sudoers rules, binaries, desktop entries, and autostart files).
- Replace `self-update`'s `install.sh` handoff with direct HTTPS tarball download + SHA-256 verification + `tar -xzf` + `<new_asusfanctl> install --from-updater --payload-dir <dir>`.
- Move PNG brand-asset pixel verification from `crates/asus-fan-core/tests/packaging_tests.rs` into `crates/asusfangui/tests/gui_state_tests.rs` using the already-present `png 0.18` crate.
- Update every repository `.md` file to reflect `v0.8.0`.

### Non-Goals
- No third GUI/tray binary (keep the exact 2 binaries: `asusfanctl` and `asusfangui`).
- No new third-party Cargo crates (`Cargo.lock` dependency set remains unchanged; only the 3 workspace member versions bump `0.7.0 → 0.8.0`).
- No changes to the fixed 17-entry `/etc/sudoers.d/asusfanctl` allowlist (`install` and `uninstall` are interactive commands, NOT sudoers entries).
- No transitional `install.sh` compatibility shim in `v0.8.0` releases. The user explicitly accepted a one-time manual upgrade from `v0.7.0 → v0.8.0` so the repository is immediately 100% shell-free; `v0.8.0 → v0.9.0+` is fully automatic via `Update Now`.

### Anti-Goals
- Adding GUI, D-Bus, graphics, or OpenSSL linkage to `asusfanctl`.
- Leaving invisible orphan processes when `minimize_to_tray == false`, no tray host exists, or `WatcherLost` persists beyond 10 seconds.
- Losing or corrupting existing `/var/lib/asus-fan-ctl/` JSON state or `~/.config/asusfangui/settings.json` during upgrade.
- Breaking any `mutate.rs` source anchor (`survived=0` must be preserved).
- Moving or overwriting historical git tags (`v0.3.0`, `v0.4.0`, `v0.5.0`, `v0.6.2`, `v0.7.0`).

---

## 3. Constraints & Preserved Invariants

- **Workspace version:** Bump `0.7.0` → `0.8.0` in `Cargo.toml`, `Cargo.lock` (workspace members only), `crates/asus-fan-core/examples/mutate.rs`, and `crates/asusfanctl/tests/cli_tests.rs`.
- **Headless `asusfanctl`:** Zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl` linkage (verified by `ldd target/release/asusfanctl`).
- **Security & hardware invariants:**
  - Exact 17-entry wildcard-free `/etc/sudoers.d/asusfanctl` allowlist.
  - `euid == 0 && non-root SUDO_USER` guard rejecting `--state-dir` and stripping `ASUS_FAN_*` override env vars (note: `install` and `uninstall` still honor `ASUS_FAN_TEST_ROOT` only when `euid != 0` for unprivileged tests, matching old `install.sh`'s `if [[ $EUID -eq 0 ]]; then root_prefix=""; fi` guard).
  - Strictly read-only system Power Mode monitoring; battery-safe NVIDIA dGPU sensing; immutable `factory_default.json`.
  - HTTPS-only GitHub endpoints (`github.com` / `*.githubusercontent.com`), max 5 redirects, mandatory SHA-256 verification before extracting or executing downloaded payloads.
- **Zero shell/Python policy:** `git ls-files '*.sh' '*.py'` must return empty, and no test or production code may invoke `python3`, `bash`, or `curl`.
- **Language:** All repository code, comments, UI copy, tests, docs, workflows, and commit messages remain 100% English.

---

## 4. Approaches Considered

| Approach | Summary | Trade-offs | Decision |
|---|---|---|---|
| **A. Single GUI binary (`asusfangui`) with 2 process modes + pure-Rust `asusfanctl install`/`uninstall`/`self-update`** | Default/`--minimized` runs a 0%-GPU D-Bus Host/Tray process; `--ui-window=<view>` runs GPUI on demand over bounded stdin/stdout JSON-line IPC. `asusfanctl` absorbs install/uninstall/tarball update. | Binary file on disk stays ~47 MB, but Linux demand-pages only the Host code (~4–8 MB RSS, 0% GPU). Zero changes to `.desktop`, `autostart`, or binary count. | **Selected** |
| **B. Split into 3 binaries (`asusfantray` + `asusfangui` + `asusfanctl`)** | Separate D-Bus tray binary with zero graphics linkage. | Slightly smaller RSS (~2 MB delta) and smaller disk binary, but adds a 3rd binary to Cargo, release tarballs, `.desktop`, `autostart`, and migration logic. | Rejected |
| **C. Rewrite UI in `iced` (`tiny-skia`), `Slint`, or C++ + Clay** | Replace GPUI entirely with a CPU software renderer or C++. | Requires rewriting 3,500–14,000 lines of tested UI (or accepting Slint's GPLv3/attribution license) when 99% of runtime is spent minimized in the tray where Approach A already achieves 0% GPU. | Rejected |

---

## 5. Detailed Design

### 5.1 Split-Process GUI Architecture (`asusfangui`)

#### Process Mode Dispatch (`crates/asusfangui/src/main.rs`)
Parse CLI args **before** touching `gpui_platform::application()`:
- `--ui-window` or `--ui-window=<main|settings|logs|updates>` → enters GPUI child mode (`run_ui_window(initial_view)`).
- Default (no `--ui-window`) or `--minimized` → enters 0%-GPU Host/Tray mode (`host::run_host(minimized)`). **Never calls `gpui_platform::application()`.**

#### Bounded JSON-Line IPC Protocol (`crates/asusfangui/src/ipc.rs`)
- Newline-delimited JSON over the UI child's piped `stdin` (`HostToUi`) and `stdout` (`UiToHost`), with a strict `MAX_IPC_LINE_BYTES = 16 * 1024` line reader cap (rejects/drops oversized lines without unbounded allocation).
- Types:
  ```rust
  #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(rename_all = "lowercase")]
  pub enum InitialView { Main, Settings, Logs, Updates }

  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(tag = "type", rename_all = "snake_case")]
  pub enum HostToUi {
      OpenView { view: InitialView },
      ToggleMainWindow,
      TrayAvailability { available: bool },
      ExternalError { message: String },
      UpdateReady,
      Shutdown,
  }

  #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
  #[serde(tag = "type", rename_all = "snake_case")]
  pub enum UiToHost {
      ReloadSettings,
      RefreshTelemetry,
      PrepareForUpdate,
      QuitApp,
  }
  ```

#### Host/Tray Process (`crates/asusfangui/src/host.rs`)
1. Run `probe_or_present_existing_instance(minimized)` first; exit `0` immediately if another instance owns `io.github.mriza.AsusFanSwitcher`.
2. Load `settings.json` (`poll_interval_secs`, `minimize_to_tray`), build initial `TraySnapshot` via `FanController::new(StateStore::new(DEFAULT_STATE_DIR), false).status(false)` + `EventLog::read_recent`, and start `start_tray_or_present(...)` using `load_app_icon_bytes()` and `installed_icon_path()`.
3. Install `SIGTERM`/`SIGINT` atomic stop flag so Host shuts down cleanly (sends `HostToUi::Shutdown` to child, calls `tray.shutdown()`, waits briefly, exits `0`).
4. Spawn lightweight telemetry thread using shared `Arc<AtomicU64>` poll interval (`FanController::status(false)` + `EventLog` stamp check) pushing updates to `TrayHandle::update_snapshot`.
5. Manage at most one active `UiChild` (`std::process::Child` with piped `stdin`/`stdout` and a small stdout reader thread forwarding `UiToHost` into an internal event channel):
   - **Startup:** If `!(minimized && available_at_start)`, spawn UI child with `--ui-window=main` and send `HostToUi::TrayAvailability { available: available_at_start }`.
   - **`TrayCommand::SelectMode(mode)`:** Run `run_privileged_cmd(&["set-mode", &mode])` on a worker thread **without spawning GPUI**, refresh status/tray snapshot; on error, spawn UI child (if not running) with `--ui-window=main` and send `HostToUi::ExternalError { message }`.
   - **`TrayCommand::ToggleWindow` / `PresentWindow` / `OpenSettings` / `OpenLogs` / `OpenUpdates`:** If a UI child is alive, send `HostToUi::ToggleMainWindow` or `HostToUi::OpenView { view }`; otherwise spawn child with the matching `--ui-window=<view>` and send `HostToUi::TrayAvailability`.
   - **`TrayCommand::Quit`:** Send `HostToUi::Shutdown`, call `tray.shutdown()`, wait up to 1s for child (kill if still stuck), exit `0`.
   - **`TrayCommand::WatcherLost`:** Update `available = false`; if child running, send `HostToUi::TrayAvailability { available: false }`; if no child running, arm a 10s `WATCHER_LOST_GRACE` deadline and spawn `--ui-window=main` if watcher does not recover (`WatcherAvailable` cancels timer and sends `TrayAvailability { available: true }`).
   - **`UiToHost::ReloadSettings`:** Re-read `settings.json` and update Host's `poll_interval_secs` atomic and `minimize_to_tray`.
   - **`UiToHost::RefreshTelemetry`:** Trigger an immediate telemetry/tray snapshot refresh.
   - **`UiToHost::PrepareForUpdate`:** Call `tray.shutdown()`, write `HostToUi::UpdateReady` + flush, wait briefly for child to take over self-update, and exit `0`.
   - **`UiToHost::QuitApp`:** Mark `quit_requested = true`, call `tray.shutdown()`, exit `0`.
   - **UI child exit:** Reap child (`try_wait`). If `quit_requested || !minimize_to_tray || !tray.is_available()`, call `tray.shutdown()` and exit `0`. Otherwise stay resident in tray at ~4–8 MB RAM and 0% GPU.

#### GPUI Child Process (`--ui-window`)
- Starts `gpui_platform::application().run(...)` **only** in `--ui-window` mode; never owns D-Bus or calls `start_tray_or_present`.
- Detects whether stdin is piped (not a TTY via `libc::isatty(libc::STDIN_FILENO) == 0`). When piped, spawns a small stdin reader thread pushing `HostToUi` messages onto a channel polled by `FanSwitcherApp` and holds a mutex-guarded `UiToHost` stdout writer. When launched standalone from a terminal (`--ui-window` with TTY stdin), runs standalone with `tray_available = false`.
- Opens the requested `InitialView` (`Main`, `Settings`, `Logs`, or `Main` + Update modal for `Updates`).
- **Close semantics:** When all three windows (`main_window`, `settings_window`, `logs_window`) are `None`:
  - If `!minimize_to_tray || !tray_available`: send `UiToHost::QuitApp` and call `cx.quit()`.
  - Else (tray host active & `minimize_to_tray == true`): call `cx.quit()` directly without `QuitApp` → GPUI child exits completely, releasing 100% GPU/VRAM/UI heap while Host stays alive in tray.
- **State notifications:** Send `UiToHost::ReloadSettings` after saving preferences in `Settings → General`; send `UiToHost::RefreshTelemetry` after `setup`, `set-mode`, `reset`, `save-profile`, or `clear-logs`.
- **`Update Now` flow:** Run `sudo -n /usr/local/bin/asusfanctl self-update` **first** while the Host stays alive (atomic rename safely replaces binaries on Linux). If `self-update` fails or returns `up_to_date`/`ahead`, keep the Host and tray intact with no orphan state. Only **after** `status == "updated"` does the UI child send `UiToHost::PrepareForUpdate`, wait up to `1.5s` for `HostToUi::UpdateReady` (or stdin EOF), execute `spawn_detached_self()` (launching the new `asusfangui` in Host mode), and call `cx.quit()`. *(Design call: matches `v0.7.0` safety ordering.)*

### 5.2 Pure-Rust Installer, Uninstaller & Self-Update (`asus-fan-core` & `asusfanctl`)

#### New Module: `crates/asus-fan-core/src/installer.rs`
Provides the complete pure-Rust replacement for `install.sh` and `uninstall.sh`.

- **CLI Subcommands in `crates/asusfanctl/src/lib.rs`** (NONE added to `/etc/sudoers.d/asusfanctl`; fixed 17-entry allowlist unchanged):
  - `asusfanctl install [--version <tag>] [--payload-dir <dir>] [--from-updater]`
  - `asusfanctl uninstall`
  - Hidden subcommand `asusfanctl internal-write-user-file --mode <octal> --dest <path>`: reads stdin, creates parent dirs, writes temp file in `dest`'s parent, `chmod`, atomic `rename`.
  - Hidden subcommand `asusfanctl internal-remove-user-artifacts --home <path>`: deletes all current & legacy user-space artifacts inside `<path>`.
- **Privilege & Target User Resolution:**
  - For **`install`**, strictly validate `TARGET_USER` / `SUDO_USER` / current user (`getpwuid(geteuid())` when non-root) — fail fast on empty, `root`, `/`, whitespace, or control bytes.
  - For **`uninstall`**, match `uninstall.sh`: when run as `root` with no non-root `SUDO_USER`/`TARGET_USER` (e.g., `sudo -i`), remove all system artifacts cleanly and print a clear warning that user-space cleanup was skipped. *(Design call: preserves `uninstall.sh` system-only cleanup parity.)*
  - Resolve `(uid, gid, home)` via `libc::getpwnam` (fallback `ASUS_FAN_TEST_ROOT/<user>` or `$HOME` when `root_prefix` is non-empty in unprivileged tests).
  - Honor `ASUS_FAN_TEST_ROOT` **only** when `libc::geteuid() != 0`; when `euid == 0`, force `root_prefix = ""`.
  - When `euid == 0`, spawn `internal-write-user-file`, `internal-remove-user-artifacts`, `desktop-file-validate`, `update-desktop-database`, `touch -c`, `gtk-update-icon-cache`, and `kbuildsycoca6`/`kbuildsycoca5` with `CommandExt::uid(uid).gid(gid)` and `pre_exec(|| unsafe { if libc::setgroups(0, std::ptr::null()) != 0 { return Err(io::Error::last_os_error()); } Ok(()) })`. When `euid != 0` (tests), run directly without `uid`/`gid` change. **Zero root writes, `mkdir`, `mv`, or `chown` ever occur inside `${target_home}`.**
  - **World-executable helper path (avoids `EACCES`/`ENOENT` after `uid`/`gid` drop):** In `install`, explicitly `chmod 0755` `/opt/asus-fan-ctl`, `/opt/asus-fan-ctl/bin`, and `/opt/asus-fan-ctl/bin/asusfanctl` regardless of root `umask`, then spawn **`/opt/asus-fan-ctl/bin/asusfanctl internal-write-user-file`** (never `current_exe()`, which sits inside a root-`0700` temp directory during `self-update`). In `uninstall`, run **`internal-remove-user-artifacts` before deleting `/opt/asus-fan-ctl/` or `/usr/local/bin/asusfanctl`**, resolving the helper from `/opt/asus-fan-ctl/bin/asusfanctl` (or `/usr/local/bin/asusfanctl`, else `current_exe()`). *(Design call: guarantees dropped-privilege helper exec succeeds in both `self-update` and `uninstall`.)*
- **`install` Flow:**
  1. Resolve payload directory:
     - Explicit `--payload-dir <dir>` (must contain `asusfanctl`, `asusfangui`, `systemd/asus-fan-{boot,wake,watch}.service`, `desktop/asusfangui.desktop.in`, `assets/asus-icon.png`).
     - Or local sibling directory of `current_exe()` (or `target/release/` inside repo root).
     - Or download `asus-fan-setting-<tag>-linux-x86_64.tar.gz` (latest release tag via `fetch_latest_release()` when `--version` omitted) + `SHA256SUMS.txt` over HTTPS (`ureq`/`rustls`, `MAX_TARBALL_BYTES = 64 MiB`, strict host/redirect allowlist), verify SHA-256 against `SHA256SUMS.txt` in Rust, then extract via `tar -xzf <archive> -C <0700_temp_dir>` (direct `execve`, no shell).
  2. If `euid != 0` and `root_prefix` is empty: escalate ONLY for the privileged install step via `sudo env TARGET_USER=<user> <current_exe> install --payload-dir <verified_dir>` (never piping remote code into `sudo`).
  3. Privileged install step:
     - Stop `asus-fan-watch.service` & legacy `asus-fan-watcher.service` under an RAII `WatchRestartGuard` that attempts `systemctl daemon-reload && systemctl start asus-fan-watch.service` if installation fails mid-replace.
     - Validate (`visudo -cf` on `0440` temp file) and atomically install the exact 17-entry `/etc/sudoers.d/asusfanctl`.
     - Atomically install `/opt/asus-fan-ctl/bin/asusfanctl` (`0755`), `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` (`0644`), symlink `/usr/local/bin/asusfanctl`, and delete legacy `/opt/asus-fan-ctl/uninstall.sh`.
     - Stream `asusfangui` (`0755`), `assets/asus-icon.png` (`0644`), and rendered `asusfangui.desktop` (`0644`) via stdin into unprivileged `internal-write-user-file`.
     - Run `desktop-file-validate`, `update-desktop-database`, `touch -c hicolor`, `gtk-update-icon-cache`, and (when `root_prefix` is empty) `kbuildsycoca6` / `kbuildsycoca5 --noincremental` as `target_user`.
     - Preserve `/var/lib/asus-fan-ctl/` JSON state & `events.log`; archive v1 `.env`/`mode` into `/var/lib/asus-fan-ctl/legacy-v1-backup/`; remove all legacy Python v1/v2 artifacts (exact parity with removed `install.sh`).
     - Install systemd unit symlinks in `/etc/systemd/system/`, run `systemctl daemon-reload`, enable `asus-fan-{boot,wake,watch}.service`, and start `asus-fan-watch.service` (when `root_prefix` is empty). Disarm `WatchRestartGuard` on success.
- **`uninstall` Flow (complete current + legacy v1/v2/v3–v7 cleanup):**
  1. If `euid != 0` and `root_prefix` is empty: self-elevate via `sudo env TARGET_USER=<user> <current_exe> uninstall`.
  2. Stop & disable `asus-fan-watch.service`, `asus-fan-watcher.service`, `asus-fan-boot.service`, `asus-fan-wake.service`, `asus-fan-service.service`, `asus-fan-ctl.service`, and `rog-fan-control.service` (when `root_prefix` is empty).
  3. Restore Factory Default fan curves in-process via `FanController::new(StateStore::new(state_dir), false).reset()` (best-effort warning if hwmon unavailable).
  4. Remove all current & legacy systemd unit files and `*.wants` symlinks (`asus-fan-{boot,wake,watch,watcher,service,ctl}.service`, `rog-fan-control.service`), then `systemctl daemon-reload` (when `root_prefix` is empty).
  5. Remove all user-space current & legacy artifacts in `${target_home}` **before deleting `/opt/asus-fan-ctl/`** via unprivileged `internal-remove-user-artifacts` (when a non-root target user is resolved):
     - `~/.local/bin/{asusfangui,asus-fan-switcher,rog-fan-switcher}`
     - `~/.local/share/applications/{asusfangui,asus-fan-switcher,rog-fan-switcher}.desktop`
     - `~/.local/share/icons/hicolor/128x128/apps/{asusfangui,asus-fan-switcher,asus-rog}.png`
     - `~/.config/autostart/asusfangui.desktop`
     - `~/.config/asusfangui/`
  6. Remove `/usr/local/bin/{asusfanctl,asus-fan-ctl,asus-fan-switcher,rog-fan-switcher,asus-fan-service,asus-fan-watcher}`.
  7. Remove `/etc/sudoers.d/{asusfanctl,asus-fan-ctl,rog-fan-ctl,rog-fan-switcher}`.
  8. Remove `/usr/share/applications/{asus-fan-switcher,rog-fan-switcher}.desktop` and `/usr/local/share/applications/{asus-fan-switcher,rog-fan-switcher}.desktop`.
  9. Remove `/opt/asus-fan-ctl/` (including legacy `/opt/asus-fan-ctl/uninstall.sh`) and `/var/lib/asus-fan-ctl/` (including `legacy-v1-backup/`).
  10. Refresh user (via `uid`/`gid` drop) and system desktop/icon/KDE caches.
- **Pure-Rust `self-update` (`crates/asus-fan-core/src/updater.rs`):**
  - Replace `INSTALL_SCRIPT_ASSET_NAME` (`install.sh`) with direct tarball download (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`, `MAX_TARBALL_BYTES = 64 MiB`) + `SHA256SUMS.txt` over HTTPS (`ureq`/`rustls`).
  - Verify the tarball SHA-256 digest in Rust against `SHA256SUMS.txt` **before** extracting via `tar -xzf` into a `0700` temp directory.
  - Execute `<extracted_dir>/asusfanctl install --from-updater --payload-dir <extracted_dir>` with `TARGET_USER=<sudo_user>`.
  - Preserve all 3 existing `mutate.rs` anchors in `updater.rs` (`updater-allow-non-https-url`, `updater-allow-untrusted-redirect-host`, `updater-bypass-sha256-gate`).

### 5.3 Release Pipeline, CI, Zero-Python Tests & Full `.md` Refresh

- Delete `install.sh` and `uninstall.sh`.
- **`.github/workflows/release.yml`:** publish 3 assets:
  1. `asus-fan-setting-${TAG}-linux-x86_64.tar.gz` (no `.sh` files)
  2. `asusfanctl-linux-x86_64` (standalone CLI/installer binary)
  3. `SHA256SUMS.txt` (SHA-256 digests covering both)
- **`.github/workflows/ci.yml`:** remove `bash -n install.sh uninstall.sh`; add a check verifying `test -z "$(git ls-files '*.sh' '*.py')"`.
- **Zero-Python PNG tests:** move `brand_assets_match_asus_corporate_blue_spec` (removing `python3 -c` zlib helper) from `crates/asus-fan-core/tests/packaging_tests.rs` into `crates/asusfangui/tests/gui_state_tests.rs` using `png::Decoder`.
- **Installer/uninstaller tests:** rewrite `crates/asus-fan-core/tests/packaging_tests.rs` to test `asusfanctl install`, `asusfanctl uninstall`, legacy v1/v2/v3–v7 artifact removal (including `/opt/asus-fan-ctl/uninstall.sh` and `asus-rog.png`), `root_prefix` symlink-safety canary preservation, SHA-256 verification before extraction, and `WatchRestartGuard`.
- **Formal verification:** bump `mutate.rs` temp workspace to `0.8.0`, add `installer.rs` to `CORE_ADAPTER_FILES`, add `host.rs` and `ipc.rs` to `GUI_WAIVER_FILES`, and refresh `verify/ledger.tsv` (`survived=0`).
- **Update all repository `.md` files:** `README.md` (pure-Rust `asusfanctl install` / `uninstall` flow, one-time manual upgrade note for `v0.7.0 → v0.8.0`, split-process 0%-GPU tray architecture, zero shell/Python), `CHANGELOG.md` (`## [0.8.0]`), `SECURITY.md` (`0.8.x`, `uid`/`gid` drop, tarball SHA-256 self-update), `CONTRIBUTING.md` (new modules, no `.sh`/`.py` rule, updated verification gate), `.github/PULL_REQUEST_TEMPLATE.md` (replace `bash -n` with `git ls-files '*.sh' '*.py'` check), and `.github/ISSUE_TEMPLATE/bug_report.md` (install method options).

---

## 6. Left to the Builder & Verification Expectations

Exact internal helper names, unit test fixtures, and TDD task ordering are left to the implementation plan. Full CI-parity verification gate required before merging `v0.8.0`:
- `cargo fmt --all -- --check`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `cargo test --workspace`
- `cargo run --quiet -p asus-fan-core --example check_properties`
- `cargo run --quiet -p asus-fan-core --example mutate` (`survived=0`)
- `cargo build --release --workspace`
- `ldd target/release/asusfanctl` (zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl`)
- `test -z "$(git ls-files '*.sh' '*.py')"` and no `python3` invocations in repo tests/source.
- `Cargo.lock` diff contains only the 3 workspace member version bumps (`0.7.0 → 0.8.0`).
