import json
import tempfile
import threading
import unittest
from pathlib import Path

from asus_fan import InvalidCurveError, InvalidModeError
from asus_fan.curves import generate_custom_profiles
from asus_fan.power_mode import USER_MODES
from asus_fan.state import StateStore


class TestStateStore(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.state_dir = Path(self.tmp.name) / "state"
        self.store = StateStore(self.state_dir)
        self.factory_curves = {
            "pwm1": [(20, 28), (48, 40), (51, 48), (54, 58), (57, 71), (61, 102), (65, 119), (98, 135)],
            "pwm2": [(20, 35), (48, 53), (51, 63), (54, 71), (57, 86), (61, 112), (65, 130), (98, 155)],
        }

    def tearDown(self) -> None:
        self.tmp.cleanup()

    def test_atomic_write_and_roundtrip_no_stray_tmp(self) -> None:
        self.assertFalse(self.store.has_factory_default())
        self.assertFalse(self.store.is_initialized())

        with self.store.locked():
            self.store.save_factory_default(self.factory_curves, temp_scale=1, system_power_mode="balanced")
            profiles = generate_custom_profiles(self.factory_curves)
            self.store.save_profiles(profiles)
            self.store.save_config("auto")

        self.assertTrue(self.store.has_factory_default())
        self.assertTrue(self.store.is_initialized())

        loaded_factory = self.store.load_factory_default()
        self.assertEqual(loaded_factory["pwm1"], self.factory_curves["pwm1"])
        self.assertEqual(loaded_factory["temp_scale"], 1)

        loaded_profiles = self.store.load_profiles()
        self.assertEqual(set(loaded_profiles["profiles"].keys()), {"quiet", "balanced", "performance"})

        loaded_cfg = self.store.load_config()
        self.assertEqual(loaded_cfg["mode"], "auto")

        # No stray .tmp files left behind
        tmp_files = list(self.state_dir.glob("*.tmp*"))
        self.assertEqual(tmp_files, [])

    def test_invalid_mode_and_corrupt_json_rejected(self) -> None:
        with self.assertRaises(InvalidModeError):
            self.store.save_config("bogus")

        self.state_dir.mkdir(parents=True, exist_ok=True)
        self.store.config_file.write_text("{corrupt json", encoding="utf-8")
        with self.assertRaises(ValueError):
            self.store.load_config()

        bad_factory = dict(self.factory_curves)
        bad_factory["pwm1"] = [(30, 10)]  # invalid length
        with self.assertRaises(InvalidCurveError):
            self.store.save_factory_default(bad_factory, temp_scale=1, system_power_mode="balanced")

    def test_clear_active_state_preserves_factory_default(self) -> None:
        with self.store.locked():
            self.store.save_factory_default(self.factory_curves, temp_scale=1, system_power_mode="balanced")
            self.store.save_profiles(generate_custom_profiles(self.factory_curves))
            self.store.save_config("performance")
            self.store.clear_active_state()

        self.assertTrue(self.store.has_factory_default())
        self.assertFalse(self.store.is_initialized())
        self.assertFalse(self.store.config_file.exists())
        self.assertFalse(self.store.profiles_file.exists())

    def test_state_lock_serializes_concurrent_writes(self) -> None:
        errors: list[Exception] = []
        modes_cycle = list(USER_MODES)

        def worker(idx: int) -> None:
            try:
                for step in range(15):
                    target = modes_cycle[(idx + step) % len(modes_cycle)]
                    with self.store.locked():
                        self.store.save_config(target)
                        cfg = self.store.load_config()
                        if cfg["mode"] != target:
                            raise AssertionError(f"Expected {target}, got {cfg['mode']}")
            except Exception as exc:
                errors.append(exc)

        threads = [threading.Thread(target=worker, args=(i,)) for i in range(6)]
        for t in threads:
            t.start()
        for t in threads:
            t.join()

        self.assertEqual(errors, [])
        final_cfg = json.loads(self.store.config_file.read_text(encoding="utf-8"))
        self.assertIn(final_cfg["mode"], USER_MODES)

    def test_single_fan_three_fan_and_legacy_v2_compatibility(self) -> None:
        # 1-fan store
        s1 = StateStore(self.state_dir / "one")
        one_curve = {"pwm1": self.factory_curves["pwm1"]}
        s1.save_factory_default(one_curve, temp_scale=1, system_power_mode="balanced")
        s1.save_profiles(generate_custom_profiles(one_curve))
        self.assertEqual(s1.load_factory_default()["channels"], ["pwm1"])
        self.assertEqual(s1.load_profiles()["channels"], ["pwm1"])

        # 3-fan store
        s3 = StateStore(self.state_dir / "three")
        three_curve = {
            "pwm1": self.factory_curves["pwm1"],
            "pwm2": self.factory_curves["pwm2"],
            "pwm3": self.factory_curves["pwm1"],
        }
        s3.save_factory_default(three_curve, temp_scale=1, system_power_mode="balanced")
        s3.save_profiles(generate_custom_profiles(three_curve))
        self.assertEqual(s3.load_factory_default()["channels"], ["pwm1", "pwm2", "pwm3"])
        self.assertEqual(s3.load_profiles()["channels"], ["pwm1", "pwm2", "pwm3"])

        # Legacy v2 factory_default.json without 'channels' key loads seamlessly
        s_legacy = StateStore(self.state_dir / "legacy")
        s_legacy.state_dir.mkdir(parents=True, exist_ok=True)
        legacy_payload = {
            "version": 1,
            "temp_scale": 1,
            "pwm1": [[t, p] for t, p in self.factory_curves["pwm1"]],
            "pwm2": [[t, p] for t, p in self.factory_curves["pwm2"]],
        }
        s_legacy.factory_file.write_text(json.dumps(legacy_payload), encoding="utf-8")
        loaded = s_legacy.load_factory_default()
        self.assertEqual(loaded["channels"], ["pwm1", "pwm2"])
        self.assertEqual(loaded["pwm1"], self.factory_curves["pwm1"])


if __name__ == "__main__":
    unittest.main()
