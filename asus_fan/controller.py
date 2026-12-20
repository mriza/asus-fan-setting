"""Controller orchestrating setup, mode switching, sync, status, and reset."""

from __future__ import annotations

from typing import Callable

from . import (
    AlreadyInitializedError,
    HwmonNotFoundError,
    InvalidModeError,
    NotInitializedError,
)
from .curves import (
    CUSTOM_PROFILE_NAMES,
    generate_custom_profiles,
    pwm_to_pct,
    validate_curve,
)
from .hwmon import (
    HwmonDevice,
    discover_hwmon,
    read_channel_curve,
    read_enable,
    read_fan_rpm,
    read_fan_sensors,
    reset_channel_to_factory_buffer,
    write_channel_curve,
)
from .power_mode import USER_MODES, read_system_power_mode, resolve_target_profile
from .sensors import read_temperatures
from .state import StateStore


class FanController:
    """Coordinates hwmon I/O, curve generation, power-mode resolution, and state."""

    def __init__(
        self,
        state_store: StateStore,
        hwmon_discoverer: Callable[[], HwmonDevice] = discover_hwmon,
        power_mode_reader: Callable[[], tuple[str, str]] = read_system_power_mode,
        temp_reader: Callable[[], dict[str, object]] = read_temperatures,
        dry_run: bool = False,
    ) -> None:
        self.state_store = state_store
        self.hwmon_discoverer = hwmon_discoverer
        self.power_mode_reader = power_mode_reader
        self.temp_reader = temp_reader
        self.dry_run = bool(dry_run)

    def _apply_profile_to_device(
        self,
        device: HwmonDevice,
        target_profile: str,
        factory_data: dict,
        profiles_data: dict | None = None,
    ) -> None:
        if target_profile == "factory":
            curves = factory_data
            enable_val = 2
        else:
            if profiles_data is None:
                profiles_data = self.state_store.load_profiles()
            curves = profiles_data["profiles"][target_profile]
            enable_val = 1

        for ch in device.channels:
            write_channel_curve(
                device,
                ch,
                curves[ch],
                enable=enable_val,
                dry_run=self.dry_run,
            )

    def setup(self) -> dict:
        """Capture factory curves (if absent), generate custom curves, and activate factory."""
        with self.state_store.locked():
            if self.state_store.is_initialized():
                raise AlreadyInitializedError(
                    "Fan profiles are already initialized. Run 'reset' first to set up again."
                )

            device = self.hwmon_discoverer()
            sys_mode, _ = self.power_mode_reader()

            if not self.state_store.has_factory_default():
                for ch in device.channels:
                    if read_enable(device, ch) == 1:
                        reset_channel_to_factory_buffer(
                            device, ch, dry_run=self.dry_run
                        )
                captured = {
                    ch: validate_curve(read_channel_curve(device, ch))
                    for ch in device.channels
                }
                if self.dry_run:
                    factory_data = dict(captured)
                else:
                    factory_data = self.state_store.save_factory_default(
                        captured,
                        temp_scale=device.temp_scale,
                        system_power_mode=sys_mode,
                    )
            else:
                factory_data = self.state_store.load_factory_default()

            custom_profiles = generate_custom_profiles(factory_data)
            self._apply_profile_to_device(device, "factory", factory_data)

            if not self.dry_run:
                self.state_store.save_profiles(custom_profiles)
                self.state_store.save_config("factory")

            return {
                "ok": True,
                "action": "setup",
                "mode": "factory",
                "system_power_mode": sys_mode,
                "effective_profile": "factory",
                "hwmon_path": str(device.curve_dir),
                "dry_run": self.dry_run,
            }

    def set_mode(self, mode: str) -> dict:
        """Persist user mode and immediately apply resolved profile to hwmon."""
        if mode not in USER_MODES:
            raise InvalidModeError(
                f"Invalid mode: {mode!r}. Choose one of {USER_MODES}"
            )

        with self.state_store.locked():
            if not self.state_store.is_initialized():
                raise NotInitializedError(
                    "Application is not initialized yet. Run 'setup' first."
                )

            device = self.hwmon_discoverer()
            sys_mode, _ = self.power_mode_reader()
            target = resolve_target_profile(mode, sys_mode)
            factory_data = self.state_store.load_factory_default()
            profiles_data = self.state_store.load_profiles()

            # Write hardware BEFORE saving config so hwmon failures never corrupt saved mode
            self._apply_profile_to_device(
                device, target, factory_data, profiles_data=profiles_data
            )

            if not self.dry_run:
                self.state_store.save_config(mode)

            return {
                "ok": True,
                "action": "set-mode",
                "mode": mode,
                "system_power_mode": sys_mode,
                "effective_profile": target,
                "hwmon_path": str(device.curve_dir),
                "dry_run": self.dry_run,
            }

    def sync(self) -> dict:
        """Re-detect hwmon and reapply the profile resolved from config and power mode."""
        with self.state_store.locked():
            if not self.state_store.is_initialized():
                return {
                    "ok": True,
                    "action": "sync",
                    "status": "skipped_uninitialized",
                    "dry_run": self.dry_run,
                }

            device = self.hwmon_discoverer()
            cfg = self.state_store.load_config()
            mode = cfg["mode"]
            sys_mode, _ = self.power_mode_reader()
            target = resolve_target_profile(mode, sys_mode)
            factory_data = self.state_store.load_factory_default()
            profiles_data = self.state_store.load_profiles()

            self._apply_profile_to_device(
                device, target, factory_data, profiles_data=profiles_data
            )

            return {
                "ok": True,
                "action": "sync",
                "status": "applied",
                "mode": mode,
                "system_power_mode": sys_mode,
                "effective_profile": target,
                "hwmon_path": str(device.curve_dir),
                "dry_run": self.dry_run,
            }

    def status(self, with_curves: bool = False) -> dict:
        """Return live device, power mode, and profile status (safe if hwmon missing)."""
        sys_mode, sys_source = self.power_mode_reader()
        initialized = self.state_store.is_initialized()
        has_factory = self.state_store.has_factory_default()

        hwmon_path: str | None = None
        rpm_hwmon_path: str | None = None
        temp_scale: int | None = None
        channels: list[str] = []
        fan_rpm: dict[str, int | None] = {"cpu": None, "gpu": None}
        fans: list[dict[str, object]] = []
        enable_states: dict[str, int] = {}
        pwm1_enable: int | None = None
        pwm2_enable: int | None = None
        hwmon_error: str | None = None

        try:
            device = self.hwmon_discoverer()
            hwmon_path = str(device.curve_dir)
            rpm_hwmon_path = str(device.rpm_dir) if device.rpm_dir else None
            temp_scale = device.temp_scale
            channels = list(device.channels)
            fan_rpm = read_fan_rpm(device)
            fans = read_fan_sensors(device)
            enable_states = {ch: read_enable(device, ch) for ch in device.channels}
            pwm1_enable = enable_states.get("pwm1")
            pwm2_enable = enable_states.get("pwm2")
        except HwmonNotFoundError as exc:
            hwmon_error = str(exc)

        user_mode: str | None = None
        effective_profile: str | None = None
        if initialized:
            user_mode = self.state_store.load_config()["mode"]
            effective_profile = resolve_target_profile(user_mode, sys_mode)

        result: dict[str, object] = {
            "initialized": initialized,
            "has_factory_default": has_factory,
            "hwmon_path": hwmon_path,
            "rpm_hwmon_path": rpm_hwmon_path,
            "temp_scale": temp_scale,
            "channels": channels,
            "fan_rpm": fan_rpm,
            "fans": fans,
            "enable_states": enable_states,
            "temperatures": self.temp_reader(),
            "user_mode": user_mode,
            "system_power_mode": sys_mode,
            "system_power_mode_source": sys_source,
            "effective_profile": effective_profile,
            "pwm1_enable": pwm1_enable,
            "pwm2_enable": pwm2_enable,
        }
        if hwmon_error is not None:
            result["hwmon_error"] = hwmon_error

        if with_curves and initialized:
            factory_data = self.state_store.load_factory_default()
            profiles_data = self.state_store.load_profiles()["profiles"]
            curve_channels = tuple(
                channels or factory_data.get("channels") or ("pwm1", "pwm2")
            )

            def _fmt(curve_map: dict) -> dict[str, list[dict[str, int]]]:
                return {
                    ch: [
                        {"temp_c": t, "pwm": p, "pct": pwm_to_pct(p)}
                        for t, p in curve_map[ch]
                    ]
                    for ch in curve_channels
                    if ch in curve_map
                }

            curves_payload = {"factory": _fmt(factory_data)}
            for name in CUSTOM_PROFILE_NAMES:
                curves_payload[name] = _fmt(profiles_data[name])
            result["curves"] = curves_payload

        return result

    def reset(self) -> dict:
        """Restore factory curves to hwmon and clear active custom state."""
        with self.state_store.locked():
            if not self.state_store.is_initialized():
                raise NotInitializedError(
                    "Application is not initialized yet; no custom profiles to reset."
                )

            device = self.hwmon_discoverer()
            factory_data = self.state_store.load_factory_default()
            self._apply_profile_to_device(device, "factory", factory_data)

            if not self.dry_run:
                self.state_store.clear_active_state()

            return {
                "ok": True,
                "action": "reset",
                "hwmon_path": str(device.curve_dir),
                "dry_run": self.dry_run,
            }
