"""Read-only detection and normalization of system power mode, plus profile resolution."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path
from typing import Mapping, Sequence

from . import InvalidModeError

USER_MODES: tuple[str, ...] = ("factory", "auto", "quiet", "balanced", "performance")
SYSTEM_POWER_MODES: tuple[str, ...] = ("quiet", "balanced", "performance")

_QUIET_TOKENS: tuple[str, ...] = (
    "power-saver",
    "powersave",
    "power save",
    "low-power",
    "quiet",
)
_PERF_TOKENS: tuple[str, ...] = (
    "performance",
    "overboost",
    "turbo",
    "throughput",
)
_BALANCED_TOKENS: tuple[str, ...] = ("balanced",)

_DISPLAY_LABELS: dict[str, str] = {
    "quiet": "Power Save (quiet)",
    "balanced": "Balanced",
    "performance": "Performance",
}


def normalize_power_mode(raw: str | None) -> str:
    """Map KDE / tuned / platform-profile strings into ('quiet', 'balanced', 'performance')."""
    if not raw or not isinstance(raw, str):
        return "balanced"
    cleaned = raw.strip().lower()
    if not cleaned:
        return "balanced"

    for token in _QUIET_TOKENS:
        if token in cleaned:
            return "quiet"
    for token in _PERF_TOKENS:
        if token in cleaned:
            return "performance"
    for token in _BALANCED_TOKENS:
        if token in cleaned:
            return "balanced"
    return "balanced"


def _default_sysfs_paths() -> list[Path]:
    base = Path("/sys/devices/platform/asus-nb-wmi/platform-profile")
    paths: list[Path] = []
    if base.is_dir():
        paths.extend(sorted(base.glob("platform-profile-*/profile")))
    paths.append(Path("/sys/firmware/acpi/platform_profile"))
    return paths


def read_system_power_mode(
    env: Mapping[str, str] | None = None,
    platform_profile_paths: Sequence[Path] | None = None,
) -> tuple[str, str]:
    """Read the current system power mode strictly read-only. Returns (mode, source)."""
    env_map = os.environ if env is None else env

    raw_override = env_map.get("ASUS_FAN_POWER_MODE", "").strip()
    if raw_override:
        return normalize_power_mode(raw_override), "env:ASUS_FAN_POWER_MODE"

    file_override = env_map.get("ASUS_FAN_PLATFORM_PROFILE_FILE", "").strip()
    if file_override:
        candidate = Path(file_override)
        try:
            text = candidate.read_text(encoding="utf-8").strip()
            if text:
                return normalize_power_mode(text), str(candidate)
        except OSError:
            pass

    candidates = (
        list(platform_profile_paths)
        if platform_profile_paths is not None
        else _default_sysfs_paths()
    )
    for path in candidates:
        try:
            text = path.read_text(encoding="utf-8").strip()
            if text:
                return normalize_power_mode(text), str(path)
        except OSError:
            continue

    for cmd, label in (
        (["tuned-adm", "active"], "tuned-adm"),
        (["powerprofilesctl", "get"], "powerprofilesctl"),
    ):
        try:
            res = subprocess.run(
                cmd,
                capture_output=True,
                text=True,
                timeout=2,
                check=False,
            )
            if res.returncode == 0 and res.stdout.strip():
                out = res.stdout.strip()
                if label == "tuned-adm" and ":" in out:
                    out = out.split(":", 1)[1].strip()
                return normalize_power_mode(out), label
        except (OSError, subprocess.SubprocessError):
            continue

    return "balanced", "fallback:default"


def resolve_target_profile(user_mode: str, system_power_mode: str) -> str:
    """Resolve active fan curve profile ('factory'|'quiet'|'balanced'|'performance')."""
    if user_mode not in USER_MODES:
        raise InvalidModeError(f"Mode pengguna tidak dikenal: {user_mode!r}")
    if user_mode == "factory":
        return "factory"
    if user_mode == "auto":
        return normalize_power_mode(system_power_mode)
    return user_mode


def display_power_mode_label(mode: str) -> str:
    """Human-readable label for a normalized system power mode."""
    normalized = normalize_power_mode(mode)
    return _DISPLAY_LABELS[normalized]
