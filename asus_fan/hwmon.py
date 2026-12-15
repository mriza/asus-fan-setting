"""Dynamic detection and safe sysfs I/O for ASUS custom fan curve hwmon devices."""

from __future__ import annotations

import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping, Sequence

from . import FactoryResetRefusedError, HwmonNotFoundError, InvalidCurveError

CHANNELS: tuple[str, ...] = ("pwm1", "pwm2")
POINT_COUNT: int = 8

_HWMON_INDEX_RE = re.compile(r"^hwmon(\d+)$")


@dataclass(frozen=True)
class HwmonDevice:
    """Resolved sysfs hwmon directories and detected temperature scale."""

    curve_dir: Path
    rpm_dir: Path | None
    temp_scale: int


def _sorted_hwmon_dirs(hwmon_root: Path) -> list[Path]:
    if not hwmon_root.is_dir():
        return []
    entries: list[tuple[int, str, Path]] = []
    try:
        children = list(hwmon_root.iterdir())
    except OSError:
        return []
    for entry in children:
        if not entry.is_dir():
            continue
        match = _HWMON_INDEX_RE.match(entry.name)
        idx = int(match.group(1)) if match else 10**9
        entries.append((idx, entry.name, entry))
    entries.sort(key=lambda item: (item[0], item[1]))
    return [item[2] for item in entries]


def _read_text_safe(path: Path) -> str | None:
    try:
        return path.read_text(encoding="utf-8").strip()
    except OSError:
        return None


def _has_required_curve_files(directory: Path) -> bool:
    for ch in CHANNELS:
        if not (directory / f"{ch}_enable").is_file():
            return False
        for idx in range(1, POINT_COUNT + 1):
            if not (directory / f"{ch}_auto_point{idx}_temp").is_file():
                return False
            if not (directory / f"{ch}_auto_point{idx}_pwm").is_file():
                return False
    return True


def _detect_temp_scale(curve_dir: Path) -> int:
    raw = _read_text_safe(curve_dir / "pwm1_auto_point1_temp")
    if raw is None:
        raise HwmonNotFoundError(
            f"Unable to read pwm1_auto_point1_temp in {curve_dir}"
        )
    try:
        val = int(raw)
    except ValueError as exc:
        raise HwmonNotFoundError(
            f"Invalid temperature value in {curve_dir}: {raw!r}"
        ) from exc
    return 1 if val < 1000 else 1000


def _discover_rpm_dir(
    hwmon_root: Path, env_map: Mapping[str, str]
) -> Path | None:
    override = env_map.get("ASUS_FAN_RPM_HWMON_DIR", "").strip()
    if override:
        candidate = Path(override)
        return candidate if candidate.is_dir() else None

    for entry in _sorted_hwmon_dirs(hwmon_root):
        if _read_text_safe(entry / "name") == "asus" and (
            (entry / "fan1_input").is_file() or (entry / "fan2_input").is_file()
        ):
            return entry
    return None


def discover_hwmon(
    hwmon_root: Path = Path("/sys/class/hwmon"),
    env: Mapping[str, str] | None = None,
) -> HwmonDevice:
    """Detect the active asus_custom_fan_curve hwmon directory and optional RPM hwmon."""
    env_map = os.environ if env is None else env
    override = env_map.get("ASUS_FAN_HWMON_DIR", "").strip()

    if override:
        curve_dir = Path(override)
        if not curve_dir.is_dir() or not _has_required_curve_files(curve_dir):
            raise HwmonNotFoundError(
                f"Invalid or incomplete hwmon override directory: {curve_dir}"
            )
        rpm_dir = _discover_rpm_dir(hwmon_root, env_map)
        return HwmonDevice(
            curve_dir=curve_dir,
            rpm_dir=rpm_dir,
            temp_scale=_detect_temp_scale(curve_dir),
        )

    for entry in _sorted_hwmon_dirs(hwmon_root):
        if _read_text_safe(entry / "name") != "asus_custom_fan_curve":
            continue
        if not _has_required_curve_files(entry):
            continue
        rpm_dir = _discover_rpm_dir(hwmon_root, env_map)
        return HwmonDevice(
            curve_dir=entry,
            rpm_dir=rpm_dir,
            temp_scale=_detect_temp_scale(entry),
        )

    raise HwmonNotFoundError(
        "No 'asus_custom_fan_curve' hwmon directory with 8 pwm1/pwm2 curve points was found."
    )


def _validate_channel(channel: str) -> None:
    if channel not in CHANNELS:
        raise ValueError(f"Invalid fan channel: {channel!r}")


def read_channel_curve(device: HwmonDevice, channel: str) -> list[tuple[int, int]]:
    """Read 8 (temp_c, pwm) points from sysfs for the given channel."""
    _validate_channel(channel)
    points: list[tuple[int, int]] = []
    for idx in range(1, POINT_COUNT + 1):
        temp_raw = _read_text_safe(device.curve_dir / f"{channel}_auto_point{idx}_temp")
        pwm_raw = _read_text_safe(device.curve_dir / f"{channel}_auto_point{idx}_pwm")
        if temp_raw is None or pwm_raw is None:
            raise HwmonNotFoundError(
                f"Failed to read point {idx} of channel {channel} in {device.curve_dir}"
            )
        points.append((int(temp_raw) // device.temp_scale, int(pwm_raw)))
    return points


def read_enable(device: HwmonDevice, channel: str) -> int:
    """Read pwm*_enable value for the given channel."""
    _validate_channel(channel)
    raw = _read_text_safe(device.curve_dir / f"{channel}_enable")
    if raw is None:
        raise HwmonNotFoundError(
            f"Failed to read {channel}_enable in {device.curve_dir}"
        )
    return int(raw)


def read_fan_rpm(device: HwmonDevice) -> dict[str, int | None]:
    """Read optional CPU/GPU RPM from the companion 'asus' hwmon directory."""
    if device.rpm_dir is None:
        return {"cpu": None, "gpu": None}

    result: dict[str, int | None] = {}
    for label, filename in (("cpu", "fan1_input"), ("gpu", "fan2_input")):
        raw = _read_text_safe(device.rpm_dir / filename)
        try:
            result[label] = int(raw) if raw is not None else None
        except ValueError:
            result[label] = None
    return result


def reset_channel_to_factory_buffer(
    device: HwmonDevice, channel: str, dry_run: bool = False
) -> None:
    """Write '3' to pwm*_enable to reset kernel custom curve buffers back to factory."""
    _validate_channel(channel)
    if dry_run:
        return
    try:
        (device.curve_dir / f"{channel}_enable").write_text("3\n", encoding="utf-8")
    except OSError as exc:
        raise FactoryResetRefusedError(
            f"Kernel refused factory buffer reset ({channel}_enable=3): {exc}"
        ) from exc


def write_channel_curve(
    device: HwmonDevice,
    channel: str,
    points: Sequence[tuple[int, int]],
    enable: int,
    dry_run: bool = False,
) -> None:
    """Write all 8 (temp, pwm) points to sysfs before updating pwm*_enable."""
    _validate_channel(channel)
    if enable not in (1, 2):
        raise ValueError(f"Invalid enable value: {enable!r} (must be 1 or 2)")
    if len(points) != POINT_COUNT:
        raise InvalidCurveError(
            f"Curve {channel} must have {POINT_COUNT} points, got {len(points)}"
        )

    if dry_run:
        return

    for idx, (temp_c, pwm_val) in enumerate(points, start=1):
        (device.curve_dir / f"{channel}_auto_point{idx}_temp").write_text(
            f"{int(temp_c) * device.temp_scale}\n", encoding="utf-8"
        )
        (device.curve_dir / f"{channel}_auto_point{idx}_pwm").write_text(
            f"{int(pwm_val)}\n", encoding="utf-8"
        )

    (device.curve_dir / f"{channel}_enable").write_text(f"{enable}\n", encoding="utf-8")
