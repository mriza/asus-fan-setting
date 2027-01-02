%{?!app_version:%define app_version 0.10.0}
%define debug_package %{nil}

Name:           asus-fan-setting
Version:        %{app_version}
Release:        1
Summary:        ASUS fan curve and battery charge limit manager for Linux
License:        MIT
URL:            https://github.com/mriza/asus-fan-setting
AutoReq: yes
Requires: sudo, systemd
ExclusiveArch: x86_64

%description
System-wide daemon, CLI (asusfanctl), and desktop GUI/tray switcher
(asusfangui) for ASUS laptops running Linux. Supports Factory Default,
Auto Power Mode, Quiet, Balanced, Performance, and custom fan curves
plus battery charge limit control.

%prep
# Binaries and assets are pre-staged in %{_sourcedir} by CI/release workflows.

%build
# Pre-built release binaries are staged in %{_sourcedir}.

%install
install -D -m 0755 "%{_sourcedir}/asusfanctl" "%{buildroot}/usr/bin/asusfanctl"
install -D -m 0755 "%{_sourcedir}/asusfangui" "%{buildroot}/usr/bin/asusfangui"
install -D -m 0644 "%{_sourcedir}/asus-fan-boot.service" "%{buildroot}/usr/lib/systemd/system/asus-fan-boot.service"
install -D -m 0644 "%{_sourcedir}/asus-fan-wake.service" "%{buildroot}/usr/lib/systemd/system/asus-fan-wake.service"
install -D -m 0644 "%{_sourcedir}/asus-fan-watch.service" "%{buildroot}/usr/lib/systemd/system/asus-fan-watch.service"
install -D -m 0644 "%{_sourcedir}/asusfangui.desktop" "%{buildroot}/usr/share/applications/asusfangui.desktop"
install -D -m 0644 "%{_sourcedir}/asusfangui.png" "%{buildroot}/usr/share/icons/hicolor/128x128/apps/asusfangui.png"
install -D -m 0440 "%{_sourcedir}/sudoers" "%{buildroot}/etc/sudoers.d/asusfanctl"

%pre
if [ "$1" -eq 1 ]; then
    if [ -e /opt/asus-fan-ctl ] || [ -L /opt/asus-fan-ctl ] \
        || [ -e /usr/local/bin/asusfanctl ] || [ -L /usr/local/bin/asusfanctl ] \
        || [ -e /usr/local/bin/asus-fan-ctl ] || [ -L /usr/local/bin/asus-fan-ctl ]; then
        cat >&2 <<'EOF'
asus-fan-setting: an existing manual installation was detected (/opt/asus-fan-ctl,
/usr/local/bin/asusfanctl, or /usr/local/bin/asus-fan-ctl).

To preserve saved fan profiles or the battery charge limit, back up
/var/lib/asus-fan-ctl first. Then remove the manual installation with:
  sudo /usr/local/bin/asusfanctl uninstall
before installing this .rpm package.
EOF
        exit 1
    fi
fi

%post
getent group asusfan >/dev/null || groupadd -r asusfan || true

if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    systemctl enable asus-fan-boot.service asus-fan-wake.service asus-fan-watch.service || true
    systemctl restart asus-fan-boot.service || true
    systemctl restart asus-fan-watch.service || true
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v touch >/dev/null 2>&1; then
    touch -c /usr/share/icons/hicolor || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor || true
fi

%preun
# RPM runs the new post-install script before the old pre-uninstall script on upgrade,
# so stop/disable/reset only on full erase ($1 -eq 0).
if [ "$1" -eq 0 ]; then
    if [ -d /run/systemd/system ]; then
        systemctl stop asus-fan-boot.service asus-fan-wake.service asus-fan-watch.service || true
        systemctl disable asus-fan-boot.service asus-fan-wake.service asus-fan-watch.service || true
    fi
    if [ -f /var/lib/asus-fan-ctl/factory_default.json ] && [ -x /usr/bin/asusfanctl ]; then
        /usr/bin/asusfanctl reset || true
    fi
fi

%postun
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
fi

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications || true
fi
if command -v touch >/dev/null 2>&1; then
    touch -c /usr/share/icons/hicolor || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t /usr/share/icons/hicolor || true
fi

%files
%attr(0755,root,root) /usr/bin/asusfanctl
%attr(0755,root,root) /usr/bin/asusfangui
%attr(0644,root,root) /usr/lib/systemd/system/asus-fan-boot.service
%attr(0644,root,root) /usr/lib/systemd/system/asus-fan-wake.service
%attr(0644,root,root) /usr/lib/systemd/system/asus-fan-watch.service
%attr(0644,root,root) /usr/share/applications/asusfangui.desktop
%attr(0644,root,root) /usr/share/icons/hicolor/128x128/apps/asusfangui.png
%attr(0440,root,root) /etc/sudoers.d/asusfanctl
