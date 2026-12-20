import unittest

from asus_fan import InvalidCurveError
from asus_fan.curves import (
    BASE_CURVES_PCT,
    CUSTOM_PROFILE_NAMES,
    PROFILE_NAMES,
    generate_custom_profiles,
    interpolate_pwm,
    pct_to_pwm,
    pwm_to_pct,
    validate_curve,
)


class TestCurves(unittest.TestCase):
    def test_profile_constants(self) -> None:
        self.assertEqual(PROFILE_NAMES, ("factory", "quiet", "balanced", "performance"))
        self.assertEqual(CUSTOM_PROFILE_NAMES, ("quiet", "balanced", "performance"))
        for name in CUSTOM_PROFILE_NAMES:
            self.assertEqual(len(BASE_CURVES_PCT[name]["pwm1"]), 8)
            self.assertEqual(len(BASE_CURVES_PCT[name]["pwm2"]), 8)

    def test_pct_to_pwm_boundaries_and_rejections(self) -> None:
        self.assertEqual(pct_to_pwm(0), 0)
        self.assertEqual(pct_to_pwm(25), 64)
        self.assertEqual(pct_to_pwm(50), 128)
        self.assertEqual(pct_to_pwm(75), 191)
        self.assertEqual(pct_to_pwm(100), 255)
        self.assertEqual(pwm_to_pct(0), 0)
        self.assertEqual(pwm_to_pct(128), 50)
        self.assertEqual(pwm_to_pct(255), 100)

        for bad in (-1, 101, 50.5, True, False, "50", None):
            with self.assertRaises(InvalidCurveError, msg=f"Should reject {bad!r}"):
                pct_to_pwm(bad)  # type: ignore[arg-type]

        for bad_pwm in (-1, 256, 128.5, True, "128"):
            with self.assertRaises(InvalidCurveError, msg=f"Should reject {bad_pwm!r}"):
                pwm_to_pct(bad_pwm)  # type: ignore[arg-type]

    def test_validate_curve_rejects_non_monotonic_and_wrong_length(self) -> None:
        valid = [(30, 0), (45, 30), (55, 56), (62, 82), (70, 115), (78, 153), (85, 191), (92, 230)]
        self.assertEqual(validate_curve(valid), valid)

        # Wrong length
        with self.assertRaises(InvalidCurveError):
            validate_curve(valid[:-1])

        # Non-monotonic temp
        bad_temp = list(valid)
        bad_temp[3] = (50, 82)
        with self.assertRaises(InvalidCurveError):
            validate_curve(bad_temp)

        # Non-monotonic pwm
        bad_pwm = list(valid)
        bad_pwm[3] = (62, 50)
        with self.assertRaises(InvalidCurveError):
            validate_curve(bad_pwm)

        # Temp out of bounds
        bad_bound = list(valid)
        bad_bound[7] = (106, 230)
        with self.assertRaises(InvalidCurveError):
            validate_curve(bad_bound)

        # Bool rejected
        bad_bool = list(valid)
        bad_bool[0] = (True, 0)  # type: ignore[assignment]
        with self.assertRaises(InvalidCurveError):
            validate_curve(bad_bool)

    def test_interpolate_pwm_clamps_and_interpolates(self) -> None:
        curve = [(30, 50), (50, 150), (50, 170), (70, 210), (75, 220), (80, 230), (85, 240), (90, 255)]
        self.assertEqual(interpolate_pwm(curve, 20), 50)
        self.assertEqual(interpolate_pwm(curve, 30), 50)
        self.assertEqual(interpolate_pwm(curve, 40), 100)
        self.assertEqual(interpolate_pwm(curve, 50), 170)
        self.assertEqual(interpolate_pwm(curve, 95), 255)

    def test_generate_custom_profiles_with_ga401iv_factory(self) -> None:
        ga401iv_factory = {
            "pwm1": [(20, 28), (48, 40), (51, 48), (54, 58), (57, 71), (61, 102), (65, 119), (98, 135)],
            "pwm2": [(20, 35), (48, 53), (51, 63), (54, 71), (57, 86), (61, 112), (65, 130), (98, 155)],
        }
        profiles = generate_custom_profiles(ga401iv_factory)
        self.assertEqual(set(profiles.keys()), {"quiet", "balanced", "performance"})

        for ch in ("pwm1", "pwm2"):
            # Quiet matches base table directly
            expected_quiet = [(t, pct_to_pwm(pct)) for t, pct in BASE_CURVES_PCT["quiet"][ch]]
            self.assertEqual(profiles["quiet"][ch], expected_quiet)

            # Balanced & performance strictly exceed GA401IV factory curve at every point
            for t, pwm in profiles["balanced"][ch]:
                self.assertGreater(pwm, interpolate_pwm(ga401iv_factory[ch], t))
            for t, pwm in profiles["performance"][ch]:
                self.assertGreater(pwm, interpolate_pwm(ga401iv_factory[ch], t))
                self.assertGreaterEqual(pwm, interpolate_pwm(profiles["balanced"][ch], t))

    def test_generate_custom_profiles_auto_lifts_when_factory_is_higher(self) -> None:
        hot_factory = {
            "pwm1": [(20, 100), (45, 150), (52, 180), (58, 200), (64, 210), (70, 220), (78, 240), (95, 255)],
            "pwm2": [(20, 100), (45, 150), (52, 180), (58, 200), (64, 210), (70, 220), (78, 240), (95, 255)],
        }
        profiles = generate_custom_profiles(hot_factory)
        for ch in ("pwm1", "pwm2"):
            bal = validate_curve(profiles["balanced"][ch])
            perf = validate_curve(profiles["performance"][ch])
            for t, pwm in bal:
                self.assertGreaterEqual(pwm, interpolate_pwm(hot_factory[ch], t))
            for t, pwm in perf:
                self.assertGreaterEqual(pwm, interpolate_pwm(hot_factory[ch], t))
                self.assertGreaterEqual(pwm, interpolate_pwm(bal, t))

    def test_generate_custom_profiles_single_and_three_fans(self) -> None:
        base_fac = [(20, 28), (48, 40), (51, 48), (54, 58), (57, 71), (61, 102), (65, 119), (98, 135)]
        one_fan = generate_custom_profiles({"pwm1": base_fac})
        for prof in ("quiet", "balanced", "performance"):
            self.assertEqual(list(one_fan[prof].keys()), ["pwm1"])

        three_fan = generate_custom_profiles({"pwm1": base_fac, "pwm2": base_fac, "pwm3": base_fac})
        for prof in ("quiet", "balanced", "performance"):
            self.assertEqual(list(three_fan[prof].keys()), ["pwm1", "pwm2", "pwm3"])
            validate_curve(three_fan[prof]["pwm3"])

        with self.assertRaises(InvalidCurveError):
            generate_custom_profiles({})


if __name__ == "__main__":
    unittest.main()
