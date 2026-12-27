# v0.8.0 Split-Process 0%-GPU Tray & Pure-Rust Installer Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver `v0.8.0` with a single-binary 0%-GPU split-process tray architecture (`asusfangui` Host default + `--ui-window` GPUI child), pure-Rust `asusfanctl install`/`uninstall`/`self-update` replacing `install.sh` and `uninstall.sh`, zero Python/shell dependencies (including tests), and fully refreshed `.md` documentation.

**Architecture:** First build `crates/asus-fan-core/src/installer.rs` and migrate `updater.rs` + `asusfanctl` to pure-Rust tarball installation/uninstallation with dropped-privilege (`uid`/`gid` + `setgroups(0, null)`) helpers for `${target_home}`. Then delete `install.sh`/`uninstall.sh`, move PNG pixel tests to `asusfangui` (`png 0.18`), rewrite `packaging_tests.rs`, update CI/release workflows, and bump to `0.8.0`. Finally add bounded JSON-line IPC (`ipc.rs`), wire GPUI child mode (`app.rs` + `settings/general_tab.rs`), add the 0%-GPU Host/Tray process (`host.rs` + two-mode `main.rs`), refresh all `.md` files, and pass the 9-step verification gate.

**Tech Stack:** Rust (edition 2021, 3-crate workspace: `asus-fan-core`, `asusfanctl`, `asusfangui`), `gpui 0.3` (`gpui_platform` Wayland/X11), `zbus 5` (`async-io`), `ureq 2` (`rustls`), `sha2 0.10`, `semver 1`, `png 0.18`, `libc 0.2`, `clap 4`, `serde`/`serde_json`, `tempfile 3`, GitHub Actions.

**Spec:** [docs/superpowers/specs/2026-12-28-v080-split-process-pure-rust-installer-design.md](../specs/2026-12-28-v080-split-process-pure-rust-installer-design.md)

## Global Constraints

- Workspace version bumps `0.7.0` → `0.8.0` in `Cargo.toml`, `Cargo.lock` (3 workspace member lines only), `crates/asus-fan-core/examples/mutate.rs`, and `crates/asusfanctl/tests/cli_tests.rs`.
- Zero new third-party Cargo crates (`Cargo.lock` dependency set unchanged).
- Exact 2 binaries: `asusfanctl` (headless) and `asusfangui` (Host/Tray + `--ui-window` GPUI child).
- Zero `.sh` and zero `.py` files tracked in git (`git ls-files '*.sh' '*.py'` must be empty), and zero `python3`, `bash`, or `curl` invocations in production code or tests.
- `asusfanctl` remains strictly headless (zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl` linkage).
- Fixed 17-entry wildcard-free `/etc/sudoers.d/asusfanctl` allowlist unchanged (`install`, `uninstall`, and internal helpers are NOT sudoers entries).
- `euid == 0 && non-root SUDO_USER` guard rejects `--state-dir` and strips `ASUS_FAN_*` override env vars; `ASUS_FAN_TEST_ROOT` is honored ONLY when `euid != 0`.
- Strictly read-only system Power Mode; battery-safe NVIDIA dGPU sensing; immutable `factory_default.json`.
- Preserve all `crates/asus-fan-core/examples/mutate.rs` source anchors verbatim (`updater-allow-non-https-url`, `updater-allow-untrusted-redirect-host`, `updater-bypass-sha256-gate`, `reset-deletes-factory-backup`, etc.) and keep `survived=0`.
- 100% English repository code, comments, UI copy, tests, docs, workflows, and commit messages.
- Do not move or overwrite historical tags (`v0.3.0`, `v0.4.0`, `v0.5.0`, `v0.6.2`, `v0.7.0`).

## Review Focus

1. **Privilege-dropped helper exec failures (`EACCES`/`ENOENT`) during `self-update` and `uninstall`:** `install` must explicitly `chmod 0755` `/opt/asus-fan-ctl`, `/opt/asus-fan-ctl/bin`, and `/opt/asus-fan-ctl/bin/asusfanctl` before invoking `/opt/asus-fan-ctl/bin/asusfanctl internal-write-user-file` (never `current_exe()` in a `0700` temp dir); `uninstall` must invoke `internal-remove-user-artifacts` before deleting `/opt/asus-fan-ctl/` or `/usr/local/bin/asusfanctl` — pinned by unit/integration tests in **Tasks 1 & 3**.
2. **Symlink attack inside `$HOME` & complete legacy v1–v7 cleanup:** `install` must never follow symlinks inside `${target_home}` or run `chown`; `uninstall` must remove all current and legacy artifacts including `asus-fan-ctl.service`, `/etc/sudoers.d/rog-fan-ctl`, `/etc/sudoers.d/rog-fan-switcher`, `/opt/asus-fan-ctl/uninstall.sh`, and `asus-rog.png`, while tolerating root without `SUDO_USER`/`TARGET_USER` by cleaning system artifacts with a warning — pinned by **Task 3**.
3. **Orphaned UI child or tray-less state if `self-update` fails or returns `up_to_date`/`ahead`:** UI child must run `sudo -n /usr/local/bin/asusfanctl self-update` FIRST while Host stays alive, sending `UiToHost::PrepareForUpdate` ONLY after `status == "updated"` — pinned by unit tests on the update-handoff decision helper in **Task 4**.
4. **Unbounded or malformed IPC line from child/parent:** `read_ipc_line_bounded` must enforce `MAX_IPC_LINE_BYTES = 16 * 1024` without unbounded allocation and handle EOF cleanly — pinned by unit tests in **Task 4**.
5. **Host standby & anti-orphan guarantees:** Host (`host.rs`) must never import or call `gpui`/`gpui_platform`, must handle `TrayCommand::SelectMode` without spawning a UI child, must reopen `--ui-window=main` if `WatcherLost` exceeds `10s`, and must exit cleanly when the UI child closes with `!minimize_to_tray || !tray_available` — pinned by unit tests + import check in **Task 5**.

---

## File Structure

### Created
- `crates/asus-fan-core/src/installer.rs` — Pure-Rust `install`, `uninstall`, target-user resolution, `WatchRestartGuard`, `write_user_file_from_reader`, `remove_user_artifacts_in_home`, legacy cleanup, and systemd/sudoers/cache helpers.
- `crates/asusfangui/src/ipc.rs` — Bounded newline-delimited JSON IPC types (`InitialView`, `HostToUi`, `UiToHost`), arg parsing (`parse_ui_window_arg`), and `MAX_IPC_LINE_BYTES` reader/writer.
- `crates/asusfangui/src/host.rs` — 0%-GPU Host/Tray process managing D-Bus single-instance, SNI/DBusMenu tray, lightweight sysfs telemetry, tray quick-mode dispatch, `WatcherLost` 10s grace timer, and `UiChild` lifecycle.

### Modified
- `crates/asus-fan-core/src/lib.rs` — Export `pub mod installer;`.
- `crates/asus-fan-core/src/updater.rs` — Replace `install.sh` handoff with HTTPS tarball + SHA-256 verification + `tar -xzf` + `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>` (keeping all 3 `mutate.rs` anchors).
- `crates/asusfanctl/src/lib.rs` — Add `install`, `uninstall`, hidden `internal-write-user-file`, and hidden `internal-remove-user-artifacts` subcommands.
- `crates/asus-fan-core/tests/updater_tests.rs`, `crates/asus-fan-core/tests/packaging_tests.rs`, `crates/asusfanctl/tests/cli_tests.rs` — Pure-Rust installer/uninstaller/updater/CLI tests (`0.8.0`).
- `crates/asusfangui/src/{lib.rs, main.rs, app.rs, settings/general_tab.rs}` — Export `ipc`/`host`, two-mode `main.rs`, GPUI child IPC bridge + `Update Now` ordering + close-to-exit semantics.
- `crates/asusfangui/tests/gui_state_tests.rs` — Pure-Rust `png::Decoder` brand-asset pixel test (moved from `packaging_tests.rs`).
- `Cargo.toml`, `Cargo.lock`, `crates/asus-fan-core/examples/mutate.rs`, `verify/ledger.tsv` — Version `0.8.0` and updated ledger file lists.
- `.github/workflows/ci.yml`, `.github/workflows/release.yml` — Drop `bash -n`, enforce zero `.sh`/`.py`, ship tarball + `asusfanctl-linux-x86_64` + `SHA256SUMS.txt`.
- `README.md`, `CHANGELOG.md`, `SECURITY.md`, `CONTRIBUTING.md`, `.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/bug_report.md` — Full `v0.8.0` documentation refresh.

### Deleted
- `install.sh` — Replaced by `asusfanctl install`.
- `uninstall.sh` — Replaced by `asusfanctl uninstall`.

---

### Task 1: Pure-Rust Installer & Uninstaller Core (`crates/asus-fan-core/src/installer.rs`)

**Files:**
- Create: `crates/asus-fan-core/src/installer.rs`
- Modify: `crates/asus-fan-core/src/lib.rs`

**Interfaces:**
- Consumes: `crate::controller::FanController`, `crate::state::StateStore`, `crate::fs_util::atomic_write_0644`, `crate::error::AsusFanError`, `crate::updater::{fetch_latest_release_assets, http_get_bytes, parse_sha256_for_asset, verify_sha256_bytes}` (or expose small `pub(crate)` download/verify helpers in Task 2 — **note:** keep download callback/hook injectable in `installer.rs` so Task 1 compiles independently before Task 2 updates `updater.rs`!).
- Produces:
  - `pub const SUDOERS_RULE_PREFIX: &str` (exact 17-entry wildcard-free allowlist matching old `install.sh:264`).
  - `pub const REQUIRED_PAYLOAD_FILES: &[&str]` (`asusfanctl`, `asusfangui`, `systemd/asus-fan-boot.service`, `systemd/asus-fan-wake.service`, `systemd/asus-fan-watch.service`, `desktop/asusfangui.desktop.in`, `assets/asus-icon.png`).
  - `pub struct InstallOptions { pub version: Option<String>, pub payload_dir: Option<PathBuf>, pub from_updater: bool }`
  - `pub struct TargetUser { pub name: String, pub uid: u32, pub gid: u32, pub home: PathBuf }`
  - `pub fn validate_target_username(raw: &str) -> Result<(), AsusFanError>`
  - `pub fn resolve_install_helper_path(root_prefix: &Path) -> PathBuf` (returns `<root>/opt/asus-fan-ctl/bin/asusfanctl`)
  - `pub fn resolve_uninstall_helper_path(root_prefix: &Path) -> PathBuf` (prefers `<root>/opt/asus-fan-ctl/bin/asusfanctl`, then `<root>/usr/local/bin/asusfanctl`, else `current_exe()`)
  - `pub fn write_user_file_from_reader(dest: &Path, mode: u32, reader: &mut dyn Read) -> Result<(), AsusFanError>`
  - `pub fn remove_user_artifacts_in_home(home: &Path) -> Result<(), AsusFanError>`
  - `pub fn run_install(opts: &InstallOptions, env: &HashMap<String, String>) -> Result<(), AsusFanError>`
  - `pub fn run_uninstall(env: &HashMap<String, String>) -> Result<(), AsusFanError>`
  - `pub fn render_sudoers_rule(target_user: &str) -> Result<String, AsusFanError>`
  - `pub fn render_desktop_entry(template: &str, gui_bin: &Path, gui_icon: &Path) -> String`

- [ ] **Step 1: Write failing unit tests in `crates/asus-fan-core/src/installer.rs` (`#[cfg(test)]`)**

  Cover:
  - `validate_target_username_rejects_empty_root_slashes_and_whitespace`
  - `render_sudoers_rule_contains_exact_17_fixed_entries_and_no_wildcards`
  - `write_user_file_from_reader_replaces_symlink_without_touching_canary`
  - `remove_user_artifacts_in_home_deletes_all_current_and_legacy_files` (includes `asusfangui`, `asus-fan-switcher`, `rog-fan-switcher`, `asus-rog.png`, `autostart/asusfangui.desktop`, `.config/asusfangui/`)
  - `resolve_uninstall_helper_path_prefers_opt_then_usr_local`
  - `watch_restart_guard_disarms_cleanly_on_success`

- [ ] **Step 2: Run tests to verify failure**

  Run: `cargo test -p asus-fan-core installer::tests`
  Expected: FAIL (`installer` module missing).

- [ ] **Step 3: Implement `crates/asus-fan-core/src/installer.rs` and export `pub mod installer;` in `crates/asus-fan-core/src/lib.rs`**

  Key implementation invariants:
  - Honor `ASUS_FAN_TEST_ROOT` ONLY when `libc::geteuid() != 0`; force `root_prefix = PathBuf::new()` when `euid == 0`.
  - `run_as_target_user` helper drops privileges via `CommandExt::uid(u.uid).gid(u.gid)` and `pre_exec(|| unsafe { if libc::setgroups(0, std::ptr::null()) != 0 { return Err(io::Error::last_os_error()); } Ok(()) })` when `euid == 0`; runs directly when `euid != 0`.
  - `run_install`:
    - Validates non-root `TargetUser` strictly (fails fast if empty or `root`).
    - Resolves `--payload-dir`, sibling dir of `current_exe()`, or `target/release/` inside repo root (tarball download fallback is wired in Task 2 via `updater::download_and_extract_release_payload`).
    - Stops `asus-fan-watch.service` & `asus-fan-watcher.service` under RAII `WatchRestartGuard` when `root_prefix.as_os_str().is_empty()`.
    - Validates `visudo -cf` on `0440` temp file before atomically installing `<root>/etc/sudoers.d/asusfanctl` (skip `visudo` only if absent under unprivileged `root_prefix` test? No — check `visudo` availability under `root_prefix`; require `visudo -cf` when `euid == 0`!).
    - Explicitly `chmod 0755` on `<root>/opt/asus-fan-ctl`, `<root>/opt/asus-fan-ctl/bin`, and `<root>/opt/asus-fan-ctl/bin/asusfanctl` regardless of root `umask`, installs systemd units (`0644`), symlinks `<root>/usr/local/bin/asusfanctl`, deletes legacy `<root>/opt/asus-fan-ctl/uninstall.sh`.
    - Streams `asusfangui` (`0755`), `assets/asus-icon.png` (`0644`), and rendered `asusfangui.desktop` (`0644`) over stdin into `<root>/opt/asus-fan-ctl/bin/asusfanctl internal-write-user-file` via `run_as_target_user`.
    - Runs `desktop-file-validate`, `update-desktop-database`, `touch -c hicolor`, `gtk-update-icon-cache`, and (when `root_prefix` is empty) `kbuildsycoca6`/`kbuildsycoca5 --noincremental` via `run_as_target_user`.
    - Preserves `<root>/var/lib/asus-fan-ctl/` JSON state & `events.log`; archives v1 `.env`/`mode` to `legacy-v1-backup/`; removes all legacy Python v1/v2 artifacts matching old `install.sh`.
    - Installs systemd unit symlinks in `<root>/etc/systemd/system/`, enables `boot`/`wake`/`watch`, starts `watch` when `root_prefix` is empty, disarms `WatchRestartGuard`.
  - `run_uninstall`:
    - If `euid == 0` and no non-root `SUDO_USER`/`TARGET_USER`, prints a clear warning and skips user-space cleanup while removing ALL system artifacts.
    - Stops & disables all 7 units (`asus-fan-watch`, `asus-fan-watcher`, `asus-fan-boot`, `asus-fan-wake`, `asus-fan-service`, `asus-fan-ctl`, `rog-fan-control`) when `root_prefix` is empty.
    - Restores Factory Default curves via `FanController::new(StateStore::new(state_dir), false).reset()` (best-effort warning).
    - Removes all 7 unit files + `*.wants` symlinks, reloads systemd when `root_prefix` is empty.
    - **Before deleting `/opt/asus-fan-ctl/`**: runs `resolve_uninstall_helper_path` `internal-remove-user-artifacts --home <target_home>` and refreshes user desktop/icon/KDE caches via `run_as_target_user`.
    - Removes all 6 `/usr/local/bin/*`, all 4 `/etc/sudoers.d/{asusfanctl,asus-fan-ctl,rog-fan-ctl,rog-fan-switcher}`, all 4 `/usr/{,local/}share/applications/{asus-fan-switcher,rog-fan-switcher}.desktop`, `/opt/asus-fan-ctl/`, and `/var/lib/asus-fan-ctl/`.
    - Refreshes system desktop databases when `root_prefix` is empty.

- [ ] **Step 4: Run tests to verify pass**

  Run: `cargo test -p asus-fan-core installer::tests`
  Expected: PASS.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asus-fan-core/src/installer.rs crates/asus-fan-core/src/lib.rs
  git commit -m "feat(core): add pure-Rust installer and uninstaller with privilege drop and legacy cleanup"
  ```

---

### Task 2: Pure-Rust Tarball `self-update` (`updater.rs`) & `asusfanctl` Subcommands

**Files:**
- Modify: `crates/asus-fan-core/src/updater.rs`, `crates/asus-fan-core/src/installer.rs` (wire remote tarball download fallback when `--payload-dir` / local payload absent), `crates/asusfanctl/src/lib.rs`
- Modify: `crates/asus-fan-core/tests/updater_tests.rs`, `crates/asusfanctl/tests/cli_tests.rs`

**Interfaces:**
- Consumes: `installer::{InstallOptions, run_install, run_uninstall, write_user_file_from_reader, remove_user_artifacts_in_home}`.
- Produces:
  - `updater.rs`:
    - `pub const STANDALONE_CTL_ASSET_NAME: &str = "asusfanctl-linux-x86_64";`
    - `pub const MAX_TARBALL_BYTES: usize = 64 * 1024 * 1024;`
    - `pub fn extract_verified_tarball(tarball_bytes: &[u8], expected_asset_name: &str, checksums_text: &str, dest_dir: &Path) -> Result<PathBuf, AsusFanError>` (verifies SHA-256 BEFORE writing/running `tar -xzf`, returns extracted single top-level directory).
    - `pub fn download_and_extract_release_payload(tag: Option<&str>, dest_dir: &Path) -> Result<PathBuf, AsusFanError>` (fetches `SHA256SUMS.txt` + tarball via `ureq`/`rustls` with `MAX_TARBALL_BYTES`, verifies SHA-256, extracts with `tar -xzf`).
    - `run_self_update_via_installer(current_version: &str, sudo_user: &str) -> Result<SelfUpdateResult, AsusFanError>` (replaces `install.sh` download with `extract_verified_tarball` + `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>` with `TARGET_USER=<sudo_user>`; keeps all 3 `mutate.rs` anchors intact!).
  - `asusfanctl/src/lib.rs`:
    - `Install { #[arg(long)] version: Option<String>, #[arg(long)] payload_dir: Option<PathBuf>, #[arg(long)] from_updater: bool }`
    - `Uninstall`
    - `#[command(hide = true)] InternalWriteUserFile { #[arg(long)] mode: String, #[arg(long)] dest: PathBuf }`
    - `#[command(hide = true)] InternalRemoveUserArtifacts { #[arg(long)] home: PathBuf }`

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/updater_tests.rs` & `crates/asusfanctl/tests/cli_tests.rs`**

  - In `updater_tests.rs`:
    - Replace `write_verified_install_script` test with `extract_verified_tarball_refuses_tampered_archive_and_extracts_on_match` (builds a real tiny `.tar.gz` in `TempDir`, tests wrong SHA-256 fails without creating extracted files, matching SHA-256 extracts cleanly).
    - Verify `validate_initial_download_url`, `validate_redirect_url`, `parse_sha256_for_asset`, and `validate_sudo_user` tests stay green.
  - In `cli_tests.rs`:
    - Bump `cli_version_flag_outputs_0_6_2`/`0_7_0` → `cli_version_flag_outputs_0_8_0`.
    - Add `cli_internal_write_and_remove_user_artifacts_roundtrip` exercising both hidden subcommands on a `TempDir`.

- [ ] **Step 2: Run tests to verify failure**

  Run: `cargo test -p asus-fan-core --test updater_tests -p asusfanctl --test cli_tests`
  Expected: FAIL (`extract_verified_tarball`, `install`/`uninstall`/hidden subcommands missing).

- [ ] **Step 3: Implement `updater.rs` tarball flow, wire remote download into `installer.rs`, and add `asusfanctl` subcommands**

  - Keep `updater-allow-non-https-url`, `updater-allow-untrusted-redirect-host`, and `updater-bypass-sha256-gate` source lines verbatim in `updater.rs`.
  - Allow `http_get_bytes` to accept a `max_bytes: usize` limit (`MAX_RESPONSE_BYTES` for JSON/checksums, `MAX_TARBALL_BYTES` for release tarballs).
  - Verify `tar -xzf` uses direct `Command::new("tar")` (no shell), refuses path traversal safely (rely on trusted SHA-256-verified tarball + `tar` default refusal of `..` and absolute paths).
  - In `asusfanctl/src/lib.rs`, ensure `install`, `uninstall`, `internal-write-user-file`, and `internal-remove-user-artifacts` never touch `/etc/sudoers.d/asusfanctl` allowlist, and when running `internal-write-user-file` parse octal mode strictly (`u32::from_str_radix(&mode, 8)`).

- [ ] **Step 4: Run tests to verify pass**

  Run: `cargo test -p asus-fan-core -p asusfanctl`
  Expected: PASS.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asus-fan-core/src/updater.rs crates/asus-fan-core/src/installer.rs crates/asus-fan-core/tests/updater_tests.rs crates/asusfanctl/
  git commit -m "feat(updater,cli): replace install.sh handoff with pure-Rust tarball self-update and CLI install/uninstall"
  ```

---

### Task 3: Delete Shell Scripts, Zero-Python PNG Tests, Pure-Rust Packaging Tests, CI/Release & Version `0.8.0`

**Files:**
- Delete: `install.sh`, `uninstall.sh`
- Modify: `Cargo.toml`, `Cargo.lock` (3 workspace member lines only), `crates/asus-fan-core/examples/mutate.rs`, `verify/ledger.tsv`, `crates/asus-fan-core/tests/packaging_tests.rs`, `crates/asusfangui/tests/gui_state_tests.rs`, `.github/workflows/ci.yml`, `.github/workflows/release.yml`

**Interfaces:**
- Consumes: `asusfanctl install`, `asusfanctl uninstall`, `installer::*`, `png::Decoder` in `asusfangui`.
- Produces: Zero `.sh` / `.py` files in repo, zero `python3` invocations anywhere, version `0.8.0`, updated `ci.yml` & `release.yml`, comprehensive pure-Rust `packaging_tests.rs`.

- [ ] **Step 1: Delete `install.sh` and `uninstall.sh`, bump version `0.7.0` → `0.8.0`**

  - Remove `install.sh` and `uninstall.sh`.
  - Bump `Cargo.toml` and `crates/asus-fan-core/examples/mutate.rs` `TEMP_WORKSPACE_CARGO_TOML` from `0.7.0` → `0.8.0`.
  - Add `"crates/asus-fan-core/src/installer.rs"` to `CORE_ADAPTER_FILES` in `mutate.rs`.

- [ ] **Step 2: Move PNG brand-asset pixel test to `crates/asusfangui/tests/gui_state_tests.rs` using `png::Decoder`**

  - Add `brand_assets_match_asus_corporate_blue_spec` decoding `../../assets/asus-icon.png` (`128×128` RGBA, transparent corner `(0, 0)`, `#00539B` squircle edge) and `../../assets/asus-logotype.png` (`256×56` RGBA, transparent corner, `#00539B` wordmark pixels), plus asserting `!assets/asus-rog.png.exists()`.

- [ ] **Step 3: Rewrite `crates/asus-fan-core/tests/packaging_tests.rs` for pure-Rust `asusfanctl install` & `uninstall`**

  Include:
  - `desktop_template_contains_placeholders_and_keywords`
  - `systemd_units_point_to_asusfanctl_only`
  - `install_and_uninstall_preserve_state_and_clean_all_legacy_artifacts` (seeds v1/v2/v3–v7 legacy artifacts including `asus-fan-ctl.service`, `rog-fan-control.service`, `/etc/sudoers.d/rog-fan-ctl`, `/etc/sudoers.d/rog-fan-switcher`, `/opt/asus-fan-ctl/uninstall.sh`, `asus-rog.png`, `autostart/asusfangui.desktop`, runs `asusfanctl install --payload-dir`, verifies upgrade preserves JSON state & cleans legacy Python files, then runs `asusfanctl uninstall` and verifies ALL current + legacy artifacts are removed!)
  - `install_replaces_user_symlinks_without_following_canary`
  - `uninstall_without_target_user_cleans_system_artifacts_and_warns`
  - `repository_contains_no_shell_scripts_or_python_files` (asserts `git ls-files '*.sh' '*.py'` is empty).

- [ ] **Step 4: Update `.github/workflows/ci.yml` and `.github/workflows/release.yml`**

  - `ci.yml`: replace `bash -n install.sh uninstall.sh` with `test -z "$(git ls-files '*.sh' '*.py')"`.
  - `release.yml`: remove `install.sh`/`uninstall.sh` checks & copies; stage 3 assets:
    1. `dist/asus-fan-setting-${TAG}-linux-x86_64.tar.gz` (no `.sh` files)
    2. `dist/asusfanctl-linux-x86_64` (copied from `target/release/asusfanctl`, `chmod 0755`)
    3. `dist/SHA256SUMS.txt` (`sha256sum "${TARBALL}" asusfanctl-linux-x86_64 > SHA256SUMS.txt`)

- [ ] **Step 5: Run tests, property checker, and mutation suite**

  Run: `cargo test -p asus-fan-core -p asusfanctl -p asusfangui --test gui_state_tests && cargo run --quiet -p asus-fan-core --example check_properties && cargo run --quiet -p asus-fan-core --example mutate`
  Expected: PASS, `check_properties` 6/6, `mutate` `survived=0`.

- [ ] **Step 6: Commit**

  ```bash
  git add -A -- install.sh uninstall.sh Cargo.toml Cargo.lock crates/asus-fan-core/ crates/asusfangui/tests/gui_state_tests.rs verify/ .github/
  git commit -m "chore(release): remove shell scripts and Python test helper, switch to pure-Rust packaging v0.8.0"
  ```

---

### Task 4: Bounded JSON-Line IPC (`ipc.rs`) & GPUI Child Mode Wiring (`app.rs`, `settings/general_tab.rs`)

**Files:**
- Create: `crates/asusfangui/src/ipc.rs`
- Modify: `crates/asusfangui/src/{lib.rs, app.rs, settings/general_tab.rs, settings/curves_tab.rs, logs_view.rs}`

**Interfaces:**
- Produces:
  - `ipc.rs`:
    - `pub const MAX_IPC_LINE_BYTES: usize = 16 * 1024;`
    - `pub enum InitialView { Main, Settings, Logs, Updates }` (`to_cli_arg(&self) -> &'static str`, `from_arg(&str) -> Option<Self>`)
    - `pub enum HostToUi { OpenView { view: InitialView }, ToggleMainWindow, TrayAvailability { available: bool }, ExternalError { message: String }, UpdateReady, Shutdown }`
    - `pub enum UiToHost { ReloadSettings, RefreshTelemetry, PrepareForUpdate, QuitApp }`
    - `pub fn parse_ui_window_arg<I: IntoIterator<Item = String>>(args: I) -> Option<InitialView>`
    - `pub fn write_ipc_message<T: Serialize>(writer: &mut dyn Write, msg: &T) -> io::Result<()>`
    - `pub fn read_ipc_line_bounded<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<Option<String>>` (returns `Ok(None)` on EOF, `Err(InvalidData)` on oversized line)
    - `pub struct HostIpcBridge` (thread-safe `send(&self, msg: &UiToHost)`, `try_recv(&self) -> Result<HostToUi, TryRecvError>`, `wait_for_update_ready(&self, timeout: Duration) -> bool`)
  - `app.rs`:
    - `pub fn should_send_prepare_for_update(result: &Result<SelfUpdateResult, String>) -> bool` (returns `true` ONLY when `Ok(res)` and `res.status == "updated"`!)
    - `pub fn attach_host_ipc(&mut self, bridge: Arc<HostIpcBridge>, cx: &mut Context<Self>)`
    - `pub fn open_initial_view(&mut self, view: InitialView, cx: &mut Context<Self>)`
    - `pub fn notify_host_settings_reloaded(&self)` / `pub fn notify_host_telemetry_changed(&self)`

- [ ] **Step 1: Write failing unit tests in `crates/asusfangui/src/ipc.rs` (`#[cfg(test)]`) and `app.rs`**

  - `parse_ui_window_arg_handles_all_views_and_defaults`
  - `ipc_roundtrip_host_to_ui_and_ui_to_host`
  - `read_ipc_line_bounded_rejects_oversized_line_and_returns_none_on_eof`
  - `should_send_prepare_for_update_only_on_updated_status` (returns `false` for `Err`, `up_to_date`, `ahead`; `true` only for `updated`!)

- [ ] **Step 2: Run tests to verify failure**

  Run: `cargo test -p asusfangui ipc::tests`
  Expected: FAIL (`ipc` module missing).

- [ ] **Step 3: Implement `ipc.rs` and wire GPUI child mode in `app.rs`, `settings/`, and `logs_view.rs`**

  - `app.rs`:
    - `tray_available(&self)`: when `host_ipc` is attached, returns `self.host_tray_available`; otherwise preserves standalone fallback (`false` when no tray).
    - `handle_main_window_closed` & `handle_secondary_window_closed`: when all 3 windows are `None` in child mode:
      - If `!self.minimize_to_tray || !self.tray_available()` (or `self.quitting`): send `UiToHost::QuitApp`, call `cx.quit()`.
      - Else: call `cx.quit()` directly without `QuitApp` so the GPUI child exits completely (releasing 100% GPU/VRAM/UI heap) while Host stays in tray!
    - `HostToUi` poll loop: handles `OpenView`, `ToggleMainWindow`, `TrayAvailability`, `ExternalError` (opens main window if hidden and sets `status_msg = Some((true, message))`), `UpdateReady` (wakes `wait_for_update_ready`), and `Shutdown` (`self.quitting = true; cx.quit()`).
    - **`Update Now` ordering (Review Focus #3):** run `sudo -n /usr/local/bin/asusfanctl self-update` FIRST while Host remains alive. Only when `should_send_prepare_for_update(&result)` is `true`, send `UiToHost::PrepareForUpdate`, call `bridge.wait_for_update_ready(Duration::from_millis(1500))`, then call `spawn_detached_self()` and `cx.quit()`.
    - Emit `UiToHost::ReloadSettings` after saving settings in `settings/general_tab.rs`, and `UiToHost::RefreshTelemetry` after `setup`, `apply_mode`, `confirm_reset`, `save_draft`, and `confirm_clear`.
  - Export `pub mod ipc;` in `crates/asusfangui/src/lib.rs`.

- [ ] **Step 4: Run tests and clippy**

  Run: `cargo test -p asusfangui && cargo clippy -p asusfangui --all-targets -- -D warnings`
  Expected: PASS.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asusfangui/
  git commit -m "feat(gui): add bounded JSON-line IPC bridge and child-mode lifecycle hooks"
  ```

---

### Task 5: 0%-GPU Host/Tray Process (`host.rs`), Two-Mode `main.rs` & Ledger Update

**Files:**
- Create: `crates/asusfangui/src/host.rs`
- Modify: `crates/asusfangui/src/{lib.rs, main.rs}`, `crates/asus-fan-core/examples/mutate.rs`, `verify/ledger.tsv`

**Interfaces:**
- Consumes: `tray::{probe_or_present_existing_instance, start_tray_or_present, StartupOutcome, TrayHandle}`, `tray_model::{TrayCommand, TraySnapshot, build_tray_snapshot_from_status}`, `ipc::{InitialView, HostToUi, UiToHost, parse_ui_window_arg, write_ipc_message, read_ipc_line_bounded}`, `backend::{run_privileged_cmd, format_command_error, installed_icon_path, load_app_icon_bytes}`, `settings_store::{load_settings, resolve_settings_path}`.
- Produces:
  - `host.rs`: `pub fn run_host(minimized: bool) -> i32` (**zero imports or calls to `gpui` / `gpui_platform`**).
  - `host.rs` pure decision helper: `pub(crate) fn should_exit_host_after_child_exit(quit_requested: bool, minimize_to_tray: bool, tray_available: bool) -> bool`.
  - `main.rs`: dispatches `--ui-window` → GPUI child mode (`run_ui_window`), else → `host::run_host(minimized)`.

- [ ] **Step 1: Write failing unit tests in `crates/asusfangui/src/host.rs` (`#[cfg(test)]`)**

  - `should_exit_host_after_child_exit_matrix`:
    - `quit_requested = true` → `true`
    - `minimize_to_tray = false` → `true`
    - `tray_available = false` → `true`
    - `quit_requested = false, minimize_to_tray = true, tray_available = true` → `false` (stay resident in tray!)
  - `host_module_has_zero_gpui_imports` (or static check in Step 4).

- [ ] **Step 2: Run tests to verify failure**

  Run: `cargo test -p asusfangui host::tests`
  Expected: FAIL (`host` module missing).

- [ ] **Step 3: Implement `host.rs`, update `main.rs`, and update `mutate.rs` / `verify/ledger.tsv`**

  - `host.rs`:
    - Runs `probe_or_present_existing_instance(minimized)` first; returns `0` immediately if an instance already owns the bus name.
    - Installs `SIGTERM`/`SIGINT` signal handler setting an `AtomicBool` stop flag.
    - Loads `settings.json`, creates initial `TraySnapshot` via `FanController::new(StateStore::new(DEFAULT_STATE_DIR), false).status(false)` + `EventLog::read_recent`, calls `start_tray_or_present(...)`.
    - Spawns lightweight `"asusfan-host-telemetry"` thread reading `status(false)` + `EventLog` stamp using shared `Arc<AtomicU64>` poll interval, sending `TrayHandle::update_snapshot`.
    - Manages at most 1 `UiChild` (spawned via `current_exe()` with `--ui-window=<view>`, piped `stdin`/`stdout`, reader thread forwarding `UiToHost` into internal `mpsc`).
    - Handles all `TrayCommand` variants (`SelectMode` runs `run_privileged_cmd(&["set-mode", &mode])` on a worker thread **without spawning GPUI**; errors spawn/forward `ExternalError` to UI child; `ToggleWindow`/`PresentWindow`/`OpenSettings`/`OpenLogs`/`OpenUpdates` forward or spawn child; `Quit` sends `Shutdown`, shuts down tray, waits up to 1s, kills if stuck, exits `0`; `WatcherLost` forwards `TrayAvailability { available: false }` or starts 10s `WATCHER_LOST_GRACE` timer to spawn `--ui-window=main`; `WatcherAvailable` cancels timer).
    - Handles all `UiToHost` variants (`ReloadSettings`, `RefreshTelemetry`, `PrepareForUpdate` → `tray.shutdown()` → `HostToUi::UpdateReady` → flush → exit `0`, `QuitApp` → `quit_requested = true` → `tray.shutdown()` → exit `0`).
    - On child exit (`try_wait`), exits `0` iff `should_exit_host_after_child_exit(quit_requested, minimize_to_tray, tray.is_available())`.
  - `main.rs`:
    - Parse `parse_ui_window_arg(env::args().skip(1))` **before** calling `gpui_platform::application()`.
    - `Some(view)` → `run_ui_window(view)` (detects piped stdin via `libc::isatty(libc::STDIN_FILENO) == 0`; attaches `HostIpcBridge` when piped, runs standalone when TTY).
    - `None` → `let code = host::run_host(minimized); std::process::exit(code);`.
  - Update `crates/asus-fan-core/examples/mutate.rs` (`GUI_WAIVER_FILES` adding `crates/asusfangui/src/host.rs` and `crates/asusfangui/src/ipc.rs`), run `mutate` to refresh `verify/ledger.tsv`.

- [ ] **Step 4: Verify zero `gpui` imports in `host.rs`, tests, and mutation suite**

  Run: `! grep -n "gpui" crates/asusfangui/src/host.rs && cargo test -p asusfangui && cargo run --quiet -p asus-fan-core --example mutate`
  Expected: PASS, zero matches, `survived=0`.

- [ ] **Step 5: Commit**

  ```bash
  git add -- crates/asusfangui/ crates/asus-fan-core/examples/mutate.rs verify/ledger.tsv
  git commit -m "feat(gui): run 0%-GPU tray host by default and spawn GPUI on demand via --ui-window"
  ```

---

### Task 6: Refresh All Repository `.md` Files & Full 9-Step Verification Gate

**Files:**
- Modify: `README.md`, `CHANGELOG.md`, `SECURITY.md`, `CONTRIBUTING.md`, `.github/PULL_REQUEST_TEMPLATE.md`, `.github/ISSUE_TEMPLATE/bug_report.md`

- [ ] **Step 1: Update all 6 `.md` files for `v0.8.0`**

  - `README.md`: document 0%-GPU split-process tray architecture, pure-Rust `asusfanctl install` / `sudo asusfanctl uninstall` (downloading standalone `asusfanctl-linux-x86_64`), note the one-time manual upgrade from `v0.7.0 → v0.8.0` (automatic `Update Now` resumes for `v0.8.0 → v0.9.0+`), replace `install.sh`/`uninstall.sh` references and `bash -n` with `git ls-files '*.sh' '*.py'`, update `ASUS_FAN_VERSION=v0.8.0`, and update shipped milestones.
  - `CHANGELOG.md`: prepend `## [0.8.0] - 2026-12-28` covering Added, Changed, Security & Fixed, and Removed.
  - `SECURITY.md`: bump supported version to `0.8.x` / `< 0.8`, document pure-Rust `uid`/`gid` + `setgroups(0, null)` user-space install/uninstall (zero root writes/`chown` in `$HOME`), tarball SHA-256 verification before `tar -xzf`, bounded `16 KiB` IPC lines, and `17`-entry wildcard-free `sudoers`.
  - `CONTRIBUTING.md`: update repository layout (`installer.rs`, `ipc.rs`, `host.rs`, removed `install.sh`/`uninstall.sh`), zero-`.sh`/`.py` invariant, and verification checklist.
  - `.github/PULL_REQUEST_TEMPLATE.md`: replace `bash -n install.sh uninstall.sh` with `test -z "$(git ls-files '*.sh' '*.py')"`.
  - `.github/ISSUE_TEMPLATE/bug_report.md`: update `Install method` line to `asusfanctl install` / local build.

- [ ] **Step 2: Run full 9-step CI-parity verification gate**

  1. `cargo fmt --all -- --check`
  2. `cargo clippy --workspace --all-targets -- -D warnings`
  3. `cargo test --workspace`
  4. `cargo run --quiet -p asus-fan-core --example check_properties`
  5. `cargo run --quiet -p asus-fan-core --example mutate` (confirm `survived=0`)
  6. `cargo build --release --workspace`
  7. `ldd target/release/asusfanctl` (confirm zero `vulkan|wayland|xcb|x11|xkbcommon|fontconfig|freetype|libssl`)
  8. `test -z "$(git ls-files '*.sh' '*.py')"` and confirm zero `python3` invocations in `crates/`
  9. `git diff 650c632..HEAD -- Cargo.lock` shows only the 3 workspace member version lines (`0.7.0` → `0.8.0`).

- [ ] **Step 3: Commit**

  ```bash
  git add -- README.md CHANGELOG.md SECURITY.md CONTRIBUTING.md .github/
  git commit -m "docs: refresh all repository markdown files for v0.8.0"
  ```
