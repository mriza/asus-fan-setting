# asus-fan-setting

Universal dynamic `hwmon` fan curve controller and live CPU/GPU telemetry utility for **ASUS laptops on Linux** (`asus-nb-wmi` / `asus_custom_fan_curve` — ZenBook, VivoBook, TUF, ProArt, and ROG), built in **Rust** as a pure-Rust dual-binary workspace (`asusfanctl` headless CLI/daemon/installer + `asusfangui` 0%-GPU tray host with on-demand **GPUI** desktop app), systemd persistence, verified tarball self-updates, and `100x` formal property verification.

![ASUS Fan Curve Switcher GUI](assets/screenshot.png)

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
6. **Full Persistence, Event Log & Hardened Headless Privilege Separation:**
   - `asus-fan-boot.service` (reapplies on boot/reboot via `/usr/local/bin/asusfanctl sync --source boot`)
   - `asus-fan-wake.service` (reapplies on resume from suspend/hibernate via `/usr/local/bin/asusfanctl sync --source wake`)
   - `asus-fan-watch.service` (monitors D-Bus `PowerProfiles` signals + sysfs `platform-profile` & per-channel `pwm*_enable` drift with a `500 ms` debounce, logging deduplicated errors per failure episode)
   - Bounded JSONL backend event log (`/var/lib/asus-fan-ctl/events.log`, capped at `300` entries under dedicated `.events.lock`, with UTF-8 self-healing on read/append) recording state changes and errors without logging periodic telemetry polls or failing fan operations.
   - `asusfanctl` links zero GUI, graphics, or OpenSSL libraries (`rustls` + `libc` only) and enforces a fixed 19-entry wildcard-free `/etc/sudoers.d/asusfanctl` subcommand allowlist (no `--state-dir` allowed under `sudo`, including `battery-limit-status`, `set-battery-limit`, `save-profile user1`, `save-profile user2`, and `clear-logs`; `install`, `uninstall`, and internal helpers are excluded).
7. **In-App Check for Updates (`Tools → Check for Updates…`):**
   - Checks GitHub Releases via HTTPS (`rustls`) with strict host/redirect validation (`github.com` / `*.githubusercontent.com`), verifies the release tarball (`asus-fan-setting-<tag>-linux-x86_64.tar.gz`) against `SHA256SUMS.txt` before `tar -xzf` extraction, and presents a 3-button modal: **`[Check Update]`**, **`[Update Now]`**, **`[Close]`** (with **`[Check Update]`** disabled and **`[Cancel]`** shown while checking; `[Update Now]` appears only when an update is available).
   - Running **`[Update Now]`** executes `sudo -n /usr/local/bin/asusfanctl self-update` while Host remains alive, sending `PrepareForUpdate` over IPC only after `status == "updated"` so Host releases its tray D-Bus name cleanly and relaunches the new `asusfangui`. Because `self-update` executes the extracted `asusfanctl` binary from `/tmp`, `/tmp` must not be mounted `noexec`.
   - **Upgrading from `v0.7.0 → v0.8.10`:** Perform a one-time manual upgrade via `sudo ./asusfanctl-linux-x86_64 install --version v0.8.10` (because `v0.7.0` looks for the removed `install.sh` asset); automatic **`[Update Now]`** resumes in pure Rust for `v0.8.10 → v0.9.0+`.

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

## Installation, Updates, Layout & Uninstall

Release binaries are built on `ubuntu-22.04` (`glibc 2.35+`) for `x86_64` Linux and distributed as 3 pure-Rust GitHub Release assets (zero `.sh` or `.py` files, and zero `python3`, `bash`, or `curl` dependencies):
- `asus-fan-setting-<tag>-linux-x86_64.tar.gz` — prebuilt binaries (`asusfanctl`, `asusfangui`), systemd units, desktop template, and icon
- `asusfanctl-linux-x86_64` — standalone headless `asusfanctl` binary for direct `install` and `uninstall`
- `SHA256SUMS.txt` — SHA-256 digests covering both the release tarball and `asusfanctl-linux-x86_64`

Run `asusfanctl install` from your **regular desktop user session** (never via `su -`). When run unprivileged, it downloads and SHA-256-verifies the release tarball as your regular user, then escalates with `sudo` only for the privileged install step (running directly with `sudo` still works too). `asusfanctl install` drops privileges via `uid`/`gid` + `setgroups(0, null)` for all user-space writes and desktop/icon cache refreshes in `$HOME` (zero root writes or `chown` calls inside `$HOME`).

### Install Methods (Side-by-Side)

| Option A: Standalone Release Binary (`asusfanctl install`) | Option B: Build & Install from Local Source |
|---|---|
| Download `asusfanctl-linux-x86_64` (and `SHA256SUMS.txt` to verify) from the [latest GitHub Release](https://github.com/mriza/asus-fan-setting/releases/latest), then run `./asusfanctl-linux-x86_64 install` | Build locally with `cargo build --release --workspace` and run `./target/release/asusfanctl install` |
| Downloads and SHA-256-verifies the release tarball unprivileged via pure-Rust HTTPS (`rustls`) before calling `sudo` | Stages your local `target/release/` binaries, systemd units, desktop template, and icon before calling `sudo` |

```text
# Option A: Standalone release binary (download from GitHub Releases, verify, then install)
sha256sum -c --ignore-missing SHA256SUMS.txt
chmod +x asusfanctl-linux-x86_64
./asusfanctl-linux-x86_64 install

# To install a specific release tag (e.g., v0.9.0):
./asusfanctl-linux-x86_64 install --version v0.9.0

# Option B: Build and install from a local git checkout
cargo build --release --workspace
./target/release/asusfanctl install
```

#### One-shot download & install (`v0.9.0`)

Copy-paste this shell snippet to download the standalone `asusfanctl`, verify its SHA-256 digest, and run `asusfanctl install --version v0.9.0` in one step (requires `curl` and `sha256sum`; `/tmp` must not be `noexec`):

```sh
set -eu
TAG=v0.9.0
BASE="https://github.com/mriza/asus-fan-setting/releases/download/${TAG}"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
cd "$TMP"
curl -fL -o SHA256SUMS.txt "${BASE}/SHA256SUMS.txt"
curl -fL -o asusfanctl-linux-x86_64 "${BASE}/asusfanctl-linux-x86_64"
sha256sum -c --ignore-missing SHA256SUMS.txt
chmod 0755 asusfanctl-linux-x86_64
./asusfanctl-linux-x86_64 install --version "${TAG}"
```

This is a documentation snippet rather than a tracked `.sh` file: the repository and every release tarball intentionally ship **zero shell or Python scripts** (`v0.8.0+` security invariant), while `asusfanctl install` itself performs the SHA-256-verified download and installation in pure Rust.

### Installed File Layout (Root vs. User-Space)

- **Root CLI, Daemon & State:**
  - `/opt/asus-fan-ctl/bin/asusfanctl` (`0755`, symlinked at `/usr/local/bin/asusfanctl`)
  - `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` (symlinked in `/etc/systemd/system/`)
  - `/etc/sudoers.d/asusfanctl` (fixed 19-entry wildcard-free subcommand allowlist including `battery-limit-status`, `set-battery-limit`, `save-profile user1`, `save-profile user2`, and `clear-logs`, validated via `visudo`; `--state-dir` is forbidden under `sudo`, and `install`/`uninstall`/internal helpers are excluded)
  - `/var/lib/asus-fan-ctl/` (`config.json`, `profiles.json`, `factory_default.json`, `battery_charge_limit`, `events.log`, `.events.lock`)
- **User-Space Desktop GUI (`~/.local/` & `~/.config/`):**
  - `~/.local/bin/asusfangui`
  - `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png`
  - `~/.local/share/applications/asusfangui.desktop` (with resolved absolute `Exec=` and `Icon=` paths)
  - `~/.config/asusfangui/settings.json` (or `$XDG_CONFIG_HOME/asusfangui/settings.json`, storing user theme preference (`Follow System`/`Light`/`Dark`), polling interval, and system tray preferences)
  - `~/.config/autostart/asusfangui.desktop` (optional, created only when autostart is enabled in **Settings → General**, launching `asusfangui --minimized`)

### Updating & Migrating

- **One-time manual upgrade (`v0.7.0 → v0.8.10`):** Because `v0.7.0` looks for the removed `install.sh` asset, upgrade once manually using `./asusfanctl-linux-x86_64 install --version v0.8.10` (or `./target/release/asusfanctl install --version v0.8.10` from a local build; both self-escalate via `sudo` after verifying the payload, and invoking with `sudo` directly also works). Your existing `/var/lib/asus-fan-ctl/` JSON state and `~/.config/asusfangui/settings.json` are preserved automatically.
- **Upgrading to `v0.9.0`:** Install `v0.9.0` with `./asusfanctl-linux-x86_64 install --version v0.9.0` (or `./target/release/asusfanctl install`) to refresh the 19-entry sudoers allowlist required by the Battery Charge Limit controls. Existing `/var/lib/asus-fan-ctl/` state (including `battery_charge_limit`) and `~/.config/asusfangui/settings.json` are preserved.
- **Automatic in-app updates (`v0.8.10 → v0.9.0+`):** Open **Tools → Check for Updates…** in `asusfangui`. When an update is available, the modal displays the new version, release notes, and **`[Update Now]`**; clicking **`[Update Now]`** runs `sudo -n /usr/local/bin/asusfanctl self-update` while Host stays alive, which downloads and SHA-256-verifies `asus-fan-setting-<tag>-linux-x86_64.tar.gz`, extracts it into a private `0700` temp directory under `/tmp`, and executes `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>`. Only after `status == "updated"` does the UI child send `PrepareForUpdate`, wait for Host to release its D-Bus name, and relaunch `asusfangui`. `asusfanctl install` drops privileges via `uid`/`gid` + `setgroups(0, null)` for all `~/.local/` writes and desktop/icon cache refreshes (including `hicolor` mtime touch and KDE `kbuildsycoca6`/`kbuildsycoca5`). If an update fails mid-replace, `WatchRestartGuard` restarts `asus-fan-watch.service` so fan drift protection stays active. **Operational note:** `self-update` executes the extracted `asusfanctl` binary from `/tmp`, so `/tmp` must not be mounted `noexec`.
- **Upgrading from Python v1/v2 or legacy `v0.3–v0.7` installs:** `asusfanctl install` stops `asus-fan-watch.service`, removes old Python modules, `/opt/asus-fan-ctl/uninstall.sh`, `/usr/share/applications/asus-fan-switcher.desktop`, old `/usr/local/bin/asus-fan-*` and `rog-fan-switcher` symlinks, and `/etc/sudoers.d/asus-fan-ctl`, while **preserving your existing `/var/lib/asus-fan-ctl/` JSON state** (`config.json`, `profiles.json`, `factory_default.json`). For legacy v1 upgrades, it archives old `.env` / `mode` files to `/var/lib/asus-fan-ctl/legacy-v1-backup/` and prompts you to run **Setup** once via `asusfangui` or `sudo asusfanctl setup`.

### Uninstall (`asusfanctl uninstall`)

To completely remove `asus-fan-setting` and restore factory fan control, run (self-elevates via `sudo`; running `sudo asusfanctl uninstall` directly also works):

```text
asusfanctl uninstall
```

`asusfanctl uninstall` stops active watcher services (`asus-fan-watch.service`, `asus-fan-watcher.service`) first, restores **Factory Default** fan curves, drops privileges (`uid`/`gid` + `setgroups(0, null)`) via `/opt/asus-fan-ctl/bin/asusfanctl internal-remove-user-artifacts` before deleting `/opt/asus-fan-ctl/` (removing `~/.local/` current & legacy GUI binaries, icons including `asus-rog.png`, desktop shortcuts, `~/.config/asusfangui/`, and `~/.config/autostart/asusfangui.desktop`), disables and removes all current and legacy v1/v2/v3–v7 systemd units (including `*.wants` symlinks, `asus-fan-ctl.service`, and `rog-fan-control.service`), removes `/usr/local/bin/` current & legacy binaries, `/etc/sudoers.d/` current & legacy rules (including `rog-fan-ctl` and `rog-fan-switcher`), `/usr/share/applications/` & `/usr/local/share/applications/` legacy `.desktop` files, `/opt/asus-fan-ctl/` (including legacy `uninstall.sh`), and `/var/lib/asus-fan-ctl/` (including `legacy-v1-backup/`). If invoked as `root` without `SUDO_USER`/`TARGET_USER`, it still cleans system artifacts with a warning.

## CLI & GUI Usage

```text
# Launch the 0%-GPU tray host (opens main window if no tray host, or starts minimized in tray with --minimized)
~/.local/bin/asusfangui
~/.local/bin/asusfangui --minimized

# Or launch a specific GPUI child window directly:
~/.local/bin/asusfangui --ui-window=main

# Or control via headless CLI:
asusfanctl status --with-curves
asusfanctl logs --limit 200            # Read recent backend events (newest first, JSON)
./asusfanctl-linux-x86_64 install       # Download unprivileged, verify, then elevate with sudo
asusfanctl uninstall                    # Self-elevate with sudo, restore Factory Default, remove all artifacts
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
sudo asusfanctl self-update            # Download, SHA-256 verify, and install the latest release tarball
sudo asusfanctl reset                  # Restore Factory Default & remove active custom config
```

## Building & Verification from Source

```text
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

## Roadmap

- Shipped milestones: Stage 1 (`v0.5.0` interactive curve canvas, draft-only export/import, logs/watcher polish), Stage 2 (`v0.6.2` KDE/GNOME System Tray & 3-button update modal), `v0.7.0` (live `Follow System`/`Light`/`Dark` theming, unified ASUS Corporate Blue `#00539B` brand assets, installer privilege drop, and codebase hardening), `v0.8.10` (0%-GPU split-process tray host + on-demand `--ui-window` GPUI child over bounded `16 KiB` JSON-line IPC, pure-Rust `asusfanctl install` / `uninstall` / tarball `self-update`, and zero `.sh`/`.py` files or `python3`/`bash`/`curl` dependencies), and `v0.9.0` (Battery Charge Limit slider with 40–100% Apply-driven sysfs control and boot/wake persistence).

## Documentation & Community

- [CHANGELOG.md](CHANGELOG.md) — release history and upgrade notes
- [SECURITY.md](SECURITY.md) — vulnerability reporting and security architecture
- [CONTRIBUTING.md](CONTRIBUTING.md) — workspace layout, build dependencies, design invariants, and PR checklist
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — community standards (Contributor Covenant v2.1)
- [LICENSE](LICENSE) — MIT License
