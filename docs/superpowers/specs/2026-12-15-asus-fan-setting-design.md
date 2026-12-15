# Desain Aplikasi: `asus-fan-setting` (ASUS ROG Zephyrus G14 Fan Control)

- **Tanggal:** 2026-12-15
- **Target Hardware Utama:** ASUS ROG Zephyrus G14 Gen 1 (`GA401IV`, AMD Ryzen 9 4900HS + RTX 2060 Max-Q), Linux `asus-nb-wmi` / `asus_custom_fan_curve` (Fedora + KDE Plasma + `tuned-adm`/`tuned-ppd`)
- **Metodologi:** `obra/superpowers` (brainstorm → design → plan → TDD → review) + `DeadInternetStudios/100x-engineer-skill` (6 properti verifikasi + mutation/red-proof + `verify/ledger.tsv`)

---

## 1. Tujuan & Alasan (Intent & Why)

Versi sebelumnya belum dipakai karena model kerjanya belum jelas dan memiliki beberapa cacat nyata (mode aktif tidak tersimpan saat diterapkan, skala suhu terdeteksi namun tidak digunakan saat menulis, symlink unit systemd rusak, belum memantau perubahan Power Mode, serta ledger verifikasi masih manual).

Aplikasi ini dirancang ulang dari awal agar memiliki **model kerja yang jelas, transparan, aman, dan persisten** untuk menjaga suhu laptop ASUS lebih dingin dibanding kurva pabrik — saat boot, reboot, wake from sleep, maupun saat pengguna mengganti Power Mode di KDE/sistem.

---

## 2. Goals, Non-Goals, dan Anti-Goals

### Goals
1. **Deteksi `hwmon` dinamis:** Saat Setup awal dan di setiap operasi baca/tulis/sync, aplikasi mendeteksi folder `hwmon` dengan `name == "asus_custom_fan_curve"` dan 8 titik kurva untuk `pwm1` (CPU) serta `pwm2` (GPU).
2. **4 Set Kurva (CPU & GPU):**
   - `factory` (**Factory Default**): disalin dari `hwmon` pada Setup pertama kali.
   - `quiet` (**Quiet**): senyap dan hemat baterai, tetap aman pada suhu tinggi.
   - `balanced` (**Balanced**): agresif-dingin namun halus dan tidak terlalu berisik saat *boost spike* ringan Ryzen.
   - `performance` (**Performance**): pendinginan dini dan agresif untuk lonjakan beban & daya CPU+GPU.
3. **5 Mode Pilihan Pengguna (Adaptif + Kunci Manual):**
   - `factory`: mengembalikan kurva pabrik (`pwm*_enable = 2`).
   - `auto` (**Otomatis — Ikuti Power Mode**): membaca Power Mode sistem dan otomatis menerapkan kurva kipas yang sesuai (KDE **Power Save** / `power-saver` / `quiet` → `quiet`, `balanced` → `balanced`, `performance` → `performance`).
   - `quiet`, `balanced`, `performance`: mengunci kurva kipas secara manual ke profil tersebut, tanpa mengubah Power Mode sistem.
4. **Antarmuka CLI + GUI Ringan:** Satu CLI backend (`asus-fan-ctl`) sebagai sumber kebenaran tunggal + jendela desktop PySide6 (`rog-fan-switcher`).
5. **Persistensi Penuh:** Pilihan mode pengguna tetap bertahan saat **boot**, **reboot**, **wake from sleep**, dan **perubahan Power Mode sistem** secara *real-time*.
6. **Verifikasi Ketat:** TDD (`python3 -m unittest` mencakup backend, watcher, dan GUI *offscreen*) + *explicit-state property checker* ala `100x` (6 jenis properti + bukti *mutation/red-run* + `verify/ledger.tsv`).

### Non-Goals
- Tidak menggantikan `asusd` (tidak mengatur RGB/Aura, AniMe Matrix, GPU MUX, charge limit, atau power limit CPU/SPL).
- Tidak menyediakan editor grafik kurva interaktif (drag-and-drop) pada versi ini; pengguna dapat meninjau tabel kurva secara *read-only*.
- Tidak menyediakan *system tray applet* permanen.

### Anti-Goals (Kegagalan Mutlak)
1. **DILARANG mengubah atau memaksa Power Mode sistem (`platform_profile` / `tuned-adm` / KDE Power Management).** Akses ke Power Mode sistem bersifat **strictly read-only**. Memilih kurva kipas `performance` saat sistem di `balanced` hanya mengubah kurva kipas, bukan Power Mode sistem.
2. **DILARANG mengeksekusi file state sebagai skrip shell** (tidak ada `source *.env` pada state yang dijalankan sebagai root). Seluruh state disimpan dalam JSON tervalidasi.
3. **DILARANG menyimpan path `/sys/class/hwmon/hwmonN` secara statis antar-boot.** Path selalu dideteksi ulang secara dinamis.
4. **DILARANG menghapus atau merusak backup `Factory Default`** pada operasi normal (`setup`, `set-mode`, `sync`, `watch`, `reset`).

---

## 3. Batasan Lingkungan & Fakta Hardware (Constraints)

Berdasarkan pemeriksaan langsung pada perangkat target (`ROG Zephyrus G14 GA401IV`, kernel `7.2.11`, Fedora 45):
- **Runtime tersedia tanpa paket tambahan:** Python `3.15.2`, PySide6 `6.12.1`, `gdbus`, `busctl`, `jq`, `tuned-adm`. (`pytest` dan `node` tidak terpasang; seluruh test dan property checker berjalan murni dengan Python 3 stdlib + PySide6.)
- **Dua `hwmon` di bawah `asus-nb-wmi`:**
  - `name == "asus"` (mis. `hwmon7`): sensor RPM (`fan1_input`/`fan2_input`, label `cpu_fan`/`gpu_fan`). Opsional dibaca untuk menampilkan RPM live; **bukan** target tulis kurva.
  - `name == "asus_custom_fan_curve"` (mis. `hwmon8`): target utama baca/tulis 8 titik `pwm1` & `pwm2` serta `pwm1_enable`/`pwm2_enable`.
- **Skala suhu & PWM:**
  - Mesin target memakai **°C langsung (`20`–`98`)**; beberapa versi kernel lain memakai miliderajat (`20000`–`98000`). Deteksi skala suhu dilakukan dinamis (`< 1000` → skala `1`; `>= 1000` → skala `1000`) dan selalu diterapkan saat membaca maupun menulis.
  - Nilai PWM berada di rentang **0–255** (`255` = 100%).
- **Semantik `pwm*_enable` (`asus_custom_fan_curve`):**
  - `1` = kurva kustom aktif.
  - `2` = mode otomatis pabrik (menonaktifkan override kustom).
  - `3` = reset buffer titik kurva kernel ke nilai pabrik + kembali ke mode `2`.
  - **Urutan tulis wajib:** tulis seluruh 16 file titik (`temp` & `pwm`) per channel terlebih dahulu sebelum menulis `pwm*_enable` (mencegah `EINVAL`).
- **Sumber Power Mode (Read-Only):**
  - Primer: `/sys/devices/platform/asus-nb-wmi/platform-profile/platform-profile-*/profile` (fallback `/sys/firmware/acpi/platform_profile`).
  - Sekunder (fallback jika sysfs tidak tersedia): `tuned-adm active` atau `powerprofilesctl get`.
- **Lokasi pemasangan:** `/opt/asus-fan-ctl/`, symlink eksekutabel di `/usr/local/bin/`, symlink unit systemd di `/etc/systemd/system/`, state di `/var/lib/asus-fan-ctl/`, izin GUI lewat `/etc/sudoers.d/asus-fan-ctl` (`0440`, divalidasi `visudo -cf`).

---

## 4. Pendekatan yang Dipertimbangkan (Approaches)

| Opsi | Ringkasan | Trade-off | Keputusan |
|---|---|---|---|
| **Opsi 1: Core Python Terpadu + PySide6 GUI + Systemd Oneshot & Event Watcher** | Paket Python 3 murni (`asus_fan/`) untuk deteksi `hwmon`, generator kurva, state JSON atomik, resolver Power Mode, CLI, dan watcher; GUI PySide6; persistensi via 2 oneshot (`boot`, `wake`) + 1 watcher ringan (`gdbus monitor` + fallback poll sysfs). | (+) Satu bahasa, nol duplikasi, JSON aman & atomik, sangat mudah diuji TDD & diverifikasi propertinya tanpa dependensi baru. (-) Startup CLI ~30–50 ms lebih lambat dari Bash. | **Dipilih** |
| **Opsi 2: Backend Bash + Watcher Bash + GUI PySide6** | Menulis ulang CLI & watcher dalam Bash, GUI tetap PySide6. | (+) Startup CLI ~5 ms. (-) State machine 5 mode, interpolasi kurva, penulisan atomik, dan property checker formal jauh lebih rapuh di Bash. | Ditolak |
| **Opsi 3: Satu Daemon Root IPC/D-Bus + Klien GUI/CLI** | Satu daemon root menangani boot, wake, watcher, dan IPC dari GUI/CLI. | (+) Tanpa `sudoers`, cukup 1 service. (-) Kompleksitas protokol IPC/polkit & recovery melampaui kebutuhan aplikasi personal yang sederhana dan transparan. | Ditolak |

---

## 5. Desain Rinci

### 5.1 Struktur Paket & File

```text
asus-fan-setting/
├── asus_fan/
│   ├── __init__.py
│   ├── hwmon.py        # Deteksi hwmon kurva & RPM, skala suhu, baca/tulis aman
│   ├── curves.py       # 4 kurva, konversi pct↔pwm, interpolasi, safety floor, validator
│   ├── power_mode.py   # Pembaca & normalizer Power Mode (read-only), profile resolver
│   ├── state.py        # Penyimpanan JSON atomik (/var/lib/asus-fan-ctl/) + flock
│   ├── controller.py   # Orkestrasi setup, set_mode, sync, status, reset
│   ├── watcher.py      # Event watcher D-Bus + fallback poll sysfs dengan debounce
│   ├── cli.py          # Entry point CLI: asus-fan-ctl
│   └── gui.py          # Entry point GUI PySide6: rog-fan-switcher
├── bin/
│   ├── asus-fan-ctl        # Wrapper eksekutabel → python3 -m asus_fan.cli
│   └── rog-fan-switcher    # Wrapper eksekutabel → python3 -m asus_fan.gui
├── systemd/
│   ├── asus-fan-boot.service
│   ├── asus-fan-wake.service
│   └── asus-fan-watch.service
├── desktop/
│   └── rog-fan-switcher.desktop
├── install.sh
├── uninstall.sh
├── tests/              # Unit & integration test (python3 -m unittest)
└── verify/             # 100x property checker, mutation runner, red evidence, ledger.tsv
```

### 5.2 Spesifikasi 4 Set Kurva (8 Titik, CPU `pwm1` & GPU `pwm2`)

Konversi persen ke PWM: `pwm = (pct * 255 + 50) // 100` (hanya menerima integer `0..100`).

1. **`factory` (Factory Default):** disalin dari `hwmon` pada Setup pertama kali ke `factory_default.json` (immutable selama aplikasi terpasang).
2. **Kurva dasar `quiet`, `balanced`, `performance` (persentase % terhadap 0–255):**

| Titik | `quiet` (T°C → CPU% / GPU%) | `balanced` (T°C → CPU% / GPU%) | `performance` (T°C → CPU% / GPU%) |
|---|---|---|---|
| 1 | 30°C → 0% / 0% | 30°C → 20% / 20% | 30°C → 30% / 30% |
| 2 | 45°C → 12% / 12% | 45°C → 28% / 28% | 45°C → 42% / 42% |
| 3 | 55°C → 22% / 22% | 52°C → 38% / 38% | 52°C → 55% / 58% |
| 4 | 62°C → 32% / 34% | 58°C → 50% / 52% | 58°C → 68% / 70% |
| 5 | 70°C → 45% / 48% | 64°C → 65% / 68% | 65°C → 80% / 82% |
| 6 | 78°C → 60% / 62% | 70°C → 78% / 80% | 72°C → 90% / 92% |
| 7 | 85°C → 75% / 78% | 78°C → 90% / 92% | 78°C → 96% / 98% |
| 8 | 92°C → 90% / 90% | 85°C → 100% / 100% | 82°C → 100% / 100% |

3. **Jaminan keamanan saat generasi kurva di `setup` (auto-lift, tidak menolak setup):**
   - Setiap kurva wajib lulus validasi: tepat 8 titik per channel, suhu monotonik non-menurun dalam `0..105°C`, PWM monotonik non-menurun dalam `0..255`.
   - Untuk `balanced`: pada setiap titik `(T, pwm)`, nilai di-**auto-lift** dengan `pwm = min(255, max(base_pwm, interp_pwm(factory, T)))`, lalu monotonisitas ditegakkan ulang (`p[i] = max(p[i], p[i-1])`).
   - Untuk `performance`: pada setiap titik `(T, pwm)`, nilai di-**auto-lift** dengan `pwm = min(255, max(base_pwm, interp_pwm(factory, T), interp_pwm(balanced, T)))`, lalu monotonisitas ditegakkan ulang.

### 5.3 Pemetaan Power Mode & Resolver (Read-Only)

- `normalize_power_mode(raw) -> "quiet" | "balanced" | "performance"`:
  - `quiet`, `low-power`, `power-saver`, `powersave`, `power save`, atau substring `powersave`/`quiet`/`low-power` (case-insensitive) → **`"quiet"`**
  - `balanced` atau substring `balanced` → **`"balanced"`**
  - `performance`, `overboost`, `turbo`, atau substring `performance`/`throughput` → **`"performance"`**
  - Nilai kosong/tak dikenal → fallback aman **`"balanced"`**.
- `resolve_target_profile(user_mode, system_power_mode) -> "factory" | "quiet" | "balanced" | "performance"`:
  - `"factory"` → `"factory"`
  - `"quiet" | "balanced" | "performance"` → `user_mode` (kunci manual; Power Mode sistem **tidak pernah diubah**)
  - `"auto"` → `normalize_power_mode(system_power_mode)`

### 5.4 State Machine, Transisi Terjaga, Penyimpanan, & CLI

Direktori state: `/var/lib/asus-fan-ctl/` (override uji: `ASUS_FAN_STATE_DIR`). Seluruh penulisan JSON dilakukan atomik (`write temp` → `fsync` → `os.replace`) di bawah `flock` pada `<state_dir>/.lock`.

File state:
- `factory_default.json` — backup pabrik asli (`pwm1`, `pwm2`, `temp_scale`, `captured_at`, `system_power_mode_at_capture`).
- `profiles.json` — 3 kurva tergenerasi (`quiet`, `balanced`, `performance`).
- `config.json` — `{"version": 1, "mode": "factory"|"auto"|"quiet"|"balanced"|"performance", "updated_at": "..."}`.

Tabel transisi lengkap:
- **`setup`:** Diizinkan saat `UNINITIALIZED` (reset kernel buffer via `3` jika `pwm*_enable == 1`, tangkap `factory_default.json` jika belum ada, bangun `profiles.json`, simpan `config.json` mode=`"factory"`, terapkan `factory` `enable=2`). Ditolak (`AlreadyInitializedError`) saat `INITIALIZED`.
- **`set-mode <m>`:** Ditolak (`NotInitializedError`) saat `UNINITIALIZED`; ditolak (`InvalidModeError`) jika `<m>` tak valid. Saat `INITIALIZED`, tulis `hwmon` terlebih dahulu, baru simpan `config.json`.
- **`sync`:** No-op exit `0` (`skipped_uninitialized`) saat `UNINITIALIZED`; saat `INITIALIZED`, re-deteksi `hwmon`, resolve `config.mode` dengan Power Mode sistem, dan terapkan ke `hwmon`.
- **`status [--with-curves]`:** Selalu diizinkan; cetak JSON status lengkap.
- **`reset`:** Ditolak (`NotInitializedError`) saat `UNINITIALIZED`. Saat `INITIALIZED`, pulihkan `factory_default.json` + `enable=2`, hapus `config.json` & `profiles.json` (pertahankan `factory_default.json`).
- **`watch`:** Sync awal + pantau D-Bus `PowerProfiles` + fallback poll sysfs `platform-profile` & `pwm*_enable`; debounce `0.5s` lalu panggil `sync`.

### 5.5 Persistensi Systemd (3 Unit)

Disimpan di `/opt/asus-fan-ctl/systemd/` dan di-symlink ke `/etc/systemd/system/`:
1. `asus-fan-boot.service` (`oneshot`, `multi-user.target`)
2. `asus-fan-wake.service` (`oneshot`, `After`/`WantedBy` `suspend`/`hibernate`/`hybrid-sleep`/`suspend-then-hibernate`)
3. `asus-fan-watch.service` (`simple`, `Restart=on-failure`)

### 5.6 Antarmuka GUI (`rog-fan-switcher`, PySide6)

- Memanggil `asus-fan-ctl status --with-curves` saat dibuka & refresh (deteksi ulang `hwmon`).
- Saat `UNINITIALIZED`: tombol **Setup Profil Kipas** tampil, mode & tombol Terapkan tersembunyi, `Tools > Reset ke Factory Default` nonaktif.
- Tepat setelah Setup berhasil: langsung beralih menampilkan 5 radio button + pratinjau tabel kurva + tombol Terapkan tanpa perlu restart.
- `Tools > Reset ke Factory Default`: konfirmasi → `reset` → kembali ke tampilan Setup.

### 5.7 Strategi Verifikasi (`superpowers` TDD + `100x` Properties)

1. `python3 -m unittest discover -s tests -v` (mencakup unit, integrasi, watcher, packaging, dan GUI `QT_QPA_PLATFORM=offscreen`).
2. `verify/check_properties.py` (BFS exhaustive 6 properti `100x` pada fungsi nyata `asus_fan`) + `verify/mutate.py` + bukti merah asli `verify/red/` + `verify/ledger.tsv`.
