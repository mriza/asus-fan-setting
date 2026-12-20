#!/usr/bin/env bash
set -euo pipefail

OPT_DIR="/opt/asus-fan-ctl"

if [[ $EUID -ne 0 ]]; then
    exec sudo bash "$0" "$@"
fi

echo "==> Restoring fan curves to Factory Default before uninstalling..."
if [[ -x /usr/local/bin/asus-fan-ctl ]]; then
    /usr/local/bin/asus-fan-ctl reset || true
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
    rm -f "/etc/systemd/system/${unit}"
done
systemctl daemon-reload

rm -f /usr/local/bin/asus-fan-ctl \
      /usr/local/bin/asus-fan-service \
      /usr/local/bin/asus-fan-watcher \
      /usr/local/bin/asus-fan-switcher \
      /usr/local/bin/rog-fan-switcher \
      /etc/sudoers.d/asus-fan-ctl \
      /usr/share/applications/asus-fan-switcher.desktop \
      /usr/local/share/applications/asus-fan-switcher.desktop \
      /usr/share/applications/rog-fan-switcher.desktop \
      /usr/local/share/applications/rog-fan-switcher.desktop

rm -rf "$OPT_DIR"
rm -rf /var/lib/asus-fan-ctl

update-desktop-database /usr/share/applications &>/dev/null || true
update-desktop-database /usr/local/share/applications &>/dev/null || true

echo "Uninstall complete. Fan curves have been restored to factory defaults."
