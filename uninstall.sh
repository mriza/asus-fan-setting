#!/usr/bin/env bash
set -euo pipefail

ROOT_PREFIX=""
if [[ $EUID -ne 0 && -n "${ASUS_FAN_TEST_ROOT:-}" ]]; then
    ROOT_PREFIX="${ASUS_FAN_TEST_ROOT%/}"
elif [[ $EUID -ne 0 ]]; then
    exec sudo TARGET_USER="${TARGET_USER:-${USER:-}}" bash "$0" "$@"
fi

OPT_DIR="${ROOT_PREFIX}/opt/asus-fan-ctl"
STATE_DIR="${ROOT_PREFIX}/var/lib/asus-fan-ctl"
SYSTEMD_ETC_DIR="${ROOT_PREFIX}/etc/systemd/system"
SUDOERS_DIR="${ROOT_PREFIX}/etc/sudoers.d"
USR_LOCAL_BIN="${ROOT_PREFIX}/usr/local/bin"

TARGET_USER="${TARGET_USER:-${SUDO_USER:-}}"
TARGET_HOME=""
if [[ -n "$TARGET_USER" && "$TARGET_USER" != "root" ]]; then
    TARGET_HOME="$(getent passwd "$TARGET_USER" 2>/dev/null | cut -d: -f6 || true)"
    if [[ -n "$TARGET_HOME" && "$TARGET_HOME" == /* && -n "$ROOT_PREFIX" ]]; then
        TARGET_HOME="${ROOT_PREFIX}${TARGET_HOME}"
    fi
fi

echo "==> Restoring fan curves to Factory Default before uninstalling..."
if [[ -x "${USR_LOCAL_BIN}/asusfanctl" ]]; then
    "${USR_LOCAL_BIN}/asusfanctl" reset || true
elif [[ -x "${USR_LOCAL_BIN}/asus-fan-ctl" ]]; then
    "${USR_LOCAL_BIN}/asus-fan-ctl" reset || true
fi

echo "==> Stopping services and removing installed files..."
for unit in \
    asus-fan-boot.service \
    asus-fan-wake.service \
    asus-fan-watch.service \
    asus-fan-service.service \
    asus-fan-watcher.service \
    asus-fan-ctl.service; do
    systemctl disable --now "$unit" &>/dev/null || true
    rm -f "${SYSTEMD_ETC_DIR}/${unit}"
done
systemctl daemon-reload

rm -f "${USR_LOCAL_BIN}/asusfanctl" \
      "${USR_LOCAL_BIN}/asus-fan-ctl" \
      "${USR_LOCAL_BIN}/asus-fan-service" \
      "${USR_LOCAL_BIN}/asus-fan-watcher" \
      "${USR_LOCAL_BIN}/asus-fan-switcher" \
      "${USR_LOCAL_BIN}/rog-fan-switcher" \
      "${SUDOERS_DIR}/asusfanctl" \
      "${SUDOERS_DIR}/asus-fan-ctl" \
      "${ROOT_PREFIX}/usr/share/applications/asus-fan-switcher.desktop" \
      "${ROOT_PREFIX}/usr/local/share/applications/asus-fan-switcher.desktop" \
      "${ROOT_PREFIX}/usr/share/applications/rog-fan-switcher.desktop" \
      "${ROOT_PREFIX}/usr/local/share/applications/rog-fan-switcher.desktop"

rm -rf "$OPT_DIR"
rm -rf "$STATE_DIR"

if [[ -n "$TARGET_HOME" && -d "$TARGET_HOME" ]]; then
    rm -f "${TARGET_HOME}/.local/bin/asusfangui" \
          "${TARGET_HOME}/.local/share/icons/hicolor/128x128/apps/asusfangui.png" \
          "${TARGET_HOME}/.local/share/applications/asusfangui.desktop"
    if command -v update-desktop-database &>/dev/null; then
        update-desktop-database "${TARGET_HOME}/.local/share/applications" &>/dev/null || true
    fi
fi

if command -v update-desktop-database &>/dev/null; then
    update-desktop-database "${ROOT_PREFIX}/usr/share/applications" &>/dev/null || true
    update-desktop-database "${ROOT_PREFIX}/usr/local/share/applications" &>/dev/null || true
fi

echo "Uninstall complete. Fan curves have been restored to factory defaults."
