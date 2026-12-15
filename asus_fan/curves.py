"""Fan curve profiles, percentage-PWM conversion, interpolation, auto-lift, and validation."""

from __future__ import annotations

from typing import Mapping, Sequence

from . import InvalidCurveError
from .hwmon import CHANNELS, POINT_COUNT

PROFILE_NAMES: tuple[str, ...] = ("factory", "quiet", "balanced", "performance")
CUSTOM_PROFILE_NAMES: tuple[str, ...] = ("quiet", "balanced", "performance")

BASE_CURVES_PCT: dict[str, dict[str, tuple[tuple[int, int], ...]]] = {
    "quiet": {
        "pwm1": (
            (30, 0),
            (45, 12),
            (55, 22),
            (62, 32),
            (70, 45),
            (78, 60),
            (85, 75),
            (92, 90),
        ),
        "pwm2": (
            (30, 0),
            (45, 12),
            (55, 22),
            (62, 34),
            (70, 48),
            (78, 62),
            (85, 78),
            (92, 90),
        ),
    },
    "balanced": {
        "pwm1": (
            (30, 20),
            (45, 28),
            (52, 38),
            (58, 50),
            (64, 65),
            (70, 78),
            (78, 90),
            (85, 100),
        ),
        "pwm2": (
            (30, 20),
            (45, 28),
            (52, 38),
            (58, 52),
            (64, 68),
            (70, 80),
            (78, 92),
            (85, 100),
        ),
    },
    "performance": {
        "pwm1": (
            (30, 30),
            (45, 42),
            (52, 55),
            (58, 68),
            (65, 80),
            (72, 90),
            (78, 96),
            (82, 100),
        ),
        "pwm2": (
            (30, 30),
            (45, 42),
            (52, 58),
            (58, 70),
            (65, 82),
            (72, 92),
            (78, 98),
            (82, 100),
        ),
    },
}


def _is_strict_int(value: object) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def pct_to_pwm(pct: int) -> int:
    """Convert an integer fan speed percentage (0..100) to PWM (0..255)."""
    if not _is_strict_int(pct) or pct < 0 or pct > 100:
        raise InvalidCurveError(f"Persentase kipas tidak valid: {pct!r} (harus int 0..100)")
    return (pct * 255 + 50) // 100


def pwm_to_pct(pwm: int) -> int:
    """Convert an integer PWM value (0..255) to rounded percentage (0..100)."""
    if not _is_strict_int(pwm) or pwm < 0 or pwm > 255:
        raise InvalidCurveError(f"Nilai PWM tidak valid: {pwm!r} (harus int 0..255)")
    return (pwm * 100 + 127) // 255


def validate_curve(points: Sequence[Sequence[int]]) -> list[tuple[int, int]]:
    """Validate an 8-point monotonic curve [(temp_c, pwm), ...] within hardware bounds."""
    if not isinstance(points, (list, tuple)) or len(points) != POINT_COUNT:
        raise InvalidCurveError(
            f"Kurva harus memiliki tepat {POINT_COUNT} titik, mendapat {len(points) if hasattr(points, '__len__') else 'invalid'}"
        )

    normalized: list[tuple[int, int]] = []
    prev_t = -1
    prev_p = -1
    for idx, pair in enumerate(points):
        if not isinstance(pair, (list, tuple)) or len(pair) != 2:
            raise InvalidCurveError(f"Titik #{idx + 1} harus pasangan [suhu, pwm]")
        t, p = pair[0], pair[1]
        if not _is_strict_int(t) or t < 0 or t > 105:
            raise InvalidCurveError(f"Suhu titik #{idx + 1} tidak valid: {t!r} (0..105)")
        if not _is_strict_int(p) or p < 0 or p > 255:
            raise InvalidCurveError(f"PWM titik #{idx + 1} tidak valid: {p!r} (0..255)")
        if t < prev_t:
            raise InvalidCurveError(
                f"Suhu tidak monotonik pada titik #{idx + 1}: {t} < {prev_t}"
            )
        if p < prev_p:
            raise InvalidCurveError(
                f"PWM tidak monotonik pada titik #{idx + 1}: {p} < {prev_p}"
            )
        prev_t, prev_p = t, p
        normalized.append((t, p))
    return normalized


def interpolate_pwm(curve: Sequence[tuple[int, int]], temp_c: int) -> int:
    """Linearly interpolate PWM at temp_c, clamped at endpoints."""
    validated = validate_curve(curve)
    if temp_c <= validated[0][0]:
        return validated[0][1]
    if temp_c >= validated[-1][0]:
        return validated[-1][1]

    # When duplicate temperatures exist, match the highest PWM at that exact temp
    exact_matches = [p for t, p in validated if t == temp_c]
    if exact_matches:
        return max(exact_matches)

    for idx in range(len(validated) - 1):
        t0, p0 = validated[idx]
        t1, p1 = validated[idx + 1]
        if t0 <= temp_c <= t1:
            if t1 == t0:
                return max(p0, p1)
            ratio = (temp_c - t0) / (t1 - t0)
            return round(p0 + ratio * (p1 - p0))
    return validated[-1][1]


def _enforce_monotonic(points: list[tuple[int, int]]) -> list[tuple[int, int]]:
    result: list[tuple[int, int]] = []
    max_pwm = 0
    for temp_c, pwm in points:
        clamped = min(255, max(max_pwm, pwm))
        max_pwm = clamped
        result.append((temp_c, clamped))
    return result


def generate_custom_profiles(
    factory_curves: Mapping[str, Sequence[tuple[int, int]]],
) -> dict[str, dict[str, list[tuple[int, int]]]]:
    """Generate quiet, balanced, and performance profiles with auto-lift safety floor."""
    validated_factory: dict[str, list[tuple[int, int]]] = {}
    for ch in CHANNELS:
        if ch not in factory_curves:
            raise InvalidCurveError(f"Kurva pabrik untuk {ch} tidak ditemukan")
        validated_factory[ch] = validate_curve(factory_curves[ch])

    quiet: dict[str, list[tuple[int, int]]] = {}
    balanced: dict[str, list[tuple[int, int]]] = {}
    performance: dict[str, list[tuple[int, int]]] = {}

    for ch in CHANNELS:
        quiet[ch] = validate_curve(
            [(t, pct_to_pwm(pct)) for t, pct in BASE_CURVES_PCT["quiet"][ch]]
        )

        bal_raw = [
            (
                t,
                min(
                    255,
                    max(pct_to_pwm(pct), interpolate_pwm(validated_factory[ch], t)),
                ),
            )
            for t, pct in BASE_CURVES_PCT["balanced"][ch]
        ]
        balanced[ch] = validate_curve(_enforce_monotonic(bal_raw))

        perf_raw = [
            (
                t,
                min(
                    255,
                    max(
                        pct_to_pwm(pct),
                        interpolate_pwm(validated_factory[ch], t),
                        interpolate_pwm(balanced[ch], t),
                    ),
                ),
            )
            for t, pct in BASE_CURVES_PCT["performance"][ch]
        ]
        performance[ch] = validate_curve(_enforce_monotonic(perf_raw))

    return {
        "quiet": quiet,
        "balanced": balanced,
        "performance": performance,
    }
