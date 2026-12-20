# Contributing to asus-fan-setting

Contributions, bug reports, and pull requests are welcome!

## Reporting Issues

When reporting hardware detection or fan curve issues, please include:
1. Laptop model (`cat /sys/class/dmi/id/product_name`) and Linux kernel version (`uname -r`).
2. Output of `asus-fan-ctl status` (feel free to redact any sensitive details if present).
3. Steps to reproduce the issue and expected vs. actual behavior.

## Development Setup

The project uses only Python 3 standard library modules plus PySide6 (no extra test runners or external packages required):

```bash
git clone git@github.com:mriza/asus-fan-setting.git
cd asus-fan-setting
```

Repository layout:
- `asus_fan/` — core modules (`hwmon.py`, `curves.py`, `power_mode.py`, `state.py`, `controller.py`, `watcher.py`, `sensors.py`, `cli.py`, `gui.py`)
- `bin/` — executable entry points (`asus-fan-ctl`, `asus-fan-switcher`)
- `systemd/` — `boot`, `wake`, and `watch` unit files
- `tests/` — `unittest` suite (including headless GUI tests)
- `verify/` — `100x` exhaustive BFS property checker (`check_properties.py`), mutation runner (`mutate.py`), authentic failure traces (`red/`), and `ledger.tsv`

## Non-Negotiable Design Invariants

Every change must preserve these core constraints:
1. **Strictly read-only toward system Power Mode:** Never write to `platform_profile`, `throttle_thermal_policy`, or invoke `tuned-adm profile` / `powerprofilesctl set`.
2. **Dynamic `hwmon` detection:** Never persist `/sys/class/hwmon/hwmonN` paths statically across runs. Always match `name == "asus_custom_fan_curve"` and handle both `1` (°C) and `1000` (m°C) temperature scales.
3. **Validated atomic JSON state:** Never source state files from shell scripts; write JSON atomically (`mkstemp` → `fsync` → `os.replace`) under `fcntl.flock`.
4. **Immutable `factory_default.json`:** Normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`) must never delete or corrupt the captured factory curve backup.
5. **Battery-safe GPU polling:** Always check PCI `runtime_status` before calling `nvidia-smi` so a runtime-suspended discrete GPU is never woken up.
6. **English-only codebase and docs:** Keep all code, comments, UI text, tests, and documentation in English.

## Required Verification Before Opening a Pull Request

All checks below must pass cleanly (never run tests or `install.sh` against live `/sys/class/hwmon` during automated testing; use env overrides and `--dry-run`):

```bash
# 1. Run full unit, integration, watcher, packaging, and offscreen GUI test suite
QT_QPA_PLATFORM=offscreen python3 -m unittest discover -s tests -v

# 2. Run 100x explicit-state exhaustive property checker
python3 verify/check_properties.py

# 3. Run mutation testing (must report 0 survivors and keep verify/ledger.tsv hashes synced)
python3 verify/mutate.py
```

## Pull Request Checklist

- [ ] Followed TDD for new logic or bug fixes.
- [ ] All `unittest` suites pass under `QT_QPA_PLATFORM=offscreen`.
- [ ] `python3 verify/check_properties.py` passes all 6 exhaustive properties.
- [ ] `python3 verify/mutate.py` kills all planted defects (`survived=0`) and updates `verify/ledger.tsv`.
- [ ] Commit messages are concise and descriptive (e.g., `feat(curves): ...`, `fix(watcher): ...`, `docs: ...`).
