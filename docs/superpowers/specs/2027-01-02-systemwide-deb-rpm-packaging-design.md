# System-Wide Multi-User Installation, Native `.deb`/`.rpm`/`.tar.gz` Packaging & README TL;DR Design

**Date:** 2027-01-02
**Target Version:** `v0.10.0` (bump `[workspace.package].version` from `0.9.0` to `0.10.0`; published tags `v0.3.0`–`v0.9.0` remain untouched)
**Status:** Approved

---

## 1. Overview & Intent

`asus-fan-setting` currently ships only a release tarball (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`) and a standalone `asusfanctl-linux-x86_64` binary. Installing via `asusfanctl install` places `asusfanctl` under `/opt/asus-fan-ctl` (symlinked at `/usr/local/bin/asusfanctl`), installs `asusfangui` and its desktop entry/icon per-user under `~/.local/`, and grants `sudoers` privileges to a single desktop username.

This design makes installation and updates easier across mainstream Linux distributions by:

1. Shipping **3 self-contained `x86_64` Linux release formats** on GitHub Releases:
   - Debian/Ubuntu package: `asus-fan-setting_<version>_amd64.deb`
   - Fedora/RHEL/openSUSE package: `asus-fan-setting-<version>-1.x86_64.rpm`
   - Manual tarball: `asus-fan-setting-<tag>-linux-x86_64.tar.gz`
   - Plus the standalone `asusfanctl-linux-x86_64` installer binary and `SHA256SUMS.txt` covering all 4 downloadable artifacts (5 release assets total).
2. **Explicitly dropping Flatpak (`.flatpak`)** because Flatpak runs inside an unprivileged `bubblewrap` sandbox with `PR_SET_NO_NEW_PRIVS`, which cannot write `/sys/class/hwmon`, install or manage root `systemd` units, write `/etc/sudoers.d/asusfanctl`, or elevate via `sudo`. A Flatpak bundle cannot function as a standalone installation.
3. Converting **all installation modes** (`.deb`, `.rpm`, and manual `.tar.gz` / `asusfanctl install`) to **system-wide**, so every user on the machine sees `ASUS Fan Curve Switcher` in their application menu and can launch `asusfangui` immediately.
4. Adding a prominent **TL;DR — Quick Install & Update** section near the top of `README.md` (immediately after the intro paragraph and hero screenshot) so users reach copy-paste install commands without scrolling past feature tables.

---

## 2. Goals, Non-Goals & Anti-Goals

### Goals
- Provide FHS-compliant `.deb` and `.rpm` packages and a system-wide `.tar.gz` manual install.
- Support multi-user machines cleanly via distro admin groups (`%sudo` / `%wheel`) plus a dedicated `%asusfan` system group (without exposing hardware writes to service/daemon accounts).
- Automatically detect installation origin (`SystemPackage` vs `ManualTarball`) so package-managed installs never run `self-update` against `dpkg`/`rpm`-owned paths, while keeping full GitHub Release update notifications and links.
- Cleanly migrate legacy per-user (`v0.3`–`v0.9`) manual installs to system-wide layout without losing `/var/lib/asus-fan-ctl/` state or `~/.config/asusfangui/` user preferences.
- Build and verify `.deb`, `.rpm`, and `.tar.gz` on every CI run and publish all 5 release assets on tagged releases.
- Reorganize `README.md` with an upfront TL;DR and refresh `SECURITY.md`, `CONTRIBUTING.md`, and `CHANGELOG.md`.

### Non-Goals
- Flatpak, Snap, AppImage, AUR, COPR, or hosted APT/DNF repositories.
- `aarch64` / ARM64 builds (remains `x86_64` Linux, `ubuntu-22.04` / `glibc 2.35+`).
- Replacing `sudoers` with a privileged system D-Bus daemon or Polkit JS `.rules`.

### Anti-Goals
- Allowing `asusfanctl self-update` or the GUI `[Update Now]` button to overwrite `/usr/bin/*` files owned by `dpkg` or `rpm`.
- Writing `ALL` in `/etc/sudoers.d/asusfanctl` (would expose fan curve and battery-limit writes to non-human accounts such as `nobody` or `www-data`).
- Granting `self-update` permission to non-admin `%asusfan` members.
- Tracking `.sh` or `.py` files in git or packaging `.sh`/`.py` files inside the `.tar.gz` release tarball.
- Adding GUI, graphics, D-Bus, or OpenSSL linkage to `asusfanctl`, or adding new Rust crates to `Cargo.lock`.

---

## 3. Approaches Considered & Selected

### 3.1 Multi-User Privilege Authorization
- **Approach A (Admin groups only: `%sudo` / `%wheel`)** — Zero setup for administrators, but non-admin accounts on shared laptops are locked into read-only mode with no clean way to grant fan control without giving full `sudo`. *Rejected.*
- **Approach B (Selected — Admin groups `%sudo` / `%wheel` + dedicated system group `%asusfan`)** — Administrators get full access out of the box (including `self-update` on `.tar.gz` installs). Every other user can launch `asusfangui` in read-only mode immediately and can be granted fan-curve and battery-limit control via `sudo usermod -aG asusfan <user>` without receiving full `sudo` or `self-update` permissions. Service/daemon accounts stay blocked.
- **Rejected alternatives:** `ALL` in sudoers (unsafe blast radius); Polkit JS `.rules` (unsupported on Ubuntu 22.04's older `policykit-1` 0.105 stack, breaking cross-distro consistency).

### 3.2 Package Build Pipeline
- **Native `dpkg-deb` + `rpmbuild` (Selected)** — Uses checked-in metadata under `packaging/deb/` and `packaging/rpm/asus-fan-setting.spec`. Zero extra Cargo plugins or build-time crates, cleanly packages both workspace binaries (`asusfanctl` and `asusfangui`) plus systemd units, desktop entry, icon, and sudoers, and runs fast in CI.
- **`cargo-deb` / `cargo-generate-rpm`** — Rejected because it adds extra CI build/download time and requires awkward multi-binary metadata across two crates in a single workspace.

---

## 4. System-Wide File Layout & Prefix Separation

Keeping `.deb`/`.rpm` under `/usr` and manual `.tar.gz` installs under `/opt/asus-fan-ctl` + `/usr/local` cleanly separates package-manager-owned files from manually managed files and lets runtime code detect installation origin unambiguously.

| Component | `.deb` & `.rpm` (`/usr` prefix) | Manual `.tar.gz` / `asusfanctl install` (`/opt` + `/usr/local`) |
|---|---|---|
| Headless CLI & daemon | `/usr/bin/asusfanctl` (`0755`) | `/opt/asus-fan-ctl/bin/asusfanctl` (`0755`), symlink `/usr/local/bin/asusfanctl` |
| Desktop GUI / tray host | `/usr/bin/asusfangui` (`0755`) | `/opt/asus-fan-ctl/bin/asusfangui` (`0755`), symlink `/usr/local/bin/asusfangui` |
| Systemd units | `/usr/lib/systemd/system/asus-fan-{boot,wake,watch}.service` (`0644`, `ExecStart=/usr/bin/asusfanctl ...`) | `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` (`0644`, `ExecStart=/usr/local/bin/asusfanctl ...`), symlinks in `/etc/systemd/system/` |
| Desktop entry | `/usr/share/applications/asusfangui.desktop` (`0644`, `Exec=/usr/bin/asusfangui`, `Icon=asusfangui`) | `/usr/local/share/applications/asusfangui.desktop` (`0644`, `Exec=/usr/local/bin/asusfangui`, `Icon=asusfangui`) |
| App icon (128×128 PNG) | `/usr/share/icons/hicolor/128x128/apps/asusfangui.png` (`0644`) | `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png` (`0644`) |
| Sudoers policy | `/etc/sudoers.d/asusfanctl` (`0440`, 18 commands — no `self-update`) | `/etc/sudoers.d/asusfanctl` (`0440`, 19 commands incl. `self-update` for admin group + 18 commands for `%asusfan`) |
| Shared hardware state | `/var/lib/asus-fan-ctl/` (`config.json`, `profiles.json`, `factory_default.json`, `battery_charge_limit`, `events.log`, `.events.lock`) | Same (`/var/lib/asus-fan-ctl/`) |
| Per-user GUI preferences | `$XDG_CONFIG_HOME/asusfangui/settings.json` (`~/.config/asusfangui/settings.json`) | Same |
| Per-user autostart (optional) | `$XDG_CONFIG_HOME/autostart/asusfangui.desktop` | Same |

---

## 5. Sudoers Policy & Group Rules

### 5.1 Command Allowlists (Zero Wildcards, No `--state-dir`)

**18 Base Commands** (all modes, both admin groups and `%asusfan`):
1. `<ctl> status`
2. `<ctl> status --with-curves`
3. `<ctl> battery-limit-status`
4. `<ctl> set-battery-limit`
5. `<ctl> setup`
6. `<ctl> set-mode factory`
7. `<ctl> set-mode auto`
8. `<ctl> set-mode quiet`
9. `<ctl> set-mode balanced`
10. `<ctl> set-mode performance`
11. `<ctl> set-mode user1`
12. `<ctl> set-mode user2`
13. `<ctl> save-profile user1`
14. `<ctl> save-profile user2`
15. `<ctl> clear-logs`
16. `<ctl> sync`
17. `<ctl> reset`
18. `<ctl> check-update`

**19th Admin-Only Manual-Install Command** (manual `.tar.gz` admin entry only):
19. `/usr/local/bin/asusfanctl self-update`

`install`, `uninstall`, and `internal-*` helpers are never permitted in sudoers.

### 5.2 Per-Format Rules

| Format | `<ctl>` | Subjects & Command Set |
|---|---|---|
| `.deb` (`packaging/deb/sudoers`) | `/usr/bin/asusfanctl` | `%sudo` → 18 base commands<br>`%asusfan` → 18 base commands |
| `.rpm` (`packaging/rpm/sudoers`) | `/usr/bin/asusfanctl` | `%wheel` → 18 base commands<br>`%asusfan` → 18 base commands |
| `.tar.gz` / `asusfanctl install` (generated) | `/usr/local/bin/asusfanctl` | Each detected existing group among `sudo`, `wheel` (falling back to the validated invoking non-root username **only** if neither group exists and a non-root user was resolved) → 19 commands (incl. `self-update`)<br>`%asusfan` → 18 base commands (no `self-update`)<br>*(Our call: if run directly as `root` with neither `sudo` nor `wheel` and no resolved non-root user, succeed with a `%asusfan`-only 18-command file and print a stderr warning instructing the admin to add users to `asusfan` or re-run with `TARGET_USER=<user>`.)* |

All generated rules are written atomically (`0440`) and validated via `visudo -cf` before moving into `/etc/sudoers.d/asusfanctl`.

### 5.3 Drift Prevention
`asus_fan_core::installer` exposes pure renderers for the 18-command base suffix and the 19-command manual suffix as well as package sudoers rendering helpers. `crates/asus-fan-core/tests/packaging_tests.rs` asserts that `packaging/deb/sudoers` and `packaging/rpm/sudoers` match the rendered output byte-for-byte.

---

## 6. Install-Origin Detection, `self-update` Guard & GUI Behavior

### 6.1 Origin Detection
Define a pure helper in `asus-fan-core` (re-exported for both `asusfanctl` and `asusfangui`):

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOrigin {
    SystemPackage,
    ManualTarball,
}
```

Classification rules (based on `fs::canonicalize(current_exe())`, falling back to raw path if canonicalization fails):
- Path equals `/usr/bin/asusfangui` or `/usr/bin/asusfanctl` → `InstallOrigin::SystemPackage`
- Any other path (`/opt/asus-fan-ctl/bin/...`, `/usr/local/bin/...`, local build under `target/release/...`, etc.) → `InstallOrigin::ManualTarball`

### 6.2 Runtime Path Resolution (`crates/asusfangui/src/backend.rs`, `host.rs`, `autostart.rs`, `settings/general_tab.rs`)
- `default_ctl_bin_for_origin(origin)`:
  - `SystemPackage` → `/usr/bin/asusfanctl`
  - `ManualTarball` → `/usr/local/bin/asusfanctl`
  - `build_privileged_cmd` continues to honor `ASUS_FAN_CTL_CMD` override when set.
- `resolve_gui_executable()`:
  - Prefers `/usr/bin/asusfangui` when `SystemPackage` and file exists; prefers `/usr/local/bin/asusfangui` when `ManualTarball` and file exists; falls back to `env::current_exe()`.
- `installed_icon_path()`:
  - Checks `/usr/share/icons/hicolor/128x128/apps/asusfangui.png` and `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png` in origin-preferred order, falling back to the embedded PNG bytes (`include_bytes!`).
- `host.rs` uses `installed_icon_path()` for `icon_theme_path` (zero `gpui` imports preserved).
- `autostart.rs` / `general_tab.rs`: resolves `exec_path` via `resolve_gui_executable()`; for `Icon=`, uses the resolved existing icon file path or falls back to the icon theme name `asusfangui`.

### 6.3 Read-Only Authorization Mode for Non-Admin, Non-`asusfan` Users
*(Our call to fulfill the agreed read-only experience without raw `sudo -n` errors.)*
- `asusfangui` checks whether the current user is eligible for privileged fan/battery control (`uid == 0`, or member of `sudo`, `wheel`, or `asusfan` via `libc::getgroups` / `getgrnam_r`; on manual installs with a username fallback, also checks whether `sudo -n` applies—specifically, if the user is not in any authorized group, re-check lazily or via a lightweight `can_control_hardware()` helper in `asus-fan-core`).
- When unauthorized:
  - Telemetry (CPU/GPU temps, fan RPMs, active profile, power mode, curves, and event logs) remains visible in read-only mode.
  - Write controls (mode radio/Apply, Save custom curves, Reset, Battery Charge Limit Apply, Clear Logs, and tray quick-mode switches) are disabled.
  - A compact banner instructs the user: `"Read-only mode: ask an administrator to run sudo usermod -aG asusfan <username> and log back in to enable fan control."`

### 6.4 Update Modal & CLI `self-update` Guards
- **GUI (`update_modal.rs`, `update_modal_view.rs`, `app.rs`):**
  - `UpdateModalState::Available` (or modal context) carries `self_update_supported: bool` (true iff `InstallOrigin::ManualTarball`).
  - When `SystemPackage`:
    - `Check for Updates` still queries GitHub Releases and displays the new version, release notes, and clickable release URL.
    - `[Update Now]` is **hidden**. Only `[Check Update]` and `[Close]` are rendered.
    - The warning banner explains clearly that this installation is managed by the system package manager (`.deb` / `.rpm`) and directs the user to download/install the updated package from the release page (no self-overwrite).
    - `UpdateModalState::transition(_, UpdateEvent::ConfirmUpdate)` rejects self-update when `!self_update_supported` (returning `UpdateAction::None`).
  - When `ManualTarball`: existing 3-button modal (`[Check Update]`, `[Update Now]`, `[Close]`) and `self-update` flow continue unchanged.
- **CLI (`crates/asusfanctl/src/lib.rs`):**
  - `asusfanctl self-update` checks `InstallOrigin` from `current_exe()` and immediately returns `Err(AsusFanError::UpdateFailed(...))` when running as `SystemPackage`, instructing the user to upgrade via their package manager (`apt` / `dnf` / `zypper`).

---

## 7. System-Wide Manual Installer, Conflict Guard & Upgrade Migration (`installer.rs`)

### 7.1 System-Package Conflict Guard
- `run_install` checks if `<root_prefix>/usr/bin/asusfanctl` exists. If present, it refuses with a clear error telling the user that a system package (`.deb`/`.rpm`) is installed and must be upgraded or removed with the system package manager first.
- `run_uninstall` performs the same guard on `<root_prefix>/usr/bin/asusfanctl`, directing the user to `apt remove asus-fan-setting` / `dnf remove asus-fan-setting` instead of deleting package-managed files.

### 7.2 Root & Non-Root Invocation
- When invoked **unprivileged** (regular desktop user), `asusfanctl install` downloads and SHA-256-verifies the release tarball unprivileged first (or stages local `target/release` payload), then escalates with `sudo` for the system-wide install step.
- When invoked **directly as `root`** (even without `SUDO_USER` / `TARGET_USER`), `asusfanctl install` **succeeds** — user-specific legacy cleanup and `kbuildsycoca` refresh are simply skipped when no non-root user is resolved.

### 7.3 Group Creation & System Installation Steps
1. Verify payload directory (`REQUIRED_PAYLOAD_FILES`).
2. Validate no conflicts with `<root_prefix>/usr/bin/asusfanctl`.
3. When `root_is_empty`, ensure the `asusfan` system group exists (`groupadd -r asusfan`, idempotent if group already exists; log a clear warning rather than failing if `groupadd` is unavailable).
4. Detect existing admin groups (`sudo`, `wheel`) via libc `getgrnam_r` (with pure testable fallback/abstraction for `ASUS_FAN_TEST_ROOT`), render sudoers (19 commands for admin groups or single fallback invoking user; 18 commands for `%asusfan`), validate with `visudo -cf`, and atomically install `/etc/sudoers.d/asusfanctl` (`0440`).
5. Stop `asus-fan-watch.service` (arming `WatchRestartGuard`) and `asus-fan-watcher.service` if updating or active.
6. Atomically install:
   - `/opt/asus-fan-ctl/bin/asusfanctl` (`0755`) + symlink `/usr/local/bin/asusfanctl`
   - `/opt/asus-fan-ctl/bin/asusfangui` (`0755`) + symlink `/usr/local/bin/asusfangui`
   - `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` (`0644`) + symlinks in `/etc/systemd/system/`
   - `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png` (`0644`)
   - `/usr/local/share/applications/asusfangui.desktop` (`0644`, rendered with `Exec=/usr/local/bin/asusfangui` and `Icon=asusfangui`)
7. Clean legacy v1/v2/v3–v9 system files and archive legacy v1 `.env`/`mode` files to `/var/lib/asus-fan-ctl/legacy-v1-backup/` (preserving existing JSON state in `/var/lib/asus-fan-ctl/`).
8. Refresh system caches: `desktop-file-validate`, `update-desktop-database /usr/local/share/applications`, `touch -c /usr/local/share/icons/hicolor`, `gtk-update-icon-cache -f -t /usr/local/share/icons/hicolor`.
9. Reload and activate systemd units (`daemon-reload`, `enable` boot/wake/watch, `restart` boot, `start` watch) when `root_is_empty`.

### 7.4 Legacy Per-User Upgrade Migration (Best-Effort)
When a non-root invoking user (`SUDO_USER` / `TARGET_USER`) is resolved and their home directory exists:
- Using the privilege-dropped helper (`uid`/`gid` + `libc::setgroups(0, null)`), remove legacy per-user binaries, desktop entries, and icons (`~/.local/bin/{asusfangui,asus-fan-switcher,rog-fan-switcher}`, `~/.local/share/applications/{asusfangui,asus-fan-switcher,rog-fan-switcher}.desktop`, `~/.local/share/icons/hicolor/128x128/apps/{asusfangui,asus-fan-switcher,asus-rog}.png`) **without touching `~/.config/asusfangui/`** (per-user theme, polling interval, and tray preferences are preserved).
- Delete `~/.local/bin/asusfangui` immediately during `install` (including `--from-updater`) without leaving compatibility symlinks. Users upgrading once from `v0.9.0` to `v0.10.0` via in-app `[Update Now]` must relaunch the app once manually from their application menu or `/usr/local/bin/asusfangui`; document this one-time manual relaunch in `README.md` and `CHANGELOG.md` (subsequent `v0.10.0+` updates relaunch automatically via `/usr/local/bin/asusfangui`).
- If `~/.config/autostart/asusfangui.desktop` exists and references `.local/bin/asusfangui`, atomically rewrite it (privilege-dropped) so `Exec=/usr/local/bin/asusfangui --minimized` and `Icon=asusfangui` (preserving symlink safety checks).
- Refresh the invoking user's desktop/icon caches and KDE `kbuildsycoca6`/`kbuildsycoca5 --noincremental` (best-effort, gated on `root_is_empty`).

### 7.5 System-Wide `asusfanctl uninstall`
- Refuses if `<root_prefix>/usr/bin/asusfanctl` exists (system package conflict guard).
- Stops watcher services, restores **Factory Default** curves (when `root_is_empty` and `factory_default.json` exists), disables/removes all current & legacy systemd units and `*.wants` symlinks.
- If a non-root user is resolved, cleans that user's legacy `~/.local/` files, `~/.config/asusfangui/`, and `~/.config/autostart/asusfangui.desktop` via the privilege-dropped helper before deleting `/opt/asus-fan-ctl/`.
- Removes `/usr/local/bin/{asusfanctl,asusfangui,...}`, `/usr/local/share/applications/asusfangui.desktop`, `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png`, legacy desktop entries under `/usr/share/applications/` and `/usr/local/share/applications/`, `/etc/sudoers.d/{asusfanctl,asus-fan-ctl,rog-fan-ctl,rog-fan-switcher}`, `/opt/asus-fan-ctl/`, and `/var/lib/asus-fan-ctl/`.
- Refreshes system desktop and hicolor icon caches (`/usr/share/applications`, `/usr/local/share/applications`, `/usr/local/share/icons/hicolor`).

*(Note: `internal-write-user-file` and `internal-remove-user-artifacts` remain available in `asusfanctl` as hidden helpers so privilege-dropped cleanup and legacy autostart rewrite never write as root into user home directories. The `asusfan` group is intentionally left in place on uninstall to avoid surprising admins who may have user memberships configured, or can be removed manually via `groupdel asusfan`.)*

---

## 8. Debian (`.deb`) & RPM (`.rpm`) Packaging Details

### 8.1 Checked-In Packaging Metadata
No tracked file uses a `.sh` or `.py` extension so `test -z "$(git ls-files '*.sh' '*.py')"` continues to pass without exceptions.

- `packaging/deb/control.in` — Metadata template (`Package: asus-fan-setting`, `Version: @VERSION@`, `Architecture: amd64`, `Section: utils`, `Priority: optional`, `Maintainer: ...`, `Homepage: https://github.com/mriza/asus-fan-setting`, runtime `Depends:` including `sudo`, `systemd`, and shared library deps resolved cleanly for `ubuntu-22.04` / Debian via `dpkg-shlibdeps` or explicit minimal runtime deps for `asusfangui`).
- `packaging/deb/preinst` — POSIX `#!/bin/sh` maintainer script (no `.sh` extension) enforcing the manual-install conflict guard on fresh install.
- `packaging/deb/postinst` — POSIX `#!/bin/sh` maintainer script (no `.sh` extension).
- `packaging/deb/prerm` — POSIX `#!/bin/sh` maintainer script.
- `packaging/deb/postrm` — POSIX `#!/bin/sh` maintainer script.
- `packaging/deb/sudoers` — Exact `%sudo` + `%asusfan` 18-command `/usr/bin/asusfanctl` rule (`0440`).
- `packaging/rpm/asus-fan-setting.spec` — RPM spec with `AutoReq: yes`, `Requires: sudo, systemd`, parameterized `%define app_version` (passed via `rpmbuild --define`), `%attr(0440,root,root) /etc/sudoers.d/asusfanctl` **without** `%config(noreplace)` so future allowlist additions always apply on upgrade, and `%pre`/`%post`/`%preun`/`%postun` scriptlets.
- `packaging/rpm/sudoers` — Exact `%wheel` + `%asusfan` 18-command `/usr/bin/asusfanctl` rule (`0440`).

### 8.2 Systemd Unit Single Source of Truth
During `.deb` and `.rpm` staging, systemd units are generated directly from `systemd/asus-fan-{boot,wake,watch}.service` by replacing `ExecStart=/usr/local/bin/asusfanctl` with `ExecStart=/usr/bin/asusfanctl`, avoiding duplicated unit files in git.

### 8.3 Maintainer Script Lifecycle

| Hook | Behavior |
|---|---|
| Pre-Install (`preinst install`, RPM `%pre` with `$1 -eq 1`) | On fresh install only, refuse with a clear stderr message and non-zero exit if `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, or `/usr/local/bin/asus-fan-ctl` exists. Instruct the user to back up `/var/lib/asus-fan-ctl` if they want to keep saved profiles or the battery charge limit, and remove the manual install via `sudo /usr/local/bin/asusfanctl uninstall` before installing the `.deb`/`.rpm`. Document in `README.md` that users who previously ran a per-user `v0.3`–`v0.9` install should remove any leftover `~/.local/` files if `uninstall` was not run from their desktop user session. |
| Install / Upgrade (`postinst configure`, RPM `%post`) | Create `asusfan` system group (`getent group asusfan >/dev/null \|\| groupadd -r asusfan \|\| true`). If `[ -d /run/systemd/system ]`, run `systemctl daemon-reload`, `systemctl enable asus-fan-boot.service asus-fan-wake.service asus-fan-watch.service`, `systemctl restart asus-fan-boot.service \|\| true`, and `systemctl restart asus-fan-watch.service \|\| true` (on upgrade, restarts watcher cleanly). Refresh `/usr/share/applications` (`update-desktop-database`) and `/usr/share/icons/hicolor` (`touch -c` + `gtk-update-icon-cache -f -t`) best-effort. |
| Pre-Remove (`prerm`, RPM `%preun`) | **Debian upgrade** (`prerm upgrade`): stop `asus-fan-watch.service \|\| true` when systemd is running (`dpkg` runs old `prerm` before new `postinst`).<br>**RPM upgrade** (`%preun` with `$1 -ge 1`): **do not** stop `asus-fan-watch.service` in `%preun`, because RPM runs new `%post` *before* old `%preun` — stopping in `%preun` would leave the watcher stopped after every upgrade.<br>**Full remove** (`prerm remove` / RPM `$1 -eq 0`): stop and disable all 3 services when systemd is running; if `/var/lib/asus-fan-ctl/factory_default.json` exists, run `/usr/bin/asusfanctl reset \|\| true` to restore factory curves. |
| Post-Remove (`postrm`, RPM `%postun`) | Run `systemctl daemon-reload \|\| true` (if systemd running), refresh `/usr/share/applications` and `/usr/share/icons/hicolor` caches best-effort. **On Debian `purge` only**: `rm -rf /var/lib/asus-fan-ctl`. RPM does not delete `/var/lib/asus-fan-ctl` on upgrade or remove. |

*(Both `.deb` and `.rpm` scripts must check `command -v` before invoking optional cache tools so minimal container installs/removals succeed cleanly.)*

### 8.4 Desktop Entry for System-Wide Installs
`desktop/asusfangui.desktop.in` remains unchanged (`Exec=__EXEC__`, `Icon=__ICON__`), rendered to:
- `.deb` / `.rpm`: `Exec=/usr/bin/asusfangui`, `Icon=asusfangui`
- `.tar.gz` / `asusfanctl install`: `Exec=/usr/local/bin/asusfangui`, `Icon=asusfangui`

Using the icon theme name `asusfangui` works reliably across KDE Plasma, GNOME, and XFCE for system-wide hicolor theme lookups (matching `hicolor/128x128/apps/asusfangui.png`).

---

## 9. CI, Release Workflows & Documentation

### 9.1 `.github/workflows/ci.yml`
In addition to existing formatting, clippy, tests, property checker, mutation tests, release build, `ldd` check, and zero-`.sh`/`.py` check:
- Install `rpm` (providing `rpmbuild`) on `ubuntu-22.04` (note `dpkg-deb` is preinstalled).
- Validate `packaging/deb/sudoers` and `packaging/rpm/sudoers` with `visudo -cf`.
- Stage and build `asus-fan-setting_<version>_amd64.deb` and `asus-fan-setting-<version>-1.x86_64.rpm` using the release binaries.
- Verify package contents and metadata: `dpkg-deb --info`, `dpkg-deb --contents`, `rpm -qp --requires`, `rpm -qpl`, and `rpm -qp --scripts`.
- Verify `.tar.gz` staging contains zero `.sh`/`.py` files and all required payload files.

### 9.2 `.github/workflows/release.yml`
- Verify tag matches `[workspace.package].version` (`v0.10.0`).
- Install `rpm` alongside existing GPUI build dependencies.
- Build and verify all **5 release assets**:
  1. `asus-fan-setting_<version>_amd64.deb`
  2. `asus-fan-setting-<version>-1.x86_64.rpm`
  3. `asus-fan-setting-<tag>-linux-x86_64.tar.gz`
  4. `asusfanctl-linux-x86_64`
  5. `SHA256SUMS.txt` (SHA-256 digests for all 4 downloadable artifacts above)
- Publish all 5 assets via `softprops/action-gh-release@v2`.

### 9.3 `README.md` TL;DR & Documentation Refresh
Reorganize `README.md` so the **TL;DR — Quick Install & Update** section appears immediately after the intro paragraph and hero screenshot:
- **Debian / Ubuntu (`.deb`):** `curl` / download + `sudo apt install ./asus-fan-setting_<ver>_amd64.deb`
- **Fedora / RHEL / openSUSE (`.rpm`):** `sudo dnf install ./asus-fan-setting-<ver>-1.x86_64.rpm` (and `zypper` note)
- **Manual / Other Distros (`.tar.gz`):** download tarball or standalone `asusfanctl-linux-x86_64` + `./asusfanctl-linux-x86_64 install` (with SHA-256 verification)
- 1-line tip for non-admin users: `sudo usermod -aG asusfan <username>` (log out/in to apply)
- 1-line note explaining why `.flatpak` is not shipped (unprivileged sandbox cannot write `hwmon` or manage root systemd units).
- Follow with Screenshots, Key Features, Baseline Fan Curves, Detailed File Layout, Upgrade/Migration (including `v0.9.0` per-user → `v0.10.0` system-wide), and Uninstall instructions.
- Refresh `SECURITY.md` (document `%sudo`/`%wheel` + `%asusfan` split and 18 vs 19 command allowlists), `CONTRIBUTING.md` (document `packaging/` layout and local `.deb`/`.rpm` verification), and `CHANGELOG.md` (`v0.10.0` entry).

---

## 10. What Is Left to the Builder

- Exact internal helper names and module decomposition inside `crates/asus-fan-core/src/installer.rs`, `crates/asusfangui/src/backend.rs`, and `crates/asus-fan-core/tests/packaging_tests.rs`.
- Whether to compute `.deb` `Depends:` via `dpkg-shlibdeps` (preferred if straightforward on `ubuntu-22.04`) or pinned Debian/Ubuntu runtime library package names verified in CI.
- Exact staging shell steps inside `.github/workflows/ci.yml` and `.github/workflows/release.yml` (meeting the asset names, zero-`.sh`/`.py` guard, `visudo -cf`, and inspection checks above).
- Exact wording and formatting polish in `README.md`, `SECURITY.md`, `CONTRIBUTING.md`, and `CHANGELOG.md`.
