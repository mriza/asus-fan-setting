"""Dynamic detection and safe sysfs I/O for ASUS custom fan curve hwmon devices."""

from __future__ import annotations

import os
import re
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping, Sequence

from . import FactoryResetRefusedError, HwmonNotFoundError, InvalidCurveError

DEFAULT_CHANNELS: tuple[str, ...] = ("pwm1", "pwm2")
CHANNELS: tuple[str, ...] = DEFAULT_CHANNELS
POINT_COUNT: int = 8

_HWMON_INDEX_RE = re.compile(r"^hwmon(\d+)$")
_PWM_ENABLE_RE = re.compile(r"^pwm(\d+)_enable$")
_FAN_INPUT_RE = re.compile(r"^fan(\d+)_input$")
_PWM_NAME_RE = re.compile(r"^pwm(\d+)$")

_DEFAULT_FAN_LABELS: dict[int, str] = {
    1: "cpu",
    2: "gpu",
    3: "mid",
}


@dataclass(frozen=True)
class HwmonDevice:
    """Resolved sysfs hwmon directories, detected temperature scale, and PWM channels."""

    curve_dir: Path
    rpm_dir: Path | None
    temp_scale: int
    channels: tuple[str, ...] = DEFAULT_CHANNELS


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


def _channel_has_required_files(directory: Path, channel: str) -> bool:
    if not (directory / f"{channel}_enable").is_file():
        return False
    for idx in range(1, POINT_COUNT + 1):
        if not (directory / f"{channel}_auto_point{idx}_temp").is_file():
            return False
        if not (directory / f"{channel}_auto_point{idx}_pwm").is_file():
            return False
    return True


def detect_channels(directory: Path) -> tuple[str, ...]:
    """Detect all complete pwm<N> curve channels (1, 2, 3, ...) in an hwmon directory."""
    if not directory.is_dir():
        return ()
    try:
        entries = list(directory.iterdir())
    except OSError:
        return ()

    found: list[tuple[int, str]] = []
    for entry in entries:
        match = _PWM_ENABLE_RE.match(entry.name)
        if not match:
            continue
        idx = int(match.group(1))
        ch = f"pwm{idx}"
        if _channel_has_required_files(directory, ch):
            found.append((idx, ch))
    found.sort(key=lambda item: item[0])
    return tuple(ch for _, ch in found)


def sort_channel_names(channels: Sequence[str]) -> tuple[str, ...]:
    """Validate and sort pwm<N> channel names numerically."""
    parsed: list[tuple[int, str]] = []
    for ch in channels:
        match = _PWM_NAME_RE.match(ch)
        if not match:
            raise ValueError(f"Invalid fan channel: {ch!r}")
        parsed.append((int(match.group(1)), ch))
    parsed.sort(key=lambda item: item[0])
    return tuple(ch for _, ch in parsed)


def _detect_temp_scale(curve_dir: Path, first_channel: str) -> int:
    filename = f"{first_channel}_auto_point1_temp"
    raw = _read_text_safe(curve_dir / filename)
    if raw is None:
        raise HwmonNotFoundError(
            f"Unable to read {filename} in {curve_dir}"
        )
    try:
        val = int(raw)
    except ValueError as exc:
        raise HwmonNotFoundError(
            f"Invalid temperature value in {curve_dir}: {raw!r}"
        ) from exc
    return 1 if val < 1000 else 1000


def _has_any_fan_input(directory: Path) -> bool:
    try:
        return any(_FAN_INPUT_RE.match(e.name) for e in directory.iterdir())
    except OSError:
        return False


def _discover_rpm_dir(
    hwmon_root: Path, env_map: Mapping[str, str]
) -> Path | None:
    override = env_map.get("ASUS_FAN_RPM_HWMON_DIR", "").strip()
    if override:
        candidate = Path(override)
        return candidate if candidate.is_dir() else None

    for entry in _sorted_hwmon_dirs(hwmon_root):
        if _read_text_safe(entry / "name") == "asus" and _has_any_fan_input(entry):
            return entry
    return None


def discover_hwmon(
    hwmon_root: Path = Path("/sys/class/hwmon"),
    env: Mapping[str, str] | None = None,
) -> HwmonDevice:
    """Detect the active asus_custom_fan_curve hwmon directory, channels, and optional RPM hwmon."""
    env_map = os.environ if env is None else env
    override = env_map.get("ASUS_FAN_HWMON_DIR", "").strip()

    if override:
        curve_dir = Path(override)
        channels = detect_channels(curve_dir)
        if not curve_dir.is_dir() or not channels:
            raise HwmonNotFoundError(
                f"Invalid or incomplete hwmon override directory: {curve_dir}"
            )
        rpm_dir = _discover_rpm_dir(hwmon_root, env_map)
        return HwmonDevice(
            curve_dir=curve_dir,
            rpm_dir=rpm_dir,
            temp_scale=_detect_temp_scale(curve_dir, channels[0]),
            channels=channels,
        )

    for entry in _sorted_hwmon_dirs(hwmon_root):
        if _read_text_safe(entry / "name") != "asus_custom_fan_curve":
            continue
        channels = detect_channels(entry)
        if not channels:
            continue
        rpm_dir = _discover_rpm_dir(hwmon_root, env_map)
        return HwmonDevice(
            curve_dir=entry,
            rpm_dir=rpm_dir,
            temp_scale=_detect_temp_scale(entry, channels[0]),
            channels=channels,
        )

    raise HwmonNotFoundError(
        "No 'asus_custom_fan_curve' hwmon directory with 8-point pwm curve files was found."
    )


def _validate_channel(channel: str, device: HwmonDevice | None = None) -> None:
    if not _PWM_NAME_RE.match(channel):
        raise ValueError(f"Invalid fan channel: {channel!r}")
    if device is not None and channel not in device.channels:
        raise ValueError(
            f"Fan channel {channel!r} not available on device (detected: {device.channels})"
        )


def read_channel_curve(device: HwmonDevice, channel: str) -> list[tuple[int, int]]:
    """Read 8 (temp_c, pwm) points from sysfs for the given channel."""
    _validate_channel(channel, device)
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
    _validate_channel(channel, device)
    raw = _read_text_safe(device.curve_dir / f"{channel}_enable")
    if raw is None:
        raise HwmonNotFoundError(
            f"Failed to read {channel}_enable in {device.curve_dir}"
        )
    return int(raw)


def read_fan_sensors(device: HwmonDevice) -> list[dict[str, object]]:
    """Dynamically read all fan<N>_input RPM values and labels from the companion 'asus' hwmon."""
    if device.rpm_dir is None or not device.rpm_dir.is_dir():
        return []
    try:
        entries = list(device.rpm_dir.iterdir())
    except OSError:
        return []

    found: list[tuple[int, Path]] = []
    for entry in entries:
        match = _FAN_INPUT_RE.match(entry.name)
        if match:
            found.append((int(match.group(1)), entry))
    found.sort(key=lambda item: item[0])

    sensors: list[dict[str, object]] = []
    for idx, input_path in found:
        label = _read_text_safe(device.rpm_dir / f"fan{idx}_label") or (
            f"{_DEFAULT_FAN_LABELS.get(idx, f'fan{idx}')}_fan"
        )
        raw = _read_text_safe(input_path)
        try:
            rpm: int | None = int(raw) if raw is not None else None
        except ValueError:
            rpm = None
        sensors.append({"index": idx, "channel": f"pwm{idx}", "label": label, "rpm": rpm})
    return sensors


def read_fan_rpm(device: HwmonDevice) -> dict[str, int | None]:
    """Read CPU/GPU (and optional Mid) RPM from the companion 'asus' hwmon directory."""
    result: dict[str, int | None] = {"cpu": None, "gpu": None}
    if device.rpm_dir is None:
        return result

    for sensor in read_fan_sensors(device):
        idx = int(sensor["index"])  # type: ignore[arg-type]
        rpm = sensor["rpm"]  # type: ignore[assignment]
        key = _DEFAULT_FAN_LABELS.get(idx, f"fan{idx}")
        result[key] = rpm  # type: ignore[assignment]
    return result


def reset_channel_to_factory_buffer(
    device: HwmonDevice, channel: str, dry_run: bool = False
) -> None:
    """Write '3' to pwm*_enable to reset kernel custom curve buffers back to factory."""
    _validate_channel(channel, device)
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
    _validate_channel(channel, device)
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
