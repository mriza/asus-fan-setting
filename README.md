# asus-fan-setting

Aplikasi pengatur kurva kipas CPU & GPU untuk laptop **ASUS ROG Zephyrus G14 Gen 1 (`GA401IV`, AMD Ryzen 9 4900HS)** pada Linux (`asus-nb-wmi` / `asus_custom_fan_curve`), dirancang ulang dengan metodologi `obra/superpowers` dan verifikasi properti `100x-engineer-skill`.

## Fitur Utama

1. **Deteksi `hwmon` dinamis** — otomatis menemukan direktori `/sys/class/hwmon/hwmon*` dengan `name=asus_custom_fan_curve` (dan sensor RPM `name=asus` bila tersedia) setiap kali berjalan, lengkap dengan deteksi skala suhu (`°C` vs `m°C`).
2. **4 Set Kurva Kipas (CPU `pwm1` & GPU `pwm2`):**
   - **Factory Default** — disalin utuh dari `hwmon` saat Setup pertama (`factory_default.json`, tetap terjaga saat `reset`).
   - **Quiet** — senyap untuk kerja ringan & baterai (`30°C→0%` hingga `92°C→90%`).
   - **Balanced** — progresif agresif-dingin tanpa bising *boost spike* Ryzen (`30°C→20%` hingga `85°C→100%`).
   - **Performance** — pendinginan dini & maksimal untuk beban berat (`30°C→30%` hingga `82°C→100%`).
   - Kurva `Balanced` dan `Performance` otomatis ditinggikan (*auto-lift*) bila kurva pabrik yang terbaca lebih tinggi pada suhu tertentu.
3. **5 Mode Pilihan Pengguna (`asus-fan-ctl` & `rog-fan-switcher`):**
   - `factory` — kembali ke kurva pabrik (`pwm*_enable = 2`).
   - `auto` — mengikuti Power Mode sistem (*read-only*): KDE **Power Save** (`power-saver`/`quiet`) → `quiet`, `balanced` → `balanced`, `performance` → `performance`.
   - `quiet`, `balanced`, `performance` — mengunci kurva kipas secara manual tanpa memaksa perubahan Power Mode sistem.
4. **Persistensi Penuh:**
   - `asus-fan-boot.service` (saat boot/reboot)
   - `asus-fan-wake.service` (saat bangun dari suspend/hibernate)
   - `asus-fan-watch.service` (memantau sinyal D-Bus `PowerProfiles` + `platform-profile` & *drift* `pwm*_enable` dengan jeda *debounce* `0.5s`)

## Instalasi Baru, Update, Shortcut Menu, & Uninstall

### Instalasi Baru atau Update (`./install.sh`)

Skrip `./install.sh` bersifat **state-aware** (mendeteksi apakah aplikasi belum pernah dipasang atau sudah terpasang sebelumnya):

```bash
./install.sh
```

- **Instalasi Baru:** memasang paket ke `/opt/asus-fan-ctl/`, membuat symlink CLI/GUI di `/usr/local/bin/`, memasang aturan `sudoers` (`/etc/sudoers.d/asus-fan-ctl`), memasang **shortcut menu aplikasi systemwide** sebagai symlink di `/usr/share/applications/rog-fan-switcher.desktop`, serta mengaktifkan unit systemd `asus-fan-boot`, `asus-fan-wake`, dan `asus-fan-watch`.
- **Update dari instalasi v2 yang sudah ada:** menghentikan sementara `asus-fan-watch.service`, mengganti file program di `/opt/asus-fan-ctl/`, mempertahankan state profil & mode di `/var/lib/asus-fan-ctl/` (`config.json`, `profiles.json`, `factory_default.json`), lalu me-restart service secara otomatis.
- **Upgrade dari v1 lama:** membersihkan berkas/unit v1 lama, mengarsipkan berkas `.env` lama ke `/var/lib/asus-fan-ctl/legacy-v1-backup/`, lalu setelah selesai cukup jalankan **Setup** sekali lagi (`rog-fan-switcher` atau `sudo asus-fan-ctl setup`).

### Shortcut Menu Aplikasi (Systemwide) & Ikon Custom

Setelah `./install.sh`, shortcut **ROG Fan Curve Switcher** terpasang secara systemwide di `/usr/share/applications/rog-fan-switcher.desktop` menggunakan ikon PNG ringan 128×128 (`assets/asus-rog.png`) yang dipasang di `/opt/asus-fan-ctl/assets/asus-rog.png` untuk menu desktop maupun ikon jendela GUI, dan langsung muncul di Application Launcher / KRunner (kata kunci: `ROG Fan Curve Switcher`, `asus`, `fan`, `kipas`).

### Uninstall (`./uninstall.sh`)

```bash
./uninstall.sh
```

Mengembalikan kurva kipas ke **Factory Default**, menonaktifkan serta menghapus semua service systemd (baru maupun lama), menghapus symlink `/usr/local/bin/`, izin sudoers, shortcut menu di `/usr/share/applications/` (dan `/usr/local/share/applications/` bila ada), `/opt/asus-fan-ctl/`, dan `/var/lib/asus-fan-ctl/`.

## Penggunaan CLI & GUI

```bash
# Buka antarmuka grafis (atau lewat menu aplikasi / KRunner)
rog-fan-switcher

# Atau via CLI:
asus-fan-ctl status --with-curves
sudo asus-fan-ctl setup
sudo asus-fan-ctl set-mode auto          # Ikuti Power Mode (KDE Power Save -> Quiet)
sudo asus-fan-ctl set-mode balanced      # Kunci kurva Balanced
sudo asus-fan-ctl set-mode performance   # Kunci kurva Performance (Power Mode sistem tetap tidak diubah)
sudo asus-fan-ctl reset                  # Kembalikan Factory Default & hapus config aktif
```

## Pengujian & Verifikasi (`superpowers` + `100x`)

```bash
# Unit, integrasi, watcher, packaging, dan GUI headless tests
QT_QPA_PLATFORM=offscreen python3 -m unittest discover -s tests -v

# Verifikasi properti eksplisit (BFS exhaustive atas fungsi nyata asus_fan)
python3 verify/check_properties.py

# Uji mutasi (menyuntikkan cacat tunggal di salinan terisolasi & memperbarui verify/ledger.tsv)
python3 verify/mutate.py
```
