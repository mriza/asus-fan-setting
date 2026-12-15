import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from asus_fan import InvalidModeError
from asus_fan.power_mode import (
    SYSTEM_POWER_MODES,
    USER_MODES,
    display_power_mode_label,
    normalize_power_mode,
    read_system_power_mode,
    resolve_target_profile,
)


class TestPowerMode(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_normalize_all_kde_and_tuned_variants(self) -> None:
        quiet_inputs = [
            "Power Save",
            "power-saver",
            "powersave",
            "low-power",
            "quiet",
            "laptop-battery-powersave",
            "  POWER SAVE  ",
        ]
        for raw in quiet_inputs:
            self.assertEqual(normalize_power_mode(raw), "quiet", msg=f"Failed for {raw!r}")

        for raw in ("balanced", "Balanced", "balanced-performance-unknown-no"[:8]):
            self.assertEqual(normalize_power_mode(raw), "balanced")

        for raw in ("performance", "Performance", "turbo", "overboost", "throughput-performance"):
            self.assertEqual(normalize_power_mode(raw), "performance", msg=f"Failed for {raw!r}")

        for raw in ("", None, "mystery-profile"):
            self.assertEqual(normalize_power_mode(raw), "balanced")

    def test_read_system_power_mode_sysfs_and_fallback(self) -> None:
        profile_file = self.root / "profile"
        profile_file.write_text("power-saver\n", encoding="utf-8")

        mode, src = read_system_power_mode(
            env={},
            platform_profile_paths=[profile_file],
        )
        self.assertEqual(mode, "quiet")
        self.assertEqual(src, str(profile_file))

        # Env override takes precedence
        mode_env, src_env = read_system_power_mode(
            env={"ASUS_FAN_POWER_MODE": "performance"},
            platform_profile_paths=[profile_file],
        )
        self.assertEqual(mode_env, "performance")
        self.assertEqual(src_env, "env:ASUS_FAN_POWER_MODE")

        # Missing sysfs falls back to tuned-adm active (read-only)
        fake_res = subprocess.CompletedProcess(
            args=["tuned-adm", "active"],
            returncode=0,
            stdout="Current active profile: powersave\n",
            stderr="",
        )
        with mock.patch("asus_fan.power_mode.subprocess.run", return_value=fake_res) as m_run:
            mode_cli, src_cli = read_system_power_mode(
                env={},
                platform_profile_paths=[self.root / "nonexistent"],
            )
        self.assertEqual(mode_cli, "quiet")
        self.assertEqual(src_cli, "tuned-adm")
        self.assertEqual(m_run.call_args.args[0], ["tuned-adm", "active"])

    def test_power_mode_strictly_read_only(self) -> None:
        profile_file = self.root / "profile"
        profile_file.write_text("balanced\n", encoding="utf-8")
        before_stat = profile_file.stat()

        with mock.patch("asus_fan.power_mode.subprocess.run") as m_run:
            mode, _ = read_system_power_mode(
                env={},
                platform_profile_paths=[profile_file],
            )
            self.assertEqual(mode, "balanced")
            m_run.assert_not_called()

        after_stat = profile_file.stat()
        self.assertEqual(profile_file.read_text(encoding="utf-8"), "balanced\n")
        self.assertEqual(before_stat.st_mtime_ns, after_stat.st_mtime_ns)

    def test_resolve_target_profile_full_matrix_and_invalid_mode(self) -> None:
        self.assertEqual(USER_MODES, ("factory", "auto", "quiet", "balanced", "performance"))
        self.assertEqual(SYSTEM_POWER_MODES, ("quiet", "balanced", "performance"))

        for sys_mode in SYSTEM_POWER_MODES:
            self.assertEqual(resolve_target_profile("factory", sys_mode), "factory")
            self.assertEqual(resolve_target_profile("auto", sys_mode), sys_mode)
            self.assertEqual(resolve_target_profile("quiet", sys_mode), "quiet")
            self.assertEqual(resolve_target_profile("balanced", sys_mode), "balanced")
            self.assertEqual(resolve_target_profile("performance", sys_mode), "performance")

        self.assertEqual(resolve_target_profile("auto", "Power Save"), "quiet")
        self.assertEqual(display_power_mode_label("quiet"), "Power Save (quiet)")
        self.assertEqual(display_power_mode_label("balanced"), "Balanced")
        self.assertEqual(display_power_mode_label("performance"), "Performance")

        with self.assertRaises(InvalidModeError):
            resolve_target_profile("turbo", "balanced")


if __name__ == "__main__":
    unittest.main()
