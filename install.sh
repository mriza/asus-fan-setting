#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OPT_DIR="/opt/asus-fan-ctl"

if [[ $EUID -ne 0 ]]; then
    echo "Menjalankan ulang dengan sudo..."
    exec sudo TARGET_USER="$USER" bash "$0" "$@"
fi

TARGET_USER="${TARGET_USER:-${SUDO_USER:-}}"
if [[ -z "$TARGET_USER" || "$TARGET_USER" == "root" ]]; then
    echo "Error: Tidak dapat mendeteksi user desktop non-root. Jalankan sebagai user biasa (tanpa su -)." >&2
    exit 1
fi

echo "==> 1. Memeriksa dependensi Python PySide6..."
if ! python3 -c "import PySide6" &>/dev/null; then
    echo "Menginstal python3-pyside6 via dnf..."
    dnf install -y python3-pyside6
fi

echo "==> 2. Memasang paket dan skrip ke ${OPT_DIR}/..."
mkdir -p "$OPT_DIR/asus_fan" "$OPT_DIR/bin" "$OPT_DIR/systemd" "$OPT_DIR/desktop"
rm -rf "$OPT_DIR/asus_fan/"*
rm -f "$OPT_DIR/asus-fan-ctl" \
      "$OPT_DIR/asus-fan-service" \
      "$OPT_DIR/rog-fan-switcher.py" \
      "$OPT_DIR/asus-fan-service.service" \
      "$OPT_DIR/asus-fan-wake.service"
cp -a "${SCRIPT_DIR}/asus_fan/"*.py "$OPT_DIR/asus_fan/"
install -m 0755 "${SCRIPT_DIR}/bin/asus-fan-ctl" "$OPT_DIR/bin/asus-fan-ctl"
install -m 0755 "${SCRIPT_DIR}/bin/rog-fan-switcher" "$OPT_DIR/bin/rog-fan-switcher"
install -m 0644 "${SCRIPT_DIR}/systemd/asus-fan-boot.service" "$OPT_DIR/systemd/asus-fan-boot.service"
install -m 0644 "${SCRIPT_DIR}/systemd/asus-fan-wake.service" "$OPT_DIR/systemd/asus-fan-wake.service"
install -m 0644 "${SCRIPT_DIR}/systemd/asus-fan-watch.service" "$OPT_DIR/systemd/asus-fan-watch.service"
install -m 0644 "${SCRIPT_DIR}/desktop/rog-fan-switcher.desktop" "$OPT_DIR/desktop/rog-fan-switcher.desktop"

echo "==> 3. Membuat symlink eksekutabel ke /usr/local/bin/..."
rm -f /usr/local/bin/asus-fan-service /usr/local/bin/asus-fan-watcher
ln -sf "$OPT_DIR/bin/asus-fan-ctl" /usr/local/bin/asus-fan-ctl
ln -sf "$OPT_DIR/bin/rog-fan-switcher" /usr/local/bin/rog-fan-switcher

echo "==> 4. Mengonfigurasi izin sudoers untuk user '${TARGET_USER}'..."
cat << EOF > /etc/sudoers.d/asus-fan-ctl
${TARGET_USER} ALL=(root) NOPASSWD: /usr/local/bin/asus-fan-ctl
EOF
chmod 0440 /etc/sudoers.d/asus-fan-ctl
visudo -cf /etc/sudoers.d/asus-fan-ctl

echo "==> 5. Memasang desktop entry..."
mkdir -p /usr/local/share/applications
install -m 0644 "$OPT_DIR/desktop/rog-fan-switcher.desktop" /usr/local/share/applications/rog-fan-switcher.desktop
update-desktop-database /usr/local/share/applications &>/dev/null || true

echo "==> 6. Memasang service systemd (symlink dari ${OPT_DIR}/systemd/)..."
for old_unit in asus-fan-service.service asus-fan-watcher.service asus-fan-ctl.service; do
    systemctl disable --now "$old_unit" &>/dev/null || true
    rm -f "/etc/systemd/system/${old_unit}"
done

ln -sf "$OPT_DIR/systemd/asus-fan-boot.service" /etc/systemd/system/asus-fan-boot.service
ln -sf "$OPT_DIR/systemd/asus-fan-wake.service" /etc/systemd/system/asus-fan-wake.service
ln -sf "$OPT_DIR/systemd/asus-fan-watch.service" /etc/systemd/system/asus-fan-watch.service
systemctl daemon-reload
systemctl enable --now asus-fan-boot.service
systemctl enable asus-fan-wake.service &>/dev/null || true
systemctl enable --now asus-fan-watch.service

echo ""
echo "Instalasi selesai!"
echo "- Program terpasang di: ${OPT_DIR}/"
echo "- Symlink CLI/GUI: /usr/local/bin/asus-fan-ctl, /usr/local/bin/rog-fan-switcher"
echo "- Service: asus-fan-boot (boot), asus-fan-wake (wake), asus-fan-watch (power-mode & drift)"
echo "- Status saat ini: $(/usr/local/bin/asus-fan-ctl status 2>/dev/null || echo 'hwmon tidak tersedia pada mesin ini')"
