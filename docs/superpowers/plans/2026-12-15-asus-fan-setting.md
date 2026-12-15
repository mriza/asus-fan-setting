# `asus-fan-setting` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Membangun ulang aplikasi pengatur kurva kipas ASUS ROG Zephyrus G14 Gen 1 (`asus_custom_fan_curve`) dengan 4 set kurva (`Factory Default`, `Quiet`, `Balanced`, `Performance`), 5 mode pengguna (`factory`, `auto`, `quiet`, `balanced`, `performance`), persistensi boot/wake/perubahan Power Mode, CLI + GUI PySide6, serta verifikasi TDD dan properti formal `100x`.

**Architecture:** Paket Python 3 murni (`asus_fan/`) tanpa dependensi eksternal tambahan, penyimpanan state JSON atomik di bawah `flock`, antarmuka CLI + PySide6 GUI, 3 unit systemd (`boot`, `wake`, `watch`), serta *explicit-state BFS checker* + *mutation runner* di `verify/`.

**Tech Stack:** Python 3.15 (stdlib + `unittest`), PySide6 6.12, systemd, `gdbus`, `bash` (installer/uninstaller), Git.

**Spec:** `docs/superpowers/specs/2026-12-15-asus-fan-setting-design.md`

## Global Constraints

- **Strictly read-only toward system Power Mode:** tidak pernah memodifikasi `platform_profile`, `tuned-adm`, atau KDE Power Management.
- **State JSON tervalidasi:** tidak ada `source *.env`; seluruh penulisan state atomik (`temp → fsync → os.replace`) di bawah `flock`.
- **Deteksi `hwmon` dinamis:** tidak pernah meng-hardcode `hwmonN`; wajib cocok `name == "asus_custom_fan_curve"` + 8 titik `pwm1`/`pwm2`, mendukung skala suhu `1` (°C) maupun `1000` (m°C).
- **Urutan tulis `hwmon`:** tulis seluruh 16 file titik per channel sebelum menulis `pwm*_enable` (`1` untuk kustom, `2` untuk `factory`).
- **Pemetaan KDE Power Save:** `Power Save` / `power-saver` / `powersave` / `low-power` / `quiet` → `"quiet"`.
- **Backup pabrik immutable:** `factory_default.json` tidak pernah dihapus pada operasi normal (`setup`, `set-mode`, `sync`, `watch`, `reset`).
- **Zero extra dependencies:** semua test dan property checker berjalan dengan Python 3 stdlib + PySide6 yang sudah terpasang.

## Review Focus

1. **Kegagalan tulis `hwmon` di tengah `set-mode` (`OSError`/`EINVAL`):** `config.json` tidak boleh berubah jika penulisan `hwmon` gagal (`tests/test_controller_cli.py::test_set_mode_does_not_mutate_config_on_hwmon_error`).
2. **Perbedaan satuan suhu (°C vs m°C) & direktori `hwmon` pengecoh (`name=asus` / tidak terbaca):** deteksi wajib melewati `hwmon` non-kurva dan melakukan *round-trip* tepat untuk skala `1` dan `1000` (`tests/test_hwmon.py::test_discover_skips_asus_rpm_and_unreadable`, `test_celsius_and_millidegree_roundtrip`).
3. **Variasi nama Power Mode KDE/`tuned-adm` & larangan modifikasi Power Mode sistem:** semua alias `Power Save` harus terpetakan ke `quiet`, nilai tak dikenal *fallback* aman ke `balanced`, dan nol operasi tulis ke sumber Power Mode (`tests/test_power_mode.py::test_normalize_all_kde_and_tuned_variants`, `test_power_mode_strictly_read_only`).
4. **Balapan eksekusi bersamaan (boot + wake + watcher + GUI `set-mode`):** seluruh mutasi diserialisasi oleh `flock` dan rentetan sinyal D-Bus di-*debounce* menjadi satu `sync` (`tests/test_state.py::test_state_lock_serializes_concurrent_writes`, `tests/test_watcher.py::test_watcher_debounces_burst_events`).
5. **Setup pertama pada sistem "kotor" (`pwm*_enable == 1`):** `setup` mereset buffer kernel via `pwm*_enable = 3` sebelum menyalin pabrik dan gagal aman jika kernel menolak `3` (`tests/test_controller_cli.py::test_setup_resets_dirty_custom_curve_via_enable_3`, `test_setup_fails_cleanly_if_enable_3_rejected`).

---

## Task Checklist

- [x] **Task 0:** Git init, simpan spec & plan, bersihkan file lama, kerangka `asus_fan/__init__.py`
- [x] **Task 1:** `asus_fan/hwmon.py` + `tests/test_hwmon.py`
- [x] **Task 2:** `asus_fan/curves.py` + `tests/test_curves.py`
- [x] **Task 3:** `asus_fan/power_mode.py` + `tests/test_power_mode.py`
- [x] **Task 4:** `asus_fan/state.py` + `tests/test_state.py`
- [x] **Task 5:** `asus_fan/controller.py` + `asus_fan/cli.py` + `bin/asus-fan-ctl` + `tests/test_controller_cli.py`
- [x] **Task 6:** `asus_fan/watcher.py` + `tests/test_watcher.py`
- [x] **Task 7:** `asus_fan/gui.py` + `bin/rog-fan-switcher` + `desktop/rog-fan-switcher.desktop` + `tests/test_gui.py`
- [x] **Task 8:** `systemd/*.service` + `install.sh` + `uninstall.sh` + `tests/test_packaging.py`
- [x] **Task 9:** `verify/check_properties.py` + `verify/mutate.py` + `verify/red/` + `verify/ledger.tsv` + `README.md` + final review
