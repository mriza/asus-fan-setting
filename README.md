# asus-fan-setting

Universal dynamic `hwmon` fan curve controller and live CPU/GPU telemetry utility for **ASUS laptops on Linux** (`asus-nb-wmi` / `asus_custom_fan_curve` — ZenBook, VivoBook, TUF, ProArt, and ROG), built in **Rust** as a pure-Rust dual-binary workspace (`asusfanctl` headless CLI/daemon/installer + `asusfangui` 0%-GPU tray host with on-demand **GPUI** desktop app), systemd persistence, native `.deb`/`.rpm` packages plus verified `.tar.gz` self-updates, and `100x` formal property verification.

![ASUS Fan Curve Switcher GUI](assets/screenshot.png)

## TL;DR — Quick Install & Update

Download and verify the `v0.10.0` release assets for your distro (`x86_64`, `glibc 2.35+`):

**Debian / Ubuntu (`.deb`):**
```sh
TAG=v0.10.0 VER=0.10.0
BASE="https://github.com/mriza/asus-fan-setting/releases/download/${TAG}"
curl -fLO "${BASE}/SHA256SUMS.txt" && curl -fLO "${BASE}/asus-fan-setting_${VER}_amd64.deb"
sha256sum -c --ignore-missing SHA256SUMS.txt
sudo apt install "./asus-fan-setting_${VER}_amd64.deb"
```

**Fedora / RHEL / openSUSE (`.rpm`):**
```sh
TAG=v0.10.0 VER=0.10.0
BASE="https://github.com/mriza/asus-fan-setting/releases/download/${TAG}"
curl -fLO "${BASE}/SHA256SUMS.txt" && curl -fLO "${BASE}/asus-fan-setting-${VER}-1.x86_64.rpm"
sha256sum -c --ignore-missing SHA256SUMS.txt
sudo dnf install "./asus-fan-setting-${VER}-1.x86_64.rpm"
```
*(On openSUSE, replace `sudo dnf install` with `sudo zypper install`.)*

**Manual / Other Distros (`.tar.gz` / standalone `asusfanctl-linux-x86_64`):**
```sh
TAG=v0.10.0
BASE="https://github.com/mriza/asus-fan-setting/releases/download/${TAG}"
curl -fLO "${BASE}/SHA256SUMS.txt" && curl -fLO "${BASE}/asusfanctl-linux-x86_64"
sha256sum -c --ignore-missing SHA256SUMS.txt
chmod 0755 asusfanctl-linux-x86_64
./asusfanctl-linux-x86_64 install --version "${TAG}"
```

Non-admin desktop users can monitor temperatures and RPMs in read-only mode; grant fan/battery control with `sudo usermod -aG asusfan <username>` (log out and back in to apply).

Flatpak is not shipped because its unprivileged sandbox cannot write `/sys/class/hwmon`, manage root systemd units, or elevate via `sudo`.

## Screenshots

| Manual Profile Dropdown | Settings — General & Polling |
|---|---|
| ![Manual Profile Dropdown](assets/screenshot-manual-dropdown.png) | ![Settings General & Polling](assets/screenshot-settings-general.png) |

| Settings — Curve Preview | Settings — Custom Curve Editor |
|---|---|
| ![Settings Curve Preview](assets/screenshot-settings-curves-preview.png) | ![Settings Custom Curve Editor](assets/screenshot-settings-curves-editor.png) |

| Event Logs Window | Check for Updates Modal |
|---|---|
| ![Event Logs Window](assets/screenshot-logs.png) | ![Check for Updates Modal](assets/screenshot-check-update.png) |

| System Tray Indicator (KDE Plasma) |
|---|
| ![System Tray Indicator](assets/screenshot-system-tray.png) |

## Key Features

1. **Universal dynamic `hwmon` & multi-fan detection** — locates `/sys/class/hwmon/hwmon*` with `name=asus_custom_fan_curve` on every run (never persisted statically), supports **1-, 2-, and 3-fan laptops** (`pwm1`, `pwm2`, `pwm3`, ...), discovers companion `name=asus` RPM sensors dynamically, and detects temperature scale (`°C` vs `m°C`).
2. **6 Fan Curve Profiles (per detected channel):**
   - **Factory Default** — captured verbatim from `hwmon` during initial Setup (`factory_default.json`, preserved across `reset` and upgrades).
   - **Quiet** — low-noise profile for light tasks and battery use (`30°C→0%` up to `92°C→90%`).
   - **Balanced** — progressive cool curve tuned to avoid noisy CPU boost spikes (`30°C→20%` up to `85°C→100%`).
   - **Performance** — early, aggressive cooling for sustained heavy workloads (`30°C→30%` up to `82°C→100%`).
   - **User 1** & **User 2** — editable custom profiles seeded from `Balanced` and `Performance`, strictly validated against the laptop's interpolated **Factory Default** floor (never silently lowered below factory).
   - `Balanced` and `Performance` automatically lift any point where the laptop's captured factory curve is higher (*auto-lift safety floor*).
3. **Compact 3-Mode UI (`asusfangui`) & 7 User Modes (`asusfanctl`):**
   - **Factory Default** (`factory`) — restores the factory curves (`pwm*_enable = 2`).
   - **Auto** (`auto`) — follows the system Power Mode (*strictly read-only*): KDE **Power Save** (`power-saver`/`quiet`) → `quiet`, `balanced` → `balanced`, `performance` → `performance`.
   - **Manual** (`quiet`, `balanced`, `performance`, `user1`, `user2`) — selects a fixed fan curve profile from the dropdown without changing or forcing the system Power Mode.
4. **Live CPU & GPU Telemetry, Settings & Logs Windows (`asusfangui`):**
   - Main window (`500×440`) reads CPU temperature (`k10temp`/`coretemp`/`acpitz`), iGPU temperature (`amdgpu`/`i915`/`xe`), and all detected fan RPM sensors directly from sysfs. Checks NVIDIA dGPU PCI `runtime_status` before querying `nvidia-smi` — displays `Sleeping` when `suspended` on battery so it never wakes the discrete GPU.
   - Single-instance **Settings** window (`660×600`) provides an **Appearance** picker (`Follow System`, `Light`, `Dark`) using ASUS Corporate Blue (`#00539B`) brand assets (`assets/asus-icon.png` squircle icon and `assets/asus-logotype.png` wordmark) with live OS `WindowAppearance` updates across all windows and the 2D curve canvas, **General** polling interval configuration (default **2 s**, presets `1`, `2`, `3`, `5`, `10` s, clamped `1..=30` s, live reload without restart, saved to `~/.config/asusfangui/settings.json`), a **System Tray & Startup** card (2 toggles: minimize to tray on close, and start minimized on login via XDG autostart writing `~/.config/autostart/asusfangui.desktop` with `--minimized`), a read-only **Background Watcher Service** status badge (`asus-fan-watch.service`: `Active`/`Inactive`/`Failed`/`Unknown`), and a **Fan Curves** tab featuring an interactive 2D vector curve canvas (drag points directly, clamped against the shaded forbidden Factory Default floor) plus a 1-row precision fine-tune bar and validated JSON **Import…** / **Export…** for `User 1` and `User 2` (imports stay draft-only until you click **Save**).
   - The **Battery Charge Limit** card in **Settings → General** provides a 40–100% slider and explicit **Apply** button. It detects Linux battery devices that expose `charge_control_end_threshold`, saves the selected limit in `/var/lib/asus-fan-ctl/battery_charge_limit`, and reapplies it on boot and wake; 100% disables the limit. The control is unavailable when no compatible threshold attribute exists.
   - Single-instance **Logs** window (`640×480`) displays the bounded persistent backend event log (`events.log`, newest first, up to **300** entries) with local timestamps, level/source filtering, **Copy**, and **Clear** (with in-window confirmation).
5. **KDE & GNOME System Tray Indicator, 0%-GPU Split-Process Architecture, Single-Instance & `--minimized` (`asusfangui`):**
   - `asusfangui` starts by default (and with `--minimized`) as a lightweight **0%-GPU Host/Tray process** (`host.rs`) with zero GPUI/Vulkan/Wayland initialization, owning D-Bus **single-instance** registration (`io.github.mriza.AsusFanSwitcher`), native **StatusNotifierItem** (`org.kde.StatusNotifierItem`) + **DBusMenu** (`com.canonical.dbusmenu`) powered by `zbus 5` (`async-io`), `futures-lite`, and `png` (zero new native C libraries), lightweight sysfs telemetry, and direct tray quick-mode switching.
   - When a window is opened (startup without `--minimized`, tray click, or second-instance activation), Host spawns `asusfangui --ui-window=<main|settings|logs|updates>` on demand over bounded **`16 KiB`** newline-delimited JSON stdio IPC (`ipc.rs`). Closing all windows while `minimize_to_tray` is enabled and a tray host is connected exits the `--ui-window` GPUI child cleanly—releasing 100% of GPU/VRAM/UI heap back to the OS while the tray host stays resident.
   - Supports `--minimized` for login autostart (waits briefly for a `StatusNotifierWatcher` and falls back to opening `--ui-window=main` if no tray host exists) and uses a 10-second `WatcherLost` grace timer so an invisible orphan process can never be stranded. Closing the UI child with `!minimize_to_tray` or no tray host exits the Host cleanly too.
6. **Multi-User Persistence, Event Log, Read-Only Mode & Hardened Privilege Separation:**
   - `asus-fan-boot.service` (reapplies on boot/reboot via `asusfanctl sync --source boot`)
   - `asus-fan-wake.service` (reapplies on resume from suspend/hibernate via `asusfanctl sync --source wake`)
   - `asus-fan-watch.service` (monitors D-Bus `PowerProfiles` signals + sysfs `platform-profile` & per-channel `pwm*_enable` drift with a `500 ms` debounce, logging deduplicated errors per failure episode)
   - Bounded JSONL backend event log (`/var/lib/asus-fan-ctl/events.log`, capped at `300` entries under dedicated `.events.lock`, with UTF-8 self-healing on read/append) recording state changes and errors without logging periodic telemetry polls or failing fan operations.
   - `asusfanctl` links zero GUI, graphics, or OpenSSL libraries (`rustls` + `libc` only) and enforces wildcard-free `/etc/sudoers.d/asusfanctl` rules: **18** commands (no `self-update`, no `--state-dir`, no `install`/`uninstall`/`internal-*`) for `.deb`/`.rpm` installs and the `%asusfan` group, and **19** commands (adding `self-update`) only for manual `.tar.gz` admin groups (`%sudo`/`%wheel`, or the validated invoking user when neither group exists).
   - Users outside `sudo`, `wheel`, and `asusfan` (with `uid != 0`) automatically enter **read-only mode** with live telemetry visible, write controls disabled, and a guidance banner referencing `sudo usermod -aG asusfan <username>`.
7. **Install-Origin-Aware Updates (`Tools → Check for Updates…`):**
   - Checks GitHub Releases via HTTPS (`rustls`) with strict host/redirect validation (`github.com` / `*.githubusercontent.com`) and verifies the release tarball (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`) against `SHA256SUMS.txt` before extracting.
   - On **manual `.tar.gz` installs**, `[Update Now]` runs `sudo -n /usr/local/bin/asusfanctl self-update` while Host remains alive, sending `PrepareForUpdate` over IPC only after `status == "updated"` so Host releases its tray D-Bus name cleanly and relaunches the new `asusfangui`. Because `self-update` executes the extracted `asusfanctl` binary from `/tmp`, `/tmp` must not be mounted `noexec`.
   - On **system package installs (`.deb`/`.rpm`)**, `[Update Now]` is hidden and the modal shows package-manager upgrade instructions (`apt`, `dnf`, or `zypper`); `asusfanctl self-update` also refuses to run when invoked from `/usr/bin/asusfanctl`.

## Baseline Fan Curves (Reference Hardware: Zephyrus G14 `GA401IV`)

| Point | `Quiet` (Temp → CPU / GPU / Mid) | `Balanced` (Temp → CPU / GPU / Mid) | `Performance` (Temp → CPU / GPU / Mid) |
|---|---|---|---|
| 1 | 30°C → 0% / 0% / 0% | 30°C → 20% / 20% / 18% | 30°C → 30% / 30% / 28% |
| 2 | 45°C → 12% / 12% / 10% | 45°C → 28% / 28% / 26% | 45°C → 42% / 42% / 40% |
| 3 | 55°C → 22% / 22% / 20% | 52°C → 38% / 38% / 36% | 52°C → 55% / 58% / 54% |
| 4 | 62°C → 32% / 34% / 30% | 58°C → 50% / 52% / 48% | 58°C → 68% / 70% / 66% |
| 5 | 70°C → 45% / 48% / 42% | 64°C → 65% / 68% / 62% | 65°C → 80% / 82% / 78% |
| 6 | 78°C → 60% / 62% / 56% | 70°C → 78% / 80% / 76% | 72°C → 90% / 92% / 88% |
| 7 | 85°C → 75% / 78% / 72% | 78°C → 90% / 92% / 88% | 78°C → 96% / 98% / 95% |
| 8 | 92°C → 90% / 90% / 88% | 85°C → 100% / 100% / 100% | 82°C → 100% / 100% / 100% |

*Note: On any ASUS model whose factory curve exceeds a baseline point, `setup` automatically lifts the custom curve upward to guarantee equal or cooler operation.*

## Release Assets, File Layout, Upgrades & Uninstall

Release binaries are built on `ubuntu-22.04` (`glibc 2.35+`) for `x86_64` Linux and distributed as **5 GitHub Release assets** (zero `.sh` or `.py` files inside the repository or release tarball):

- `asus-fan-setting_0.10.0_amd64.deb` — native Debian/Ubuntu package (`%sudo` + `%asusfan`, 18-command sudoers)
- `asus-fan-setting-0.10.0-1.x86_64.rpm` — native Fedora/RHEL/openSUSE package (`%wheel` + `%asusfan`, 18-command sudoers)
- `asus-fan-setting-v0.10.0-linux-x86_64.tar.gz` — prebuilt binaries (`asusfanctl`, `asusfangui`), systemd units, desktop template, and icon
- `asusfanctl-linux-x86_64` — standalone headless `asusfanctl` binary for direct `install` and `uninstall`
- `SHA256SUMS.txt` — SHA-256 digests covering the `.deb`, `.rpm`, `.tar.gz`, and `asusfanctl-linux-x86_64`

### Detailed File Layout

| Component | `.deb` / `.rpm` (System Package) | `.tar.gz` (Manual Install) |
|---|---|---|
| Headless CLI & daemon | `/usr/bin/asusfanctl` | `/opt/asus-fan-ctl/bin/asusfanctl` (symlinked at `/usr/local/bin/asusfanctl`) |
| Desktop GUI & tray host | `/usr/bin/asusfangui` | `/opt/asus-fan-ctl/bin/asusfangui` (symlinked at `/usr/local/bin/asusfangui`) |
| Systemd units (`boot`, `wake`, `watch`) | `/usr/lib/systemd/system/asus-fan-*.service` | `/opt/asus-fan-ctl/systemd/asus-fan-*.service` (symlinked in `/etc/systemd/system/`) |
| Desktop launcher | `/usr/share/applications/asusfangui.desktop` (`Exec=/usr/bin/asusfangui`, `Icon=asusfangui`) | `/usr/local/share/applications/asusfangui.desktop` (`Exec=/usr/local/bin/asusfangui`, `Icon=asusfangui`) |
| Application icon | `/usr/share/icons/hicolor/128x128/apps/asusfangui.png` | `/usr/local/share/icons/hicolor/128x128/apps/asusfangui.png` |
| Sudoers policy (`0440`) | `/etc/sudoers.d/asusfanctl` (`%sudo` or `%wheel` + `%asusfan`, **18** commands, no `self-update`) | `/etc/sudoers.d/asusfanctl` (`%sudo`/`%wheel` with **19** commands incl. `self-update`; `%asusfan` with **18** commands) |
| Shared state (all modes) | `/var/lib/asus-fan-ctl/` (`config.json`, `profiles.json`, `factory_default.json`, `battery_charge_limit`, `events.log`, `.events.lock`) | Same |
| Per-user preferences | `~/.config/asusfangui/settings.json` and optional `~/.config/autostart/asusfangui.desktop` (`--minimized`) | Same |

### Installing from Local Source (`.tar.gz` Layout)

Run `asusfanctl install` from your **regular desktop user session** (never via `su -`). When run unprivileged, it stages your local build or downloads and SHA-256-verifies the release tarball as your regular user, then escalates with `sudo` only for the privileged install step (running directly with `sudo` still works too).

```sh
cargo build --release --workspace
./target/release/asusfanctl install
```

### Updating & Migrating

- **Switching from manual `.tar.gz` to `.deb` or `.rpm`:** The package pre-install guard (`preinst` / `%pre`) refuses to install if `/opt/asus-fan-ctl`, `/usr/local/bin/asusfanctl`, or `/usr/local/bin/asus-fan-ctl` exists.
  1. If you want to keep saved fan profiles or your battery charge limit, back up `/var/lib/asus-fan-ctl` first (for example: `sudo cp -a /var/lib/asus-fan-ctl /tmp/asus-fan-ctl-backup`).
  2. Remove the manual installation: `sudo /usr/local/bin/asusfanctl uninstall` (or run `asusfanctl uninstall` from your desktop user session).
  3. If `uninstall` was not run from your desktop user session, remove any leftover per-user files under `~/.local/bin/asusfangui`, `~/.local/share/applications/asusfangui.desktop`, and `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png`.
  4. If you backed up `/var/lib/asus-fan-ctl`, restore it **before** installing the `.deb` or `.rpm` (`preinst`/`%pre` does not block on it); then install the package. If you restore it afterward, run `sudo systemctl restart asus-fan-boot.service asus-fan-watch.service`.
  *(The reverse direction is also guarded: `asusfanctl install` and `asusfanctl uninstall` refuse to run when `/usr/bin/asusfanctl` exists.)*
- **Upgrading `v0.9.0 → v0.10.0` via in-app `[Update Now]` (manual `.tar.gz`):** `v0.10.0` moves `asusfangui` system-wide to `/usr/local/bin/asusfangui` and removes `~/.local/bin/asusfangui` immediately **without leaving a compatibility symlink**. Because the old `v0.9.0` process tries to relaunch `~/.local/bin/asusfangui`, relaunch the app **once manually** from your application menu or `/usr/local/bin/asusfangui` after the update finishes. Subsequent `v0.10.0+` in-app updates relaunch automatically. Your `/var/lib/asus-fan-ctl/` JSON state and `~/.config/asusfangui/settings.json` are preserved, and `~/.config/autostart/asusfangui.desktop` (if present) is rewritten to `/usr/local/bin/asusfangui --minimized` with `Icon=asusfangui`.
- **Upgrading `.deb` / `.rpm` installs:** Use your package manager (`sudo apt install ./asus-fan-setting_<ver>_amd64.deb`, `sudo dnf upgrade ./asus-fan-setting-<ver>-1.x86_64.rpm`, or `sudo zypper install ./asus-fan-setting-<ver>-1.x86_64.rpm`). Existing `/var/lib/asus-fan-ctl/` state and `~/.config/asusfangui/settings.json` are preserved. RPM upgrades keep `asus-fan-watch.service` running across the transaction.
- **Upgrading from Python v1/v2 or legacy `v0.3–v0.7` installs:** `asusfanctl install` stops `asus-fan-watch.service`, removes legacy binaries, unit files, `/opt/asus-fan-ctl/uninstall.sh`, old `/usr/local/bin/asus-fan-*` and `rog-fan-switcher` symlinks, and `/etc/sudoers.d/asus-fan-ctl`, while preserving `/var/lib/asus-fan-ctl/`. For legacy v1 upgrades, it archives old `.env` / `mode` files to `/var/lib/asus-fan-ctl/legacy-v1-backup/` and prompts you to run **Setup** once via `asusfangui` or `sudo asusfanctl setup`.

### Uninstall

- **Debian / Ubuntu (`.deb`):**
  - Keep saved state (`/var/lib/asus-fan-ctl`): `sudo apt remove asus-fan-setting`
  - Remove saved state as well: `sudo apt purge asus-fan-setting`
- **Fedora / RHEL / openSUSE (`.rpm`):**
  - `sudo dnf remove asus-fan-setting` (or `sudo zypper remove asus-fan-setting`). RPM removal stops/disables the systemd units, restores Factory Default curves when `factory_default.json` exists, and preserves `/var/lib/asus-fan-ctl`.
- **Manual `.tar.gz` install:**
  ```sh
  asusfanctl uninstall
  ```
  Self-elevates via `sudo` (running `sudo asusfanctl uninstall` directly also works), stops active watcher services, restores **Factory Default** fan curves, drops privileges to clean per-user artifacts (including `~/.config/asusfangui/` and `~/.config/autostart/asusfangui.desktop`), removes `asus-fan-setting`'s binaries, desktop/icon files, and unit symlinks inside `/usr/local/bin/`, `/usr/local/share/`, and `/etc/systemd/system/` (leaving those shared directories intact), and removes `/opt/asus-fan-ctl/`, `/etc/sudoers.d/asusfanctl`, and `/var/lib/asus-fan-ctl/`.

## CLI & GUI Usage

```text
# Launch the 0%-GPU tray host (from /usr/bin/asusfangui on .deb/.rpm, or /usr/local/bin/asusfangui on .tar.gz)
asusfangui
asusfangui --minimized

# Or launch a specific GPUI child window directly:
asusfangui --ui-window=main

# Or control via headless CLI:
asusfanctl status --with-curves
asusfanctl logs --limit 200            # Read recent backend events (newest first, JSON)
./asusfanctl-linux-x86_64 install       # Manual install (download unprivileged, verify, elevate with sudo)
asusfanctl uninstall                    # Manual uninstall (refuses on .deb/.rpm installs)
sudo asusfanctl setup
sudo asusfanctl set-mode auto          # Follow Power Mode (KDE Power Save -> Quiet)
sudo asusfanctl set-mode balanced      # Lock Balanced curve
sudo asusfanctl set-mode performance   # Lock Performance curve (system Power Mode stays untouched)
sudo asusfanctl set-mode user1         # Lock custom User 1 curve
sudo asusfanctl save-profile user1 < profile.json   # Validate (>= factory floor) and save User 1
sudo asusfanctl battery-limit-status   # Read battery charge-limit support and current/saved threshold (JSON)
echo 80 | sudo asusfanctl set-battery-limit # Apply and persist an 80% stop threshold (40..100; 100 disables)
sudo asusfanctl clear-logs             # Clear /var/lib/asus-fan-ctl/events.log (authorized sudoers entry)
sudo asusfanctl sync --source cli     # Reapply current mode and log source label
sudo asusfanctl check-update           # Query GitHub Releases for a newer version
sudo asusfanctl self-update            # Manual .tar.gz installs only (refused on .deb/.rpm)
sudo asusfanctl reset                  # Restore Factory Default & remove active custom config
```

## Building & Verification from Source

```sh
# Formatting & lints
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# Run unit & integration tests
cargo test --workspace

# Run 100x explicit-state exhaustive BFS property checker (6 properties)
cargo run --quiet -p asus-fan-core --example check_properties

# Run 100x mutation verification (must report killed=13, survived=0 and update verify/ledger.tsv)
cargo run --quiet -p asus-fan-core --example mutate

# Build release binaries & verify headless CLI linkage (zero GPU/GUI/OpenSSL libs)
cargo build --release --workspace
ldd target/release/asusfanctl

# Verify zero .sh/.py files, zero python3 calls in crates/, and 0%-GPU host isolation
test -z "$(git ls-files '*.sh' '*.py')"
! grep -n "gpui" crates/asusfangui/src/host.rs
! grep -rn "python3" crates/
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for local `.deb`, `.rpm`, maintainer-script (`sh -n`), and `visudo -cf` verification commands.

## Roadmap

- Shipped milestones: Stage 1 (`v0.5.0` interactive curve canvas, draft-only export/import, logs/watcher polish), Stage 2 (`v0.6.2` KDE/GNOME System Tray & 3-button update modal), `v0.7.0` (live `Follow System`/`Light`/`Dark` theming, unified ASUS Corporate Blue `#00539B` brand assets, installer privilege drop, and codebase hardening), `v0.8.10` (0%-GPU split-process tray host + on-demand `--ui-window` GPUI child over bounded `16 KiB` JSON-line IPC, pure-Rust `asusfanctl install` / `uninstall` / tarball `self-update`, and zero `.sh`/`.py` files or `python3`/`bash`/`curl` dependencies), `v0.9.0` (Battery Charge Limit slider with 40–100% Apply-driven sysfs control and boot/wake persistence), and `v0.10.0` (system-wide multi-user installation, native `.deb` and `.rpm` packages alongside `.tar.gz`, `%asusfan` group + read-only mode, `InstallOrigin` guards, and upfront `README.md` TL;DR).

## Documentation & Community

- [CHANGELOG.md](CHANGELOG.md) — release history and upgrade notes
- [SECURITY.md](SECURITY.md) — vulnerability reporting and security architecture
- [CONTRIBUTING.md](CONTRIBUTING.md) — workspace layout, build dependencies, packaging checks, design invariants, and PR checklist
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — community standards (Contributor Covenant v2.1)
- [LICENSE](LICENSE) — MIT License
