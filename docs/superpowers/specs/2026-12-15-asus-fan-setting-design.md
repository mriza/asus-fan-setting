# Design Specification: `asus-fan-setting` (Universal ASUS Laptop Fan Control)

- **Date:** 2026-12-15 (updated 2026-12-21 for universal 1/2/3-fan ASUS support)
- **Target Hardware:** ASUS laptops on Linux supporting `asus-nb-wmi` / `asus_custom_fan_curve` (ZenBook, VivoBook, TUF, ProArt, and ROG; 1, 2, or 3 fan channels; reference test machine: ROG Zephyrus G14 `GA401IV`, AMD Ryzen 9 4900HS + RTX 2060 Max-Q, Fedora + KDE Plasma)
- **Methodology:** `obra/superpowers` (brainstorm → design → plan → TDD → review) + `DeadInternetStudios/100x-engineer-skill` (6 verification properties + mutation/red-proof + `verify/ledger.tsv`)

---

## 1. Intent & Why

The previous v1 implementation was never adopted in daily use because its operating model was unclear and contained concrete defects (active mode was not persisted when switching profiles, detected temperature scale was unused when writing, systemd unit symlinks were broken, Power Mode changes were not monitored, and the verification ledger was manual).

This application is redesigned from scratch around a **clear, transparent, safe, and persistent operating model** to keep ASUS laptop temperatures lower than the factory curve — across boot, reboot, wake from sleep, and live Power Mode switches in KDE/system settings.

---

## 2. Goals, Non-Goals, and Anti-Goals

### Goals
1. **Dynamic `hwmon` & multi-fan detection:** During initial Setup and on every read/write/sync operation, detect the `hwmon` directory where `name == "asus_custom_fan_curve"` and discover all complete `pwm<N>` curve channels (1, 2, or 3 fans with 8 curve points each).
2. **4 Curve Profiles (CPU & GPU):**
   - `factory` (**Factory Default**): copied verbatim from `hwmon` on initial Setup.
   - `quiet` (**Quiet**): quiet and battery-friendly, with safe high-temperature ramp-up.
   - `balanced` (**Balanced**): cool and progressive without annoying noise during light Ryzen boost spikes.
   - `performance` (**Performance**): early, aggressive cooling for high CPU+GPU load and power spikes.
3. **5 User Modes (Adaptive + Manual Lock):**
   - `factory`: restores factory curves (`pwm*_enable = 2`).
   - `auto` (**Auto — Follow System Power Mode**): reads system Power Mode and applies the matching fan curve (KDE **Power Save** / `power-saver` / `quiet` → `quiet`, `balanced` → `balanced`, `performance` → `performance`).
   - `quiet`, `balanced`, `performance`: manually locks the fan curve to the selected profile without changing system Power Mode.
4. **CLI + Lightweight GUI:** One backend CLI (`asus-fan-ctl`) as the single source of truth, plus a PySide6 desktop window (`asus-fan-switcher`).
5. **Full Persistence:** User choice persists across **boot**, **reboot**, **wake from sleep**, and **real-time system Power Mode changes**.
6. **Rigorous Verification:** TDD (`python3 -m unittest` covering backend, watcher, and offscreen GUI) + `100x`-style explicit-state property checker (6 property kinds + mutation/red-run evidence + `verify/ledger.tsv`).

### Non-Goals
- Does not replace `asusd` (does not manage RGB/Aura, AniMe Matrix, GPU MUX, battery charge limits, or CPU SPL power limits).
- Does not provide an interactive drag-and-drop curve editor in v2; users inspect curve tables read-only.
- Does not provide a permanent system tray applet.

### Anti-Goals (Absolute Failures)
1. **NEVER modify or force system Power Mode (`platform_profile` / `tuned-adm` / KDE Power Management).** Access to system Power Mode is **strictly read-only**. Selecting the `performance` fan curve while the system is in `balanced` changes only the fan curve, never the system Power Mode.
2. **NEVER execute state files as shell scripts** (no `source *.env` on root-owned state). All state is validated JSON.
3. **NEVER persist `/sys/class/hwmon/hwmonN` paths statically across reboots.** Paths are always re-detected dynamically.
4. **NEVER delete or overwrite the `Factory Default` backup** during normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`).

---

## 3. Environment Constraints & Hardware Facts

Observed directly on the target machine (`ROG Zephyrus G14 GA401IV`, kernel `7.2.11`, Fedora 45):
- **Available runtimes without extra packages:** Python `3.15.2`, PySide6 `6.12.1`, `gdbus`, `busctl`, `jq`, `tuned-adm`. (`pytest` and `node` are not installed; all tests and property checkers run purely with Python 3 stdlib + PySide6.)
- **Two `hwmon` devices under `asus-nb-wmi`:**
  - `name == "asus"` (e.g., `hwmon7`): RPM sensor (`fan1_input`/`fan2_input`, labels `cpu_fan`/`gpu_fan`). Optionally read for live RPM display; **not** a curve write target.
  - `name == "asus_custom_fan_curve"` (e.g., `hwmon8`): primary read/write target with 8 `pwm1` & `pwm2` curve points plus `pwm1_enable`/`pwm2_enable`.
- **Temperature & PWM scaling:**
  - Target hardware uses **raw °C (`20`–`98`)**; some kernels expose millidegrees (`20000`–`98000`). Scale is detected dynamically (`< 1000` → scale `1`; `>= 1000` → scale `1000`) and applied on both reads and writes.
  - PWM values range **0–255** (`255` = 100%).
- **`pwm*_enable` semantics (`asus_custom_fan_curve`):**
  - `1` = custom fan curve active.
  - `2` = automatic factory curve active (disables custom override).
  - `3` = reset kernel curve buffers to factory defaults + return to mode `2`.
  - **Required write order:** write all 16 point files (`temp` & `pwm`) per channel before writing `pwm*_enable` (prevents `EINVAL`).
- **Power Mode Sources (Read-Only):**
  - Primary: `/sys/devices/platform/asus-nb-wmi/platform-profile/platform-profile-*/profile` (fallback `/sys/firmware/acpi/platform_profile`).
  - Secondary (fallback if sysfs unavailable): `tuned-adm active` or `powerprofilesctl get`.
- **Install layout:** `/opt/asus-fan-ctl/`, executable symlinks in `/usr/local/bin/`, systemd unit symlinks in `/etc/systemd/system/`, state in `/var/lib/asus-fan-ctl/`, GUI privilege config in `/etc/sudoers.d/asus-fan-ctl` (`0440`, validated via `visudo -cf`), systemwide desktop shortcut symlink in `/usr/share/applications/asus-fan-switcher.desktop`, bundled 128×128 PNG icon at `/opt/asus-fan-ctl/assets/asus-rog.png`.

---

## 4. Approaches Considered

| Option | Summary | Trade-offs | Decision |
|---|---|---|---|
| **Option 1: Unified Python Core + PySide6 GUI + Systemd Oneshot & Event Watcher** | Pure Python 3 package (`asus_fan/`) for `hwmon` detection, curve generator, atomic JSON state, Power Mode resolver, CLI, and watcher; PySide6 GUI; persistence via 2 oneshot units (`boot`, `wake`) + 1 lightweight watcher (`gdbus monitor` + sysfs poll fallback). | (+) Single language, zero duplication, safe atomic JSON, straightforward TDD and formal property checking without extra dependencies. (-) CLI startup ~30–50 ms slower than Bash. | **Chosen** |
| **Option 2: Bash Backend + Bash Watcher + PySide6 GUI** | Rewrite CLI & watcher in Bash, keep PySide6 GUI. | (+) ~5 ms CLI startup. (-) 5-mode state machine, curve interpolation, atomic writes, and formal property verification are much more fragile in Bash. | Rejected |
| **Option 3: Single Root IPC/D-Bus Daemon + CLI/GUI Clients** | Single root daemon handles boot, wake, watcher, and IPC requests from CLI/GUI. | (+) No `sudoers`, single unit. (-) IPC/polkit protocol and recovery complexity outweigh benefits for a simple, auditable personal tool. | Rejected |

---

## 5. Detailed Design

### 5.1 Package & File Structure

```text
asus-fan-setting/
├── asus_fan/
│   ├── __init__.py
│   ├── hwmon.py        # Dynamic curve & RPM hwmon detection, temp scaling, safe sysfs I/O
│   ├── curves.py       # 4 curves, pct↔pwm conversion, interpolation, auto-lift floor, validator
│   ├── power_mode.py   # Read-only Power Mode reader & normalizer, profile resolver
│   ├── state.py        # Atomic JSON storage (/var/lib/asus-fan-ctl/) + flock
│   ├── controller.py   # Orchestrates setup, set_mode, sync, status, reset
│   ├── watcher.py      # Debounced D-Bus + sysfs poll watcher
│   ├── cli.py          # CLI entry point: asus-fan-ctl
│   └── gui.py          # PySide6 GUI entry point: asus-fan-switcher
├── assets/
│   └── asus-rog.png    # Bundled 128x128 custom PNG icon
├── bin/
│   ├── asus-fan-ctl        # Executable wrapper -> python3 -m asus_fan.cli
│   └── asus-fan-switcher   # Executable wrapper -> python3 -m asus_fan.gui
├── systemd/
│   ├── asus-fan-boot.service
│   ├── asus-fan-wake.service
│   └── asus-fan-watch.service
├── desktop/
│   └── asus-fan-switcher.desktop
├── install.sh
├── uninstall.sh
├── tests/              # Unit & integration tests (python3 -m unittest)
└── verify/             # 100x property checker, mutation runner, red evidence, ledger.tsv
```

### 5.2 4-Curve Specification (8 Points, CPU `pwm1` & GPU `pwm2`)

Percentage-to-PWM conversion: `pwm = (pct * 255 + 50) // 100` (accepts integer `0..100` only).

1. **`factory` (Factory Default):** copied from `hwmon` on initial Setup to `factory_default.json` (immutable while installed).
2. **Base `quiet`, `balanced`, `performance` curves (% of 0–255):**

| Point | `quiet` (T°C → CPU% / GPU%) | `balanced` (T°C → CPU% / GPU%) | `performance` (T°C → CPU% / GPU%) |
|---|---|---|---|
| 1 | 30°C → 0% / 0% | 30°C → 20% / 20% | 30°C → 30% / 30% |
| 2 | 45°C → 12% / 12% | 45°C → 28% / 28% | 45°C → 42% / 42% |
| 3 | 55°C → 22% / 22% | 52°C → 38% / 38% | 52°C → 55% / 58% |
| 4 | 62°C → 32% / 34% | 58°C → 50% / 52% | 58°C → 68% / 70% |
| 5 | 70°C → 45% / 48% | 64°C → 65% / 68% | 65°C → 80% / 82% |
| 6 | 78°C → 60% / 62% | 70°C → 78% / 80% | 72°C → 90% / 92% |
| 7 | 85°C → 75% / 78% | 78°C → 90% / 92% | 78°C → 96% / 98% |
| 8 | 92°C → 90% / 90% | 85°C → 100% / 100% | 82°C → 100% / 100% |

3. **Safety floor during `setup` (auto-lift, never rejects setup):**
   - Every curve must pass validation: 8 points per channel, monotonic non-decreasing temps in `0..105°C`, monotonic non-decreasing PWM in `0..255`.
   - For `balanced`: at each `(T, pwm)`, apply `pwm = min(255, max(base_pwm, interp_pwm(factory, T)))`, then re-enforce monotonic non-decreasing PWM (`p[i] = max(p[i], p[i-1])`).
   - For `performance`: at each `(T, pwm)`, apply `pwm = min(255, max(base_pwm, interp_pwm(factory, T), interp_pwm(balanced, T)))`, then re-enforce monotonic non-decreasing PWM.

### 5.3 Power Mode Mapping & Resolver (Read-Only)

- `normalize_power_mode(raw) -> "quiet" | "balanced" | "performance"`:
  - `quiet`, `low-power`, `power-saver`, `powersave`, `power save`, or substring `powersave`/`quiet`/`low-power` (case-insensitive) → **`"quiet"`**
  - `balanced` or substring `balanced` → **`"balanced"`**
  - `performance`, `overboost`, `turbo`, or substring `performance`/`throughput` → **`"performance"`**
  - Empty/unknown values → safe fallback **`"balanced"`**.
- `resolve_target_profile(user_mode, system_power_mode) -> "factory" | "quiet" | "balanced" | "performance"`:
  - `"factory"` → `"factory"`
  - `"quiet" | "balanced" | "performance"` → `user_mode` (manual lock; system Power Mode is **never modified**)
  - `"auto"` → `normalize_power_mode(system_power_mode)`

### 5.4 State Machine, Guarded Transitions, Storage, & CLI

State directory: `/var/lib/asus-fan-ctl/` (test override: `ASUS_FAN_STATE_DIR`). All JSON writes are atomic (`mkstemp` → `fsync` → `os.replace`) under `flock` on `<state_dir>/.lock`.

State files:
- `factory_default.json` — original factory backup (`pwm1`, `pwm2`, `temp_scale`, `captured_at`, `system_power_mode_at_capture`).
- `profiles.json` — 3 generated curves (`quiet`, `balanced`, `performance`).
- `config.json` — `{"version": 1, "mode": "factory"|"auto"|"quiet"|"balanced"|"performance", "updated_at": "..."}`.

Transition summary:
- **`setup`:** Allowed when `UNINITIALIZED` (resets kernel buffer via `pwm*_enable = 3` if dirty `enable == 1`, captures `factory_default.json` if absent, generates `profiles.json`, saves `config.json` with `mode="factory"`, applies `factory` `enable=2`). Rejected (`AlreadyInitializedError`) when `INITIALIZED`.
- **`set-mode <m>`:** Rejected (`NotInitializedError`) when `UNINITIALIZED`; rejected (`InvalidModeError`) if `<m>` invalid. When `INITIALIZED`, writes `hwmon` first, then saves `config.json`.
- **`sync`:** Explicit no-op exit `0` (`skipped_uninitialized`) when `UNINITIALIZED`; when `INITIALIZED`, re-detects `hwmon`, resolves `config.mode` against system Power Mode, and applies target curve to `hwmon`.
- **`status [--with-curves]`:** Always allowed; prints JSON status.
- **`reset`:** Rejected (`NotInitializedError`) when `UNINITIALIZED`. When `INITIALIZED`, restores `factory_default.json` + `enable=2`, removes `config.json` & `profiles.json` (preserves `factory_default.json`).
- **`watch`:** Initial `sync` + monitors D-Bus `PowerProfiles` + sysfs `platform-profile` & `pwm*_enable` polling; `0.5s` debounce before calling `sync`.

### 5.5 Systemd Persistence (3 Units)

Stored in `/opt/asus-fan-ctl/systemd/` and symlinked into `/etc/systemd/system/`:
1. `asus-fan-boot.service` (`oneshot`, `multi-user.target`)
2. `asus-fan-wake.service` (`oneshot`, `After`/`WantedBy` `suspend`/`hibernate`/`hybrid-sleep`/`suspend-then-hibernate`)
3. `asus-fan-watch.service` (`simple`, `Restart=on-failure`)

### 5.6 GUI (`asus-fan-switcher`, PySide6)

- Calls `asus-fan-ctl status --with-curves` on open and refresh (re-detecting `hwmon`).
- When `UNINITIALIZED`: shows **Setup Fan Profiles** button, hides mode radios and Apply button, disables `Tools > Reset to Factory Default`.
- Immediately after Setup succeeds: switches directly to the 5 mode radio buttons + read-only curve preview table + Apply button without restarting.
- `Tools > Reset to Factory Default`: confirmation dialog → `reset` → returns immediately to Setup view.

### 5.7 Verification Strategy (`superpowers` TDD + `100x` Properties)

1. `python3 -m unittest discover -s tests -v` (unit, integration, watcher, packaging, and `QT_QPA_PLATFORM=offscreen` GUI tests).
2. `verify/check_properties.py` (exhaustive BFS over real `asus_fan` functions checking all 6 `100x` property kinds) + `verify/mutate.py` + authentic failing traces in `verify/red/` + `verify/ledger.tsv`.
