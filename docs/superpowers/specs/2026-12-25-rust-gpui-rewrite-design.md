# Design Specification: `asus-fan-setting` v0.3.0 (Full Rust + GPUI Rewrite, Release Installer & Self-Updater)

- **Date:** 2026-12-25
- **Target Version:** `v0.3.0` (supersedes `v0.2` Python/PySide6 implementation)
- **Target Platform & Hardware:** `x86_64` Linux (systemd-based distributions) on ASUS laptops supporting `asus-nb-wmi` / `asus_custom_fan_curve` (ZenBook, VivoBook, TUF, ProArt, and ROG; 1, 2, or 3+ fan channels; reference test machine: ROG Zephyrus G14 `GA401IV`, AMD Ryzen 9 4900HS + RTX 2060 Max-Q, Fedora + KDE Plasma)
- **Methodology:** `obra/superpowers` (brainstorm → design → plan → TDD → review) + `DeadInternetStudios/100x-engineer-skill` (6 verification properties + mutation/red-proof + `verify/ledger.tsv`)

---

## 1. Intent & Why

The `v0.2` Python + PySide6 release works well on Fedora, but distributing it cleanly across Linux distributions ran into packaging friction: Debian/Ubuntu split PySide6 into modular packages (`python3-pyside6.qtcore`, `.qtgui`, `.qtwidgets`) without a unified meta-package, older LTS releases ship incompatible Qt/Python versions, and Flatpak sandboxing cannot install root `systemd` units or write root-owned `/sys/class/hwmon/...` files.

`v0.3.0` rewrites the application into a **pure Rust, 2-binary Cargo workspace** (`asusfanctl` headless CLI/daemon + `asusfangui` native GPUI desktop frontend) distributed via **3 release assets per tag** on GitHub Releases (`latest`): the `x86_64` binary tarball (without `install.sh`), a standalone `install.sh` matching that tag, and `SHA256SUMS.txt` covering both. First-time installs run `install.sh` (manual download or `curl | bash`), and in-app updates confirm automatic restart before `asusfanctl self-update` downloads and SHA-256-verifies that release's `install.sh` and delegates the replacement to it.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Pure Rust 3-crate workspace (2 binaries):**
   - `crates/asus-fan-core` (shared library containing all domain logic, sysfs/sensor I/O, state persistence, controller, watcher, and release updater helpers).
   - `crates/asusfanctl` (headless CLI + `systemd` daemon binary — zero GUI, Wayland, X11, Vulkan, or OpenSSL shared library dependencies).
   - `crates/asusfangui` (native desktop GUI using `gpui 0.3` + `gpui_platform 0.3`, reading live telemetry directly through `asus-fan-core` without spawning subprocesses every 2 seconds).
2. **100% feature and state parity with `v0.2`:**
   - Dynamic `hwmon` detection (`name == "asus_custom_fan_curve"`) on every operation, supporting 1, 2, 3, or more `pwm<N>` channels and dynamic `temp_scale` (`1` for °C vs `1000` for m°C).
   - Exact 8-point baseline curves (`quiet`, `balanced`, `performance`) across `pwm1`/`pwm2`/`pwm3` with monotonic auto-lift safety floor against the captured `factory` curve.
   - 5 user modes (`factory`, `auto`, `quiet`, `balanced`, `performance`) with strictly read-only system Power Mode detection (KDE **Power Save** / `power-saver` / `quiet` → `quiet`, `balanced` → `balanced`, `performance` → `performance`).
   - Battery-safe CPU (`k10temp`/`coretemp`/`acpitz`), iGPU (`amdgpu`/`i915`/`xe`), and NVIDIA dGPU (`power/runtime_status` check before `nvidia-smi`) temperatures plus all detected fan RPM sensors.
   - Full atomic JSON compatibility with existing `/var/lib/asus-fan-ctl/{factory_default,profiles,config}.json` state files (including legacy `v2` `factory_default.json` without a `"channels"` field) under `flock`.
   - `systemd` persistence via `asus-fan-boot.service`, `asus-fan-wake.service`, and `asus-fan-watch.service` (D-Bus `PowerProfiles` monitor + sysfs `platform-profile` & per-channel `pwm*_enable` drift polling with `0.5s` debounce).
3. **Clear privilege-separated install layout outside `/usr/bin/`:**
   - User GUI files in `~/.local/`: `~/.local/bin/asusfangui`, `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png` (keeping `assets/asus-rog.png`), and `~/.local/share/applications/asusfangui.desktop`.
   - Root-owned CLI/daemon in `/opt/asus-fan-ctl/bin/asusfanctl` (`root:root`, `0755`) with symlink `/usr/local/bin/asusfanctl`, systemd units in `/opt/asus-fan-ctl/systemd/` symlinked into `/etc/systemd/system/`, and sudoers rule `/etc/sudoers.d/asusfanctl` (`0440`, validated with `visudo -cf`).
4. **Distro-independent `install.sh` & 3-asset GitHub Releases distribution:**
   - Each release tag `vX.Y.Z` publishes **3 files**: `asus-fan-setting-vX.Y.Z-linux-x86_64.tar.gz` (**no `install.sh` inside the tarball**), standalone `install.sh` matching that tag, and `SHA256SUMS.txt` containing SHA-256 digests for **both**.
   - `install.sh` supports both standalone manual execution (`./install.sh`) and piped `curl -fsSL https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh | bash`.
   - Downloads the release tarball and `SHA256SUMS.txt` from GitHub Releases `latest` (or `ASUS_FAN_VERSION=vX.Y.Z` when pinned, or installs local prebuilt binaries when present alongside the script), verifies SHA-256, preserves existing `/var/lib/asus-fan-ctl/` v2 state, archives legacy v1 `.env` files, and removes obsolete Python/PySide6 files (`asus-fan-ctl`, `asus-fan-switcher`, `rog-fan-switcher`, `/opt/asus-fan-ctl/asus_fan`, `/etc/sudoers.d/asus-fan-ctl`, and legacy desktop entries).
   - `README.md` documents both manual `install.sh` download and one-line `curl | bash`.
5. **In-app Check for Updates & Self-Update modal (backed by standalone release `install.sh`):**
   - `Tools -> Check for Updates…` menu item and modal displaying current vs latest GitHub release version.
   - When a newer version is available, shows an explicit confirmation warning that the application will download the latest release, replace the installed binaries and units via the verified release `install.sh`, and **automatically restart** once finished.
   - On confirmation, `asusfangui` calls `sudo -n /usr/local/bin/asusfanctl self-update`, which downloads the tag's standalone `install.sh` (~5 KB) and `SHA256SUMS.txt` into a root `0700` temp dir, strictly verifies `install.sh`'s SHA-256, executes `TARGET_USER="$SUDO_USER" ASUS_FAN_VERSION="<tag>" bash <tmp>/install.sh --from-updater` (which downloads the tarball **once**, verifies its SHA-256, stops `asus-fan-watch.service`, atomically replaces root & user files, runs `daemon-reload`, and starts `asus-fan-watch.service`), and returns JSON; `asusfangui` then launches the newly replaced `~/.local/bin/asusfangui` detached and exits cleanly.
6. **GitHub Actions CI & tag-triggered Releases:**
   - `ci.yml` validates formatting, clippy, unit tests, `100x` properties, and shell syntax on pushes/PRs to `main`.
   - `release.yml` builds on `ubuntu-22.04` (`glibc 2.35` baseline) whenever a `v*` tag is pushed, runs the full test + `100x` property + mutation gate, verifies `asusfanctl` has no graphics/OpenSSL linkage, packages `asus-fan-setting-${TAG}-linux-x86_64.tar.gz` + `SHA256SUMS.txt`, and publishes to GitHub Releases with `make_latest: true` for stable tags (and `prerelease: true`, `make_latest: false` for `-alpha`/`-beta`/`-rc`).
7. **Clean repository & parity verification:**
   - Remove legacy Python implementation, wrappers, and Python-only packaging/tests once the Rust workspace reaches full parity and passes all verification gates.

### Non-Goals
- No `.deb`, `.rpm`, or Flatpak packages.
- No ARM64 (`aarch64`) release builds in `v0.3.0`.
- No interactive drag-and-drop curve editor or persistent system tray icon.
- Does not replace `asusd` (no RGB/Aura, AniMe Matrix, GPU MUX, charge limit, or SPL power limit control).

### Anti-Goals (Absolute Failures)
1. **NEVER modify or force system Power Mode** (`platform_profile`, `tuned-adm`, `powerprofilesctl`, KDE settings). System Power Mode access is strictly read-only.
2. **NEVER wake a runtime-suspended NVIDIA dGPU.** `power/runtime_status` must be checked before executing `nvidia-smi`.
3. **NEVER link Vulkan, Wayland, X11, Fontconfig, FreeType, XCB, or OpenSSL (`libssl`) into `asusfanctl`.**
4. **NEVER place root-executed `asusfanctl` inside user-writable `~/.local/bin/`** (prevents local privilege escalation via `systemd` or `sudoers`).
5. **NEVER let `asusfanctl self-update` accept arbitrary URLs or user-supplied local archive paths.** It must fetch `install.sh` and `SHA256SUMS.txt` strictly from hardcoded repository URLs (`https://api.github.com/repos/mriza/asus-fan-setting/releases/latest` and `https://github.com/mriza/asus-fan-setting/releases/download/...`) over HTTPS (`rustls`) with mandatory SHA-256 verification before executing `install.sh --from-updater`.
6. **NEVER download or replace binaries during an update check before the user explicitly confirms automatic restart.**
7. **NEVER delete or overwrite `factory_default.json`** during normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`, `self-update`, `install.sh` upgrades).
8. **NEVER persist `/sys/class/hwmon/hwmonN` paths statically across reboots.**
9. **NEVER commit non-English text in repository code, comments, UI labels, tests, docs, or commit messages.**

---

## 3. Approaches Considered

### 3.1 Binary & Language Architecture

| Option | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Option A: Hybrid (Rust GPUI frontend + Python stdlib backend)** | Rewrite only `asusfangui` in Rust/GPUI; keep `asus-fan-ctl` in Python 3 stdlib. | (+) Faster transition; reuses verified Python backend. (-) Two languages in repo; `python3` runtime required; 2s telemetry polling spawns subprocesses. | Rejected |
| **Option B: Full Rust, 2 Binaries (`asusfanctl` + `asusfangui`)** | Shared `asus-fan-core` library compiled into a headless `asusfanctl` CLI/daemon and a user-space GPUI `asusfangui` desktop app. | (+) Zero Python dependency; strict root/graphics privilege separation; `asusfanctl` runs headless on early boot; GUI reads telemetry in-process with zero spawn overhead; single language & toolchain. (-) Requires full backend port + Rust verification suite before v0.3.0 release. | **Chosen** |
| **Option C: Full Rust, 1 Monolithic Binary** | Single binary serving GUI, CLI, and systemd daemon. | (+) Single binary file. (-) Pulls Vulkan/Wayland/X11/Fontconfig into root-privileged boot/wake/watch processes; GPU driver bugs can break fan control at boot. | Rejected |

### 3.2 Packaging & Distribution Strategy

| Option | Summary | Trade-offs | Decision |
|---|---|---|---|
| **`.deb` + `.rpm` + Flatpak** | Native distro packages plus Flatpak bundle. | (-) Flatpak sandbox cannot install root systemd units or write root sysfs; maintaining `.deb` and `.rpm` specs adds per-distro packaging overhead. | Rejected |
| **Prebuilt `x86_64` Tarball on GitHub Releases (`latest`) + `install.sh` + In-App Self-Updater** | Build glibc-2.35-compatible binaries once on `ubuntu-22.04` in GitHub Actions; install via `install.sh` (manual or `curl \| bash`); update inside GUI via `Check for Updates…`. | (+) One release artifact works across Fedora, Ubuntu, Debian, Arch, Mint, Pop!_OS, openSUSE; no Flatpak sandbox limits; instant one-click updates from GUI. (-) Requires `x86_64` + `systemd` + working Vulkan driver for GUI. | **Chosen** |

---

## 4. Workspace Architecture & Dependencies

### 4.1 Directory Tree

```text
asus-fan-setting/
├── Cargo.toml                         # Workspace root (version = "0.3.0", edition = "2021")
├── Cargo.lock
├── crates/
│   ├── asus-fan-core/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs                 # Public exports, APP_VERSION, domain error types
│   │       ├── error.rs               # thiserror domain errors
│   │       ├── hwmon.rs               # Dynamic curve/RPM hwmon & multi-channel detection, temp_scale, safe sysfs I/O
│   │       ├── curves.rs              # 4 profiles, pct<->pwm rounding, interpolation, auto-lift floor, validator
│   │       ├── power_mode.rs          # Read-only Power Mode reader/normalizer & target profile resolver
│   │       ├── sensors.rs             # CPU, iGPU, and battery-safe NVIDIA dGPU temperature readers
│   │       ├── state.rs               # Atomic JSON storage + libc flock locking + legacy v2 compatibility
│   │       ├── controller.rs          # setup, set_mode, sync, status, reset orchestration
│   │       ├── watcher.rs             # Debounced D-Bus PowerProfiles monitor + sysfs poll drift watcher
│   │       └── updater.rs             # GitHub latest release check, semver compare, HTTPS download, SHA-256 verify, verified install.sh --from-updater handoff
│   ├── asusfanctl/
│   │   ├── Cargo.toml
│   │   └── src/
│   │       └── main.rs                # Headless CLI & daemon entry point (clap)
│   └── asusfangui/
│       ├── Cargo.toml
│       └── src/
│           ├── main.rs                # GPUI application bootstrap & icon loading
│           ├── app.rs                 # Window state, 2s telemetry background poll, privileged command calls
│           ├── views.rs               # Setup view, 5-mode radios, dynamic multi-column curve preview table
│           └── update_modal.rs        # Check for Updates modal, restart confirmation, self-update & relaunch
├── assets/
│   ├── asus-rog.png                   # Bundled 128x128 custom PNG icon (unchanged)
│   └── screenshot.png                 # README screenshot (updated after GPUI build if desired)
├── systemd/
│   ├── asus-fan-boot.service          # ExecStart=/usr/local/bin/asusfanctl sync
│   ├── asus-fan-wake.service          # ExecStart=/usr/local/bin/asusfanctl sync
│   └── asus-fan-watch.service         # ExecStart=/usr/local/bin/asusfanctl watch
├── desktop/
│   └── asusfangui.desktop.in          # Template with __EXEC__ and __ICON__ placeholders
├── install.sh                         # Distro-independent installer & v1/v2 migrator (manual or curl | bash)
├── uninstall.sh                       # Factory restore + root, user, and legacy cleanup
├── verify/
│   ├── check_properties.rs / bin      # 100x exhaustive BFS checker (or cargo test/example target inside workspace)
│   ├── mutate.py                      # Isolated mutation runner proving 0 survivors & writing verify/red/*.txt + ledger.tsv
│   ├── red/                           # Authentic failing traces per property
│   └── ledger.tsv                     # Verified property ledger with SHA-256 coverage hashes
├── .github/
│   └── workflows/
│       ├── ci.yml                     # Format, clippy, tests, property check, shell check on main
│       └── release.yml                # Tag-triggered ubuntu-22.04 build, gates, tarball, SHA256SUMS, GitHub Release
├── LICENSE                            # MIT
├── CONTRIBUTING.md
└── README.md
```

### 4.2 Crate Dependencies (Key Decisions)

- **`asus-fan-core`:**
  - `serde` (`derive`), `serde_json` — JSON state, CLI output, GitHub Release API payload.
  - `thiserror` — typed domain errors (`HwmonNotFound`, `InvalidCurve`, `InvalidMode`, `AlreadyInitialized`, `NotInitialized`, `FactoryResetRefused`, `UpdateFailed`, etc.).
  - `libc` — `flock` advisory locking and `fsync` / permission helpers without shelling out.
  - `chrono` (`serde`, minimal features) — UTC ISO-8601 timestamps matching Python `datetime.now(timezone.utc).isoformat()`.
  - `ureq` with **`rustls`** (pure-Rust TLS, `default-features = false`, `features = ["tls", "json"]`) — avoids OpenSSL `libssl.so.*` SONAME mismatches across distros (e.g., Debian 12 vs Fedora vs Arch).
  - `sha2` — SHA-256 verification of standalone `install.sh` against `SHA256SUMS.txt` (tarball extraction and verification happen once inside `install.sh`).
  - `semver` — strict semantic version comparison between `CARGO_PKG_VERSION` and GitHub `tag_name`.
  - `tempfile` — atomic temp files (`write` → `sync_all` → `chmod` → `persist` / `rename`) and `0700` temp dirs.
- **`asusfanctl`:**
  - Depends on `asus-fan-core`, `clap` (`derive`), `serde_json`. Zero graphics/GUI dependencies.
- **`asusfangui`:**
  - Depends on `asus-fan-core`, `gpui = "0.3"`, `gpui_platform = { version = "0.3", features = ["font-kit", "wayland", "x11"] }`, `image` (minimal PNG feature to decode bundled `assets/asus-rog.png` if needed for window icon), `serde_json`. Minimal custom pure-GPUI widgets (no heavy third-party component library required).
  - *Spec call (dependency sourcing):* Prefer official `crates.io` releases for `gpui` and `gpui_platform`. If `gpui_platform 0.3` is not published on `crates.io` under Zed Industries' official account, pin both `gpui` and `gpui_platform` from the official upstream repository `https://github.com/zed-industries/gpui` at a fixed release tag or commit SHA (committed in `Cargo.lock`). Never use unofficial third-party mirror crates.

---

## 5. Detailed Behavioral Contracts

### 5.1 Curves, Rounding, & State Compatibility

1. **Exact integer conversion:**
   - `pct_to_pwm(pct)`: accepts `0..=100` → `(pct as u16 * 255 + 50) / 100`.
   - `pwm_to_pct(pwm)`: accepts `0..=255` → `(pwm as u16 * 100 + 127) / 255`.
2. **Exact 8-point baseline curves (`pwm1` CPU, `pwm2` GPU, `pwm3` Mid; additional channels `pwm4+` reuse `pwm3` baseline):**

| Point | `quiet` (T°C → CPU% / GPU% / Mid%) | `balanced` (T°C → CPU% / GPU% / Mid%) | `performance` (T°C → CPU% / GPU% / Mid%) |
|---|---|---|---|
| 1 | 30°C → 0% / 0% / 0% | 30°C → 20% / 20% / 18% | 30°C → 30% / 30% / 28% |
| 2 | 45°C → 12% / 12% / 10% | 45°C → 28% / 28% / 26% | 45°C → 42% / 42% / 40% |
| 3 | 55°C → 22% / 22% / 20% | 52°C → 38% / 38% / 36% | 52°C → 55% / 58% / 54% |
| 4 | 62°C → 32% / 34% / 30% | 58°C → 50% / 52% / 48% | 58°C → 68% / 70% / 66% |
| 5 | 70°C → 45% / 48% / 42% | 64°C → 65% / 68% / 62% | 65°C → 80% / 82% / 78% |
| 6 | 78°C → 60% / 62% / 56% | 70°C → 78% / 80% / 76% | 72°C → 90% / 92% / 88% |
| 7 | 85°C → 75% / 78% / 72% | 78°C → 90% / 92% / 88% | 78°C → 96% / 98% / 95% |
| 8 | 92°C → 90% / 90% / 88% | 85°C → 100% / 100% / 100% | 82°C → 100% / 100% / 100% |

3. **Safety floor (auto-lift) during `setup`:**
   - Every curve must have 8 points, monotonic non-decreasing temps in `0..=105`, and monotonic non-decreasing PWM in `0..=255`.
   - `balanced`: `pwm = min(255, max(base_pwm, interp_pwm(factory, t)))`, then re-enforce monotonic non-decreasing PWM.
   - `performance`: `pwm = min(255, max(base_pwm, interp_pwm(factory, t), interp_pwm(balanced, t)))`, then re-enforce monotonic non-decreasing PWM.
4. **Hardware write order:**
   - Always write all 8 `(temp, pwm)` point files (`pwm<N>_auto_point<1..8>_{temp,pwm}`) scaled by `temp_scale` before writing `pwm<N>_enable` (`1` for custom, `2` for factory).
   - During `setup` when `factory_default.json` does not exist and any channel has `pwm<N>_enable == 1`, reset kernel buffers via `pwm<N>_enable = 3` before reading factory curves.
5. **Backward-compatible JSON state (`/var/lib/asus-fan-ctl/`):**
   - `factory_default.json`: accepts legacy `v2` files missing `"channels"` by extracting and numerically sorting all `pwm<N>` top-level keys.
   - `profiles.json`: `{ version, generated_at, channels, profiles: { quiet, balanced, performance } }`.
   - `config.json`: `{ version, mode, updated_at }`.
   - All writes go through `tempfile` in `state_dir` → `sync_all()` → `chmod 0644` → atomic `rename()` while holding `LOCK_EX` on `<state_dir>/.lock`.
   - Test/override environment variables preserved from `v0.2`: `ASUS_FAN_STATE_DIR`, `ASUS_FAN_HWMON_DIR`, `ASUS_FAN_RPM_HWMON_DIR`, `ASUS_FAN_POWER_MODE`, `ASUS_FAN_PLATFORM_PROFILE_FILE`, `ASUS_FAN_SENSOR_HWMON_ROOT`, `ASUS_FAN_PCI_ROOT`, `ASUS_FAN_CTL_CMD`.
6. **Power Mode mapping (strictly read-only):**
   - Order: `ASUS_FAN_POWER_MODE` → `ASUS_FAN_PLATFORM_PROFILE_FILE` → `/sys/devices/platform/asus-nb-wmi/platform-profile/platform-profile-*/profile` → `/sys/firmware/acpi/platform_profile` → `tuned-adm active` → `powerprofilesctl get` → fallback `"balanced"`.
   - Tokens (case-insensitive substring match): quiet (`power-saver`, `powersave`, `power save`, `low-power`, `quiet`), performance (`performance`, `overboost`, `turbo`, `throughput`), balanced (`balanced`), unknown/empty → `"balanced"`.
7. **NVIDIA dGPU battery-safe telemetry:**
   - Locate PCI device with `vendor == "0x10de"` and `class` starting with `"0x0300"` or `"0x0302"`.
   - Read `power/runtime_status`. If `"suspended"`, return `(None, "suspended")` **without** invoking `nvidia-smi`.

### 5.2 `asusfanctl` CLI Contract

- **Global flags:** `--dry-run`, `--state-dir <PATH>` (default `$ASUS_FAN_STATE_DIR` or `/var/lib/asus-fan-ctl`), `--version` / `-V`.
  - *Spec call (privilege boundary guard):* When running with `euid == 0` and a non-root `SUDO_USER` is present, `asusfanctl` MUST reject `--state-dir` (exit `2`) and ignore test-override env vars (`ASUS_FAN_STATE_DIR`, `ASUS_FAN_HWMON_DIR`, `ASUS_FAN_RPM_HWMON_DIR`, `ASUS_FAN_POWER_MODE`, `ASUS_FAN_PLATFORM_PROFILE_FILE`, `ASUS_FAN_SENSOR_HWMON_ROOT`, `ASUS_FAN_PCI_ROOT`) so an unprivileged caller can never redirect privileged root operations or bypass the auto-lift safety floor with a forged JSON directory. Integration tests continue to pass `--state-dir` or env overrides unprivileged (or with `--dry-run`).
- **Subcommands:**
  - `status [--with-curves]` — always allowed even when `hwmon` is absent or state is uninitialized; prints JSON status matching `v0.2` fields (`initialized`, `has_factory_default`, `hwmon_path`, `rpm_hwmon_path`, `temp_scale`, `channels`, `fan_rpm`, `fans`, `enable_states`, `temperatures`, `user_mode`, `system_power_mode`, `system_power_mode_source`, `effective_profile`, `pwm1_enable`, `pwm2_enable`, optional `hwmon_error`, optional `curves`, plus `version`).
  - `setup` — captures factory backup (if missing), generates profiles, applies `factory` (`enable=2`), writes `profiles.json` & `config.json`. Rejected with `AlreadyInitialized` when initialized.
  - `set-mode <factory|auto|quiet|balanced|performance>` — writes `hwmon` first, then saves `config.json`. Rejected with `NotInitialized` or `InvalidMode`.
  - `sync` — explicit no-op (`"status": "skipped_uninitialized"`, exit `0`) when uninitialized; otherwise re-detects `hwmon`, resolves active mode against current Power Mode, and reapplies.
  - `reset` — restores `factory_default.json` (`enable=2`) and removes `config.json` & `profiles.json` while preserving `factory_default.json`. Rejected with `NotInitialized` when uninitialized.
  - `watch [--debounce-ms 500] [--poll-ms 2000]` — initial `sync`, then listens to D-Bus (`gdbus monitor` on `org.freedesktop.UPower.PowerProfiles` and fallback `net.hadess.PowerProfiles`) plus periodic sysfs polling for Power Mode changes and per-channel `pwm*_enable` drift, coalescing bursts with debounce. Cleanly shuts down on `SIGTERM`/`SIGINT`.
  - `check-update` — queries GitHub Releases `latest`, compares semver vs `APP_VERSION`, prints JSON `{ current_version, latest_version, update_available, relation, release_url, release_notes, asset_name, published_at }`. Never writes files.
  - `self-update` — requires root privilege with a valid non-root `SUDO_USER` (rejects missing or `root` `SUDO_USER`). Accepts **no** URL or path flags. Fetches standalone `install.sh` and `SHA256SUMS.txt` strictly from hardcoded GitHub repository release endpoints for the latest tag, verifies `install.sh`'s SHA-256 into a `0700` root temp dir, runs `TARGET_USER="$SUDO_USER" ASUS_FAN_VERSION="<tag>" bash <tmp>/install.sh --from-updater`, cleans up the temp dir, and prints JSON `{ ok, status, updated_from, updated_to }`.
    - *Spec call (idempotency & single-source-of-truth install):* When `latest <= current` (`UpToDate` or `Ahead`), `self-update` exits `0` as a no-op with `status: "up_to_date"` or `"ahead"` and `updated_to: current`. Delegating installation to the tag's standalone SHA-256-verified `install.sh --from-updater` keeps **one** source of truth, avoids version drift against `main`, downloads the tarball only once, and handles stopping/starting `asus-fan-watch.service`, atomic binary/unit replacement, `sudoers` updates, user `~/.local/` GUI replacement, and future migrations.
- **Output & exit codes:** Success prints JSON to `stdout` and exits `0`. Errors print `{"ok": false, "error": "<ErrorKind>", "message": "..."}` to `stderr` and exit non-zero (`1` general/runtime, `2` invalid input/CLI).

### 5.3 `asusfangui` (GPUI) UI & Telemetry Contract

- **Window & branding:** Title `"ASUS Fan Curve Switcher"`, fixed width `500px` (flexible height), dark/light neutral styling readable on both KDE and GNOME themes, bundled `assets/asus-rog.png` icon, `Esc` closes the window.
- **Direct telemetry polling:** Background thread reads `hwmon`, RPM, `temperatures`, and `power_mode` directly via `asus-fan-core` every **2 seconds** (never spawns a subprocess during polling) and pushes updates to the GPUI view via an async channel/entity update. Stops cleanly on window close.
- **Top bar / `Tools` menu:**
  - `Refresh Status`
  - `Check for Updates…`
  - `Reset to Factory Default` (enabled only when initialized)
  - Subtle version label `v0.3.0`
- **Uninitialized view:** Displays detected `hwmon`, Power Mode (read-only), live CPU/GPU telemetry, explanatory hint, and primary **Setup Fan Profiles** button. Mode radios, curve table, and `Apply` are hidden.
- **Initialized view:**
  - 5 radio buttons: `Factory Default`, `Auto — Follow system Power Mode (Power Save → Quiet)`, `Quiet — Manual lock (low noise)`, `Balanced — Manual lock (cool & smooth)` *(note: literal `&`, no Qt mnemonic escaping needed in GPUI)*, `Performance — Manual lock (maximum cooling)`.
  - Dynamic read-only curve preview table: `Temp`, `CPU (pwm1)`, optional `GPU (pwm2)`, optional `Mid (pwm3)` (and `pwm4+` if detected).
  - Live telemetry lines: `CPU: <T>°C | <RPM> RPM`, `GPU: <dGPU/iGPU/Sleeping> | <RPM> RPM` (plus `| Mid: <RPM> RPM` when 3+ fans present).
  - `Apply` and `Close` buttons + status feedback line.
- **Privileged calls:** `Setup`, `Apply`, `Reset`, and privileged step of `Update & Restart` invoke `sudo -n /usr/local/bin/asusfanctl <args>` (overridable via `ASUS_FAN_CTL_CMD` for tests).
- **Reset confirmation:** Shows an in-window modal confirmation dialog before calling `reset`.

### 5.4 Check for Updates & Self-Update Flow

1. **Endpoints (hardcoded constants in `crates/asus-fan-core/src/updater.rs`):**
   - Metadata: `https://api.github.com/repos/mriza/asus-fan-setting/releases/latest` (`Accept: application/vnd.github+json`, `User-Agent: asusfangui/<APP_VERSION>`, 10s request timeout).
   - Release asset pattern: `asus-fan-setting-v<X.Y.Z>-linux-x86_64.tar.gz` and `SHA256SUMS.txt` served under `https://github.com/mriza/asus-fan-setting/releases/download/v<X.Y.Z>/`.
   - `updater.rs` validates the **initial** download URL against HTTPS + prefix `https://github.com/mriza/asus-fan-setting/releases/download/`, and follows redirects (GitHub Releases 302-redirects assets to `*.githubusercontent.com`) strictly over HTTPS to `github.com` or `*.githubusercontent.com` hosts only (maximum 5 redirects).
2. **Version comparison:**
   - Strips leading `v` from `tag_name` and parses both local `APP_VERSION` and remote tag with `semver::Version`.
   - `remote > local` (`UpdateRelation::Outdated`): shows **Update Available** modal with current version → latest version, release notes excerpt (truncated cleanly with link to GitHub release), and **explicit confirmation warning**:
     > *"This update will download the latest release, replace the installed binaries (`asusfanctl` and `asusfangui`), and automatically restart the application when finished."*
     Buttons: **`Update & Restart`** and **`Cancel`**. **No download or file modification occurs until `Update & Restart` is clicked.**
   - `remote == local` (`UpdateRelation::UpToDate`): modal shows `"You are up to date (vX.Y.Z)."` with `Close`.
   - `local > remote` (`UpdateRelation::Ahead`): modal shows `"Running newer/development version (vX.Y.Z; latest release is vA.B.C)."` with `Close`.
   - Network/API/parse error: modal shows a clear human-readable error message with `Close` / `Retry`.
3. **Confirmed `Update & Restart` sequence (performed on a background worker while modal shows progress):**
   - **Step 1 — Verify `install.sh` and hand off with `--from-updater`:** `asusfangui` invokes a single privileged command: `sudo -n /usr/local/bin/asusfanctl self-update`.
     - `asusfanctl self-update` verifies `euid == 0` and a non-root `SUDO_USER`, checks `latest` release (exits `0` no-op if `latest <= current`), downloads the tag's standalone `install.sh` (~5 KB) + `SHA256SUMS.txt` over HTTPS (`rustls`) into a root-owned `0700` temp dir, strictly verifies `install.sh`'s SHA-256 against `SHA256SUMS.txt`, and executes `TARGET_USER="$SUDO_USER" ASUS_FAN_VERSION="<tag>" bash <tmp>/install.sh --from-updater`.
     - `install.sh --from-updater` downloads the `<tag>` release tarball **once**, verifies its SHA-256 against `SHA256SUMS.txt`, safely extracts it, and performs:
       1. `systemctl stop asus-fan-watch.service` (only after tarball SHA-256 passed; registers an error trap that attempts to restart the previous `asus-fan-watch.service` if replacement fails mid-way).
       2. Atomic same-directory temp write + `chmod` + `mv -f` (`rename(2)`) for `/opt/asus-fan-ctl/bin/asusfanctl` (`root:root`, `0755`), `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` (`0644`), `/etc/sudoers.d/asusfanctl` (validated via `visudo -cf` on a temp file before moving), AND user files `$TARGET_HOME/.local/bin/asusfangui` (`0755`), `$TARGET_HOME/.local/share/icons/hicolor/128x128/apps/asusfangui.png` (`0644`), and `$TARGET_HOME/.local/share/applications/asusfangui.desktop` (rendered with resolved absolute `Exec=`/`Icon=`, owned by `$TARGET_USER`).
       3. Preserves `/var/lib/asus-fan-ctl/` state intact.
       4. Runs `systemctl daemon-reload` and `systemctl start asus-fan-watch.service` (which performs initial `sync`).
     - `asusfanctl self-update` removes its temp dir and returns JSON `{"ok": true, "status": "updated", "updated_from": "...", "updated_to": "..."}`.
     - If Step 1 fails (network, checksum, or installer failure), existing binaries & state remain intact and `asusfangui` displays the error in the modal with `Close` / `Retry`.
   - **Step 2 — Clean restart:** Once Step 1 returns `"status": "updated"`, `asusfangui` spawns `~/.local/bin/asusfangui` as a detached child process (`stdin/stdout/stderr` null, new session / `setsid` on Unix so it outlives the parent), then calls `cx.quit()` so Vulkan/Wayland resources are released cleanly.
   - **Single-source-of-truth benefit:** Both first-time installs (`./install.sh` / `curl | bash`) and in-app updates execute the exact same tag-pinned, SHA-256-verified `install.sh` from GitHub Releases, avoiding redundant copies inside the tarball, version drift against `main`, or stale updater logic in old binaries.

---

## 6. Installation, Upgrade Migration & Uninstall Layout

### 6.1 File Layout

| Scope | Path | Owner / Mode | Purpose |
|---|---|---|---|
| Root | `/opt/asus-fan-ctl/bin/asusfanctl` | `root:root` `0755` | Headless CLI & systemd daemon |
| Root | `/usr/local/bin/asusfanctl` | symlink → `/opt/asus-fan-ctl/bin/asusfanctl` | Stable PATH entry |
| Root | `/opt/asus-fan-ctl/systemd/asus-fan-{boot,wake,watch}.service` | `root:root` `0644` | Unit definitions |
| Root | `/etc/systemd/system/asus-fan-{boot,wake,watch}.service` | symlinks → `/opt/asus-fan-ctl/systemd/...` | Active systemd units |
| Root | `/etc/sudoers.d/asusfanctl` | `root:root` `0440` | Explicit subcommand allowlist for `<TARGET_USER>` (blocks `--state-dir` / arbitrary flags; see below) |
| State | `/var/lib/asus-fan-ctl/{factory_default,profiles,config}.json` | `root:root` `0644` | Preserved across upgrades & updates |
| User | `~/.local/bin/asusfangui` | `<USER>` `0755` | Native GPUI desktop GUI |
| User | `~/.local/share/icons/hicolor/128x128/apps/asusfangui.png` | `<USER>` `0644` | Bundled 128×128 icon |
| User | `~/.local/share/applications/asusfangui.desktop` | `<USER>` `0644` | Desktop launcher (`Exec=` and `Icon=` use resolved absolute paths, never `~`) |

### 6.2 `install.sh` Behavior (Distro-Independent)

- Works in three modes through one script (kept in repo and uploaded as a standalone release asset, **not** inside the tarball):
  1. **Local/extracted tarball** (`./install.sh` alongside `asusfanctl`, `asusfangui`, `systemd/`, `desktop/`, `assets/`).
  2. **Standalone / piped remote** (`curl -fsSL https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh | bash`).
     - *Critical `curl | bash` safety requirement:* When running as non-root via piped stdin (where `$0` is `bash` and not a real script path on disk), `install.sh` must **NOT** run `exec sudo bash "$0"`. Instead, it downloads and SHA-256-verifies the tarball as the regular user into a `mktemp -d` directory, extracts it, and invokes `sudo` only for privileged system install steps (with `TARGET_USER="$USER"`), so piped execution works cleanly across all distros.
  3. **Updater handoff** (`TARGET_USER="$SUDO_USER" ASUS_FAN_VERSION="<tag>" bash <tmp>/install.sh --from-updater`, called as `root` by `asusfanctl self-update`). Downloads the `<tag>` tarball and `SHA256SUMS.txt` once, verifies SHA-256, extracts safely, suppresses interactive prompts, stops `asus-fan-watch.service` right before replacing files (with error recovery trap attempting to restart the previous service on failure), replaces all root and user files via atomic same-directory temp write + `chmod` + `mv -f`, runs `systemctl daemon-reload`, and starts `asus-fan-watch.service`.
- Requires `bash`, `curl`, `tar`, `sha256sum`, `sudo`, and `systemd` (no `dnf`/`apt`/`pacman`/`python3`/`PySide6` required!).
- Resolves `TARGET_USER` and `TARGET_HOME` via `getent passwd "$TARGET_USER"` (never trusts root's `$HOME` after `sudo`).
- When downloading remotely: queries `https://api.github.com/repos/mriza/asus-fan-setting/releases/latest` (or supports optional `ASUS_FAN_VERSION=vX.Y.Z` override for pinning), downloads `asus-fan-setting-${TAG}-linux-x86_64.tar.gz` and `SHA256SUMS.txt` into a `mktemp -d` directory, verifies checksum with `sha256sum -c --ignore-missing` (or explicit grep match), extracts, and cleans up on `trap EXIT`.
- Rejects non-`x86_64` architectures early with a clear error message.
- Stops `asus-fan-watch.service` (and legacy `asus-fan-watcher.service`) right after archive verification and before replacing `asusfanctl`; uses an error trap to restart `asus-fan-watch.service` if installation fails mid-replace.
- Uses atomic same-directory temp write + `chmod` + `mv -f` (`rename(2)`) for `asusfanctl`, `systemd/*.service`, `asusfangui`, icon, and `.desktop` files so running binaries never fail with `ETXTBSY` and are never partially written.
- Installs root files, validates `/etc/sudoers.d/asusfanctl` via `visudo -cf` (writing to a temp file and validating before moving into `/etc/sudoers.d/`).
  - *Spec call (sudoers allowlist):* Restrict `NOPASSWD` strictly to explicit operations without `--state-dir`:
    ```text
    <TARGET_USER> ALL=(root) NOPASSWD: /usr/local/bin/asusfanctl status, /usr/local/bin/asusfanctl status --with-curves, /usr/local/bin/asusfanctl setup, /usr/local/bin/asusfanctl set-mode factory, /usr/local/bin/asusfanctl set-mode auto, /usr/local/bin/asusfanctl set-mode quiet, /usr/local/bin/asusfanctl set-mode balanced, /usr/local/bin/asusfanctl set-mode performance, /usr/local/bin/asusfanctl sync, /usr/local/bin/asusfanctl reset, /usr/local/bin/asusfanctl check-update, /usr/local/bin/asusfanctl self-update
    ```
- Installs user files in `$TARGET_HOME/.local/...` and restores ownership with `chown -R "$TARGET_USER:$(id -gn "$TARGET_USER")"`.
- Runs `update-desktop-database "$TARGET_HOME/.local/share/applications"` and `gtk-update-icon-cache` best-effort (`|| true`).
- **Seamless migration from legacy Python `v1`/`v2`:**
  - Preserves `/var/lib/asus-fan-ctl/{factory_default,profiles,config}.json` intact (no re-setup needed from `v2`).
  - Archives legacy `v1` `.env`/`mode` files to `/var/lib/asus-fan-ctl/legacy-v1-backup/` if present.
  - Removes obsolete Python/PySide6 files: `/opt/asus-fan-ctl/asus_fan/`, `/opt/asus-fan-ctl/assets/`, `/opt/asus-fan-ctl/bin/asus-fan-ctl`, `/opt/asus-fan-ctl/bin/asus-fan-switcher`, `/opt/asus-fan-ctl/bin/rog-fan-switcher`, `/opt/asus-fan-ctl/desktop/`, `/opt/asus-fan-ctl/asus-fan-ctl`, `/opt/asus-fan-ctl/asus-fan-service`, `/opt/asus-fan-ctl/rog-fan-switcher.py`, `/usr/local/bin/asus-fan-ctl`, `/usr/local/bin/asus-fan-switcher`, `/usr/local/bin/rog-fan-switcher`, `/usr/local/bin/asus-fan-service`, `/usr/local/bin/asus-fan-watcher`, `/etc/sudoers.d/asus-fan-ctl`, `/usr/share/applications/{asus,rog}-fan-switcher.desktop`, and `/usr/local/share/applications/{asus,rog}-fan-switcher.desktop`.
- Enables and restarts `asus-fan-boot.service`, `asus-fan-wake.service`, and `asus-fan-watch.service`.
- Note on `README.md`: Shows both options side-by-side:
  1. Download `install.sh` manually from `https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh`, inspect, `chmod +x install.sh`, run `./install.sh`.
  2. One-line `curl -fsSL https://github.com/mriza/asus-fan-setting/releases/latest/download/install.sh | bash`.

### 6.3 `uninstall.sh`

- Restores Factory Default via `/usr/local/bin/asusfanctl reset || true` (falling back to legacy `/usr/local/bin/asus-fan-ctl reset || true` if present).
- Disables and removes all current and legacy systemd units and runs `systemctl daemon-reload`.
- Removes root files (`/opt/asus-fan-ctl/`, `/usr/local/bin/asusfanctl`, `/etc/sudoers.d/asusfanctl`, `/var/lib/asus-fan-ctl/`), user GUI files under `$TARGET_HOME/.local/{bin/asusfangui,share/icons/hicolor/128x128/apps/asusfangui.png,share/applications/asusfangui.desktop}`, and all legacy Python/PySide6 paths.
- Runs `update-desktop-database` best-effort on user and system application directories.

---

## 7. GitHub Actions CI & Release Workflows

### 7.1 `.github/workflows/ci.yml`
- Triggers: `push` and `pull_request` on `main`.
- Runner: `ubuntu-22.04` (`glibc 2.35`).
- Steps:
  1. Checkout + `dtolnay/rust-toolchain@stable` (`rustfmt`, `clippy`) + `Swatinem/rust-cache@v2`.
  2. Install Linux GPUI build deps (`build-essential`, `pkg-config`, `clang`, `libfontconfig1-dev`, `libfreetype6-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`, `libwayland-dev`, `libx11-xcb-dev`, `libxcb1-dev`, `libxcb-render0-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libvulkan1`, `mesa-vulkan-drivers`).
  3. `cargo fmt --all -- --check`
  4. `cargo clippy --workspace --all-targets -- -D warnings`
  5. `cargo test --workspace`
  6. `100x` property verification runner (all 6 property kinds + updater invariants).
  7. `bash -n install.sh uninstall.sh`

### 7.2 `.github/workflows/release.yml`
- Triggers: `push` tags matching `v*` (e.g., `v0.3.0`, `v0.3.1-rc.1`).
- Permissions: `contents: write`.
- Runner: `ubuntu-22.04` (ensures compiled binaries link against `glibc <= 2.35` so they run on Debian 12, Ubuntu 22.04/24.04+, Linux Mint, Pop!_OS, Fedora, Arch, openSUSE).
- Steps:
  1. Verify `GITHUB_REF_NAME` equals `v<workspace.package.version>` from `Cargo.toml` (fail fast on mismatch).
  2. Install GPUI Linux build dependencies & Rust stable toolchain.
  3. Run full gate: `cargo test --workspace`, `100x` property checker, and mutation runner (`survived=0`).
  4. Build release binaries: `cargo build --release --workspace`.
  5. **Linkage invariant check:** run `ldd target/release/asusfanctl` and fail if output mentions `vulkan`, `wayland`, `xcb`, `x11`, `xkbcommon`, `fontconfig`, `freetype`, or `libssl`.
  6. Assemble tarball staging directory `asus-fan-setting-${TAG}-linux-x86_64/` (**without `install.sh`**):
     - `asusfanctl`, `asusfangui`
     - `systemd/asus-fan-{boot,wake,watch}.service`
     - `desktop/asusfangui.desktop.in`
     - `assets/asus-rog.png`
     - `uninstall.sh`, `LICENSE`, `README.md`
  7. Create `asus-fan-setting-${TAG}-linux-x86_64.tar.gz`, copy standalone `install.sh` alongside it, and generate `SHA256SUMS.txt` covering **both** files (`sha256sum asus-fan-setting-${TAG}-linux-x86_64.tar.gz install.sh > SHA256SUMS.txt`).
  8. Determine `IS_PRERELEASE`: `true` if tag contains `-` (`-alpha`, `-beta`, `-rc`), else `false`.
  9. Publish all **3 assets** (`asus-fan-setting-${TAG}-linux-x86_64.tar.gz`, `install.sh`, `SHA256SUMS.txt`) to GitHub Release via `softprops/action-gh-release` (or `gh release create`) with:
     - `generate_release_notes: true`
     - `prerelease: <IS_PRERELEASE>`
     - `latest: <not IS_PRERELEASE>` (`make_latest: true` so `/releases/latest` always resolves to the newest stable version).

---

## 8. Verification Strategy & Local Build Notes

1. **Automated Rust tests (`cargo test --workspace`):**
   - Unit & integration tests for `hwmon` (1/2/3-fan discovery, `temp_scale` 1 vs 1000, RPM sensors, write ordering), `curves` (rounding parity with Python, interpolation, auto-lift floor, monotonic errors), `power_mode` (KDE `power-saver` → `quiet`, read-only fallbacks), `sensors` (CPU/iGPU parsing, suspended NVIDIA dGPU never invokes `nvidia-smi`), `state` (atomic writes, `flock`, legacy v2 `factory_default.json` without `"channels"`), `controller` (all transitions & error paths), `watcher` (debounce coalescing + drift on 3rd fan), `updater` (semver comparisons, URL/redirect allowlist rejection, SHA-256 mismatch rejection for standalone `install.sh`, `SUDO_USER` validation, idempotent no-op when up to date), and `asusfanctl` CLI JSON output.
2. **Formal `100x` property verification & mutation testing:**
   - Exhaustive BFS property checker implemented in Rust covering all 6 property kinds (`state-domains`, `transition-coverage`, `strict-preconditions`, `pinned-postconditions`, `core-invariants`, `system-liveness`) plus updater invariants (URL allowlist & checksum gate).
   - Isolated mutation runner (`verify/mutate.py`) injecting single defects into temp copies, proving `survived=0`, recording authentic failing traces in `verify/red/*.txt`, and regenerating `verify/ledger.tsv` with SHA-256 hashes over Rust source files.
3. **Shell packaging checks:**
   - `bash -n install.sh uninstall.sh` plus unit assertions confirming paths, legacy cleanup, sudoers validation, and absolute desktop `Exec=`/`Icon=` rendering.
4. **Local Fedora build environment note:**
   - `rustc 1.100.1` and `cargo 1.100.1` are already installed.
   - `asus-fan-core` and `asusfanctl` compile locally with **zero** C GUI libraries.
   - Compiling `asusfangui` locally on Fedora requires installing GPUI development headers (`fontconfig-devel`, `freetype-devel`, `libxkbcommon-devel`, `libxkbcommon-x11-devel`, `wayland-devel`, `libX11-devel`, `libxcb-devel`, `xcb-util-renderutil-devel`, `vulkan-loader-devel`).

---

## 9. What Is Left to the Builder

- Exact GPUI color palette, typography sizing, border radii, and spacing tokens (as long as the window remains clean, readable on light and dark desktop environments, fixed 500px width, and compact).
- Internal widget/module split within `crates/asusfangui/src/`.
- Exact `clap` help text wording and internal test fixture helpers.
- Exact GitHub Actions `Swatinem/rust-cache` keys and compression settings.
- Exact screenshot recapture for `assets/screenshot.png` after the GPUI frontend compiles.
