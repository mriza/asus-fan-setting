#!/usr/bin/env bash
set -euo pipefail

ROOT_PREFIX=""
if [[ $EUID -ne 0 && -n "${ASUS_FAN_TEST_ROOT:-}" ]]; then
    ROOT_PREFIX="${ASUS_FAN_TEST_ROOT%/}"
elif [[ $EUID -ne 0 ]]; then
    if [[ -f "${BASH_SOURCE[0]:-}" ]]; then
        exec sudo TARGET_USER="${TARGET_USER:-${USER:-}}" bash "${BASH_SOURCE[0]}" "$@"
    else
        echo "Error: Run uninstall.sh as root (or pass a file path instead of piping stdin), e.g.:" >&2
        echo "  sudo /opt/asus-fan-ctl/uninstall.sh" >&2
        echo "  curl -fsSL https://raw.githubusercontent.com/mriza/asus-fan-setting/main/uninstall.sh | sudo TARGET_USER=\"\$USER\" bash" >&2
        exit 1
    fi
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

echo "==> 1. Stopping active watcher services before resetting fan curves..."
for watcher_unit in asus-fan-watch.service asus-fan-watcher.service; do
    systemctl stop "$watcher_unit" &>/dev/null || true
done

echo "==> 2. Restoring fan curves to Factory Default before uninstalling..."
if [[ -x "${USR_LOCAL_BIN}/asusfanctl" ]]; then
    "${USR_LOCAL_BIN}/asusfanctl" reset || true
elif [[ -x "${USR_LOCAL_BIN}/asus-fan-ctl" ]]; then
    "${USR_LOCAL_BIN}/asus-fan-ctl" reset || true
elif [[ -x "${OPT_DIR}/asus-fan-ctl" ]]; then
    "${OPT_DIR}/asus-fan-ctl" reset || true
fi

echo "==> 3. Disabling systemd units and removing installed & legacy artifacts..."
for unit in \
    asus-fan-boot.service \
    asus-fan-wake.service \
    asus-fan-watch.service \
    asus-fan-service.service \
    asus-fan-watcher.service \
    asus-fan-ctl.service \
    rog-fan-control.service; do
    systemctl disable --now "$unit" &>/dev/null || true
    rm -f "${SYSTEMD_ETC_DIR}/${unit}"
    if [[ -d "$SYSTEMD_ETC_DIR" ]]; then
        for wants_dir in "${SYSTEMD_ETC_DIR}"/*.wants; do
            [[ -d "$wants_dir" ]] || continue
            rm -f "${wants_dir}/${unit}"
        done
    fi
done
systemctl daemon-reload &>/dev/null || true

rm -f "${USR_LOCAL_BIN}/asusfanctl" \
      "${USR_LOCAL_BIN}/asus-fan-ctl" \
      "${USR_LOCAL_BIN}/asus-fan-service" \
      "${USR_LOCAL_BIN}/asus-fan-watcher" \
      "${USR_LOCAL_BIN}/asus-fan-switcher" \
      "${USR_LOCAL_BIN}/rog-fan-switcher" \
      "${SUDOERS_DIR}/asusfanctl" \
      "${SUDOERS_DIR}/asus-fan-ctl" \
      "${SUDOERS_DIR}/rog-fan-ctl" \
      "${SUDOERS_DIR}/rog-fan-switcher" \
      "${ROOT_PREFIX}/usr/share/applications/asus-fan-switcher.desktop" \
      "${ROOT_PREFIX}/usr/share/applications/rog-fan-switcher.desktop" \
      "${ROOT_PREFIX}/usr/local/share/applications/asus-fan-switcher.desktop" \
      "${ROOT_PREFIX}/usr/local/share/applications/rog-fan-switcher.desktop"

rm -rf "$OPT_DIR"
rm -rf "$STATE_DIR"

if [[ -n "$TARGET_HOME" && -d "$TARGET_HOME" ]]; then
    rm -f "${TARGET_HOME}/.local/bin/asusfangui" \
          "${TARGET_HOME}/.local/bin/asus-fan-switcher" \
          "${TARGET_HOME}/.local/bin/rog-fan-switcher" \
          "${TARGET_HOME}/.local/share/applications/asusfangui.desktop" \
          "${TARGET_HOME}/.local/share/applications/asus-fan-switcher.desktop" \
          "${TARGET_HOME}/.local/share/applications/rog-fan-switcher.desktop" \
          "${TARGET_HOME}/.local/share/icons/hicolor/128x128/apps/asusfangui.png" \
          "${TARGET_HOME}/.local/share/icons/hicolor/128x128/apps/asus-fan-switcher.png" \
          "${TARGET_HOME}/.local/share/icons/hicolor/128x128/apps/asus-rog.png" \
          "${TARGET_HOME}/.config/autostart/asusfangui.desktop"
    rm -rf "${TARGET_HOME}/.config/asusfangui"
    if command -v update-desktop-database &>/dev/null; then
        update-desktop-database "${TARGET_HOME}/.local/share/applications" &>/dev/null || true
    fi
    if command -v gtk-update-icon-cache &>/dev/null && [[ -d "${TARGET_HOME}/.local/share/icons/hicolor" ]]; then
        gtk-update-icon-cache -f -t "${TARGET_HOME}/.local/share/icons/hicolor" &>/dev/null || true
    fi
fi

if command -v update-desktop-database &>/dev/null; then
    update-desktop-database "${ROOT_PREFIX}/usr/share/applications" &>/dev/null || true
    update-desktop-database "${ROOT_PREFIX}/usr/local/share/applications" &>/dev/null || true
fi

echo "Uninstall complete. Fan curves have been restored to factory defaults and legacy artifacts removed."
