#!/usr/bin/env python3
"""100x mutation verification runner: plants defects in isolated copies, proves 0 survivors,
writes verify/red/<id>.txt, and generates verify/ledger.tsv."""

from __future__ import annotations

import hashlib
import os
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RED_DIR = ROOT / "verify" / "red"
LEDGER_PATH = ROOT / "verify" / "ledger.tsv"


@dataclass(frozen=True)
class MutationSpec:
    defect_id: str
    property_id: str
    rel_file: str
    target: str
    replacement: str
    save_red: bool = True


MUTATIONS: tuple[MutationSpec, ...] = (
    MutationSpec(
        defect_id="factory-writes-enable-3",
        property_id="state-domains",
        rel_file="asus_fan/controller.py",
        target="            enable_val = 2",
        replacement="            enable_val = 3",
        save_red=True,
    ),
    MutationSpec(
        defect_id="drop-auto-user-mode",
        property_id="transition-coverage",
        rel_file="asus_fan/power_mode.py",
        target='USER_MODES: tuple[str, ...] = ("factory", "auto", "quiet", "balanced", "performance")',
        replacement='USER_MODES: tuple[str, ...] = ("factory", "quiet", "balanced", "performance")',
        save_red=True,
    ),
    MutationSpec(
        defect_id="setup-silent-noop-when-initialized",
        property_id="strict-preconditions",
        rel_file="asus_fan/controller.py",
        target='                raise AlreadyInitializedError(\n                    "Fan profiles are already initialized. Run \'reset\' first to set up again."\n                )',
        replacement='                return {"ok": True, "action": "setup", "mode": "factory"}',
        save_red=True,
    ),
    MutationSpec(
        defect_id="set-mode-forgets-save-config",
        property_id="pinned-postconditions",
        rel_file="asus_fan/controller.py",
        target="            if not self.dry_run:\n                self.state_store.save_config(mode)",
        replacement="            if False:\n                self.state_store.save_config(mode)",
        save_red=True,
    ),
    MutationSpec(
        defect_id="kde-power-saver-mapped-to-balanced",
        property_id="core-invariants",
        rel_file="asus_fan/power_mode.py",
        target='    for token in _QUIET_TOKENS:\n        if token in cleaned:\n            return "quiet"',
        replacement='    for token in _QUIET_TOKENS:\n        if token in cleaned:\n            return "balanced"',
        save_red=True,
    ),
    MutationSpec(
        defect_id="curves-skip-auto-lift-floor",
        property_id="core-invariants",
        rel_file="asus_fan/curves.py",
        target="                    max(\n                        pct_to_pwm(pct),\n                        interpolate_pwm(validated_factory[ch], t),\n                    ),",
        replacement="                    pct_to_pwm(pct),",
        save_red=False,
    ),
    MutationSpec(
        defect_id="reset-deletes-factory-backup",
        property_id="core-invariants",
        rel_file="asus_fan/state.py",
        target="        for target in (self.config_file, self.profiles_file):",
        replacement="        for target in (self.config_file, self.profiles_file, self.factory_file):",
        save_red=False,
    ),
    MutationSpec(
        defect_id="sync-skips-when-initialized",
        property_id="system-liveness",
        rel_file="asus_fan/controller.py",
        target='            device = self.hwmon_discoverer()\n            cfg = self.state_store.load_config()',
        replacement='            return {"ok": True, "action": "sync", "status": "skipped_bug"}\n            device = self.hwmon_discoverer()\n            cfg = self.state_store.load_config()',
        save_red=True,
    ),
)

LEDGER_ROWS: tuple[tuple[str, str, str, tuple[str, ...], str], ...] = (
    (
        "state-domains",
        "state",
        "exhaustive",
        ("asus_fan/controller.py", "asus_fan/state.py", "asus_fan/hwmon.py"),
        "All reachable states stay within valid mode, factory_exists, and hwmon_enable (1 or 2) domains",
    ),
    (
        "transition-coverage",
        "transitions",
        "exhaustive",
        ("asus_fan/controller.py", "asus_fan/power_mode.py"),
        "All 5 user modes, invalid inputs, setup, sync, reset, and 3 system power mode switches are exercised",
    ),
    (
        "strict-preconditions",
        "preconditions",
        "exhaustive",
        ("asus_fan/controller.py", "asus_fan/curves.py", "asus_fan/power_mode.py"),
        "Out-of-state setup/set-mode/reset and out-of-range inputs raise domain errors without mutating state",
    ),
    (
        "pinned-postconditions",
        "postconditions",
        "exhaustive",
        ("asus_fan/controller.py", "asus_fan/curves.py", "asus_fan/state.py"),
        "Every allowed transition updates and pins config.mode, hwmon points, and pwm*_enable accurately",
    ),
    (
        "core-invariants",
        "invariants",
        "exhaustive",
        ("asus_fan/controller.py", "asus_fan/curves.py", "asus_fan/power_mode.py", "asus_fan/state.py"),
        "System power mode stays read-only, KDE power-saver maps to quiet, custom curves >= factory, factory_default.json immutable",
    ),
    (
        "system-liveness",
        "liveness",
        "exhaustive",
        ("asus_fan/controller.py",),
        "Every uninitialized state reaches initialized via setup; every initialized/drifted state converges via sync or restores factory via reset",
    ),
)


def _sha256_files(rel_paths: tuple[str, ...]) -> str:
    h = hashlib.sha256()
    for rel in sorted(rel_paths):
        p = ROOT / rel
        h.update(rel.encode("utf-8"))
        h.update(p.read_bytes())
    return h.hexdigest()[:16]


def main() -> int:
    RED_DIR.mkdir(parents=True, exist_ok=True)
    killed = 0
    survived = 0

    for spec in MUTATIONS:
        with tempfile.TemporaryDirectory() as tmp:
            work_root = Path(tmp) / "repo"
            shutil.copytree(ROOT / "asus_fan", work_root / "asus_fan")
            shutil.copytree(ROOT / "verify", work_root / "verify")

            target_file = work_root / spec.rel_file
            original = target_file.read_text(encoding="utf-8")
            if spec.target not in original:
                print(
                    f"ERROR: mutation target not found for {spec.defect_id} in {spec.rel_file}",
                    file=sys.stderr,
                )
                return 2
            mutated = original.replace(spec.target, spec.replacement, 1)
            target_file.write_text(mutated, encoding="utf-8")

            cmd = [
                sys.executable,
                str(work_root / "verify" / "check_properties.py"),
                "--property",
                spec.property_id,
            ]
            env = dict(os.environ)
            env["PYTHONPATH"] = str(work_root)
            res = subprocess.run(cmd, env=env, capture_output=True, text=True, check=False)
            output = (res.stdout + res.stderr).strip()
            if res.returncode != 0:
                killed += 1
                print(f"KILLED [{spec.defect_id}] -> property '{spec.property_id}' caught defect")
                if spec.save_red:
                    digest = hashlib.sha256(output.encode("utf-8")).hexdigest()[:16]
                    red_file = RED_DIR / f"{spec.property_id}.txt"
                    header = (
                        f"# command: python3 verify/check_properties.py --property {spec.property_id}\n"
                        f"# mutation: {spec.defect_id} ({spec.rel_file})\n"
                        f"# output_sha256: {digest}\n\n"
                    )
                    red_file.write_text(header + output + "\n", encoding="utf-8")
            else:
                survived += 1
                print(
                    f"SURVIVED [{spec.defect_id}] -> property '{spec.property_id}' MISSED defect!",
                    file=sys.stderr,
                )

    # Verify green run on unmutated workspace before writing ledger
    green_res = subprocess.run(
        [sys.executable, str(ROOT / "verify" / "check_properties.py")],
        capture_output=True,
        text=True,
        check=False,
    )
    if green_res.returncode != 0:
        print("ERROR: unmutated property check failed:\n" + green_res.stdout + green_res.stderr, file=sys.stderr)
        return 1

    # Write verify/ledger.tsv
    lines = ["id\tkind\tstatus\tlevel\tcovers\tcode_sha256\tcommand\tred_evidence\tproperty"]
    for pid, kind, level, covers, desc in LEDGER_ROWS:
        sha = _sha256_files(covers)
        cmd_str = f"python3 verify/check_properties.py --property {pid}"
        red_rel = f"verify/red/{pid}.txt"
        lines.append(
            "\t".join(
                [pid, kind, "holds", level, ",".join(covers), sha, cmd_str, red_rel, desc]
            )
        )
    # Explicit waivers for pure layout/desktop/packaging glue with no state-machine logic
    lines.append(
        "\t".join(
            [
                "gui-layout-waiver",
                "waived",
                "waived",
                "waived",
                "asus_fan/gui.py,desktop/asus-fan-switcher.desktop",
                _sha256_files(("asus_fan/gui.py", "desktop/asus-fan-switcher.desktop")),
                "QT_QPA_PLATFORM=offscreen python3 -m unittest tests/test_gui.py -v",
                "-",
                "PySide6 widget layout & desktop entry verified by offscreen GUI tests; no core curve/state logic",
            ]
        )
    )
    LEDGER_PATH.write_text("\n".join(lines) + "\n", encoding="utf-8")

    print(f"\nMutation summary: killed={killed}, survived={survived}")
    return 1 if survived > 0 else 0


if __name__ == "__main__":
    raise SystemExit(main())
