# Battery Charge Limit Design

## Intent

Add a battery charge limit control to the Settings window so users can manage charging without installing TLP or replacing the desktop's power-profile service. The feature should work through the Linux power-supply sysfs interface and remain active after reboot and resume.

## Goals

- Show charge-limit capability and the current threshold in Settings when a compatible battery attribute is available.
- Let the user choose a threshold with a slider and explicitly apply it with an adjacent Apply button.
- Persist the selected threshold in root-owned application state and restore it on boot and wake, independent of the GUI process.
- Detect battery devices dynamically through `charge_control_end_threshold`; do not hard-code ASUS model names or `BAT0`.
- Give clear unavailable, applying, success, and error feedback.

## Non-goals

- No TLP integration or changes to KDE `power-profiles-daemon`.
- No start-charge threshold support; this feature controls only the stop threshold.
- No fan-control changes.

## Approaches

1. Store the value only in GUI preferences and apply it when the GUI starts. This is simpler, but the threshold can remain at the firmware default after reboot until the GUI runs.
2. Store the validated value through a narrowly scoped privileged `asusfanctl` command and reapply it from the existing boot and wake services. This is the selected approach because it remains effective independently of GUI startup and follows the project's existing privileged-command boundary.

## Design

- Add a Battery Charge Limit card to the Settings window's General tab. A 40–100% slider selects a value; the adjacent Apply button performs the write. A value of 100% restores the default/no-limit behavior.
- Discover supported batteries by enumerating power-supply devices exposing `charge_control_end_threshold`. Apply the threshold to each compatible battery, verify the reported value, and show a useful error if none are available or a write fails.
- Persist the validated percentage in root-owned state under the existing application state directory. The CLI accepts the percentage through bounded stdin rather than a sysfs path or unrestricted command argument.
- Extend the exact sudoers allowlist with the fixed CLI command; do not add wildcard command arguments.
- Reapply the saved value during existing `sync --source boot` and `sync --source wake` flows, after the relevant sysfs attributes are available. If no saved limit exists, leave firmware behavior unchanged.
- Treat 100% as the disabled/default threshold. Do not silently claim success if the kernel reports a different threshold.

## Constraints and open implementation details

- ASUS `asus_wmi` exposes only a stop threshold; some firmware may ignore unsupported values even when the sysfs write itself succeeds.
- Preserve compatibility with existing settings JSON by adding any new persisted field with a serde default, or keep the privileged battery value in its dedicated root-owned state file.
- Preserve the project's fixed, wildcard-free sudoers security model and use its existing background-task pattern for privileged work.
