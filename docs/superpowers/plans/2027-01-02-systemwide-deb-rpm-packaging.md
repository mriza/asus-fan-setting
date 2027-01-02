# System-Wide Multi-User Installation, Native `.deb`/`.rpm`/`.tar.gz` Packaging & README TL;DR Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship system-wide, multi-user `asus-fan-setting` `v0.10.0` in three self-contained `x86_64` Linux formats (`.deb`, `.rpm`, and `.tar.gz` plus standalone `asusfanctl-linux-x86_64` and `SHA256SUMS.txt`), enforce install-origin-aware update and conflict guards, add read-only mode for unauthorized users, and put a TL;DR Quick Install section at the top of `README.md`.

**Architecture:** `asus-fan-core` owns `InstallOrigin` classification, multi-user sudoers rendering (`%sudo`/`%wheel` + `%asusfan`, 18 vs 19 commands), hardware authorization checks, and the system-wide manual installer/uninstaller with conflict and legacy-migration handling. `asusfangui` resolves executables, icons, and `sudo -n` CLI paths from `InstallOrigin`, hides `[Update Now]` on package-managed installs, and disables write controls with a guidance banner when `!can_control_hardware`. Checked-in metadata under `packaging/deb/` and `packaging/rpm/` drives `dpkg-deb` and `rpmbuild` in CI and Release workflows without any tracked `.sh` or `.py` files.

**Tech Stack:** Rust workspace (`asus-fan-core`, `asusfanctl`, `asusfangui`), `libc` (`geteuid`, `getgroups`, `getgrnam_r`, `setgroups`), `gpui 0.3`, `dpkg-deb`, `rpmbuild`, `visudo`, GitHub Actions (`ubuntu-22.04`).

**Spec:** `docs/superpowers/specs/2027-01-02-systemwide-deb-rpm-packaging-design.md`

## Global Constraints

- Target version is `0.10.0` (`v0.10.0`); published tags `v0.3.0`–`v0.9.0` must remain untouched.
- Zero new Rust crates in `Cargo.lock`; zero GUI, graphics, D-Bus, or OpenSSL linkage in `asusfanctl`; zero `gpui` imports in `crates/asusfangui/src/host.rs`.
- Zero tracked `*.sh` or `*.py` files in git (`test -z "$(git ls-files '*.sh' '*.py')"`) and zero `.sh`/`.py` files inside the `.tar.gz` release tarball.
- Wildcard-free `/etc/sudoers.d/asusfanctl` rules: exact 18 base commands (no `self-update`, no `--state-dir`, no `install`/`uninstall`/`internal-*`) for `.deb`/`.rpm` and `%asusfan`; 19 commands (incl. `self-update`) only for manual `.tar.gz` admin groups (`%sudo`/`%wheel`, or validated fallback invoking user when neither group exists).
- Flatpak is excluded (not built, not published, documented as unsupported due to sandbox limits).
- Preserve `/var/lib/asus-fan-ctl/` JSON state and `~/.config/asusfangui/settings.json` on upgrades.
- All code, comments, UI copy, tests, workflows, docs, and commit messages must remain 100% English.

## Review Focus

1. **RPM `%preun` upgrade ordering:** During an RPM upgrade, new `%post` runs *before* old `%preun`; stopping `asus-fan-watch.service` in `%preun` for `$1 -ge 1` leaves the watcher dead after upgrade. Pinned in Task 4.
2. **Symlink / merged-`/usr` `InstallOrigin` classification:** `current_exe()` invoked via a symlink (or `/bin/asusfanctl` on merged-`/usr`) must resolve via `fs::canonicalize` so `/usr/bin/asusfanctl` and `/usr/bin/asusfangui` always classify as `SystemPackage`, while `/usr/local/bin/*` and `/opt/asus-fan-ctl/bin/*` classify as `ManualTarball`. Pinned in Task 1.
3. **Privilege separation for `%asusfan` vs unauthorized users:** `%asusfan` must never receive `self-update`; users outside `sudo`/`wheel`/`asusfan` (and `uid != 0`) must see read-only telemetry with disabled write controls and a `usermod -aG asusfan` banner rather than raw `sudo -n` errors. Pinned in Tasks 1 & 3.
4. **`v0.9.0` → `v0.10.0` per-user migration:** Manual `install` must remove `~/.local/bin/asusfangui` immediately (no compatibility symlink), preserve `~/.config/asusfangui/settings.json`, and rewrite `~/.config/autostart/asusfangui.desktop` from `.local/bin/asusfangui` to `/usr/local/bin/asusfangui --minimized` with `Icon=asusfangui`. Pinned in Task 2.
5. **Bidirectional dual-install conflict guard:** `asusfanctl install` and `uninstall` must refuse when `<root>/usr/bin/asusfanctl` exists; `.deb` `preinst install` and `.rpm` `%pre` (`$1 -eq 1`) must refuse when `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, or `/usr/local/bin/asus-fan-ctl` exists. Pinned in Tasks 2 & 4.

---

### Task 1: Install Origin, Hardware Authorization & Multi-User Sudoers Policy

**Files:**
- Modify: `crates/asus-fan-core/src/installer.rs`
- Modify: `crates/asus-fan-core/src/lib.rs` (only if re-export needed; `pub mod installer;` already exists)

**Interfaces:**
- Produces (all `pub` in `asus_fan_core::installer`):
  - `#[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum InstallOrigin { SystemPackage, ManualTarball }`
  - `pub fn classify_install_origin(exe_path: &Path) -> InstallOrigin`
  - `pub fn current_install_origin() -> InstallOrigin`
  - `pub const BASE_SUDOERS_COMMANDS: &[&str]` (exact 18 subcommand strings in spec §5.1 order)
  - `pub const SELF_UPDATE_SUDOERS_COMMAND: &str = "self-update"`
  - `pub fn render_sudoers_line(subject: &str, ctl_path: &str, include_self_update: bool) -> Result<String, AsusFanError>`
  - `pub fn render_package_sudoers(admin_group: &str, ctl_path: &str) -> Result<String, AsusFanError>`
  - `pub fn render_manual_sudoers(admin_groups: &[&str], fallback_user: Option<&str>) -> Result<String, AsusFanError>`
  - `pub fn is_authorized_for_hardware(uid: u32, member_groups: &[&str]) -> bool`
  - `pub fn can_control_hardware() -> bool`

- [ ] **Step 1: Write failing unit tests in `crates/asus-fan-core/src/installer.rs` (`mod tests`)**
  - `classify_install_origin_distinguishes_system_package_and_manual`:
    - Assert `/usr/bin/asusfanctl` and `/usr/bin/asusfangui` → `InstallOrigin::SystemPackage`.
    - Assert `/usr/local/bin/asusfanctl`, `/usr/local/bin/asusfangui`, `/opt/asus-fan-ctl/bin/asusfanctl`, and `/home/u/target/release/asusfangui` → `InstallOrigin::ManualTarball`.
    - Create a tempdir symlink pointing to a path outside `/usr/bin` and verify `classify_install_origin` uses `fs::canonicalize` with fallback to raw path.
  - `render_package_sudoers_emits_18_commands_without_self_update`:
    - Verify `render_package_sudoers("sudo", "/usr/bin/asusfanctl")` and `render_package_sudoers("wheel", "/usr/bin/asusfanctl")` emit exactly 2 lines (`%<admin>` and `%asusfan`), each with all 18 `BASE_SUDOERS_COMMANDS` prefixed by `/usr/bin/asusfanctl `, zero `self-update`, zero `*`, and trailing `\n`.
  - `render_manual_sudoers_handles_admin_groups_fallback_and_asusfan_only`:
    - `admin_groups = &["sudo", "wheel"]`, `fallback_user = Some("alice")` → `%sudo` (19 cmds), `%wheel` (19 cmds), `%asusfan` (18 cmds, no `self-update`), no `alice` line.
    - `admin_groups = &[]`, `fallback_user = Some("alice")` → `alice` (19 cmds), `%asusfan` (18 cmds).
    - `admin_groups = &[]`, `fallback_user = None` → `%asusfan` only (18 cmds, no `self-update`).
    - Invalid `admin_group` / `fallback_user` (`"root"`, `"ALL"`, `"bad;user"`) returns `Err(AsusFanError::PrivilegeError(_))`.
  - `is_authorized_for_hardware_allows_root_or_expected_groups_only`:
    - `(0, &[])` → `true`; `(1000, &["sudo"])` → `true`; `(1000, &["wheel"])` → `true`; `(1000, &["asusfan"])` → `true`; `(1000, &["users", "video"])` → `false`.

- [ ] **Step 2: Run tests to verify they fail**
  - Run: `cargo test -p asus-fan-core installer::tests`
  - Expected: FAIL (missing types and functions).

- [ ] **Step 3: Implement the Task 1 types and functions in `crates/asus-fan-core/src/installer.rs`**
  - `classify_install_origin`: canonicalize `exe_path` (fall back to `exe_path` on error); return `SystemPackage` iff exact path is `/usr/bin/asusfanctl` or `/usr/bin/asusfangui`.
  - `current_install_origin`: calls `env::current_exe()` and delegates to `classify_install_origin`, defaulting to `ManualTarball` on error.
  - `BASE_SUDOERS_COMMANDS`: exact 18 entries from spec §5.1; retain `SUDOERS_RULE_PREFIX` if referenced elsewhere (or derive from constants).
  - `render_sudoers_line`: validate `subject` (leading `%` checks group name against username validator; otherwise `validate_target_username`), require absolute `ctl_path` with no whitespace, join comma-separated commands with `ALL=(root) NOPASSWD: `.
  - `render_package_sudoers`: two lines (`%<admin_group>`, `%asusfan`), `include_self_update = false`.
  - `render_manual_sudoers`: `/usr/local/bin/asusfanctl`; admin lines get `include_self_update = true`, `%asusfan` line gets `false`. If `admin_groups.is_empty()` and `fallback_user` is `Some(u)`, emit `u` with `include_self_update = true`.
  - `can_control_hardware`: return `true` if `geteuid() == 0`; collect supplementary GIDs via `libc::getgroups` plus `libc::getegid()`; resolve `sudo`, `wheel`, `asusfan` via `libc::getgrnam_r` and pass matching names to `is_authorized_for_hardware`.

- [ ] **Step 4: Verify tests pass**
  - Run: `cargo test -p asus-fan-core installer::tests`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `git add -- crates/asus-fan-core/src/installer.rs && git commit -m "feat(core): add install origin, hardware auth, and multi-user sudoers renderers"`

---

### Task 2: System-Wide Manual Installer, Conflict Guard, Legacy Migration & CLI `self-update` Guard

**Files:**
- Modify: `crates/asus-fan-core/src/installer.rs`
- Modify: `crates/asusfanctl/src/lib.rs`
- Modify: `crates/asusfanctl/tests/packaging_tests.rs`
- Modify: `crates/asusfanctl/tests/cli_tests.rs`
- Modify: `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: Task 1 `InstallOrigin`, `current_install_origin`, `render_manual_sudoers`, `BASE_SUDOERS_COMMANDS`, `SELF_UPDATE_SUDOERS_COMMAND`.
- Produces:
  - System-wide `run_install` and `run_uninstall` matching spec §7.1–§7.5.
  - `pub(crate)`/private `execute_self_update_with_origin` in `crates/asusfanctl/src/lib.rs` accepting `origin: InstallOrigin` and refusing `InstallOrigin::SystemPackage` with `AsusFanError::UpdateFailed`.
  - `internal-write-user-file` and `internal-remove-user-artifacts` kept intact as hidden helpers.

- [ ] **Step 1: Write failing tests across `installer.rs`, `asusfanctl/tests/packaging_tests.rs`, `asus-fan-core/tests/packaging_tests.rs`, and `asusfanctl/tests/cli_tests.rs`**
  - `run_install_and_uninstall_refuse_when_system_package_exists`: seed `<root>/usr/bin/asusfanctl`; assert both `run_install` and `run_uninstall` return `Err(_)` mentioning system package / package manager without deleting seeded files.
  - `install_deploys_systemwide_gui_and_migrates_legacy_per_user_preserving_settings`:
    - Seed legacy `~/.local/bin/{asusfangui,asus-fan-switcher,rog-fan-switcher}`, `~/.local/share/applications/asusfangui.desktop`, `~/.local/share/icons/hicolor/128x128/apps/asus-rog.png`, `~/.config/asusfangui/settings.json` (`{"poll_interval_secs":5}`), and `~/.config/autostart/asusfangui.desktop` (`Exec=<home>/.local/bin/asusfangui --minimized\nIcon=<home>/.local/share/icons/hicolor/128x128/apps/asusfangui.png\n`).
    - Run `asusfanctl install --payload-dir <payload>` with `ASUS_FAN_TEST_ROOT`.
    - Assert `/opt/asus-fan-ctl/bin/{asusfanctl,asusfangui}` exist (`0755`), symlinks `/usr/local/bin/{asusfanctl,asusfangui}` exist, `/usr/local/share/applications/asusfangui.desktop` contains `Exec=/usr/local/bin/asusfangui` and `Icon=asusfangui`, `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png` exists (`0644`), and `/etc/sudoers.d/asusfanctl` contains `%asusfan` (18 cmds) and admin group(s) (19 cmds).
    - Assert legacy `~/.local/bin/asusfangui` is deleted (not a symlink!), `~/.config/asusfangui/settings.json` is byte-for-byte preserved, and `~/.config/autostart/asusfangui.desktop` contains `Exec=/usr/local/bin/asusfangui --minimized` and `Icon=asusfangui`.
    - Run `asusfanctl uninstall` with `ASUS_FAN_TEST_ROOT`; assert system-wide `/usr/local/bin/asusfangui`, `/usr/local/share/applications/asusfangui.desktop`, `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png`, `/opt/asus-fan-ctl`, `/var/lib/asus-fan-ctl`, `/etc/sudoers.d/asusfanctl`, and `~/.config/asusfangui/` are removed.
  - `run_install_succeeds_as_root_without_target_user_or_admin_groups`: test helper/install flow with `admin_groups = &[]` and `target_user = None` emits `%asusfan`-only 18-command sudoers and succeeds (no `PrivilegeError` demanding `SUDO_USER`).
  - `self_update_refuses_system_package_origin`: unit test in `crates/asusfanctl/src/lib.rs` asserts `execute_self_update_with_origin(..., InstallOrigin::SystemPackage, ...)` returns `Err(AsusFanError::UpdateFailed(msg))` mentioning package manager without invoking the installer callback.
  - Update existing tests in `installer.rs`, `asusfanctl/tests/packaging_tests.rs`, and `asus-fan-core/tests/packaging_tests.rs` that asserted old per-user `~/.local/` installation paths.

- [ ] **Step 2: Run tests to verify they fail**
  - Run: `cargo test -p asus-fan-core -p asusfanctl`
  - Expected: FAIL on new assertions.

- [ ] **Step 3: Implement system-wide `run_install`, `run_uninstall`, legacy migration, conflict guard, and CLI `self-update` guard**
  - In `crates/asus-fan-core/src/installer.rs`:
    - Add `check_no_system_package_conflict(root_prefix)` checking `<root_prefix>/usr/bin/asusfanctl` in both `run_install` and `run_uninstall`.
    - Add `detect_existing_admin_groups()` querying `sudo` and `wheel` via `libc::getgrnam_r` (with an injectable/testable path for unit tests).
    - Add `ensure_asusfan_system_group()` calling `groupadd -r asusfan` when `root_is_empty` (idempotent if group already exists; stderr warning if `groupadd` is missing).
    - Allow `resolve_target_user(env, &root_prefix, false)` in `run_install` so direct-`root` install works without `SUDO_USER`/`TARGET_USER`; when escalating from unprivileged `euid != 0`, resolve the invoking user cleanly to preserve `TARGET_USER`.
    - Install `asusfangui` to `/opt/asus-fan-ctl/bin/asusfangui` (`0755`) + symlink `/usr/local/bin/asusfangui`, icon to `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png` (`0644`), and desktop entry to `/usr/local/share/applications/asusfangui.desktop` (`0644`) with `Exec=/usr/local/bin/asusfangui` and `Icon=asusfangui`.
    - Refresh system caches (`desktop-file-validate`, `update-desktop-database /usr/local/share/applications`, `touch -c /usr/local/share/icons/hicolor`, `gtk-update-icon-cache -f -t /usr/local/share/icons/hicolor`).
    - When a non-root user is resolved: remove legacy `~/.local/` binaries/desktop/icons (NOT `~/.config/asusfangui/`!) via privilege-dropped helper (passing a flag or dedicated `remove_legacy_user_gui_files_in_home` helper — ensure `internal-remove-user-artifacts` still removes `~/.config/asusfangui/` on full uninstall, while `install` preserves `~/.config/asusfangui/`!). Rewrite `~/.config/autostart/asusfangui.desktop` atomically via privilege-dropped `internal-write-user-file` only if it exists (non-symlink ancestor check) and references `.local/bin/asusfangui`, setting `Exec=/usr/local/bin/asusfangui --minimized` and `Icon=asusfangui`. Run best-effort `kbuildsycoca6`/`kbuildsycoca5 --noincremental` when `root_is_empty`.
    - In `run_uninstall`: also remove `/usr/local/bin/asusfangui`, `/usr/local/share/applications/asusfangui.desktop`, `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png`, and refresh `/usr/local/share/icons/hicolor` + `/usr/share/icons/hicolor` caches.
  - In `crates/asusfanctl/src/lib.rs`:
    - Guard `Commands::SelfUpdate` via `execute_self_update_with_origin(..., current_install_origin(), ...)`.
    - Also allow an internal flag `--preserve-config` on `InternalRemoveUserArtifacts` (default `false` so existing callers/uninstall still remove `~/.config/asusfangui/`, `true` during `install` migration).

- [ ] **Step 4: Run tests to verify they pass**
  - Run: `cargo test -p asus-fan-core -p asusfanctl`
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `git add -- crates/asus-fan-core/src/installer.rs crates/asus-fan-core/tests/packaging_tests.rs crates/asusfanctl/src/lib.rs crates/asusfanctl/tests/packaging_tests.rs crates/asusfanctl/tests/cli_tests.rs && git commit -m "feat(installer): switch manual install to system-wide with conflict guard and legacy migration"`

---

### Task 3: System-Wide GUI Paths, Package-Managed Update Modal & Read-Only Mode

**Files:**
- Modify: `crates/asusfangui/src/backend.rs`
- Modify: `crates/asusfangui/src/update_modal.rs`
- Modify: `crates/asusfangui/src/update_modal_view.rs`
- Modify: `crates/asusfangui/src/app.rs`
- Modify: `crates/asusfangui/src/views.rs`
- Modify: `crates/asusfangui/src/tray_model.rs`
- Modify: `crates/asusfangui/src/host.rs`
- Modify: `crates/asusfangui/src/settings/general_tab.rs`
- Modify: `crates/asusfangui/src/settings/curves_tab.rs`
- Modify: `crates/asusfangui/src/logs_view.rs`
- Modify: `crates/asusfangui/tests/gui_state_tests.rs`

**Interfaces:**
- Consumes: Task 1 `asus_fan_core::installer::{InstallOrigin, current_install_origin, can_control_hardware}`.
- Produces:
  - `backend.rs`:
    - `pub fn default_ctl_bin_for_origin(origin: InstallOrigin) -> &'static str`
    - `pub fn build_privileged_cmd_with_origin_and_override(args: &[&str], origin: InstallOrigin, override_cmd: Option<&str>) -> Vec<String>`
    - `pub fn resolve_gui_executable_for_origin(origin: InstallOrigin) -> Option<PathBuf>`
    - `pub fn installed_icon_path_for_origin(origin: InstallOrigin) -> Option<PathBuf>`
  - `update_modal.rs`:
    - `pub const PACKAGE_MANAGED_UPDATE_COPY: &str`
    - `UpdateModalState::Available { info: UpdateCheckResult, self_update_supported: bool }`
    - `UpdateModalState::transition_with_policy(self, event: UpdateEvent, self_update_supported: bool) -> (Self, UpdateAction)`
  - `tray_model.rs`:
    - `TraySnapshot.can_control_hardware: bool` (disables all mode action items when `false`)
  - `views.rs`:
    - `pub const READ_ONLY_BANNER_COPY: &str` (includes `sudo usermod -aG asusfan`)

- [ ] **Step 1: Write failing tests in `crates/asusfangui/tests/gui_state_tests.rs`**
  - `build_privileged_cmd_uses_origin_default_and_honors_override`:
    - `SystemPackage` + `None` → `["sudo", "-n", "/usr/bin/asusfanctl", "set-mode", "balanced"]`.
    - `ManualTarball` + `None` → `["sudo", "-n", "/usr/local/bin/asusfanctl", "set-mode", "balanced"]`.
    - Either origin + `Some("/tmp/mock-ctl")` → `["sudo", "-n", "/tmp/mock-ctl", ...]`.
  - `update_modal_hides_and_blocks_self_update_on_system_package`:
    - `UpdateEvent::CheckSucceeded(outdated)` with `self_update_supported = false` produces `UpdateModalState::Available { info, self_update_supported: false }`.
    - Subsequent `UpdateEvent::ConfirmUpdate` keeps state `Available { .. }` and returns `UpdateAction::None` (never `RunSelfUpdate`).
    - With `self_update_supported = true`, `ConfirmUpdate` transitions to `Updating` and returns `UpdateAction::RunSelfUpdate(vec!["self-update"])`.
  - `tray_menu_disables_mode_actions_when_read_only`:
    - `build_tray_menu_items` with `can_control_hardware: false` marks all 7 mode actions `enabled == false` while keeping `Open Switcher`, `Settings...`, `Logs...`, `Check for Updates...`, and `Quit` enabled.

- [ ] **Step 2: Run tests to verify they fail**
  - Run: `cargo test -p asusfangui --test gui_state_tests`
  - Expected: FAIL (new signatures and struct fields missing).

- [ ] **Step 3: Implement Task 3 changes across `crates/asusfangui/src/`**
  - `backend.rs`: origin-aware CLI, GUI binary, and icon path resolution (`/usr/bin` & `/usr/share/icons/...` vs `/usr/local/bin` & `/usr/local/share/icons/...`, falling back to `current_exe()` / embedded PNG). Keep existing `build_privileged_cmd_with_override` delegating to `ManualTarball` or `current_install_origin()`.
  - `update_modal.rs` / `update_modal_view.rs` / `app.rs`: pass `self_update_supported = matches!(current_install_origin(), InstallOrigin::ManualTarball)` into `transition_with_policy`; render `[Update Now]` only when `self_update_supported`, otherwise render `[Check Update]` + `[Close]` and `PACKAGE_MANAGED_UPDATE_COPY`.
  - `tray_model.rs` & `host.rs` (zero `gpui` imports in `host.rs`!): populate `can_control_hardware: asus_fan_core::installer::can_control_hardware()` in `TraySnapshot`, disable mode items and ignore `TrayCommand::SelectMode` when unauthorized.
  - `app.rs`, `views.rs`, `settings/general_tab.rs`, `settings/curves_tab.rs`, `logs_view.rs`: store `pub can_control_hardware: bool` on `FanSwitcherApp`; when `false`, display `READ_ONLY_BANNER_COPY` (formatting the current username via `USER`/`LOGNAME` or `<username>`) and disable Apply, Reset, Battery Charge Limit Apply, Save custom curves, and Clear Logs (without invoking `sudo -n battery-limit-status` when unauthorized).
  - `settings/general_tab.rs`: autostart `Icon=` falls back to `asusfangui` theme name when no icon file is found.

- [ ] **Step 4: Run tests and `host.rs` GPUI guard**
  - Run: `cargo test -p asusfangui && ! grep -n "gpui" crates/asusfangui/src/host.rs`
  - Expected: PASS, exit 0.

- [ ] **Step 5: Commit**
  - `git add -- crates/asusfangui/src crates/asusfangui/tests/gui_state_tests.rs && git commit -m "feat(gui): add origin-aware paths, package update modal, and read-only mode"`

---

### Task 4: Native `.deb` & `.rpm` Packaging Metadata & Drift-Proof Tests

**Files:**
- Create: `packaging/deb/control.in`
- Create: `packaging/deb/preinst`
- Create: `packaging/deb/postinst`
- Create: `packaging/deb/prerm`
- Create: `packaging/deb/postrm`
- Create: `packaging/deb/sudoers`
- Create: `packaging/rpm/asus-fan-setting.spec`
- Create: `packaging/rpm/sudoers`
- Modify: `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: Task 1 `render_package_sudoers`.
- Produces: checked-in `.deb` and `.rpm` packaging files (zero `.sh`/`.py` extensions) consumed by Task 5 CI/Release workflows.

- [ ] **Step 1: Write failing tests in `crates/asus-fan-core/tests/packaging_tests.rs`**
  - `packaged_sudoers_match_core_renderer_byte_for_byte`:
    - Assert `packaging/deb/sudoers` == `render_package_sudoers("sudo", "/usr/bin/asusfanctl").unwrap()`.
    - Assert `packaging/rpm/sudoers` == `render_package_sudoers("wheel", "/usr/bin/asusfanctl").unwrap()`.
  - `debian_maintainer_scripts_pass_sh_syntax_and_guard_conflicts`:
    - Run `sh -n` on `packaging/deb/{preinst,postinst,prerm,postrm}`.
    - Assert `preinst` checks `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, `/usr/local/bin/asus-fan-ctl` on `install`.
    - Assert `postrm` removes `/var/lib/asus-fan-ctl` only on `purge`.
  - `rpm_spec_guards_upgrade_ordering_conflicts_and_sudoers`:
    - Assert `%pre` refuses on `$1 -eq 1` when `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, or `/usr/local/bin/asus-fan-ctl` exists.
    - Assert `%preun` stops/disables/resets ONLY under `$1 -eq 0` (must NOT stop watcher on `$1 -ge 1`).
    - Assert `AutoReq: yes`, `Requires: sudo, systemd`, and `%attr(0440,root,root) /etc/sudoers.d/asusfanctl` without `noreplace`.

- [ ] **Step 2: Run tests to verify they fail**
  - Run: `cargo test -p asus-fan-core --test packaging_tests`
  - Expected: FAIL (files missing).

- [ ] **Step 3: Create `packaging/deb/*` and `packaging/rpm/*`**
  - `packaging/deb/sudoers` and `packaging/rpm/sudoers`: exact outputs of `render_package_sudoers` (18 base cmds, zero `self-update`).
  - `packaging/deb/control.in`: `Package: asus-fan-setting`, `Version: @VERSION@`, `Architecture: amd64`, `Section: utils`, `Priority: optional`, `Depends: @DEPENDS@`, `Homepage: https://github.com/mriza/asus-fan-setting`, description.
  - `packaging/deb/{preinst,postinst,prerm,postrm}` (mode `0755`, POSIX `#!/bin/sh`, no `.sh` extension) matching spec §8.3 exactly (`command -v` checks before optional cache tools; `[ -d /run/systemd/system ]` guard; `getent group asusfan >/dev/null || groupadd -r asusfan || true`).
  - `packaging/rpm/asus-fan-setting.spec`: parameterized `%define app_version` (default `0.10.0`), `AutoReq: yes`, `Requires: sudo, systemd`, installs staged binaries/units/desktop/icon/sudoers from `%{?_sourcedir}` (or `buildroot`), exact `%pre`/`%post`/`%preun`/`%postun` matching spec §8.3 (RPM `%preun` runs stop/disable/reset ONLY when `$1 -eq 0`!).

- [ ] **Step 4: Run tests and local `rpmbuild` smoke check**
  - Run: `cargo test -p asus-fan-core --test packaging_tests && test -z "$(git ls-files '*.sh' '*.py')"`
  - Smoke-test `rpmbuild` syntax/build locally if `target/release/{asusfanctl,asusfangui}` exist (otherwise after Task 5 release build).
  - Expected: PASS.

- [ ] **Step 5: Commit**
  - `git add -- packaging crates/asus-fan-core/tests/packaging_tests.rs && git commit -m "feat(packaging): add native deb and rpm metadata with drift-proof tests"`

---

### Task 5: CI & Release Workflows + Workspace Version Bump `v0.10.0`

**Files:**
- Modify: `Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `.github/workflows/ci.yml`
- Modify: `.github/workflows/release.yml`
- Modify: `crates/asus-fan-core/tests/packaging_tests.rs`
- Modify: `verify/ledger.tsv` (only if `mutate` updates it)

**Interfaces:**
- Consumes: Task 4 `packaging/deb/*` and `packaging/rpm/*`.
- Produces: workspace version `0.10.0`, CI `.deb`/`.rpm`/`.tar.gz` build & verification, Release 5-asset upload (`asus-fan-setting_0.10.0_amd64.deb`, `asus-fan-setting-0.10.0-1.x86_64.rpm`, `asus-fan-setting-v0.10.0-linux-x86_64.tar.gz`, `asusfanctl-linux-x86_64`, `SHA256SUMS.txt`).

- [ ] **Step 1: Write failing workflow tests in `crates/asus-fan-core/tests/packaging_tests.rs`**
  - Update `release_and_ci_workflows_publish_and_guard_v088_assets` (rename to `..._v010_assets`) to assert:
    - `release.yml` builds and publishes `.deb`, `.rpm`, `.tar.gz`, `asusfanctl-linux-x86_64`, and `SHA256SUMS.txt` (all 5 assets), derives `/usr/bin/asusfanctl` systemd units from `systemd/`, runs `visudo -cf`, and keeps the `.sh`/`.py` tarball guard.
    - `ci.yml` installs `rpm`, validates `packaging/deb/sudoers` and `packaging/rpm/sudoers` with `visudo -cf`, builds and inspects `.deb` (`dpkg-deb --info`, `--contents`) and `.rpm` (`rpm -qp --requires`, `-qpl`, `--scripts`), and keeps `test -z "$(git ls-files '*.sh' '*.py')"`.

- [ ] **Step 2: Run test to verify it fails**
  - Run: `cargo test -p asus-fan-core --test packaging_tests release_and_ci_workflows`
  - Expected: FAIL.

- [ ] **Step 3: Bump version to `0.10.0` and update `.github/workflows/ci.yml` & `.github/workflows/release.yml`**
  - Bump `[workspace.package].version` in `Cargo.toml` to `"0.10.0"` and update `Cargo.lock` via `cargo check --workspace` (zero new crates!).
  - In `ci.yml`: install `rpm` (and `dpkg-dev` if `dpkg-shlibdeps` is used); validate both sudoers files with `visudo -cf`; stage & build `.deb` (resolving `Depends:` via `dpkg-shlibdeps` or verified explicit runtime libs) and `.rpm` (`rpmbuild --define "app_version <ver>" -bb`); inspect metadata, file lists, and scripts; verify `.tar.gz` payload and zero `.sh`/`.py` files.
  - In `release.yml`: mirror the exact `.deb`/`.rpm`/`.tar.gz` staging & verification steps (computing `VERSION` from `Cargo.toml`), generate `SHA256SUMS.txt` covering all 4 downloadable files, and pass all 5 files to `softprops/action-gh-release@v2`.

- [ ] **Step 4: Build release, run local `rpmbuild` smoke test, and verify workflows**
  - Run: `cargo build --release --workspace && cargo test -p asus-fan-core --test packaging_tests`
  - Run `rpmbuild -bb` against a staged temp dir with the newly built `target/release/{asusfanctl,asusfangui}`, then inspect with `rpm -qp --requires`, `rpm -qpl`, and `rpm -qp --scripts`.
  - Check `ldd target/release/asusfanctl` has no GUI/graphics/OpenSSL libs.
  - Expected: all PASS.

- [ ] **Step 5: Commit**
  - `git add -- Cargo.toml Cargo.lock .github/workflows/ci.yml .github/workflows/release.yml crates/asus-fan-core/tests/packaging_tests.rs && git commit -m "build: bump v0.10.0 and build/publish deb, rpm, and tar.gz in CI/Release"`

---

### Task 6: `README.md` TL;DR Reorganization & Docs Refresh

**Files:**
- Modify: `README.md`
- Modify: `SECURITY.md`
- Modify: `CONTRIBUTING.md`
- Modify: `CHANGELOG.md`
- Modify: `crates/asus-fan-core/tests/packaging_tests.rs`

**Interfaces:**
- Consumes: Task 1–5 paths, filenames, commands, and version `v0.10.0`.
- Produces: user-ready docs with upfront TL;DR install section and updated security/contributing/changelog records.

- [ ] **Step 1: Update `active_metadata_references_*` in `crates/asus-fan-core/tests/packaging_tests.rs`**
  - Assert `README.md` contains `## TL;DR`, `.deb`, `.rpm`, `.tar.gz`, `usermod -aG asusfan`, `Flatpak`, `v0.10.0`, and `./asusfanctl-linux-x86_64 install`.
  - Assert `SECURITY.md` references `0.10.x`, `%asusfan`, and both `18` and `19` sudoers entries.
  - Assert `CHANGELOG.md` contains `## [0.10.0]`.

- [ ] **Step 2: Run test to verify it fails**
  - Run: `cargo test -p asus-fan-core --test packaging_tests active_metadata`
  - Expected: FAIL.

- [ ] **Step 3: Update `README.md`, `SECURITY.md`, `CONTRIBUTING.md`, and `CHANGELOG.md`**
  - `README.md`: place **TL;DR — Quick Install & Update** immediately after the intro paragraph and hero screenshot with copy-paste commands for Debian/Ubuntu (`.deb`), Fedora/RHEL/openSUSE (`.rpm`), and Manual/Other Distros (`.tar.gz` / standalone `asusfanctl-linux-x86_64`), plus the 1-line `sudo usermod -aG asusfan <username>` tip and 1-line Flatpak non-support note. Update system-wide file layout, `v0.9.0 → v0.10.0` one-time manual relaunch note (Point 2 — Option A), switching `.tar.gz` → `.deb`/`.rpm` instructions including backup of `/var/lib/asus-fan-ctl` and leftover `~/.local/` cleanup (Point 1 — Option A), and uninstall instructions.
  - `SECURITY.md`: update supported version to `0.10.x`, document system-wide `/usr/bin` vs `/usr/local/bin` layout, `%sudo`/`%wheel` + `%asusfan` split, 18 vs 19 command allowlists, `InstallOrigin` `self-update` guard, and read-only mode.
  - `CONTRIBUTING.md`: document `packaging/deb/`, `packaging/rpm/`, and local `.deb`/`.rpm`/sudoers verification commands.
  - `CHANGELOG.md`: add `## [0.10.0] - 2027-01-02` summarizing all additions, changes, security hardening, and upgrade notes.

- [ ] **Step 4: Run full final verification gate**
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
  - `cargo run --quiet -p asus-fan-core --example check_properties`
  - `cargo run --quiet -p asus-fan-core --example mutate` (expect `survived=0`)
  - `cargo build --release --workspace`
  - `ldd target/release/asusfanctl`
  - `test -z "$(git ls-files '*.sh' '*.py')"`
  - `! grep -n "gpui" crates/asusfangui/src/host.rs`
  - Expected: all PASS.

- [ ] **Step 5: Commit**
  - `git add -- README.md SECURITY.md CONTRIBUTING.md CHANGELOG.md crates/asus-fan-core/tests/packaging_tests.rs verify/ledger.tsv && git commit -m "docs: add README TL;DR and refresh v0.10.0 packaging documentation"`
