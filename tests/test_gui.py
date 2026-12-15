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
        self.env = {
            "ASUS_FAN_HWMON_DIR": str(self.hw_curve),
            "ASUS_FAN_RPM_HWMON_DIR": str(self.hw_rpm),
            "ASUS_FAN_PLATFORM_PROFILE_FILE": str(self.profile_file),
            "ASUS_FAN_STATE_DIR": str(self.state_dir),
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
        self.assertIn("2500 RPM", win.lbl_active_info.text())
        self.assertIn("2800 RPM", win.lbl_active_info.text())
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


if __name__ == "__main__":
    unittest.main()
