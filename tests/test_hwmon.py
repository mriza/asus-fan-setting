import os
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from asus_fan import FactoryResetRefusedError, HwmonNotFoundError
from asus_fan.hwmon import (
    CHANNELS,
    POINT_COUNT,
    HwmonDevice,
    discover_hwmon,
    read_channel_curve,
    read_enable,
    read_fan_rpm,
    reset_channel_to_factory_buffer,
    write_channel_curve,
)


def make_fake_curve_hwmon(path: Path, temp_scale: int = 1, enable: int = 2) -> None:
    path.mkdir(parents=True, exist_ok=True)
    (path / "name").write_text("asus_custom_fan_curve\n", encoding="utf-8")
    temps = [20, 48, 51, 54, 57, 61, 65, 98]
    pwms = [28, 40, 48, 58, 71, 102, 119, 135]
    for ch in CHANNELS:
        for i in range(1, POINT_COUNT + 1):
            (path / f"{ch}_auto_point{i}_temp").write_text(
                f"{temps[i - 1] * temp_scale}\n", encoding="utf-8"
            )
            (path / f"{ch}_auto_point{i}_pwm").write_text(
                f"{pwms[i - 1]}\n", encoding="utf-8"
            )
        (path / f"{ch}_enable").write_text(f"{enable}\n", encoding="utf-8")


class TestHwmon(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_discover_skips_asus_rpm_and_unreadable(self) -> None:
        hw0 = self.root / "hwmon0"
        hw0.mkdir()
        (hw0 / "name").write_text("acpitz\n", encoding="utf-8")

        hw1 = self.root / "hwmon1"
        hw1.mkdir()
        # Missing/unreadable name
        hw7 = self.root / "hwmon7"
        hw7.mkdir()
        (hw7 / "name").write_text("asus\n", encoding="utf-8")
        (hw7 / "fan1_input").write_text("2500\n", encoding="utf-8")
        (hw7 / "fan2_input").write_text("2800\n", encoding="utf-8")
        (hw7 / "pwm1_enable").write_text("2\n", encoding="utf-8")
        (hw7 / "pwm2_enable").write_text("0\n", encoding="utf-8")

        hw8 = self.root / "hwmon8"
        make_fake_curve_hwmon(hw8, temp_scale=1)

        dev = discover_hwmon(hwmon_root=self.root, env={})
        self.assertEqual(dev.curve_dir, hw8)
        self.assertEqual(dev.rpm_dir, hw7)
        self.assertEqual(dev.temp_scale, 1)
        self.assertEqual(read_fan_rpm(dev), {"cpu": 2500, "gpu": 2800})

    def test_discover_raises_when_missing(self) -> None:
        hw7 = self.root / "hwmon7"
        hw7.mkdir()
        (hw7 / "name").write_text("asus\n", encoding="utf-8")
        with self.assertRaises(HwmonNotFoundError):
            discover_hwmon(hwmon_root=self.root, env={})

    def test_discover_env_override_validation(self) -> None:
        hw_custom = self.root / "custom_hw"
        make_fake_curve_hwmon(hw_custom, temp_scale=1000)
        dev = discover_hwmon(
            hwmon_root=self.root,
            env={"ASUS_FAN_HWMON_DIR": str(hw_custom)},
        )
        self.assertEqual(dev.curve_dir, hw_custom)
        self.assertEqual(dev.temp_scale, 1000)

        with self.assertRaises(HwmonNotFoundError):
            discover_hwmon(
                hwmon_root=self.root,
                env={"ASUS_FAN_HWMON_DIR": str(self.root / "does_not_exist")},
            )

    def test_celsius_and_millidegree_roundtrip(self) -> None:
        hw_c = self.root / "hwmon_c"
        hw_mc = self.root / "hwmon_mc"
        make_fake_curve_hwmon(hw_c, temp_scale=1)
        make_fake_curve_hwmon(hw_mc, temp_scale=1000)

        dev_c = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw_c)})
        dev_mc = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw_mc)})

        target = [(30, 51), (45, 71), (52, 97), (58, 128), (64, 166), (70, 199), (78, 230), (85, 255)]
        write_channel_curve(dev_c, "pwm1", target, enable=1)
        write_channel_curve(dev_mc, "pwm1", target, enable=1)

        self.assertEqual((hw_c / "pwm1_auto_point2_temp").read_text(encoding="utf-8").strip(), "45")
        self.assertEqual((hw_mc / "pwm1_auto_point2_temp").read_text(encoding="utf-8").strip(), "45000")
        self.assertEqual(read_channel_curve(dev_c, "pwm1"), target)
        self.assertEqual(read_channel_curve(dev_mc, "pwm1"), target)
        self.assertEqual(read_enable(dev_c, "pwm1"), 1)
        self.assertEqual(read_enable(dev_mc, "pwm1"), 1)

    def test_write_order_points_before_enable(self) -> None:
        hw = self.root / "hwmon8"
        make_fake_curve_hwmon(hw, temp_scale=1)
        dev = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw)})
        target = [(30, 51), (45, 71), (52, 97), (58, 128), (64, 166), (70, 199), (78, 230), (85, 255)]

        written_names: list[str] = []
        orig_write_text = Path.write_text

        def spy_write_text(path_obj: Path, data: str, *args, **kwargs):
            written_names.append(path_obj.name)
            return orig_write_text(path_obj, data, *args, **kwargs)

        with mock.patch.object(Path, "write_text", autospec=True, side_effect=spy_write_text):
            write_channel_curve(dev, "pwm1", target, enable=1)

        self.assertEqual(len(written_names), POINT_COUNT * 2 + 1)
        self.assertEqual(written_names[-1], "pwm1_enable")
        self.assertTrue(all("_auto_point" in name for name in written_names[:-1]))

    def test_dry_run_performs_zero_writes(self) -> None:
        hw = self.root / "hwmon8"
        make_fake_curve_hwmon(hw, temp_scale=1, enable=2)
        dev = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw)})
        before_curve = read_channel_curve(dev, "pwm1")
        before_enable = read_enable(dev, "pwm1")

        target = [(30, 51), (45, 71), (52, 97), (58, 128), (64, 166), (70, 199), (78, 230), (85, 255)]
        write_channel_curve(dev, "pwm1", target, enable=1, dry_run=True)
        reset_channel_to_factory_buffer(dev, "pwm1", dry_run=True)

        self.assertEqual(read_channel_curve(dev, "pwm1"), before_curve)
        self.assertEqual(read_enable(dev, "pwm1"), before_enable)

    def test_reset_channel_to_factory_buffer_writes_3_and_wraps_oserror(self) -> None:
        hw = self.root / "hwmon8"
        make_fake_curve_hwmon(hw, temp_scale=1, enable=1)
        dev = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw)})

        reset_channel_to_factory_buffer(dev, "pwm1")
        self.assertEqual(read_enable(dev, "pwm1"), 3)

        with mock.patch.object(Path, "write_text", side_effect=OSError("EINVAL")):
            with self.assertRaises(FactoryResetRefusedError):
                reset_channel_to_factory_buffer(dev, "pwm2")

    def test_discover_single_fan_zenbook(self) -> None:
        hw_rpm = self.root / "hwmon5"
        hw_rpm.mkdir()
        (hw_rpm / "name").write_text("asus\n", encoding="utf-8")
        (hw_rpm / "fan1_label").write_text("cpu_fan\n", encoding="utf-8")
        (hw_rpm / "fan1_input").write_text("2100\n", encoding="utf-8")

        hw_curve = self.root / "hwmon6"
        hw_curve.mkdir()
        (hw_curve / "name").write_text("asus_custom_fan_curve\n", encoding="utf-8")
        temps = [20, 48, 51, 54, 57, 61, 65, 98]
        pwms = [28, 40, 48, 58, 71, 102, 119, 135]
        for i in range(1, POINT_COUNT + 1):
            (hw_curve / f"pwm1_auto_point{i}_temp").write_text(f"{temps[i - 1]}\n", encoding="utf-8")
            (hw_curve / f"pwm1_auto_point{i}_pwm").write_text(f"{pwms[i - 1]}\n", encoding="utf-8")
        (hw_curve / "pwm1_enable").write_text("2\n", encoding="utf-8")

        dev = discover_hwmon(hwmon_root=self.root, env={})
        self.assertEqual(dev.channels, ("pwm1",))
        self.assertEqual(dev.rpm_dir, hw_rpm)
        self.assertEqual(read_fan_rpm(dev), {"cpu": 2100, "gpu": None})
        with self.assertRaises(ValueError):
            read_enable(dev, "pwm2")

    def test_discover_three_fan_model(self) -> None:
        hw_rpm = self.root / "hwmon7"
        hw_rpm.mkdir()
        (hw_rpm / "name").write_text("asus\n", encoding="utf-8")
        for idx, (label, rpm) in enumerate((("cpu_fan", 2600), ("gpu_fan", 2900), ("mid_fan", 1800)), start=1):
            (hw_rpm / f"fan{idx}_label").write_text(f"{label}\n", encoding="utf-8")
            (hw_rpm / f"fan{idx}_input").write_text(f"{rpm}\n", encoding="utf-8")

        hw_curve = self.root / "hwmon8"
        hw_curve.mkdir()
        (hw_curve / "name").write_text("asus_custom_fan_curve\n", encoding="utf-8")
        temps = [20, 48, 51, 54, 57, 61, 65, 98]
        pwms = [28, 40, 48, 58, 71, 102, 119, 135]
        for ch in ("pwm1", "pwm2", "pwm3"):
            for i in range(1, POINT_COUNT + 1):
                (hw_curve / f"{ch}_auto_point{i}_temp").write_text(f"{temps[i - 1]}\n", encoding="utf-8")
                (hw_curve / f"{ch}_auto_point{i}_pwm").write_text(f"{pwms[i - 1]}\n", encoding="utf-8")
            (hw_curve / f"{ch}_enable").write_text("2\n", encoding="utf-8")

        from asus_fan.hwmon import read_fan_sensors

        dev = discover_hwmon(hwmon_root=self.root, env={})
        self.assertEqual(dev.channels, ("pwm1", "pwm2", "pwm3"))
        self.assertEqual(read_fan_rpm(dev), {"cpu": 2600, "gpu": 2900, "mid": 1800})
        sensors = read_fan_sensors(dev)
        self.assertEqual(len(sensors), 3)
        self.assertEqual(sensors[2], {"index": 3, "channel": "pwm3", "label": "mid_fan", "rpm": 1800})


if __name__ == "__main__":
    unittest.main()
