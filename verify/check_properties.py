#!/usr/bin/env python3
"""100x explicit-state BFS property checker driving real asus_fan code."""

from __future__ import annotations

import argparse
import hashlib
import shutil
import sys
import tempfile
from collections import deque
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from asus_fan import (
    AlreadyInitializedError,
    InvalidCurveError,
    InvalidModeError,
    NotInitializedError,
)
from asus_fan.controller import FanController
from asus_fan.curves import (
    generate_custom_profiles,
    interpolate_pwm,
    pct_to_pwm,
    validate_curve,
)
from asus_fan.hwmon import (
    CHANNELS,
    POINT_COUNT,
    discover_hwmon,
    read_channel_curve,
    read_enable,
)
from asus_fan.power_mode import (
    SYSTEM_POWER_MODES,
    USER_MODES,
    normalize_power_mode,
    read_system_power_mode,
    resolve_target_profile,
)
from asus_fan.state import StateStore

FACTORY_PWM1 = [(20, 28), (48, 40), (51, 48), (54, 58), (57, 71), (61, 102), (65, 119), (98, 135)]
FACTORY_PWM2 = [(20, 35), (48, 53), (51, 63), (54, 71), (57, 86), (61, 112), (65, 130), (98, 155)]
DIRTY_CUSTOM_PWM1 = [(30, 80), (45, 120), (52, 150), (58, 180), (64, 200), (70, 220), (78, 240), (85, 255)]
DIRTY_CUSTOM_PWM2 = [(30, 85), (45, 125), (52, 155), (58, 185), (64, 205), (70, 225), (78, 245), (85, 255)]

PROPERTY_IDS = (
    "state-domains",
    "transition-coverage",
    "strict-preconditions",
    "pinned-postconditions",
    "core-invariants",
    "system-liveness",
)


@dataclass(frozen=True)
class ModelState:
    initialized: bool
    factory_exists: bool
    user_mode: str | None
    system_power_mode: str
    hwmon_enable: int
    applied_profile: str | None


def _setup_sandbox(
    base_dir: Path, state: ModelState
) -> tuple[Path, Path, Path, StateStore, FanController]:
    if base_dir.exists():
        shutil.rmtree(base_dir)
    base_dir.mkdir(parents=True, exist_ok=True)

    hw_dir = base_dir / "hwmon8"
    hw_dir.mkdir(parents=True)
    (hw_dir / "name").write_text("asus_custom_fan_curve\n", encoding="utf-8")

    state_dir = base_dir / "state"
    store = StateStore(state_dir)

    factory_curves = {"pwm1": FACTORY_PWM1, "pwm2": FACTORY_PWM2}
    profiles = generate_custom_profiles(factory_curves)

    if state.factory_exists:
        store.save_factory_default(
            factory_curves,
            temp_scale=1,
            system_power_mode=state.system_power_mode,
        )
    if state.initialized:
        store.save_profiles(profiles)
        assert state.user_mode is not None
        store.save_config(state.user_mode)

    if state.applied_profile in ("quiet", "balanced", "performance"):
        hw_curves = profiles[state.applied_profile]
    elif state.applied_profile == "dirty":
        hw_curves = {"pwm1": DIRTY_CUSTOM_PWM1, "pwm2": DIRTY_CUSTOM_PWM2}
    else:
        hw_curves = factory_curves

    for ch in CHANNELS:
        for idx, (temp_c, pwm_val) in enumerate(hw_curves[ch], start=1):
            (hw_dir / f"{ch}_auto_point{idx}_temp").write_text(
                f"{temp_c}\n", encoding="utf-8"
            )
            (hw_dir / f"{ch}_auto_point{idx}_pwm").write_text(
                f"{pwm_val}\n", encoding="utf-8"
            )
        (hw_dir / f"{ch}_enable").write_text(
            f"{state.hwmon_enable}\n", encoding="utf-8"
        )

    profile_file = base_dir / "platform_profile"
    profile_file.write_text(f"{state.system_power_mode}\n", encoding="utf-8")

    env = {
        "ASUS_FAN_HWMON_DIR": str(hw_dir),
        "ASUS_FAN_PLATFORM_PROFILE_FILE": str(profile_file),
    }

    ctl = FanController(
        state_store=store,
        hwmon_discoverer=lambda: discover_hwmon(env=env),
        power_mode_reader=lambda: read_system_power_mode(env=env),
        dry_run=False,
    )
    return hw_dir, profile_file, state_dir, store, ctl


def _classify_hwmon_profile(hw_dir: Path, profiles: dict) -> str | None:
    dev = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw_dir)})
    p1 = read_channel_curve(dev, "pwm1")
    p2 = read_channel_curve(dev, "pwm2")
    if p1 == FACTORY_PWM1 and p2 == FACTORY_PWM2:
        return "factory"
    for name in ("quiet", "balanced", "performance"):
        if p1 == profiles[name]["pwm1"] and p2 == profiles[name]["pwm2"]:
            return name
    return "dirty"


def _observe_state(
    hw_dir: Path,
    profile_file: Path,
    store: StateStore,
    profiles: dict,
) -> ModelState:
    initialized = store.is_initialized()
    factory_exists = store.has_factory_default()
    user_mode = store.load_config()["mode"] if initialized else None
    sys_mode, _ = read_system_power_mode(
        env={"ASUS_FAN_PLATFORM_PROFILE_FILE": str(profile_file)}
    )
    dev = discover_hwmon(env={"ASUS_FAN_HWMON_DIR": str(hw_dir)})
    e1 = read_enable(dev, "pwm1")
    e2 = read_enable(dev, "pwm2")
    if e1 != e2:
        raise AssertionError(f"Divergent channel enables: pwm1={e1}, pwm2={e2}")
    applied = _classify_hwmon_profile(hw_dir, profiles)
    return ModelState(
        initialized=initialized,
        factory_exists=factory_exists,
        user_mode=user_mode,
        system_power_mode=sys_mode,
        hwmon_enable=e1,
        applied_profile=applied,
    )


def _check_domain_and_curve_invariants(failures: dict[str, list[str]]) -> None:
    # Value boundaries (0, negative, float, past limit)
    for bad in (-1, 101, 50.5, True):
        try:
            pct_to_pwm(bad)  # type: ignore[arg-type]
            failures["strict-preconditions"].append(
                f"pct_to_pwm accepted invalid value {bad!r}"
            )
        except InvalidCurveError:
            pass
    if pct_to_pwm(0) != 0 or pct_to_pwm(100) != 255:
        failures["pinned-postconditions"].append("pct_to_pwm boundary mismatch for 0/100")

    # KDE Power Save & alias normalization
    for raw, expected in (
        ("Power Save", "quiet"),
        ("power-saver", "quiet"),
        ("powersave", "quiet"),
        ("low-power", "quiet"),
        ("quiet", "quiet"),
        ("balanced", "balanced"),
        ("performance", "performance"),
    ):
        got = normalize_power_mode(raw)
        if got != expected:
            failures["core-invariants"].append(
                f"normalize_power_mode({raw!r}) returned {got!r}, expected {expected!r}"
            )

    # Auto-lift safety floor check across 1-fan, 2-fan (GA401IV), 3-fan, and hot factory curves
    hot_factory = {
        "pwm1": [(20, 90), (45, 140), (52, 175), (58, 195), (64, 210), (70, 225), (78, 240), (95, 255)],
        "pwm2": [(20, 90), (45, 140), (52, 175), (58, 195), (64, 210), (70, 225), (78, 240), (95, 255)],
    }
    for label, fac in (
        ("one-fan", {"pwm1": FACTORY_PWM1}),
        ("ga401iv", {"pwm1": FACTORY_PWM1, "pwm2": FACTORY_PWM2}),
        ("three-fan", {"pwm1": FACTORY_PWM1, "pwm2": FACTORY_PWM2, "pwm3": FACTORY_PWM1}),
        ("hot", hot_factory),
    ):
        profs = generate_custom_profiles(fac)
        for ch in fac:
            bal = validate_curve(profs["balanced"][ch])
            perf = validate_curve(profs["performance"][ch])
            for t, p in bal:
                if p < interpolate_pwm(fac[ch], t):
                    failures["core-invariants"].append(
                        f"Auto-lift invariant broken ({label}/{ch}): balanced({t}°C)={p} < factory"
                    )
            for t, p in perf:
                if p < interpolate_pwm(fac[ch], t) or p < interpolate_pwm(bal, t):
                    failures["core-invariants"].append(
                        f"Auto-lift invariant broken ({label}/{ch}): performance({t}°C)={p} < floor"
                    )


def run_verification(target_property: str | None = None) -> int:
    failures: dict[str, list[str]] = {pid: [] for pid in PROPERTY_IDS}
    _check_domain_and_curve_invariants(failures)

    base_profiles = generate_custom_profiles(
        {"pwm1": FACTORY_PWM1, "pwm2": FACTORY_PWM2}
    )

    # Start states: clean uninitialized + post-reset uninitialized (factory_exists=True)
    # across all 3 system power modes
    init_states = [
        ModelState(False, False, None, sys_m, 2, "factory")
        for sys_m in SYSTEM_POWER_MODES
    ] + [
        ModelState(False, True, None, sys_m, 2, "factory")
        for sys_m in SYSTEM_POWER_MODES
    ]

    visited: set[ModelState] = set(init_states)
    queue: deque[ModelState] = deque(init_states)
    edges: dict[ModelState, dict[str, ModelState]] = {}
    transition_count = 0
    seen_actions: set[str] = set()

    with tempfile.TemporaryDirectory() as tmp:
        sandbox = Path(tmp) / "sandbox"

        while queue:
            cur = queue.popleft()
            edges.setdefault(cur, {})

            # Validate state domains
            if cur.system_power_mode not in SYSTEM_POWER_MODES:
                failures["state-domains"].append(f"Invalid system_power_mode: {cur}")
            if cur.initialized and cur.user_mode not in USER_MODES:
                failures["state-domains"].append(f"Invalid user_mode when initialized: {cur}")
            if not cur.initialized and cur.user_mode is not None:
                failures["state-domains"].append(f"Uninitialized state has user_mode: {cur}")
            if cur.hwmon_enable not in (1, 2):
                failures["state-domains"].append(f"Invalid hwmon_enable: {cur}")

            # Build transition list including valid & invalid inputs
            actions: list[tuple[str, object]] = [("setup", None), ("sync", None), ("reset", None)]
            for m in (*USER_MODES, "invalid", ""):
                actions.append((f"set_mode:{m}", m))
            for pm in SYSTEM_POWER_MODES:
                actions.append((f"sys_power:{pm}", pm))

            for action_name, arg in actions:
                transition_count += 1
                seen_actions.add(action_name)
                hw_dir, profile_file, _state_dir, store, ctl = _setup_sandbox(sandbox, cur)
                before_sys_mode = cur.system_power_mode

                if action_name == "setup":
                    if cur.initialized:
                        try:
                            ctl.setup()
                            failures["strict-preconditions"].append(
                                f"setup allowed when already initialized: {cur}"
                            )
                        except AlreadyInitializedError:
                            pass
                        after = _observe_state(hw_dir, profile_file, store, base_profiles)
                        if after != cur:
                            failures["strict-preconditions"].append(
                                f"Refused setup mutated state: {cur} -> {after}"
                            )
                    else:
                        res = ctl.setup()
                        after = _observe_state(hw_dir, profile_file, store, base_profiles)
                        if not (
                            after.initialized
                            and after.factory_exists
                            and after.user_mode == "factory"
                            and after.hwmon_enable == 2
                            and after.applied_profile == "factory"
                            and res.get("mode") == "factory"
                        ):
                            failures["pinned-postconditions"].append(
                                f"setup postcondition failed: {cur} -> {after}"
                            )
                        if after.system_power_mode != before_sys_mode:
                            failures["core-invariants"].append(
                                f"setup mutated system_power_mode: {before_sys_mode} -> {after.system_power_mode}"
                            )
                        edges[cur][action_name] = after
                        if after not in visited:
                            visited.add(after)
                            queue.append(after)

                elif action_name.startswith("set_mode:"):
                    mode_arg = str(arg)
                    allowed = cur.initialized and mode_arg in USER_MODES
                    if not allowed:
                        expected_exc = (
                            InvalidModeError if mode_arg not in USER_MODES else NotInitializedError
                        )
                        try:
                            ctl.set_mode(mode_arg)
                            failures["strict-preconditions"].append(
                                f"set_mode({mode_arg!r}) allowed in state {cur}"
                            )
                        except expected_exc:
                            pass
                        after = _observe_state(hw_dir, profile_file, store, base_profiles)
                        if after != cur:
                            failures["strict-preconditions"].append(
                                f"Refused set_mode({mode_arg!r}) mutated state: {cur} -> {after}"
                            )
                    else:
                        res = ctl.set_mode(mode_arg)
                        after = _observe_state(hw_dir, profile_file, store, base_profiles)
                        exp_profile = resolve_target_profile(mode_arg, cur.system_power_mode)
                        exp_enable = 2 if exp_profile == "factory" else 1
                        if not (
                            after.initialized
                            and after.factory_exists
                            and after.user_mode == mode_arg
                            and after.applied_profile == exp_profile
                            and after.hwmon_enable == exp_enable
                            and res.get("effective_profile") == exp_profile
                        ):
                            failures["pinned-postconditions"].append(
                                f"set_mode({mode_arg}) postcondition failed: {cur} -> {after}"
                            )
                        if after.system_power_mode != before_sys_mode:
                            failures["core-invariants"].append(
                                f"set_mode({mode_arg}) mutated system_power_mode!"
                            )
                        edges[cur][action_name] = after
                        if after not in visited:
                            visited.add(after)
                            queue.append(after)

                elif action_name == "sync":
                    res = ctl.sync()
                    after = _observe_state(hw_dir, profile_file, store, base_profiles)
                    if not cur.initialized:
                        if res.get("status") != "skipped_uninitialized" or after != cur:
                            failures["pinned-postconditions"].append(
                                f"sync uninitialized changed state or status: {cur} -> {after}, res={res}"
                            )
                    else:
                        exp_profile = resolve_target_profile(
                            cur.user_mode or "factory", cur.system_power_mode
                        )
                        exp_enable = 2 if exp_profile == "factory" else 1
                        if not (
                            after.initialized
                            and after.user_mode == cur.user_mode
                            and after.applied_profile == exp_profile
                            and after.hwmon_enable == exp_enable
                        ):
                            failures["pinned-postconditions"].append(
                                f"sync postcondition failed: {cur} -> {after}"
                            )
                    if after.system_power_mode != before_sys_mode:
                        failures["core-invariants"].append("sync mutated system_power_mode!")
                    edges[cur][action_name] = after
                    if after not in visited:
                        visited.add(after)
                        queue.append(after)

                elif action_name == "reset":
                    if not cur.initialized:
                        try:
                            ctl.reset()
                            failures["strict-preconditions"].append(
                                f"reset allowed when uninitialized: {cur}"
                            )
                        except NotInitializedError:
                            pass
                        after = _observe_state(hw_dir, profile_file, store, base_profiles)
                        if after != cur:
                            failures["strict-preconditions"].append(
                                f"Refused reset mutated state: {cur} -> {after}"
                            )
                    else:
                        ctl.reset()
                        after = _observe_state(hw_dir, profile_file, store, base_profiles)
                        if not (
                            not after.initialized
                            and after.factory_exists
                            and after.user_mode is None
                            and after.hwmon_enable == 2
                            and after.applied_profile == "factory"
                        ):
                            failures["pinned-postconditions"].append(
                                f"reset postcondition failed: {cur} -> {after}"
                            )
                        if after.system_power_mode != before_sys_mode:
                            failures["core-invariants"].append("reset mutated system_power_mode!")
                        edges[cur][action_name] = after
                        if after not in visited:
                            visited.add(after)
                            queue.append(after)

                elif action_name.startswith("sys_power:"):
                    new_pm = str(arg)
                    # External KDE/kernel switch changes platform_profile and resets hwmon_enable=2
                    nxt = ModelState(
                        initialized=cur.initialized,
                        factory_exists=cur.factory_exists,
                        user_mode=cur.user_mode,
                        system_power_mode=new_pm,
                        hwmon_enable=2,
                        applied_profile="factory",
                    )
                    edges[cur][action_name] = nxt
                    if nxt not in visited:
                        visited.add(nxt)
                        queue.append(nxt)

            # Invariant: once factory_exists is True, it stays True in all outgoing transitions
            if cur.factory_exists:
                for act, nxt in edges[cur].items():
                    if not nxt.factory_exists:
                        failures["core-invariants"].append(
                            f"factory_default.json lost on {act}: {cur} -> {nxt}"
                        )

    # Transition coverage check
    expected_user_modes = ("factory", "auto", "quiet", "balanced", "performance")
    if set(USER_MODES) != set(expected_user_modes):
        failures["transition-coverage"].append(
            f"USER_MODES drift: got {USER_MODES!r}, expected {expected_user_modes!r}"
        )
    expected_actions = {"setup", "sync", "reset"} | {
        f"set_mode:{m}" for m in (*expected_user_modes, "invalid", "")
    } | {f"sys_power:{pm}" for pm in SYSTEM_POWER_MODES}
    missing_actions = expected_actions - seen_actions
    if missing_actions:
        failures["transition-coverage"].append(f"Unexercised actions: {sorted(missing_actions)}")

    # Liveness checks over the explored transition graph
    for st in visited:
        if not st.initialized:
            nxt = edges[st].get("setup")
            if nxt is None or not nxt.initialized:
                failures["system-liveness"].append(
                    f"Liveness failed: uninitialized {st} did not reach initialized via setup"
                )
        else:
            nxt_sync = edges[st].get("sync")
            exp_prof = resolve_target_profile(st.user_mode or "factory", st.system_power_mode)
            exp_en = 2 if exp_prof == "factory" else 1
            if nxt_sync is None or nxt_sync.applied_profile != exp_prof or nxt_sync.hwmon_enable != exp_en:
                failures["system-liveness"].append(
                    f"Liveness failed: {st} did not converge via sync"
                )
            nxt_reset = edges[st].get("reset")
            if nxt_reset is None or nxt_reset.initialized or nxt_reset.hwmon_enable != 2:
                failures["system-liveness"].append(
                    f"Liveness failed: {st} did not restore factory via reset"
                )

    ids_to_report = (target_property,) if target_property else PROPERTY_IDS
    any_failed = False
    for pid in ids_to_report:
        if pid not in failures:
            print(f"ERROR: unknown property {pid!r}", file=sys.stderr)
            return 2
        errs = failures[pid]
        if errs:
            any_failed = True
            print(f"FAIL [{pid}] ({len(errs)} issues):")
            for err in errs[:5]:
                print(f"  - {err}")
        else:
            print(
                f"PASS [{pid}] exhaustive over {len(visited)} states, "
                f"{transition_count} transitions"
            )

    return 1 if any_failed else 0


def compute_files_sha256(paths: list[Path]) -> str:
    h = hashlib.sha256()
    for p in sorted(paths):
        h.update(str(p.relative_to(ROOT)).encode("utf-8"))
        h.update(p.read_bytes())
    return h.hexdigest()[:16]


def main() -> int:
    parser = argparse.ArgumentParser(description="100x exhaustive property checker")
    parser.add_argument("--property", choices=PROPERTY_IDS, default=None)
    args = parser.parse_args()
    return run_verification(args.property)


if __name__ == "__main__":
    raise SystemExit(main())
