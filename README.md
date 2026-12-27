# asus-fan-setting

Universal dynamic `hwmon` fan curve controller and live CPU/GPU telemetry utility for **ASUS laptops on Linux** (`asus-nb-wmi` / `asus_custom_fan_curve` — ZenBook, VivoBook, TUF, ProArt, and ROG), built in **Rust** as a dual-binary workspace (`asusfanctl` headless CLI/daemon + `asusfangui` native **GPUI** desktop app) with systemd persistence, verified self-updates, and `100x` formal property verification.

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
   - Single-instance **Logs** window (`640×480`) displays the bounded persistent backend event log (`events.log`, newest first, up to **300** entries) with local timestamps, level/source filtering, **Copy**, and **Clear** (with in-window confirmation).
5. **KDE & GNOME System Tray Indicator, Single-Instance & `--minimized` (`asusfangui`):**
   - Native in-process D-Bus **StatusNotifierItem** (`org.kde.StatusNotifierItem`) + **DBusMenu** (`com.canonical.dbusmenu`) indicator powered by the already-cached `zbus 5` (`async-io`), `futures-lite`, and `png` crates (zero new transitive crates or native C libraries).
   - Live tooltip and menu with quick mode switching, Settings, Logs, Open Switcher (left-click toggles Show/Hide), and Quit. Enforces **single-instance** ownership on `io.github.mriza.AsusFanSwitcher` (launching a second instance activates and brings the existing window forward, then exits `0`).
   - Supports `--minimized` for login autostart (waits briefly for a `StatusNotifierWatcher` and falls back to showing the window if no tray host exists — never leaving an invisible orphan process). Closing the main window minimizes to tray only when `minimize_to_tray` is enabled and a tray host is connected.
6. **Full Persistence, Event Log & Hardened Headless Privilege Separation:**
   - `asus-fan-boot.service` (reapplies on boot/reboot via `/usr/local/bin/asusfanctl sync --source boot`)
   - `asus-fan-wake.service` (reapplies on resume from suspend/hibernate via `/usr/local/bin/asusfanctl sync --source wake`)
   - `asus-fan-watch.service` (monitors D-Bus `PowerProfiles` signals + sysfs `platform-profile` & per-channel `pwm*_enable` drift with a `500 ms` debounce, logging deduplicated errors per failure episode)
   - Bounded JSONL backend event log (`/var/lib/asus-fan-ctl/events.log`, capped at `300` entries under dedicated `.events.lock`, with UTF-8 self-healing on read/append) recording state changes and errors without logging periodic telemetry polls or failing fan operations.
   - `asusfanctl` links zero GUI, graphics, or OpenSSL libraries (`rustls` + `libc` only) and enforces a fixed 17-entry `/etc/sudoers.d/asusfanctl` subcommand allowlist (no wildcards or `--state-dir` allowed under `sudo`, including `save-profile user1`, `save-profile user2`, and `clear-logs`).
7. **In-App Check for Updates (`Tools → Check for Updates…`):**
   - Checks GitHub Releases via HTTPS (`rustls`) with strict host/redirect validation (`github.com` / `*.githubusercontent.com`), verifies the release's standalone `install.sh` against `SHA256SUMS.txt`, and presents a 3-button modal: **`[Check Update]`**, **`[Update Now]`**, **`[Close]`** (with **`[Check Update]`** disabled and **`[Cancel]`** shown while checking; `[Update Now]` appears only when an update is available). Running **`[Update Now]`** cleanly releases the tray D-Bus name before executing `sudo -n /usr/local/bin/asusfanctl self-update` (`install.sh --from-updater`) and restarting `asusfangui`.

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

Release binaries are built on `ubuntu-22.04` (`glibc 2.35+`) for `x86_64` Linux and distributed as 3 GitHub Release assets:
- `asus-fan-setting-<tag>-linux-x86_64.tar.gz` — prebuilt binaries (`asusfanctl`, `asusfangui`), systemd units, desktop template, icon, and `uninstall.sh`
- `install.sh` — standalone state-aware installer/updater
- `SHA256SUMS.txt` — SHA-256 digests covering both the release tarball and `install.sh`

Run the installer as your **regular desktop user** (never with `su -`); `install.sh` downloads and SHA-256-verifies the tarball first and prompts for `sudo` only for root-owned system steps.

### Install Methods (Side-by-Side)

| Option A: Manual Download & Inspect | Option B: One-Line Installer |
|---|---|
| Download [`install.sh`](https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh), inspect it, then run `./install.sh` | Stream and execute the latest release installer directly via `curl ... \| bash` |
| Best when reviewing scripts before execution | Fastest single-command setup; still SHA-256-verifies the tarball before `sudo` |

```bash
# Option A: Manual download & inspect
curl -fsSLO https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh
less install.sh && chmod +x install.sh && ./install.sh

# Option B: One-line install
curl -fsSL https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh | bash
```

To install a specific version tag, set `ASUS_FAN_VERSION=v0.7.0`. When building from a local git checkout (`cargo build --release --workspace`), running `./install.sh` in the repository root detects and installs your local `target/release/` binaries automatically.

### Installed File Layout (Root vs. User-Space)

- **Root CLI, Daemon & State:**
  - `/opt/asus-fan-ctl/bin/asusfanctl` (symlinked at `/usr/local/bin/asusfanctl`)
  - `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` (symlinked in `/etc/systemd/system/`)
  - `/etc/sudoers.d/asusfanctl` (fixed 17-entry subcommand allowlist including `save-profile user1`, `save-profile user2`, and `clear-logs`, validated via `visudo`; `--state-dir` is forbidden under `sudo`)
  - `/var/lib/asus-fan-ctl/` (`config.json`, `profiles.json`, `factory_default.json`, `events.log`, `.events.lock`)
- **User-Space Desktop GUI (`~/.local/` & `~/.config/`):**
  - `~/.local/bin/asusfangui`
  - `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png`
  - `~/.local/share/applications/asusfangui.desktop` (with resolved absolute `Exec=` and `Icon=` paths)
  - `~/.config/asusfangui/settings.json` (or `$XDG_CONFIG_HOME/asusfangui/settings.json`, storing user theme preference (`Follow System`/`Light`/`Dark`), polling interval, and system tray preferences)
  - `~/.config/autostart/asusfangui.desktop` (optional, created only when autostart is enabled in **Settings → General**, launching `asusfangui --minimized`)

### Updating & Migrating from Python v1/v2

- **In-app updates (`v0.3.0+`):** Open **Tools → Check for Updates…** in `asusfangui`. When an update is available, the modal displays the new version, release notes, and **`[Update Now]`**; clicking **`[Update Now]`** runs `sudo -n /usr/local/bin/asusfanctl self-update`, which verifies `install.sh` against `SHA256SUMS.txt` and executes `install.sh --from-updater` before automatically restarting `asusfangui`. `install.sh` drops privileges to your user account for all `~/.local/` writes and refreshes desktop/icon caches (including KDE `kbuildsycoca6`/`kbuildsycoca5`). If an update fails mid-replace, `install.sh` attempts to restart `asus-fan-watch.service` so fan drift protection stays active.
- **Upgrading from Python v2 (`asus-fan-ctl` / `asus-fan-switcher`):** `install.sh` stops `asus-fan-watch.service`, removes old Python modules, `/usr/share/applications/asus-fan-switcher.desktop`, old `/usr/local/bin/asus-fan-*` and `rog-fan-switcher` symlinks, and `/etc/sudoers.d/asus-fan-ctl`, and **preserves your existing `/var/lib/asus-fan-ctl/` JSON state** (`config.json`, `profiles.json`, `factory_default.json` — no re-setup required!).
- **Upgrading from legacy v1:** `install.sh` disables legacy units, archives old `.env` / `mode` files to `/var/lib/asus-fan-ctl/legacy-v1-backup/`, and prompts you to run **Setup** once via `asusfangui` or `sudo asusfanctl setup`.

### Uninstall (`uninstall.sh`)

If you installed via `curl | bash` or a release tarball, run the installed uninstaller directly:

```bash
sudo /opt/asus-fan-ctl/uninstall.sh
```

Or from a repository checkout / extracted tarball:

```bash
./uninstall.sh
```

`uninstall.sh` stops active watcher services (`asus-fan-watch.service`, `asus-fan-watcher.service`) first, restores **Factory Default** fan curves (`asusfanctl reset` with legacy `asus-fan-ctl` fallback), disables and removes all current and legacy v1/v2 systemd units (including `*.wants` symlinks and `rog-fan-control.service`), removes `/usr/local/bin/` current & legacy binaries, `/etc/sudoers.d/` current & legacy rules, `/usr/share/applications/` & `/usr/local/share/applications/` legacy `.desktop` files, `/opt/asus-fan-ctl/`, `/var/lib/asus-fan-ctl/` (including `legacy-v1-backup/`), `~/.config/autostart/asusfangui.desktop`, and `~/.local/` current & legacy GUI binaries, icons, and desktop shortcuts.

## CLI & GUI Usage

```bash
# Launch the native GPUI desktop window (or open from your application launcher)
~/.local/bin/asusfangui

# Launch directly into the system tray (falls back to showing the window if no tray host exists)
~/.local/bin/asusfangui --minimized

# Or control via headless CLI:
asusfanctl status --with-curves
asusfanctl logs --limit 200            # Read recent backend events (newest first, JSON)
sudo asusfanctl setup
sudo asusfanctl set-mode auto          # Follow Power Mode (KDE Power Save -> Quiet)
sudo asusfanctl set-mode balanced      # Lock Balanced curve
sudo asusfanctl set-mode performance   # Lock Performance curve (system Power Mode stays untouched)
sudo asusfanctl set-mode user1         # Lock custom User 1 curve
sudo asusfanctl save-profile user1 < profile.json   # Validate (>= factory floor) and save User 1
sudo asusfanctl clear-logs             # Clear /var/lib/asus-fan-ctl/events.log (authorized sudoers entry)
sudo asusfanctl sync --source cli     # Reapply current mode and log source label
sudo asusfanctl check-update           # Query GitHub Releases for a newer version
sudo asusfanctl self-update            # Download, SHA-256 verify, and install the latest release
sudo asusfanctl reset                  # Restore Factory Default & remove active custom config
```

## Building & Verification from Source

```bash
# Build release binaries
cargo build --release --workspace

# Run unit & integration tests
cargo test --workspace

# Run 100x explicit-state exhaustive BFS property checker (6 properties)
cargo run --quiet -p asus-fan-core --example check_properties

# Run 100x mutation verification (must report survived=0 and update verify/ledger.tsv)
cargo run --quiet -p asus-fan-core --example mutate

# Verify headless CLI linkage (must report no GPU/GUI/OpenSSL libs)
ldd target/release/asusfanctl
```

## Roadmap

- Shipped milestones: Stage 1 (`v0.5.0` interactive curve canvas, draft-only export/import, logs/watcher polish), Stage 2 (`v0.6.2` KDE/GNOME System Tray & 3-button update modal), and `v0.7.0` (live `Follow System`/`Light`/`Dark` theming, unified ASUS Corporate Blue `#00539B` brand assets, installer privilege drop, and codebase hardening).

## Documentation & Community

- [CHANGELOG.md](CHANGELOG.md) — release history and upgrade notes
- [SECURITY.md](SECURITY.md) — vulnerability reporting and security architecture
- [CONTRIBUTING.md](CONTRIBUTING.md) — workspace layout, build dependencies, design invariants, and PR checklist
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — community standards (Contributor Covenant v2.1)
- [LICENSE](LICENSE) — MIT License
