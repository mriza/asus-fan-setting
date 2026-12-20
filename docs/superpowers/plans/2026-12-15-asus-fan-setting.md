# `asus-fan-setting` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rebuild the ASUS ROG Zephyrus G14 Gen 1 (`asus_custom_fan_curve`) fan curve manager with 4 curve sets (`Factory Default`, `Quiet`, `Balanced`, `Performance`), 5 user modes (`factory`, `auto`, `quiet`, `balanced`, `performance`), boot/wake/Power-Mode persistence, CLI + PySide6 GUI, TDD unit tests, and `100x` formal property verification.

**Architecture:** Pure Python 3 package (`asus_fan/`) with zero external dependencies beyond PySide6, atomic JSON state storage under `flock`, CLI + PySide6 GUI, 3 systemd units (`boot`, `wake`, `watch`), and an explicit-state BFS checker + mutation runner under `verify/`.

**Tech Stack:** Python 3.15 (stdlib + `unittest`), PySide6 6.12, systemd, `gdbus`, `bash` (installer/uninstaller), Git.

**Spec:** `docs/superpowers/specs/2026-12-15-asus-fan-setting-design.md`

## Global Constraints

- **Strictly read-only toward system Power Mode:** never modify `platform_profile`, `tuned-adm`, or KDE Power Management.
- **Validated JSON state:** no shell `source *.env`; all state writes are atomic (`temp → fsync → os.replace`) under `flock`.
- **Dynamic `hwmon` detection:** never hardcode `hwmonN`; require `name == "asus_custom_fan_curve"` + 8 `pwm1`/`pwm2` points, supporting both `1` (°C) and `1000` (m°C) scales.
- **Sysfs write order:** write all 16 point files per channel before writing `pwm*_enable` (`1` for custom, `2` for `factory`).
- **KDE Power Save mapping:** `Power Save` / `power-saver` / `powersave` / `low-power` / `quiet` → `"quiet"`.
- **Immutable factory backup:** `factory_default.json` is never removed by normal operations (`setup`, `set-mode`, `sync`, `watch`, `reset`).
- **Zero extra dependencies:** all tests and property checkers run with Python 3 stdlib + installed PySide6.

## Review Focus

1. **Mid-`set-mode` `hwmon` write failure (`OSError`/`EINVAL`):** `config.json` must remain unchanged if writing to `hwmon` fails (`tests/test_controller_cli.py::test_set_mode_does_not_mutate_config_on_hwmon_error`).
2. **Temperature unit differences (°C vs m°C) & decoy `hwmon` dirs (`name=asus` / unreadable):** discovery must skip non-curve devices and round-trip both scales accurately (`tests/test_hwmon.py::test_discover_skips_asus_rpm_and_unreadable`, `test_celsius_and_millidegree_roundtrip`).
3. **KDE/`tuned-adm` Power Mode variants & read-only guarantee:** all `Power Save` aliases map to `quiet`, unknown values fall back safely to `balanced`, and zero writes target Power Mode sources (`tests/test_power_mode.py::test_normalize_all_kde_and_tuned_variants`, `test_power_mode_strictly_read_only`).
4. **Concurrent execution races (boot + wake + watcher + GUI `set-mode`):** mutations are serialized by `flock` and D-Bus event bursts coalesce into one `sync` (`tests/test_state.py::test_state_lock_serializes_concurrent_writes`, `tests/test_watcher.py::test_watcher_debounces_burst_events`).
5. **Initial setup on a dirty system (`pwm*_enable == 1`):** `setup` resets kernel buffers via `pwm*_enable = 3` before capturing factory curves and fails cleanly if `3` is rejected (`tests/test_controller_cli.py::test_setup_resets_dirty_custom_curve_via_enable_3`, `test_setup_fails_cleanly_if_enable_3_rejected`).

---

## Task Checklist

- [x] **Task 0:** Git init, save spec & plan, clean old v1 files, skeleton `asus_fan/__init__.py`
- [x] **Task 1:** `asus_fan/hwmon.py` + `tests/test_hwmon.py`
- [x] **Task 2:** `asus_fan/curves.py` + `tests/test_curves.py`
- [x] **Task 3:** `asus_fan/power_mode.py` + `tests/test_power_mode.py`
- [x] **Task 4:** `asus_fan/state.py` + `tests/test_state.py`
- [x] **Task 5:** `asus_fan/controller.py` + `asus_fan/cli.py` + `bin/asus-fan-ctl` + `tests/test_controller_cli.py`
- [x] **Task 6:** `asus_fan/watcher.py` + `tests/test_watcher.py`
- [x] **Task 7:** `asus_fan/gui.py` + `bin/asus-fan-switcher` + `desktop/asus-fan-switcher.desktop` + `tests/test_gui.py`
- [x] **Task 8:** `systemd/*.service` + `install.sh` + `uninstall.sh` + `tests/test_packaging.py`
- [x] **Task 9:** `verify/check_properties.py` + `verify/mutate.py` + `verify/red/` + `verify/ledger.tsv` + `README.md` + final review
