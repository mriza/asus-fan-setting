"""Atomic JSON state storage with advisory file locking for asus-fan-ctl."""

from __future__ import annotations

import fcntl
import json
import os
import re
import tempfile
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path
from typing import Iterator, Mapping, Sequence

from . import InvalidCurveError, InvalidModeError
from .curves import CUSTOM_PROFILE_NAMES, validate_curve
from .hwmon import sort_channel_names
from .power_mode import USER_MODES

DEFAULT_STATE_DIR = Path("/var/lib/asus-fan-ctl")
_PWM_KEY_RE = re.compile(r"^pwm(\d+)$")


def _extract_channel_keys(mapping: Mapping[str, object]) -> tuple[str, ...]:
    keys = [key for key in mapping if _PWM_KEY_RE.match(key)]
    if not keys:
        raise InvalidCurveError("No pwm<N> curve channels found in state data")
    return sort_channel_names(keys)


def _utc_now_iso() -> str:
    return datetime.now(timezone.utc).isoformat()


def _atomic_write_json(path: Path, payload: Mapping[str, object]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    serialized = json.dumps(payload, indent=2, sort_keys=True) + "\n"
    fd, tmp_name = tempfile.mkstemp(
        prefix=f".{path.name}.",
        suffix=".tmp",
        dir=str(path.parent),
    )
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as handle:
            handle.write(serialized)
            handle.flush()
            os.fsync(handle.fileno())
        os.chmod(tmp_path, 0o644)
        os.replace(tmp_path, path)
    except BaseException:
        try:
            tmp_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise


def _read_json(path: Path) -> dict:
    try:
        raw = path.read_text(encoding="utf-8")
    except OSError as exc:
        raise ValueError(f"Failed to read state file {path}: {exc}") from exc
    try:
        data = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise ValueError(f"Invalid JSON in {path}: {exc}") from exc
    if not isinstance(data, dict):
        raise ValueError(f"JSON root must be an object in {path}")
    return data


def _serialize_points(points: Sequence[Sequence[int]]) -> list[list[int]]:
    return [[int(t), int(p)] for t, p in validate_curve(points)]


class StateStore:
    """Manages factory backup, generated profiles, and active user mode JSON files."""

    def __init__(self, state_dir: Path | str = DEFAULT_STATE_DIR) -> None:
        self.state_dir = Path(state_dir)

    @property
    def factory_file(self) -> Path:
        return self.state_dir / "factory_default.json"

    @property
    def profiles_file(self) -> Path:
        return self.state_dir / "profiles.json"

    @property
    def config_file(self) -> Path:
        return self.state_dir / "config.json"

    @property
    def lock_file(self) -> Path:
        return self.state_dir / ".lock"

    @contextmanager
    def locked(self) -> Iterator[None]:
        self.state_dir.mkdir(parents=True, exist_ok=True)
        fd = os.open(self.lock_file, os.O_CREAT | os.O_RDWR, 0o644)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            yield
        finally:
            try:
                fcntl.flock(fd, fcntl.LOCK_UN)
            finally:
                os.close(fd)

    def has_factory_default(self) -> bool:
        return self.factory_file.is_file()

    def is_initialized(self) -> bool:
        return (
            self.factory_file.is_file()
            and self.profiles_file.is_file()
            and self.config_file.is_file()
        )

    def save_factory_default(
        self,
        curves: Mapping[str, Sequence[Sequence[int]]],
        temp_scale: int,
        system_power_mode: str,
    ) -> dict:
        if temp_scale not in (1, 1000):
            raise ValueError(f"Invalid temp_scale: {temp_scale!r}")
        ch_keys = _extract_channel_keys(curves)
        payload: dict[str, object] = {
            "version": 1,
            "captured_at": _utc_now_iso(),
            "temp_scale": int(temp_scale),
            "system_power_mode_at_capture": str(system_power_mode),
            "channels": list(ch_keys),
        }
        for ch in ch_keys:
            payload[ch] = _serialize_points(curves[ch])
        _atomic_write_json(self.factory_file, payload)
        return self.load_factory_default()

    def load_factory_default(self) -> dict:
        data = _read_json(self.factory_file)
        ch_keys = _extract_channel_keys(data)
        for ch in ch_keys:
            data[ch] = validate_curve(data[ch])
        data["channels"] = list(ch_keys)
        return data

    def save_profiles(
        self,
        profiles: Mapping[str, Mapping[str, Sequence[Sequence[int]]]],
    ) -> dict:
        serialized_profiles: dict[str, dict[str, list[list[int]]]] = {}
        expected_channels: tuple[str, ...] | None = None
        for name in CUSTOM_PROFILE_NAMES:
            if name not in profiles:
                raise InvalidCurveError(f"Missing profile '{name}'")
            ch_keys = _extract_channel_keys(profiles[name])
            if expected_channels is None:
                expected_channels = ch_keys
            elif ch_keys != expected_channels:
                raise InvalidCurveError(
                    f"Channel mismatch in profile '{name}': {ch_keys} != {expected_channels}"
                )
            serialized_profiles[name] = {
                ch: _serialize_points(profiles[name][ch]) for ch in ch_keys
            }
        payload = {
            "version": 1,
            "generated_at": _utc_now_iso(),
            "channels": list(expected_channels or ()),
            "profiles": serialized_profiles,
        }
        _atomic_write_json(self.profiles_file, payload)
        return self.load_profiles()

    def load_profiles(self) -> dict:
        data = _read_json(self.profiles_file)
        profiles = data.get("profiles")
        if not isinstance(profiles, dict):
            raise InvalidCurveError("Invalid profiles.json structure")
        validated: dict[str, dict[str, list[tuple[int, int]]]] = {}
        expected_channels: tuple[str, ...] | None = None
        for name in CUSTOM_PROFILE_NAMES:
            if name not in profiles or not isinstance(profiles[name], dict):
                raise InvalidCurveError(f"Profile '{name}' missing from profiles.json")
            ch_keys = _extract_channel_keys(profiles[name])
            if expected_channels is None:
                expected_channels = ch_keys
            elif ch_keys != expected_channels:
                raise InvalidCurveError(
                    f"Channel mismatch in profile '{name}': {ch_keys} != {expected_channels}"
                )
            validated[name] = {
                ch: validate_curve(profiles[name][ch]) for ch in ch_keys
            }
        data["channels"] = list(expected_channels or ())
        data["profiles"] = validated
        return data

    def save_config(self, mode: str) -> dict:
        if mode not in USER_MODES:
            raise InvalidModeError(f"Invalid mode: {mode!r}")
        payload = {
            "version": 1,
            "mode": mode,
            "updated_at": _utc_now_iso(),
        }
        _atomic_write_json(self.config_file, payload)
        return dict(payload)

    def load_config(self) -> dict:
        data = _read_json(self.config_file)
        mode = data.get("mode")
        if mode not in USER_MODES:
            raise InvalidModeError(f"Invalid mode in config.json: {mode!r}")
        return data

    def clear_active_state(self) -> None:
        """Remove active config and generated profiles while keeping factory_default.json."""
        for target in (self.config_file, self.profiles_file):
            try:
                target.unlink(missing_ok=True)
            except OSError:
                pass
