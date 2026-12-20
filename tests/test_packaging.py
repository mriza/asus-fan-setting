import configparser
import os
import re
import struct
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


class TestPackaging(unittest.TestCase):
    def test_shell_scripts_syntax_and_executable(self) -> None:
        for script_name in ("install.sh", "uninstall.sh"):
            script = ROOT / script_name
            self.assertTrue(script.is_file(), f"{script_name} missing")
            self.assertTrue(os.access(script, os.X_OK), f"{script_name} must be executable")
            res = subprocess.run(["bash", "-n", str(script)], capture_output=True, text=True, check=False)
            self.assertEqual(res.returncode, 0, msg=f"bash -n failed for {script_name}: {res.stderr}")

    def test_systemd_units_valid_and_complete(self) -> None:
        units = {
            "asus-fan-boot.service": {
                "Type": "oneshot",
                "ExecStart": "/usr/local/bin/asus-fan-ctl sync",
                "WantedBy": "multi-user.target",
            },
            "asus-fan-wake.service": {
                "Type": "oneshot",
                "ExecStart": "/usr/local/bin/asus-fan-ctl sync",
                "WantedBy_contains": ("suspend.target", "hibernate.target", "hybrid-sleep.target"),
            },
            "asus-fan-watch.service": {
                "Type": "simple",
                "ExecStart": "/usr/local/bin/asus-fan-ctl watch",
                "Restart": "on-failure",
                "WantedBy": "multi-user.target",
            },
        }
        for filename, checks in units.items():
            path = ROOT / "systemd" / filename
            self.assertTrue(path.is_file(), f"Missing systemd unit: {filename}")
            cp = configparser.ConfigParser()
            cp.read(path, encoding="utf-8")
            self.assertEqual(cp["Service"]["Type"], checks["Type"])
            self.assertEqual(cp["Service"]["ExecStart"], checks["ExecStart"])
            if "Restart" in checks:
                self.assertEqual(cp["Service"]["Restart"], checks["Restart"])
            if "WantedBy" in checks:
                self.assertEqual(cp["Install"]["WantedBy"], checks["WantedBy"])
            if "WantedBy_contains" in checks:
                for tgt in checks["WantedBy_contains"]:
                    self.assertIn(tgt, cp["Install"]["WantedBy"])
                    self.assertIn(tgt, cp["Unit"]["After"])

    def test_install_sh_copies_every_systemd_symlink_target_to_opt(self) -> None:
        install_text = (ROOT / "install.sh").read_text(encoding="utf-8")
        linked_units = re.findall(r'ln\s+-sf\s+"\$OPT_DIR/systemd/([a-zA-Z0-9._-]+)"', install_text)
        self.assertEqual(
            set(linked_units),
            {"asus-fan-boot.service", "asus-fan-wake.service", "asus-fan-watch.service"},
        )
        for unit in linked_units:
            self.assertIn(unit, install_text)
            self.assertIn('"$OPT_DIR/systemd/', install_text)
        self.assertIn("visudo -cf /etc/sudoers.d/asus-fan-ctl", install_text)
        self.assertIn("NOPASSWD: /usr/local/bin/asus-fan-ctl", install_text)

    def test_install_sh_cleans_legacy_v1_and_rog_artifacts(self) -> None:
        install_text = (ROOT / "install.sh").read_text(encoding="utf-8")
        for legacy_path in (
            '"$OPT_DIR/asus-fan-ctl"',
            '"$OPT_DIR/asus-fan-service"',
            '"$OPT_DIR/rog-fan-switcher.py"',
            '"$OPT_DIR/asus-fan-service.service"',
            '"$OPT_DIR/asus-fan-wake.service"',
            '"$OPT_DIR/bin/rog-fan-switcher"',
            '"$OPT_DIR/desktop/rog-fan-switcher.desktop"',
            "/usr/local/bin/asus-fan-service",
            "/usr/local/bin/asus-fan-watcher",
            "/usr/local/bin/rog-fan-switcher",
            "/usr/share/applications/rog-fan-switcher.desktop",
            "/usr/local/share/applications/rog-fan-switcher.desktop",
        ):
            self.assertIn(legacy_path, install_text)

    def test_desktop_entry_has_menu_metadata(self) -> None:
        desktop_path = ROOT / "desktop" / "asus-fan-switcher.desktop"
        cp = configparser.ConfigParser(interpolation=None)
        cp.read(desktop_path, encoding="utf-8")
        entry = cp["Desktop Entry"]
        self.assertEqual(entry["Type"], "Application")
        self.assertEqual(entry["Name"], "ASUS Fan Curve Switcher")
        self.assertEqual(entry["Exec"], "/usr/local/bin/asus-fan-switcher")
        self.assertEqual(entry["Icon"], "/opt/asus-fan-ctl/assets/asus-rog.png")
        self.assertEqual(entry["StartupNotify"], "true")
        self.assertIn("cooling", entry["Keywords"])
        self.assertIn("zenbook", entry["Keywords"])

    def test_custom_icon_asset_and_installer(self) -> None:
        icon_path = ROOT / "assets" / "asus-rog.png"
        self.assertTrue(icon_path.is_file(), "assets/asus-rog.png missing")
        raw = icon_path.read_bytes()
        self.assertTrue(raw.startswith(b"\x89PNG\r\n\x1a\n"), "Not a valid PNG")
        width, height = struct.unpack(">II", raw[16:24])
        self.assertEqual((width, height), (128, 128))
        self.assertLess(len(raw), 100 * 1024)

        install_text = (ROOT / "install.sh").read_text(encoding="utf-8")
        self.assertIn('"$OPT_DIR/assets"', install_text)
        self.assertIn(
            'install -m 0644 "${SCRIPT_DIR}/assets/asus-rog.png" "$OPT_DIR/assets/asus-rog.png"',
            install_text,
        )

    def test_install_sh_is_update_aware_and_installs_systemwide_shortcut(self) -> None:
        install_text = (ROOT / "install.sh").read_text(encoding="utf-8")
        self.assertIn("IS_UPDATE=0", install_text)
        self.assertIn("IS_V1_UPGRADE=", install_text)
        self.assertIn("systemctl stop asus-fan-watch.service", install_text)
        self.assertIn("legacy-v1-backup", install_text)
        self.assertIn(
            'ln -sf "$OPT_DIR/desktop/asus-fan-switcher.desktop" "$DESKTOP_LINK"',
            install_text,
        )
        self.assertIn('DESKTOP_LINK="/usr/share/applications/asus-fan-switcher.desktop"', install_text)
        self.assertIn("update-desktop-database /usr/share/applications", install_text)
        self.assertIn("systemctl restart asus-fan-boot.service", install_text)
        self.assertIn("systemctl restart asus-fan-watch.service", install_text)

    def test_uninstall_sh_cleans_systemwide_and_local_desktop_shortcuts(self) -> None:
        uninstall_text = (ROOT / "uninstall.sh").read_text(encoding="utf-8")
        self.assertIn("/usr/local/bin/asus-fan-switcher", uninstall_text)
        self.assertIn("/usr/local/bin/rog-fan-switcher", uninstall_text)
        self.assertIn("/usr/share/applications/asus-fan-switcher.desktop", uninstall_text)
        self.assertIn("/usr/local/share/applications/asus-fan-switcher.desktop", uninstall_text)
        self.assertIn("/usr/share/applications/rog-fan-switcher.desktop", uninstall_text)
        self.assertIn("/usr/local/share/applications/rog-fan-switcher.desktop", uninstall_text)
        self.assertIn("update-desktop-database /usr/share/applications", uninstall_text)
        self.assertIn("update-desktop-database /usr/local/share/applications", uninstall_text)

    def test_uninstall_sh_restores_and_cleans_legacy_and_new_units(self) -> None:
        uninstall_text = (ROOT / "uninstall.sh").read_text(encoding="utf-8")
        self.assertIn("/usr/local/bin/asus-fan-ctl reset || true", uninstall_text)
        for unit in (
            "asus-fan-boot.service",
            "asus-fan-wake.service",
            "asus-fan-watch.service",
            "asus-fan-service.service",
            "asus-fan-watcher.service",
            "asus-fan-ctl.service",
        ):
            self.assertIn(unit, uninstall_text)
        self.assertIn('rm -rf "$OPT_DIR"', uninstall_text)
        self.assertIn("rm -rf /var/lib/asus-fan-ctl", uninstall_text)


if __name__ == "__main__":
    unittest.main()
