# asus-fan-setting

Universal dynamic `hwmon` fan curve controller and live CPU/GPU telemetry utility for **ASUS laptops on Linux** (`asus-nb-wmi` / `asus_custom_fan_curve` — ZenBook, VivoBook, TUF, ProArt, and ROG), built with a PySide6 desktop GUI, systemd persistence, and `100x` formal property verification.

![ASUS Fan Curve Switcher GUI](assets/screenshot.png)

## Key Features

1. **Universal dynamic `hwmon` & multi-fan detection** — automatically locates `/sys/class/hwmon/hwmon*` with `name=asus_custom_fan_curve` on every run, supports **1-, 2-, and 3-fan laptops** (`pwm1`, `pwm2`, `pwm3`, ...), discovers companion `name=asus` RPM sensors dynamically, and detects temperature scale (`°C` vs `m°C`).
2. **4 Fan Curve Profiles (per detected channel):**
   - **Factory Default** — captured verbatim from `hwmon` during initial Setup (`factory_default.json`, preserved across `reset`).
   - **Quiet** — low-noise profile for light tasks and battery use (`30°C→0%` up to `92°C→90%`).
   - **Balanced** — progressive cool curve tuned to avoid noisy CPU boost spikes (`30°C→20%` up to `85°C→100%`).
   - **Performance** — early, aggressive cooling for sustained heavy workloads (`30°C→30%` up to `82°C→100%`).
   - `Balanced` and `Performance` automatically lift any point where the laptop's captured factory curve is higher (*auto-lift safety floor*).
3. **5 User Modes (`asus-fan-ctl` & `asus-fan-switcher`):**
   - `factory` — restores the factory curves (`pwm*_enable = 2`).
   - `auto` — follows the system Power Mode (*strictly read-only*): KDE **Power Save** (`power-saver`/`quiet`) → `quiet`, `balanced` → `balanced`, `performance` → `performance`.
   - `quiet`, `balanced`, `performance` — locks the fan curve manually without changing or forcing the system Power Mode.
4. **Live CPU & GPU Telemetry (`asus-fan-ctl status` & GUI):**
   - Reads CPU temperature (`k10temp`/`coretemp`/`acpitz`), iGPU temperature (`amdgpu`/`i915`/`xe`), and all detected fan RPM sensors directly from sysfs.
   - Checks NVIDIA dGPU PCI `runtime_status` before querying `nvidia-smi` — displays `Sleeping` when suspended on battery so it never wakes the discrete GPU.
   - The `asus-fan-switcher` window auto-refreshes live temperatures and fan speeds every **2 seconds** while open and adapts its curve table columns dynamically to 1, 2, or 3 fans.
5. **Full Persistence:**
   - `asus-fan-boot.service` (reapplies on boot/reboot)
   - `asus-fan-wake.service` (reapplies on resume from suspend/hibernate)
   - `asus-fan-watch.service` (monitors D-Bus `PowerProfiles` signals + sysfs `platform-profile` & per-channel `pwm*_enable` drift with a `0.5s` debounce)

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

## Installation, Updates, Menu Shortcut, & Uninstall

### Fresh Install or Update (`./install.sh`)

`./install.sh` is **state-aware** (automatically detects whether the app is being installed fresh or updated):

```bash
./install.sh
```

- **Fresh Install:** installs the package to `/opt/asus-fan-ctl/`, creates CLI/GUI symlinks in `/usr/local/bin/` (`asus-fan-ctl`, `asus-fan-switcher`), configures `sudoers` (`/etc/sudoers.d/asus-fan-ctl`), installs the **systemwide application menu shortcut** as a symlink at `/usr/share/applications/asus-fan-switcher.desktop`, and enables `asus-fan-boot`, `asus-fan-wake`, and `asus-fan-watch`.
- **Updating an existing v2 install:** temporarily stops `asus-fan-watch.service`, replaces program files under `/opt/asus-fan-ctl/`, removes any old `rog-fan-switcher` binary/desktop symlinks seamlessly, **preserves existing v2 state** under `/var/lib/asus-fan-ctl/` (`config.json`, `profiles.json`, `factory_default.json` — no re-setup required!), and restarts the systemd services automatically.
- **Upgrading from legacy v1:** cleans up obsolete v1 files/units, archives old `.env` files to `/var/lib/asus-fan-ctl/legacy-v1-backup/`, and prompts you to run **Setup** once (`asus-fan-switcher` or `sudo asus-fan-ctl setup`).

### Systemwide Application Menu Shortcut & Icon

After running `./install.sh`, the **ASUS Fan Curve Switcher** shortcut is installed systemwide at `/usr/share/applications/asus-fan-switcher.desktop` using the bundled 128×128 PNG icon (`assets/asus-rog.png`) installed at `/opt/asus-fan-ctl/assets/asus-rog.png` for both the desktop menu and GUI window. It appears immediately in Application Launcher / KRunner (keywords: `asus`, `fan`, `cooling`, `zenbook`, `vivobook`, `tuf`, `rog`, `zephyrus`).

### Uninstall (`./uninstall.sh`)

```bash
./uninstall.sh
```

Restores **Factory Default** fan curves, disables and removes all systemd units (new and legacy), removes `/usr/local/bin/` symlinks (including legacy `rog-fan-switcher`), `sudoers` rule, desktop shortcuts in `/usr/share/applications/` and `/usr/local/share/applications/`, `/opt/asus-fan-ctl/`, and `/var/lib/asus-fan-ctl/`.

## CLI & GUI Usage

```bash
# Launch the desktop GUI (or open from the application menu / KRunner)
asus-fan-switcher

# Or control via CLI:
asus-fan-ctl status --with-curves
sudo asus-fan-ctl setup
sudo asus-fan-ctl set-mode auto          # Follow Power Mode (KDE Power Save -> Quiet)
sudo asus-fan-ctl set-mode balanced      # Lock Balanced curve
sudo asus-fan-ctl set-mode performance   # Lock Performance curve (system Power Mode stays untouched)
sudo asus-fan-ctl reset                  # Restore Factory Default & remove active config
```

## Testing & Verification (`superpowers` + `100x`)

```bash
# Unit, integration, watcher, packaging, and headless GUI tests
QT_QPA_PLATFORM=offscreen python3 -m unittest discover -s tests -v

# Explicit-state property verification (exhaustive BFS over real asus_fan code)
python3 verify/check_properties.py

# Mutation testing (injects single defects into isolated copies & updates verify/ledger.tsv)
python3 verify/mutate.py
```

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for architecture invariants, verification requirements, and pull request guidelines.

## License

Licensed under the [MIT License](LICENSE).
