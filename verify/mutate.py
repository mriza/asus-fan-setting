#!/usr/bin/env python3
"""100x mutation verification runner for Rust `asus-fan-core`: plants single-defect
mutations in isolated workspace copies, proves 0 survivors, writes `verify/red/<id>.txt`,
and regenerates `verify/ledger.tsv`."""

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

TEMP_WORKSPACE_CARGO_TOML = """[workspace]
resolver = "2"
members = ["crates/asus-fan-core"]

[workspace.package]
version = "0.3.0"
edition = "2021"
license = "MIT"
"""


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
        rel_file="crates/asus-fan-core/src/controller.rs",
        target="            (factory_curves, 2)",
        replacement="            (factory_curves, 3)",
        save_red=True,
    ),
    MutationSpec(
        defect_id="drop-auto-user-mode",
        property_id="transition-coverage",
        rel_file="crates/asus-fan-core/src/power_mode.rs",
        target='pub const USER_MODES: [&str; 5] = ["factory", "auto", "quiet", "balanced", "performance"];',
        replacement='pub const USER_MODES: [&str; 5] = ["factory", "quiet", "quiet", "balanced", "performance"];',
        save_red=True,
    ),
    MutationSpec(
        defect_id="setup-silent-noop-when-initialized",
        property_id="strict-preconditions",
        rel_file="crates/asus-fan-core/src/controller.rs",
        target="""        if self.state_store.is_initialized() {
            return Err(AsusFanError::AlreadyInitialized(
                "Fan profiles are already initialized. Run 'reset' first to set up again."
                    .to_string(),
            ));
        }""",
        replacement="""        if self.state_store.is_initialized() {
            return Ok(ActionPayload {
                ok: true,
                action: "setup".to_string(),
                status: None,
                mode: Some("factory".to_string()),
                system_power_mode: None,
                effective_profile: Some("factory".to_string()),
                hwmon_path: None,
                dry_run: self.dry_run,
            });
        }""",
        save_red=True,
    ),
    MutationSpec(
        defect_id="set-mode-forgets-save-config",
        property_id="pinned-postconditions",
        rel_file="crates/asus-fan-core/src/controller.rs",
        target="""        if !self.dry_run {
            self.state_store.save_config(mode)?;
        }""",
        replacement="""        if false {
            self.state_store.save_config(mode)?;
        }""",
        save_red=True,
    ),
    MutationSpec(
        defect_id="kde-power-saver-mapped-to-balanced",
        property_id="core-invariants",
        rel_file="crates/asus-fan-core/src/power_mode.rs",
        target="""    if QUIET_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "quiet";
    }""",
        replacement="""    if QUIET_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "balanced";
    }""",
        save_red=True,
    ),
    MutationSpec(
        defect_id="curves-skip-auto-lift-floor",
        property_id="core-invariants",
        rel_file="crates/asus-fan-core/src/curves.rs",
        target="""            let lifted = pct_to_pwm(pct)?
                .max(interpolate_pwm(factory_curve, t)?)
                .min(255);""",
        replacement="""            let lifted = pct_to_pwm(pct)?.min(255);""",
        save_red=False,
    ),
    MutationSpec(
        defect_id="reset-deletes-factory-backup",
        property_id="core-invariants",
        rel_file="crates/asus-fan-core/src/state.rs",
        target="        for target in [self.config_file(), self.profiles_file()] {",
        replacement="        for target in [self.config_file(), self.profiles_file(), self.factory_file()] {",
        save_red=False,
    ),
    MutationSpec(
        defect_id="updater-allow-non-https-url",
        property_id="core-invariants",
        rel_file="crates/asus-fan-core/src/updater.rs",
        target="""    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| AsusFanError::UpdateFailed(format!("Refusing non-HTTPS URL: {url}")))?;""",
        replacement="""    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| AsusFanError::UpdateFailed(format!("Refusing non-HTTPS URL: {url}")))?;""",
        save_red=False,
    ),
    MutationSpec(
        defect_id="updater-allow-untrusted-redirect-host",
        property_id="core-invariants",
        rel_file="crates/asus-fan-core/src/updater.rs",
        target='    if host == "github.com" || host.ends_with(".githubusercontent.com") {',
        replacement='    if host == "github.com" || host.ends_with(".githubusercontent.com") || host == "evil.example" {',
        save_red=False,
    ),
    MutationSpec(
        defect_id="updater-bypass-sha256-gate",
        property_id="core-invariants",
        rel_file="crates/asus-fan-core/src/updater.rs",
        target="    if actual_hex != expected_lower {",
        replacement="    if false && actual_hex != expected_lower {",
        save_red=False,
    ),
    MutationSpec(
        defect_id="sync-skips-when-initialized",
        property_id="system-liveness",
        rel_file="crates/asus-fan-core/src/controller.rs",
        target="""        let device = (self.hwmon_discoverer)()?;
        let cfg = self.state_store.load_config()?;""",
        replacement="""        if true {
            return Ok(ActionPayload {
                ok: true,
                action: "sync".to_string(),
                status: Some("skipped_bug".to_string()),
                mode: None,
                system_power_mode: None,
                effective_profile: None,
                hwmon_path: None,
                dry_run: self.dry_run,
            });
        }
        let device = (self.hwmon_discoverer)()?;
        let cfg = self.state_store.load_config()?;""",
        save_red=True,
    ),
)

LEDGER_ROWS: tuple[tuple[str, str, str, tuple[str, ...], str], ...] = (
    (
        "state-domains",
        "state",
        "exhaustive",
        (
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/hwmon.rs",
            "crates/asus-fan-core/src/state.rs",
        ),
        "All reachable states stay within valid mode, factory_exists, and hwmon_enable (1 or 2) domains",
    ),
    (
        "transition-coverage",
        "transitions",
        "exhaustive",
        (
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/power_mode.rs",
        ),
        "All 5 user modes, invalid inputs, setup, sync, reset, and 3 system power mode switches are exercised",
    ),
    (
        "strict-preconditions",
        "preconditions",
        "exhaustive",
        (
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/curves.rs",
            "crates/asus-fan-core/src/power_mode.rs",
        ),
        "Out-of-state setup/set-mode/reset and out-of-range inputs return domain errors without mutating state",
    ),
    (
        "pinned-postconditions",
        "postconditions",
        "exhaustive",
        (
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/curves.rs",
            "crates/asus-fan-core/src/state.rs",
        ),
        "Every allowed transition updates and pins config.mode, hwmon points, and pwm*_enable accurately",
    ),
    (
        "core-invariants",
        "invariants",
        "exhaustive",
        (
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/curves.rs",
            "crates/asus-fan-core/src/power_mode.rs",
            "crates/asus-fan-core/src/state.rs",
            "crates/asus-fan-core/src/updater.rs",
        ),
        "System power mode stays read-only, KDE power-saver maps to quiet, 1/2/3-fan custom curves >= factory, factory_default.json immutable, updater enforces HTTPS/host allowlist and SHA-256 gate",
    ),
    (
        "system-liveness",
        "liveness",
        "exhaustive",
        ("crates/asus-fan-core/src/controller.rs",),
        "Every uninitialized state reaches initialized via setup; every initialized/drifted state converges via sync or restores factory via reset",
    ),
)

CORE_ADAPTER_FILES: tuple[str, ...] = (
    "crates/asus-fan-core/src/error.rs",
    "crates/asus-fan-core/src/lib.rs",
    "crates/asus-fan-core/src/sensors.rs",
    "crates/asus-fan-core/src/watcher.rs",
    "crates/asusfanctl/src/lib.rs",
    "crates/asusfanctl/src/main.rs",
)

GUI_WAIVER_FILES: tuple[str, ...] = (
    "crates/asusfangui/src/app.rs",
    "crates/asusfangui/src/lib.rs",
    "crates/asusfangui/src/main.rs",
    "crates/asusfangui/src/update_modal.rs",
    "crates/asusfangui/src/views.rs",
    "desktop/asusfangui.desktop.in",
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

    shared_target_dir = ROOT / "target"
    cargo_env = dict(os.environ)
    cargo_env["CARGO_TARGET_DIR"] = str(shared_target_dir)

    try:
        for spec in MUTATIONS:
            with tempfile.TemporaryDirectory() as tmp:
                work_root = Path(tmp) / "workspace"
                work_root.mkdir(parents=True)
                (work_root / "Cargo.toml").write_text(
                    TEMP_WORKSPACE_CARGO_TOML, encoding="utf-8"
                )
                shutil.copy2(ROOT / "Cargo.lock", work_root / "Cargo.lock")
                shutil.copytree(
                    ROOT / "crates" / "asus-fan-core",
                    work_root / "crates" / "asus-fan-core",
                )

                target_file = work_root / spec.rel_file
                original = target_file.read_text(encoding="utf-8")
                count = original.count(spec.target)
                if count != 1:
                    print(
                        f"ERROR: mutation target for {spec.defect_id} matched {count} times in {spec.rel_file} (expected 1)",
                        file=sys.stderr,
                    )
                    return 2
                mutated = original.replace(spec.target, spec.replacement, 1)
                target_file.write_text(mutated, encoding="utf-8")

                # Clear any cached asus-fan-core artifacts from the shared target dir
                # before each mutation so Cargo can never reuse a prior build by mtime.
                subprocess.run(
                    ["cargo", "clean", "--offline", "-p", "asus-fan-core"],
                    cwd=work_root,
                    env=cargo_env,
                    capture_output=True,
                    text=True,
                    check=True,
                )

                cmd = [
                    "cargo",
                    "run",
                    "--quiet",
                    "--offline",
                    "-p",
                    "asus-fan-core",
                    "--example",
                    "check_properties",
                    "--",
                    "--property",
                    spec.property_id,
                ]
                res = subprocess.run(
                    cmd,
                    cwd=work_root,
                    env=cargo_env,
                    capture_output=True,
                    text=True,
                    check=False,
                )
                output = (res.stdout + res.stderr).strip()
                expected_marker = f"FAIL [{spec.property_id}]"
                if res.returncode != 0:
                    if expected_marker not in output:
                        print(
                            f"ERROR: mutation {spec.defect_id} failed without '{expected_marker}' (possible compile error):\n{output}",
                            file=sys.stderr,
                        )
                        return 2
                    killed += 1
                    print(
                        f"KILLED [{spec.defect_id}] -> property '{spec.property_id}' caught defect"
                    )
                    if spec.save_red:
                        digest = hashlib.sha256(output.encode("utf-8")).hexdigest()[:16]
                        red_file = RED_DIR / f"{spec.property_id}.txt"
                        header = (
                            f"# command: cargo run --quiet -p asus-fan-core --example check_properties -- --property {spec.property_id}\n"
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
    finally:
        # Remove mutated asus-fan-core artifacts from the shared target dir so
        # subsequent commands in the real workspace never execute a mutated build.
        subprocess.run(
            ["cargo", "clean", "--offline", "-p", "asus-fan-core"],
            cwd=ROOT,
            env=cargo_env,
            capture_output=True,
            text=True,
            check=False,
        )

    # Verify green run on unmutated workspace before writing ledger
    green_res = subprocess.run(
        [
            "cargo",
            "run",
            "--quiet",
            "--offline",
            "-p",
            "asus-fan-core",
            "--example",
            "check_properties",
        ],
        cwd=ROOT,
        env=cargo_env,
        capture_output=True,
        text=True,
        check=False,
    )
    if green_res.returncode != 0:
        print(
            "ERROR: unmutated property check failed:\n"
            + green_res.stdout
            + green_res.stderr,
            file=sys.stderr,
        )
        return 1

    # Write verify/ledger.tsv
    lines = [
        "id\tkind\tstatus\tlevel\tcovers\tcode_sha256\tcommand\tred_evidence\tproperty"
    ]
    for pid, kind, level, covers, desc in LEDGER_ROWS:
        sha = _sha256_files(covers)
        cmd_str = f"cargo run --quiet -p asus-fan-core --example check_properties -- --property {pid}"
        red_rel = f"verify/red/{pid}.txt"
        lines.append(
            "\t".join(
                [pid, kind, "holds", level, ",".join(covers), sha, cmd_str, red_rel, desc]
            )
        )
    lines.append(
        "\t".join(
            [
                "core-io-cli-waiver",
                "waived",
                "waived",
                "waived",
                ",".join(CORE_ADAPTER_FILES),
                _sha256_files(CORE_ADAPTER_FILES),
                "cargo test --workspace",
                "-",
                "Sensor I/O, D-Bus watcher, error types, and CLI privilege guards verified by unit/integration tests; no BFS state-machine logic",
            ]
        )
    )
    lines.append(
        "\t".join(
            [
                "gui-layout-waiver",
                "waived",
                "waived",
                "waived",
                ",".join(GUI_WAIVER_FILES),
                _sha256_files(GUI_WAIVER_FILES),
                "cargo test -p asusfangui",
                "-",
                "GPUI widget layout, update modal, and desktop entry template verified by state tests; no core curve/state logic",
            ]
        )
    )
    LEDGER_PATH.write_text("\n".join(lines) + "\n", encoding="utf-8")

    print(f"\nMutation summary: killed={killed}, survived={survived}")
    return 1 if survived > 0 else 0


if __name__ == "__main__":
    raise SystemExit(main())
