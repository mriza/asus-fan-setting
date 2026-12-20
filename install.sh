#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OPT_DIR="/opt/asus-fan-ctl"
STATE_DIR="/var/lib/asus-fan-ctl"
DESKTOP_LINK="/usr/share/applications/asus-fan-switcher.desktop"

if [[ $EUID -ne 0 ]]; then
    echo "Re-running with sudo..."
    exec sudo TARGET_USER="$USER" bash "$0" "$@"
fi

TARGET_USER="${TARGET_USER:-${SUDO_USER:-}}"
if [[ -z "$TARGET_USER" || "$TARGET_USER" == "root" ]]; then
    echo "Error: Unable to detect a non-root desktop user. Run as a regular user (without su -)." >&2
    exit 1
fi

IS_UPDATE=0
IS_V1_UPGRADE=0
if [[ -d "$OPT_DIR" || -e /usr/local/bin/asus-fan-ctl || -e /etc/systemd/system/asus-fan-boot.service || -e /etc/systemd/system/asus-fan-service.service ]]; then
    IS_UPDATE=1
fi
if [[ -f "$STATE_DIR/factory_backup.env" || -f "$STATE_DIR/default.env" || -f "$STATE_DIR/aggressive.env" || -f "$STATE_DIR/mode" || -f "$OPT_DIR/rog-fan-switcher.py" || -e /etc/systemd/system/asus-fan-service.service ]]; then
    IS_V1_UPGRADE=1
fi

if [[ $IS_UPDATE -eq 1 && $IS_V1_UPGRADE -eq 1 ]]; then
    echo "==> Mode: UPDATE (upgrade v1 -> v2)"
elif [[ $IS_UPDATE -eq 1 ]]; then
    echo "==> Mode: UPDATE (updating existing v2 installation)"
else
    echo "==> Mode: FRESH INSTALL"
fi

echo "==> 1. Checking PySide6 Python dependency..."
if ! python3 -c "import PySide6" &>/dev/null; then
    echo "Installing python3-pyside6 via dnf..."
    dnf install -y python3-pyside6
fi

if [[ $IS_UPDATE -eq 1 ]]; then
    echo "==> 2a. Stopping active watcher service before updating..."
    systemctl stop asus-fan-watch.service &>/dev/null || true
    systemctl stop asus-fan-watcher.service &>/dev/null || true
fi

echo "==> 2. Installing/updating package and scripts in ${OPT_DIR}/..."
mkdir -p "$OPT_DIR/asus_fan" "$OPT_DIR/assets" "$OPT_DIR/bin" "$OPT_DIR/systemd" "$OPT_DIR/desktop"
rm -rf "$OPT_DIR/asus_fan/"*
rm -f "$OPT_DIR/asus-fan-ctl" \
      "$OPT_DIR/asus-fan-service" \
      "$OPT_DIR/rog-fan-switcher.py" \
      "$OPT_DIR/asus-fan-service.service" \
      "$OPT_DIR/asus-fan-wake.service" \
      "$OPT_DIR/bin/rog-fan-switcher" \
      "$OPT_DIR/desktop/rog-fan-switcher.desktop"
cp -a "${SCRIPT_DIR}/asus_fan/"*.py "$OPT_DIR/asus_fan/"
install -m 0644 "${SCRIPT_DIR}/assets/asus-rog.png" "$OPT_DIR/assets/asus-rog.png"
install -m 0755 "${SCRIPT_DIR}/bin/asus-fan-ctl" "$OPT_DIR/bin/asus-fan-ctl"
install -m 0755 "${SCRIPT_DIR}/bin/asus-fan-switcher" "$OPT_DIR/bin/asus-fan-switcher"
install -m 0644 "${SCRIPT_DIR}/systemd/asus-fan-boot.service" "$OPT_DIR/systemd/asus-fan-boot.service"
install -m 0644 "${SCRIPT_DIR}/systemd/asus-fan-wake.service" "$OPT_DIR/systemd/asus-fan-wake.service"
install -m 0644 "${SCRIPT_DIR}/systemd/asus-fan-watch.service" "$OPT_DIR/systemd/asus-fan-watch.service"
install -m 0644 "${SCRIPT_DIR}/desktop/asus-fan-switcher.desktop" "$OPT_DIR/desktop/asus-fan-switcher.desktop"

echo "==> 3. Creating executable symlinks in /usr/local/bin/..."
rm -f /usr/local/bin/asus-fan-service /usr/local/bin/asus-fan-watcher /usr/local/bin/rog-fan-switcher
ln -sf "$OPT_DIR/bin/asus-fan-ctl" /usr/local/bin/asus-fan-ctl
ln -sf "$OPT_DIR/bin/asus-fan-switcher" /usr/local/bin/asus-fan-switcher

echo "==> 4. Configuring sudoers permissions for user '${TARGET_USER}'..."
cat << EOF > /etc/sudoers.d/asus-fan-ctl
${TARGET_USER} ALL=(root) NOPASSWD: /usr/local/bin/asus-fan-ctl
EOF
chmod 0440 /etc/sudoers.d/asus-fan-ctl
visudo -cf /etc/sudoers.d/asus-fan-ctl

echo "==> 5. Installing systemwide application menu shortcut..."
rm -f /usr/share/applications/rog-fan-switcher.desktop \
      /usr/local/share/applications/rog-fan-switcher.desktop \
      /usr/local/share/applications/asus-fan-switcher.desktop
mkdir -p /usr/share/applications
ln -sf "$OPT_DIR/desktop/asus-fan-switcher.desktop" "$DESKTOP_LINK"
desktop-file-validate "$DESKTOP_LINK" &>/dev/null || true
update-desktop-database /usr/share/applications &>/dev/null || true
update-desktop-database /usr/local/share/applications &>/dev/null || true

echo "==> 6. Handling configuration state (${STATE_DIR}/)..."
NEED_SETUP_NOTICE=0
if [[ $IS_V1_UPGRADE -eq 1 ]]; then
    mkdir -p "$STATE_DIR/legacy-v1-backup"
    for legacy_state in factory_backup.env default.env aggressive.env mode; do
        if [[ -e "${STATE_DIR}/${legacy_state}" ]]; then
            mv -f "${STATE_DIR}/${legacy_state}" "$STATE_DIR/legacy-v1-backup/${legacy_state}"
        fi
    done
    NEED_SETUP_NOTICE=1
    echo "    - Legacy v1 state files archived to ${STATE_DIR}/legacy-v1-backup/"
elif [[ -f "$STATE_DIR/config.json" && -f "$STATE_DIR/profiles.json" ]]; then
    echo "    - Existing v2 state preserved (profiles and active mode kept intact)."
fi

echo "==> 7. Installing/updating systemd units (symlinked from ${OPT_DIR}/systemd/)..."
for old_unit in asus-fan-service.service asus-fan-watcher.service asus-fan-ctl.service; do
    systemctl disable --now "$old_unit" &>/dev/null || true
    rm -f "/etc/systemd/system/${old_unit}"
done

ln -sf "$OPT_DIR/systemd/asus-fan-boot.service" /etc/systemd/system/asus-fan-boot.service
ln -sf "$OPT_DIR/systemd/asus-fan-wake.service" /etc/systemd/system/asus-fan-wake.service
ln -sf "$OPT_DIR/systemd/asus-fan-watch.service" /etc/systemd/system/asus-fan-watch.service
systemctl daemon-reload
systemctl enable asus-fan-boot.service
systemctl enable asus-fan-wake.service &>/dev/null || true
systemctl enable asus-fan-watch.service
systemctl restart asus-fan-boot.service
systemctl restart asus-fan-watch.service

echo ""
if [[ $IS_UPDATE -eq 1 ]]; then
    echo "Update complete!"
else
    echo "Installation complete!"
fi
echo "- Program installed in: ${OPT_DIR}/"
echo "- Application icon: ${OPT_DIR}/assets/asus-rog.png"
echo "- CLI/GUI symlinks: /usr/local/bin/asus-fan-ctl, /usr/local/bin/asus-fan-switcher"
echo "- Menu shortcut (systemwide): ${DESKTOP_LINK}"
echo "- Services: asus-fan-boot (boot), asus-fan-wake (wake), asus-fan-watch (power-mode & drift)"
if [[ $NEED_SETUP_NOTICE -eq 1 ]]; then
    echo "- Upgrade note (v1 -> v2): Run Setup once via the 'ASUS Fan Curve Switcher' GUI or 'sudo asus-fan-ctl setup'."
fi
echo "- Current status: $(/usr/local/bin/asus-fan-ctl status 2>/dev/null || echo 'hwmon unavailable on this machine')"
