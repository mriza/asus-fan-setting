"""Read-only CPU, iGPU, and battery-safe NVIDIA dGPU temperature readers."""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path
from typing import Callable, Mapping

from .hwmon import _read_text_safe, _sorted_hwmon_dirs

_CPU_DRIVER_PRIORITY: tuple[str, ...] = ("k10temp", "coretemp", "acpitz")
_IGPU_DRIVERS: tuple[str, ...] = ("amdgpu", "i915", "xe")


def _parse_temp_c(raw: str | None) -> float | None:
    if raw is None:
        return None
    try:
        val = int(raw)
    except ValueError:
        return None
    temp_c = val / 1000.0 if val >= 200 else float(val)
    return round(temp_c, 1)


def _read_labeled_temp(
    hwmon_dir: Path, preferred_labels: tuple[str, ...]
) -> float | None:
    try:
        input_files = sorted(hwmon_dir.glob("temp*_input"))
    except OSError:
        return None

    for input_path in input_files:
        prefix = input_path.name[: -len("_input")]
        label = (_read_text_safe(hwmon_dir / f"{prefix}_label") or "").lower()
        if any(tok in label for tok in preferred_labels):
            parsed = _parse_temp_c(_read_text_safe(input_path))
            if parsed is not None:
                return parsed

    return _parse_temp_c(_read_text_safe(hwmon_dir / "temp1_input"))


def read_cpu_temp_c(hwmon_root: Path = Path("/sys/class/hwmon")) -> float | None:
    """Read CPU temperature in Celsius from k10temp, coretemp, or acpitz."""
    by_name: dict[str, Path] = {}
    for entry in _sorted_hwmon_dirs(hwmon_root):
        name = _read_text_safe(entry / "name")
        if name in _CPU_DRIVER_PRIORITY and name not in by_name:
            by_name[name] = entry

    for driver in _CPU_DRIVER_PRIORITY:
        if driver in by_name:
            temp = _read_labeled_temp(by_name[driver], ("tctl", "package"))
            if temp is not None:
                return temp
    return None


def read_igpu_temp_c(hwmon_root: Path = Path("/sys/class/hwmon")) -> float | None:
    """Read integrated GPU temperature in Celsius from amdgpu, i915, or xe."""
    for entry in _sorted_hwmon_dirs(hwmon_root):
        name = _read_text_safe(entry / "name")
        if name in _IGPU_DRIVERS:
            temp = _read_labeled_temp(entry, ("edge",))
            if temp is not None:
                return temp
    return None


def detect_nvidia_gpu_runtime_status(
    pci_root: Path = Path("/sys/bus/pci/devices"),
) -> str | None:
    """Return runtime_status of the NVIDIA display PCI device, or None if absent."""
    if not pci_root.is_dir():
        return None
    try:
        devices = sorted(pci_root.iterdir())
    except OSError:
        return None

    for dev in devices:
        if not dev.is_dir():
            continue
        vendor = (_read_text_safe(dev / "vendor") or "").lower()
        pci_class = (_read_text_safe(dev / "class") or "").lower()
        if vendor == "0x10de" and (
            pci_class.startswith("0x0300") or pci_class.startswith("0x0302")
        ):
            status = _read_text_safe(dev / "power" / "runtime_status")
            return status.lower() if status else "unknown"
    return None


def read_dgpu_temp_c(
    pci_root: Path = Path("/sys/bus/pci/devices"),
    runner: Callable[..., subprocess.CompletedProcess[str]] = subprocess.run,
    which: Callable[[str], str | None] = shutil.which,
) -> tuple[float | None, str]:
    """Read NVIDIA dGPU temperature without waking a runtime-suspended GPU."""
    state = detect_nvidia_gpu_runtime_status(pci_root)
    if state is None:
        return None, "unavailable"
    if state == "suspended":
        return None, "suspended"

    if which("nvidia-smi") is None:
        return None, state

    try:
        res = runner(
            [
                "nvidia-smi",
                "--query-gpu=temperature.gpu",
                "--format=csv,noheader",
            ],
            capture_output=True,
            text=True,
            timeout=2,
            check=False,
        )
    except (OSError, subprocess.SubprocessError):
        return None, state

    if res.returncode != 0 or not res.stdout.strip():
        return None, state

    first_line = res.stdout.strip().splitlines()[0].strip()
    try:
        return round(float(first_line), 1), "active"
    except ValueError:
        return None, state


def read_temperatures(
    hwmon_root: Path | None = None,
    pci_root: Path | None = None,
    env: Mapping[str, str] | None = None,
) -> dict[str, object]:
    """Read CPU, iGPU, and dGPU temperatures safely without waking suspended dGPU."""
    env_map = os.environ if env is None else env
    resolved_hwmon = hwmon_root or Path(
        env_map.get("ASUS_FAN_SENSOR_HWMON_ROOT", "").strip() or "/sys/class/hwmon"
    )
    resolved_pci = pci_root or Path(
        env_map.get("ASUS_FAN_PCI_ROOT", "").strip() or "/sys/bus/pci/devices"
    )

    cpu_c = read_cpu_temp_c(resolved_hwmon)
    igpu_c = read_igpu_temp_c(resolved_hwmon)
    dgpu_c, dgpu_state = read_dgpu_temp_c(resolved_pci)
    return {
        "cpu_c": cpu_c,
        "igpu_c": igpu_c,
        "dgpu_c": dgpu_c,
        "dgpu_state": dgpu_state,
    }
