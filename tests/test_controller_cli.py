import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from asus_fan import (
    AlreadyInitializedError,
    FactoryResetRefusedError,
    InvalidModeError,
    NotInitializedError,
)
from asus_fan.controller import FanController
from asus_fan.hwmon import CHANNELS, POINT_COUNT, read_channel_curve, read_enable
from asus_fan.state import StateStore


def make_fake_sysfs(root: Path, enable: int = 2, power_mode: str = "balanced") -> tuple[Path, Path, Path]:
    hwmon_root = root / "hwmon_root"
    hw_rpm = hwmon_root / "hwmon7"
    hw_rpm.mkdir(parents=True)
    (hw_rpm / "name").write_text("asus\n", encoding="utf-8")
    (hw_rpm / "fan1_input").write_text("2500\n", encoding="utf-8")
    (hw_rpm / "fan2_input").write_text("2800\n", encoding="utf-8")

    hw_curve = hwmon_root / "hwmon8"
    hw_curve.mkdir(parents=True)
    (hw_curve / "name").write_text("asus_custom_fan_curve\n", encoding="utf-8")
    temps = [20, 48, 51, 54, 57, 61, 65, 98]
    pwms1 = [28, 40, 48, 58, 71, 102, 119, 135]
    pwms2 = [35, 53, 63, 71, 86, 112, 130, 155]
    for ch, pwms in (("pwm1", pwms1), ("pwm2", pwms2)):
        for i in range(1, POINT_COUNT + 1):
            (hw_curve / f"{ch}_auto_point{i}_temp").write_text(f"{temps[i - 1]}\n", encoding="utf-8")
            (hw_curve / f"{ch}_auto_point{i}_pwm").write_text(f"{pwms[i - 1]}\n", encoding="utf-8")
        (hw_curve / f"{ch}_enable").write_text(f"{enable}\n", encoding="utf-8")

    profile_file = root / "platform_profile"
    profile_file.write_text(f"{power_mode}\n", encoding="utf-8")
    return hw_curve, hw_rpm, profile_file


class TestControllerAndCli(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.state_dir = self.root / "state"
        self.hw_curve, self.hw_rpm, self.profile_file = make_fake_sysfs(self.root)
        self.store = StateStore(self.state_dir)
        self.env = {
            "ASUS_FAN_HWMON_DIR": str(self.hw_curve),
            "ASUS_FAN_RPM_HWMON_DIR": str(self.hw_rpm),
            "ASUS_FAN_PLATFORM_PROFILE_FILE": str(self.profile_file),
            "ASUS_FAN_STATE_DIR": str(self.state_dir),
        }

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def _ctl(self, dry_run: bool = False) -> FanController:
        from asus_fan.hwmon import discover_hwmon
        from asus_fan.power_mode import read_system_power_mode

        return FanController(
            state_store=self.store,
            hwmon_discoverer=lambda: discover_hwmon(env=self.env),
            power_mode_reader=lambda: read_system_power_mode(env=self.env),
            dry_run=dry_run,
        )

    def test_uninitialized_refusals_and_sync_noop(self) -> None:
        ctl = self._ctl()
        st = ctl.status(with_curves=True)
        self.assertFalse(st["initialized"])
        self.assertEqual(st["hwmon_path"], str(self.hw_curve))
        self.assertEqual(st["fan_rpm"], {"cpu": 2500, "gpu": 2800})
        self.assertEqual(
            set(st["temperatures"].keys()),
            {"cpu_c", "igpu_c", "dgpu_c", "dgpu_state"},
        )

        sync_res = ctl.sync()
        self.assertEqual(sync_res["status"], "skipped_uninitialized")

        with self.assertRaises(NotInitializedError):
            ctl.set_mode("balanced")

        with self.assertRaises(NotInitializedError):
            ctl.reset()

    def test_full_lifecycle_setup_set_mode_sync_reset(self) -> None:
        ctl = self._ctl()
        setup_res = ctl.setup()
        self.assertEqual(setup_res["mode"], "factory")
        self.assertTrue(self.store.is_initialized())
        self.assertTrue(self.store.has_factory_default())

        # Out-of-state setup must refuse
        with self.assertRaises(AlreadyInitializedError):
            ctl.setup()

        # Invalid mode must refuse
        with self.assertRaises(InvalidModeError):
            ctl.set_mode("invalid_mode")

        # Set auto while system is Power Save -> quiet
        self.profile_file.write_text("power-saver\n", encoding="utf-8")
        res_auto = ctl.set_mode("auto")
        self.assertEqual(res_auto["effective_profile"], "quiet")

        from asus_fan.hwmon import discover_hwmon

        dev = discover_hwmon(env=self.env)
        self.assertEqual(read_enable(dev, "pwm1"), 1)
        self.assertEqual(read_enable(dev, "pwm2"), 1)
        self.assertEqual(
            read_channel_curve(dev, "pwm1"),
            self.store.load_profiles()["profiles"]["quiet"]["pwm1"],
        )

        # Simulate wake from sleep where kernel reset enable=2 and system profile is performance
        (self.hw_curve / "pwm1_enable").write_text("2\n", encoding="utf-8")
        (self.hw_curve / "pwm2_enable").write_text("2\n", encoding="utf-8")
        self.profile_file.write_text("performance\n", encoding="utf-8")
        sync_res = ctl.sync()
        self.assertEqual(sync_res["effective_profile"], "performance")
        self.assertEqual(read_enable(dev, "pwm1"), 1)
        self.assertEqual(
            read_channel_curve(dev, "pwm1"),
            self.store.load_profiles()["profiles"]["performance"]["pwm1"],
        )

        # Manual lock to balanced while system stays performance (strictly read-only!)
        res_bal = ctl.set_mode("balanced")
        self.assertEqual(res_bal["effective_profile"], "balanced")
        self.assertEqual(self.profile_file.read_text(encoding="utf-8").strip(), "performance")

        # Status with curves
        st = ctl.status(with_curves=True)
        self.assertTrue(st["initialized"])
        self.assertEqual(st["user_mode"], "balanced")
        self.assertEqual(st["effective_profile"], "balanced")
        self.assertEqual(set(st["curves"].keys()), {"factory", "quiet", "balanced", "performance"})

        # Reset returns factory curve, enable=2, keeps factory_default.json
        ctl.reset()
        self.assertFalse(self.store.is_initialized())
        self.assertTrue(self.store.has_factory_default())
        self.assertEqual(read_enable(dev, "pwm1"), 2)
        self.assertEqual(
            read_channel_curve(dev, "pwm1"),
            self.store.load_factory_default()["pwm1"],
        )

    def test_setup_resets_dirty_custom_curve_via_enable_3(self) -> None:
        # Simulate dirty system left with pwm1_enable=1 and custom points
        (self.hw_curve / "pwm1_enable").write_text("1\n", encoding="utf-8")
        (self.hw_curve / "pwm1_auto_point8_pwm").write_text("255\n", encoding="utf-8")

        orig_write_text = Path.write_text

        def simulate_kernel_enable_3(path_obj: Path, data: str, *args, **kwargs):
            res = orig_write_text(path_obj, data, *args, **kwargs)
            if path_obj.name == "pwm1_enable" and data.strip() == "3":
                # Kernel restores factory buffer on enable=3
                (self.hw_curve / "pwm1_auto_point8_pwm").write_text("135\n", encoding="utf-8")
                orig_write_text(path_obj, "2\n", *args, **kwargs)
            return res

        ctl = self._ctl()
        with mock.patch.object(Path, "write_text", autospec=True, side_effect=simulate_kernel_enable_3):
            ctl.setup()

        factory = self.store.load_factory_default()
        self.assertEqual(factory["pwm1"][-1], (98, 135))

    def test_setup_fails_cleanly_if_enable_3_rejected(self) -> None:
        (self.hw_curve / "pwm1_enable").write_text("1\n", encoding="utf-8")
        ctl = self._ctl()

        def fail_on_enable_3(path_obj: Path, data: str, *args, **kwargs):
            if path_obj.name.endswith("_enable") and data.strip() == "3":
                raise OSError("Operation not supported")
            return Path.__dict__["write_text"](path_obj, data, *args, **kwargs)

        with mock.patch.object(Path, "write_text", autospec=True, side_effect=fail_on_enable_3):
            with self.assertRaises(FactoryResetRefusedError):
                ctl.setup()

        self.assertFalse(self.store.has_factory_default())
        self.assertFalse(self.store.is_initialized())

    def test_set_mode_does_not_mutate_config_on_hwmon_error(self) -> None:
        ctl = self._ctl()
        ctl.setup()
        self.assertEqual(self.store.load_config()["mode"], "factory")

        with mock.patch("asus_fan.controller.write_channel_curve", side_effect=OSError("EINVAL")):
            with self.assertRaises(OSError):
                ctl.set_mode("performance")

        # config.json must still say factory!
        self.assertEqual(self.store.load_config()["mode"], "factory")

    def test_dry_run_modifies_neither_hwmon_nor_state(self) -> None:
        ctl = self._ctl(dry_run=True)
        ctl.setup()
        self.assertFalse(self.store.has_factory_default())
        self.assertFalse(self.store.is_initialized())

    def test_cli_subprocess_invocation(self) -> None:
        repo_dir = Path(__file__).resolve().parent.parent
        bin_ctl = repo_dir / "bin" / "asus-fan-ctl"
        env = dict(os.environ)
        env.update(self.env)

        res_status = subprocess.run(
            [str(bin_ctl), "status"],
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        data = json.loads(res_status.stdout)
        self.assertFalse(data["initialized"])
        self.assertEqual(data["hwmon_path"], str(self.hw_curve))

        subprocess.run([str(bin_ctl), "setup"], env=env, capture_output=True, text=True, check=True)
        subprocess.run([str(bin_ctl), "set-mode", "auto"], env=env, capture_output=True, text=True, check=True)

        res_after = subprocess.run(
            [str(bin_ctl), "status", "--with-curves"],
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        after_data = json.loads(res_after.stdout)
        self.assertTrue(after_data["initialized"])
        self.assertEqual(after_data["user_mode"], "auto")
        self.assertEqual(after_data["effective_profile"], "balanced")
        self.assertIn("curves", after_data)

    def test_single_fan_and_three_fan_lifecycle(self) -> None:
        from asus_fan.hwmon import discover_hwmon
        from asus_fan.power_mode import read_system_power_mode

        for label, chs in (("one", ("pwm1",)), ("three", ("pwm1", "pwm2", "pwm3"))):
            sub_root = self.root / f"multi_{label}"
            hw_curve = sub_root / "hwmon8"
            hw_curve.mkdir(parents=True)
            (hw_curve / "name").write_text("asus_custom_fan_curve\n", encoding="utf-8")
            temps = [20, 48, 51, 54, 57, 61, 65, 98]
            pwms = [28, 40, 48, 58, 71, 102, 119, 135]
            for ch in chs:
                for i in range(1, POINT_COUNT + 1):
                    (hw_curve / f"{ch}_auto_point{i}_temp").write_text(f"{temps[i - 1]}\n", encoding="utf-8")
                    (hw_curve / f"{ch}_auto_point{i}_pwm").write_text(f"{pwms[i - 1]}\n", encoding="utf-8")
                (hw_curve / f"{ch}_enable").write_text("2\n", encoding="utf-8")
            prof_file = sub_root / "platform_profile"
            prof_file.write_text("balanced\n", encoding="utf-8")
            env = {
                "ASUS_FAN_HWMON_DIR": str(hw_curve),
                "ASUS_FAN_PLATFORM_PROFILE_FILE": str(prof_file),
            }
            store = StateStore(sub_root / "state")
            ctl = FanController(
                state_store=store,
                hwmon_discoverer=lambda e=env: discover_hwmon(env=e),
                power_mode_reader=lambda e=env: read_system_power_mode(env=e),
            )
            ctl.setup()
            ctl.set_mode("performance")
            st = ctl.status(with_curves=True)
            self.assertEqual(st["channels"], list(chs))
            self.assertEqual(set(st["curves"]["performance"].keys()), set(chs))
            self.assertEqual(set(st["enable_states"].values()), {1})
            if label == "one":
                self.assertIsNone(st["pwm2_enable"])
            ctl.reset()
            self.assertFalse(store.is_initialized())


if __name__ == "__main__":
    unittest.main()
