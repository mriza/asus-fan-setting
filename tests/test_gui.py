import os
import tempfile
import unittest
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")

from PySide6.QtWidgets import QApplication

from asus_fan.cli import main as cli_main
from asus_fan.gui import FanSwitcherWindow, _load_app_icon
from tests.test_controller_cli import make_fake_sysfs


class InProcessCliRunner:
    """Runs real asus_fan.cli.main in-process against isolated test env."""

    def __init__(self, env: dict[str, str]) -> None:
        self.env = env
        self.calls: list[list[str]] = []

    def __call__(self, args: list[str], use_sudo: bool = False) -> tuple[int, str, str]:
        import io
        from contextlib import redirect_stderr, redirect_stdout

        self.calls.append(list(args))
        old_env = dict(os.environ)
        os.environ.update(self.env)
        stdout_buf = io.StringIO()
        stderr_buf = io.StringIO()
        try:
            with redirect_stdout(stdout_buf), redirect_stderr(stderr_buf):
                rc = cli_main(args)
        finally:
            os.environ.clear()
            os.environ.update(old_env)
        return rc, stdout_buf.getvalue(), stderr_buf.getvalue()


class TestGui(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.app = QApplication.instance() or QApplication([])

    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.state_dir = self.root / "state"
        self.hw_curve, self.hw_rpm, self.profile_file = make_fake_sysfs(self.root)
        self.sensor_hwmon = self.root / "sensor_hwmon"
        self.sensor_hwmon.mkdir()
        k10 = self.sensor_hwmon / "hwmon6"
        k10.mkdir()
        (k10 / "name").write_text("k10temp\n", encoding="utf-8")
        (k10 / "temp1_label").write_text("Tctl\n", encoding="utf-8")
        (k10 / "temp1_input").write_text("54900\n", encoding="utf-8")
        amdgpu = self.sensor_hwmon / "hwmon5"
        amdgpu.mkdir()
        (amdgpu / "name").write_text("amdgpu\n", encoding="utf-8")
        (amdgpu / "temp1_label").write_text("edge\n", encoding="utf-8")
        (amdgpu / "temp1_input").write_text("46000\n", encoding="utf-8")

        self.pci_root = self.root / "pci"
        gpu_dev = self.pci_root / "0000:01:00.0"
        (gpu_dev / "power").mkdir(parents=True)
        (gpu_dev / "vendor").write_text("0x10de\n", encoding="utf-8")
        (gpu_dev / "class").write_text("0x030000\n", encoding="utf-8")
        (gpu_dev / "power" / "runtime_status").write_text("suspended\n", encoding="utf-8")

        self.env = {
            "ASUS_FAN_HWMON_DIR": str(self.hw_curve),
            "ASUS_FAN_RPM_HWMON_DIR": str(self.hw_rpm),
            "ASUS_FAN_PLATFORM_PROFILE_FILE": str(self.profile_file),
            "ASUS_FAN_STATE_DIR": str(self.state_dir),
            "ASUS_FAN_SENSOR_HWMON_ROOT": str(self.sensor_hwmon),
            "ASUS_FAN_PCI_ROOT": str(self.pci_root),
        }
        self.runner = InProcessCliRunner(self.env)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_uninitialized_shows_setup_hides_modes_disables_reset(self) -> None:
        win = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: True)
        self.assertFalse(win.btn_setup.isHidden())
        self.assertTrue(win.rb_factory.isHidden())
        self.assertTrue(win.rb_auto.isHidden())
        self.assertTrue(win.tbl_curve.isHidden())
        self.assertTrue(win.btn_apply.isHidden())
        self.assertFalse(win.action_reset.isEnabled())
        self.assertIn(str(self.hw_curve), win.lbl_hwmon.text())
        win.close()

    def test_setup_transitions_immediately_to_modes_and_curve_table(self) -> None:
        win = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: True)
        win.btn_setup.click()

        self.assertTrue(win.btn_setup.isHidden())
        self.assertFalse(win.rb_factory.isHidden())
        self.assertFalse(win.rb_auto.isHidden())
        self.assertFalse(win.rb_quiet.isHidden())
        self.assertFalse(win.rb_balanced.isHidden())
        self.assertFalse(win.rb_performance.isHidden())
        self.assertFalse(win.tbl_curve.isHidden())
        self.assertFalse(win.btn_apply.isHidden())
        self.assertTrue(win.action_reset.isEnabled())
        self.assertTrue(win.rb_factory.isChecked())
        self.assertEqual(win.tbl_curve.rowCount(), 8)
        win.close()

    def test_hwmon_path_and_kde_power_save_displayed_in_status(self) -> None:
        self.profile_file.write_text("power-saver\n", encoding="utf-8")
        self.runner(["setup"])
        self.runner(["set-mode", "auto"])

        win = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: True)
        self.assertIn(str(self.hw_curve), win.lbl_hwmon.text())
        self.assertIn("Power Save (quiet)", win.lbl_power_mode.text())
        self.assertIn("54.9°C", win.lbl_cpu_telemetry.text())
        self.assertIn("2500 RPM", win.lbl_cpu_telemetry.text())
        self.assertIn("Sleeping", win.lbl_gpu_telemetry.text())
        self.assertIn("46.0°C", win.lbl_gpu_telemetry.text())
        self.assertIn("2800 RPM", win.lbl_gpu_telemetry.text())
        self.assertTrue(win.rb_auto.isChecked())
        win.close()

    def test_selecting_radio_updates_curve_preview_and_apply_calls_set_mode(self) -> None:
        self.runner(["setup"])
        win = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: True)

        win.rb_performance.setChecked(True)
        # Performance point 8 is 82°C -> 100% / 100%
        self.assertEqual(win.tbl_curve.item(7, 0).text(), "82°C")
        self.assertEqual(win.tbl_curve.item(7, 1).text(), "100%")
        self.assertEqual(win.tbl_curve.item(7, 2).text(), "100%")

        win.btn_apply.click()
        self.assertIn(["set-mode", "performance"], self.runner.calls)
        self.assertIn("performance", win.lbl_active_info.text().lower())
        win.close()

    def test_reset_confirmation_returns_to_setup_view(self) -> None:
        self.runner(["setup"])
        self.runner(["set-mode", "balanced"])

        # Decline reset first -> remains initialized
        win_no = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: False)
        win_no.reset_to_factory()
        self.assertFalse(win_no.rb_balanced.isHidden())
        win_no.close()

        # Accept reset -> returns to Setup view immediately
        win_yes = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: True)
        win_yes.reset_to_factory()
        self.assertFalse(win_yes.btn_setup.isHidden())
        self.assertTrue(win_yes.rb_factory.isHidden())
        self.assertFalse(win_yes.action_reset.isEnabled())
        win_yes.close()

    def test_window_loads_custom_icon(self) -> None:
        icon = _load_app_icon()
        self.assertFalse(icon.isNull())
        win = FanSwitcherWindow(cmd_runner=self.runner, confirm_fn=lambda *_: True)
        self.assertFalse(win.windowIcon().isNull())
        win.close()

    def test_telemetry_displays_dgpu_active_and_sleeping_and_preserves_radio_selection(self) -> None:
        import json

        self.runner(["setup"])
        payloads = [
            json.dumps({
                "initialized": True,
                "hwmon_path": str(self.hw_curve),
                "system_power_mode": "balanced",
                "effective_profile": "factory",
                "user_mode": "factory",
                "fan_rpm": {"cpu": 2500, "gpu": 2800},
                "temperatures": {"cpu_c": 54.9, "igpu_c": 46.0, "dgpu_c": None, "dgpu_state": "suspended"},
                "curves": {
                    "factory": {"pwm1": [{"temp_c": 30, "pct": 20}] * 8, "pwm2": [{"temp_c": 30, "pct": 20}] * 8},
                    "performance": {"pwm1": [{"temp_c": 82, "pct": 100}] * 8, "pwm2": [{"temp_c": 82, "pct": 100}] * 8},
                },
            }),
            json.dumps({
                "initialized": True,
                "hwmon_path": str(self.hw_curve),
                "system_power_mode": "performance",
                "effective_profile": "factory",
                "user_mode": "factory",
                "fan_rpm": {"cpu": 4200, "gpu": 4500},
                "temperatures": {"cpu_c": 71.2, "igpu_c": 52.0, "dgpu_c": 63.5, "dgpu_state": "active"},
            }),
        ]

        def fake_runner(args: list[str], use_sudo: bool = False) -> tuple[int, str, str]:
            return 0, payloads.pop(0), ""

        win = FanSwitcherWindow(cmd_runner=fake_runner, confirm_fn=lambda *_: True, poll_interval_ms=2000)
        self.assertTrue(win._telemetry_timer.isActive())
        self.assertIn("Sleeping", win.lbl_gpu_telemetry.text())

        # User selects performance radio without clicking Apply yet
        win.rb_performance.setChecked(True)
        win.refresh_telemetry()

        # Telemetry updates live without resetting the user's unapplied radio choice
        self.assertTrue(win.rb_performance.isChecked())
        self.assertIn("71.2°C", win.lbl_cpu_telemetry.text())
        self.assertIn("4200 RPM", win.lbl_cpu_telemetry.text())
        self.assertIn("63.5°C (dGPU)", win.lbl_gpu_telemetry.text())
        self.assertIn("4500 RPM", win.lbl_gpu_telemetry.text())

        win.close()
        self.assertFalse(win._telemetry_timer.isActive())

    def test_dynamic_curve_columns_and_mnemonic_escape(self) -> None:
        import json

        for label, channels, rpm_map, expected_cols in (
            ("one", ["pwm1"], {"cpu": 2100, "gpu": None}, 2),
            ("three", ["pwm1", "pwm2", "pwm3"], {"cpu": 2500, "gpu": 2800, "mid": 1800}, 4),
        ):
            curve_map = {
                ch: [{"temp_c": 30 + i * 5, "pct": 20 + i * 10} for i in range(8)]
                for ch in channels
            }
            payload = json.dumps({
                "initialized": True,
                "hwmon_path": str(self.hw_curve),
                "system_power_mode": "balanced",
                "effective_profile": "balanced",
                "user_mode": "balanced",
                "channels": channels,
                "fan_rpm": rpm_map,
                "temperatures": {"cpu_c": 50.0, "igpu_c": 45.0, "dgpu_c": None, "dgpu_state": "unavailable"},
                "curves": {"balanced": curve_map},
            })
            win = FanSwitcherWindow(
                cmd_runner=lambda *_, p=payload: (0, p, ""),
                confirm_fn=lambda *_: True,
                poll_interval_ms=0,
            )
            self.assertEqual(win.tbl_curve.columnCount(), expected_cols, msg=f"Failed for {label}")
            self.assertIn("cool && smooth", win.rb_balanced.text())
            if label == "three":
                self.assertIn("Mid: 1800 RPM", win.lbl_gpu_telemetry.text())
            win.close()


if __name__ == "__main__":
    unittest.main()
