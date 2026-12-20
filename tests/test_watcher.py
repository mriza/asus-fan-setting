import tempfile
import threading
import time
import unittest
from pathlib import Path
from unittest import mock

from asus_fan.controller import FanController
from asus_fan.hwmon import discover_hwmon, read_channel_curve, read_enable
from asus_fan.power_mode import read_system_power_mode
from asus_fan.state import StateStore
from asus_fan.watcher import FanWatcher
from tests.test_controller_cli import make_fake_sysfs


class TestWatcher(unittest.TestCase):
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
        self.ctl = FanController(
            state_store=self.store,
            hwmon_discoverer=lambda: discover_hwmon(env=self.env),
            power_mode_reader=lambda: read_system_power_mode(env=self.env),
        )

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_watcher_uninitialized_is_safe_noop(self) -> None:
        watcher = FanWatcher(self.ctl, debounce_sec=0.05, poll_interval_sec=0.1)
        cur_mode, synced = watcher.check_and_sync_if_needed(None)
        self.assertEqual(cur_mode, "balanced")
        self.assertFalse(synced)

    def test_watcher_debounces_burst_events(self) -> None:
        self.ctl.setup()
        self.ctl.set_mode("auto")

        watcher = FanWatcher(self.ctl, debounce_sec=0.05, poll_interval_sec=0.5)
        with mock.patch.object(self.ctl, "sync", wraps=self.ctl.sync) as spy_sync:
            burst = [
                "PropertiesChanged: ActiveProfile = 'power-saver'\n",
                "PropertiesChanged: ActiveProfile = 'balanced'\n",
                "PropertiesChanged: ActiveProfile = 'performance'\n",
                "PropertiesChanged: ActiveProfile = 'power-saver'\n",
                "PropertiesChanged: ActiveProfile = 'quiet'\n",
            ]
            count = watcher.run_debounced_events(burst)
        self.assertEqual(count, 1)
        self.assertEqual(spy_sync.call_count, 1)

    def test_watcher_auto_mode_switches_on_power_mode_change(self) -> None:
        self.ctl.setup()
        self.ctl.set_mode("auto")
        watcher = FanWatcher(self.ctl, debounce_sec=0.02, poll_interval_sec=0.1)

        # Change system power mode to power-saver (KDE Power Save)
        self.profile_file.write_text("power-saver\n", encoding="utf-8")
        cur_mode, synced = watcher.check_and_sync_if_needed("balanced")
        self.assertEqual(cur_mode, "quiet")
        self.assertTrue(synced)

        dev = discover_hwmon(env=self.env)
        profiles = self.store.load_profiles()["profiles"]
        self.assertEqual(read_channel_curve(dev, "pwm1"), profiles["quiet"]["pwm1"])

        # Change system power mode to performance
        self.profile_file.write_text("performance\n", encoding="utf-8")
        cur_mode, synced = watcher.check_and_sync_if_needed("quiet")
        self.assertEqual(cur_mode, "performance")
        self.assertTrue(synced)
        self.assertEqual(read_channel_curve(dev, "pwm1"), profiles["performance"]["pwm1"])

        # Steady state without change or drift does not resync unnecessarily
        cur_mode, synced = watcher.check_and_sync_if_needed("performance")
        self.assertFalse(synced)

    def test_watcher_manual_lock_persists_on_power_mode_change_and_drift(self) -> None:
        self.ctl.setup()
        self.ctl.set_mode("performance")
        watcher = FanWatcher(self.ctl, debounce_sec=0.02, poll_interval_sec=0.1)

        # External KDE change switches platform_profile to quiet and kernel resets pwm*_enable=2
        self.profile_file.write_text("quiet\n", encoding="utf-8")
        (self.hw_curve / "pwm1_enable").write_text("2\n", encoding="utf-8")
        (self.hw_curve / "pwm2_enable").write_text("2\n", encoding="utf-8")

        cur_mode, synced = watcher.check_and_sync_if_needed("balanced")
        self.assertEqual(cur_mode, "quiet")
        self.assertTrue(synced)

        dev = discover_hwmon(env=self.env)
        profiles = self.store.load_profiles()["profiles"]
        self.assertEqual(read_enable(dev, "pwm1"), 1)
        self.assertEqual(read_enable(dev, "pwm2"), 1)
        self.assertEqual(read_channel_curve(dev, "pwm1"), profiles["performance"]["pwm1"])
        # System power mode remains untouched!
        self.assertEqual(self.profile_file.read_text(encoding="utf-8").strip(), "quiet")

    def test_watcher_run_polls_and_stops_cleanly(self) -> None:
        self.ctl.setup()
        self.ctl.set_mode("auto")
        watcher = FanWatcher(
            self.ctl,
            debounce_sec=0.02,
            poll_interval_sec=0.05,
            dbus_cmd_factory=lambda: None,
        )
        stop_ev = threading.Event()
        thread = threading.Thread(target=watcher.run, kwargs={"stop_event": stop_ev})
        thread.start()
        try:
            time.sleep(0.06)
            self.profile_file.write_text("power-saver\n", encoding="utf-8")
            time.sleep(0.15)
        finally:
            stop_ev.set()
            thread.join(timeout=2.0)

        self.assertFalse(thread.is_alive())
        dev = discover_hwmon(env=self.env)
        profiles = self.store.load_profiles()["profiles"]
        self.assertEqual(read_channel_curve(dev, "pwm1"), profiles["quiet"]["pwm1"])

    def test_watcher_detects_drift_on_third_fan_channel(self) -> None:
        # Add pwm3 channel to existing fake hwmon
        temps = [20, 48, 51, 54, 57, 61, 65, 98]
        pwms = [28, 40, 48, 58, 71, 102, 119, 135]
        for i in range(1, 9):
            (self.hw_curve / f"pwm3_auto_point{i}_temp").write_text(f"{temps[i - 1]}\n", encoding="utf-8")
            (self.hw_curve / f"pwm3_auto_point{i}_pwm").write_text(f"{pwms[i - 1]}\n", encoding="utf-8")
        (self.hw_curve / "pwm3_enable").write_text("2\n", encoding="utf-8")

        self.ctl.setup()
        self.ctl.set_mode("balanced")

        # Only pwm3 drifts back to enable=2
        (self.hw_curve / "pwm3_enable").write_text("2\n", encoding="utf-8")
        watcher = FanWatcher(self.ctl, debounce_sec=0.02, poll_interval_sec=0.1)
        _, synced = watcher.check_and_sync_if_needed("balanced")
        self.assertTrue(synced)
        dev = discover_hwmon(env=self.env)
        self.assertEqual(read_enable(dev, "pwm3"), 1)


if __name__ == "__main__":
    unittest.main()
