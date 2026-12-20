"""ASUS laptop custom fan curve controller package (asus-nb-wmi / asus_custom_fan_curve)."""

__version__ = "2.0.0"


class AsusFanError(Exception):
    """Base exception for all asus-fan-setting domain errors."""


class HwmonNotFoundError(AsusFanError):
    """Raised when no compatible asus_custom_fan_curve hwmon directory is found."""


class InvalidCurveError(AsusFanError):
    """Raised when a fan curve or PWM/percentage value violates constraints."""


class InvalidModeError(AsusFanError):
    """Raised when an unsupported user mode is requested."""


class AlreadyInitializedError(AsusFanError):
    """Raised when setup is invoked while profiles are already initialized."""


class NotInitializedError(AsusFanError):
    """Raised when set-mode or reset is invoked before initial setup."""


class FactoryResetRefusedError(AsusFanError):
    """Raised when kernel hwmon refuses to reset custom fan buffers to factory defaults."""


__all__ = [
    "__version__",
    "AsusFanError",
    "HwmonNotFoundError",
    "InvalidCurveError",
    "InvalidModeError",
    "AlreadyInitializedError",
    "NotInitializedError",
    "FactoryResetRefusedError",
]
