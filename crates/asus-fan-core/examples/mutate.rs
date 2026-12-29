//! 100x mutation verification runner for Rust `asus-fan-core`: plants single-defect
//! mutations in isolated workspace copies, proves 0 survivors, writes `verify/red/<id>.txt`,
//! and regenerates `verify/ledger.tsv`.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

const TEMP_WORKSPACE_CARGO_TOML: &str = r#"[workspace]
resolver = "2"
members = ["crates/asus-fan-core"]

[workspace.package]
version = "0.9.0"
edition = "2021"
license = "MIT"
"#;

struct MutationSpec {
    defect_id: &'static str,
    property_id: &'static str,
    rel_file: &'static str,
    target: &'static str,
    replacement: &'static str,
    save_red: bool,
}

const MUTATIONS: &[MutationSpec] = &[
    MutationSpec {
        defect_id: "factory-writes-enable-3",
        property_id: "state-domains",
        rel_file: "crates/asus-fan-core/src/controller.rs",
        target: "            (factory_curves, 2)",
        replacement: "            (factory_curves, 3)",
        save_red: true,
    },
    MutationSpec {
        defect_id: "drop-auto-user-mode",
        property_id: "transition-coverage",
        rel_file: "crates/asus-fan-core/src/power_mode.rs",
        target: r#"pub const USER_MODES: [&str; 7] = [
    "factory",
    "auto",
    "quiet",
    "balanced",
    "performance",
    "user1",
    "user2",
];"#,
        replacement: r#"pub const USER_MODES: [&str; 7] = [
    "factory",
    "quiet",
    "quiet",
    "balanced",
    "performance",
    "user1",
    "user2",
];"#,
        save_red: true,
    },
    MutationSpec {
        defect_id: "setup-silent-noop-when-initialized",
        property_id: "strict-preconditions",
        rel_file: "crates/asus-fan-core/src/controller.rs",
        target: r#"        if self.state_store.is_initialized() {
            return Err(AsusFanError::AlreadyInitialized(
                "Fan profiles are already initialized. Run 'reset' first to set up again."
                    .to_string(),
            ));
        }"#,
        replacement: r#"        if self.state_store.is_initialized() {
            return Ok((
                ActionPayload {
                    ok: true,
                    action: "setup".to_string(),
                    status: None,
                    mode: Some("factory".to_string()),
                    system_power_mode: None,
                    effective_profile: Some("factory".to_string()),
                    hwmon_path: None,
                    dry_run: self.dry_run,
                },
                0,
            ));
        }"#,
        save_red: true,
    },
    MutationSpec {
        defect_id: "set-mode-forgets-save-config",
        property_id: "pinned-postconditions",
        rel_file: "crates/asus-fan-core/src/controller.rs",
        target: r#"        if !self.dry_run {
            self.state_store.save_config(mode)?;
        }"#,
        replacement: r#"        if false {
            self.state_store.save_config(mode)?;
        }"#,
        save_red: true,
    },
    MutationSpec {
        defect_id: "kde-power-saver-mapped-to-balanced",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/power_mode.rs",
        target: r#"    if QUIET_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "quiet";
    }"#,
        replacement: r#"    if QUIET_TOKENS.iter().any(|tok| cleaned.contains(tok)) {
        return "balanced";
    }"#,
        save_red: true,
    },
    MutationSpec {
        defect_id: "curves-skip-auto-lift-floor",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/curves.rs",
        target: r#"            let lifted = pct_to_pwm(pct)?
                .max(interpolate_pwm(factory_curve, t)?)
                .min(255);"#,
        replacement: "            let lifted = pct_to_pwm(pct)?.min(255);",
        save_red: false,
    },
    MutationSpec {
        defect_id: "factory-floor-validation-bypassed",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/curves.rs",
        target: "        if p < floor {",
        replacement: "        if false && p < floor {",
        save_red: false,
    },
    MutationSpec {
        defect_id: "import-floor-validation-bypassed",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/curves.rs",
        target: "        let validated = validate_curve_above_factory(&profile.curves[ch], factory_curve)?;",
        replacement: "        let validated = validate_curve(&profile.curves[ch])?;",
        save_red: false,
    },
    MutationSpec {
        defect_id: "reset-deletes-factory-backup",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/state.rs",
        target: "        for target in [self.config_file(), self.profiles_file()] {",
        replacement: "        for target in [self.config_file(), self.profiles_file(), self.factory_file()] {",
        save_red: false,
    },
    MutationSpec {
        defect_id: "updater-allow-non-https-url",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/updater.rs",
        target: r#"    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| AsusFanError::UpdateFailed(format!("Refusing non-HTTPS URL: {url}")))?;"#,
        replacement: r#"    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or_else(|| AsusFanError::UpdateFailed(format!("Refusing non-HTTPS URL: {url}")))?;"#,
        save_red: false,
    },
    MutationSpec {
        defect_id: "updater-allow-untrusted-redirect-host",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/updater.rs",
        target: r#"    if host == "github.com" || host.ends_with(".githubusercontent.com") {"#,
        replacement: r#"    if host == "github.com" || host.ends_with(".githubusercontent.com") || host == "evil.example" {"#,
        save_red: false,
    },
    MutationSpec {
        defect_id: "updater-bypass-sha256-gate",
        property_id: "core-invariants",
        rel_file: "crates/asus-fan-core/src/updater.rs",
        target: "    if actual_hex != expected_lower {",
        replacement: "    if false && actual_hex != expected_lower {",
        save_red: false,
    },
    MutationSpec {
        defect_id: "sync-skips-when-initialized",
        property_id: "system-liveness",
        rel_file: "crates/asus-fan-core/src/controller.rs",
        target: r#"        let device = (self.hwmon_discoverer)()?;
        let cfg = self.state_store.load_config()?;"#,
        replacement: r#"        if true {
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
        let cfg = self.state_store.load_config()?;"#,
        save_red: true,
    },
];

struct LedgerRow {
    id: &'static str,
    kind: &'static str,
    level: &'static str,
    covers: &'static [&'static str],
    description: &'static str,
}

const LEDGER_ROWS: &[LedgerRow] = &[
    LedgerRow {
        id: "state-domains",
        kind: "state",
        level: "exhaustive",
        covers: &[
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/hwmon.rs",
            "crates/asus-fan-core/src/state.rs",
        ],
        description: "All reachable states stay within valid mode, factory_exists, and hwmon_enable (1 or 2) domains",
    },
    LedgerRow {
        id: "transition-coverage",
        kind: "transitions",
        level: "exhaustive",
        covers: &[
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/power_mode.rs",
        ],
        description: "All 7 user modes, invalid inputs, setup, sync, reset, and 3 system power mode switches are exercised",
    },
    LedgerRow {
        id: "strict-preconditions",
        kind: "preconditions",
        level: "exhaustive",
        covers: &[
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/curves.rs",
            "crates/asus-fan-core/src/power_mode.rs",
        ],
        description: "Out-of-state setup/set-mode/reset and out-of-range inputs return domain errors without mutating state",
    },
    LedgerRow {
        id: "pinned-postconditions",
        kind: "postconditions",
        level: "exhaustive",
        covers: &[
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/curves.rs",
            "crates/asus-fan-core/src/state.rs",
        ],
        description: "Every allowed transition updates and pins config.mode, hwmon points, and pwm*_enable accurately",
    },
    LedgerRow {
        id: "core-invariants",
        kind: "invariants",
        level: "exhaustive",
        covers: &[
            "crates/asus-fan-core/src/controller.rs",
            "crates/asus-fan-core/src/curves.rs",
            "crates/asus-fan-core/src/power_mode.rs",
            "crates/asus-fan-core/src/state.rs",
            "crates/asus-fan-core/src/updater.rs",
        ],
        description: "System power mode stays read-only, KDE power-saver maps to quiet, 1/2/3-fan custom curves >= factory, strict factory-floor and JSON import floor validation reject below-factory curves, EventLog caps at 300 and skips dry_run writes, factory_default.json immutable, updater enforces HTTPS/host allowlist and SHA-256 gate",
    },
    LedgerRow {
        id: "system-liveness",
        kind: "liveness",
        level: "exhaustive",
        covers: &["crates/asus-fan-core/src/controller.rs"],
        description: "Every uninitialized state reaches initialized via setup; every initialized/drifted state converges via sync or restores factory via reset",
    },
];

const CORE_ADAPTER_FILES: &[&str] = &[
    "crates/asus-fan-core/src/command.rs",
    "crates/asus-fan-core/src/error.rs",
    "crates/asus-fan-core/src/event_log.rs",
    "crates/asus-fan-core/src/fs_util.rs",
    "crates/asus-fan-core/src/installer.rs",
    "crates/asus-fan-core/src/battery.rs",
    "crates/asus-fan-core/src/lib.rs",
    "crates/asus-fan-core/src/sensors.rs",
    "crates/asus-fan-core/src/watcher.rs",
    "crates/asusfanctl/src/lib.rs",
    "crates/asusfanctl/src/main.rs",
];

const GUI_WAIVER_FILES: &[&str] = &[
    "crates/asusfangui/src/app.rs",
    "crates/asusfangui/src/autostart.rs",
    "crates/asusfangui/src/backend.rs",
    "crates/asusfangui/src/curve_canvas.rs",
    "crates/asusfangui/src/curve_editor.rs",
    "crates/asusfangui/src/host.rs",
    "crates/asusfangui/src/ipc.rs",
    "crates/asusfangui/src/lib.rs",
    "crates/asusfangui/src/logs_model.rs",
    "crates/asusfangui/src/logs_view.rs",
    "crates/asusfangui/src/main.rs",
    "crates/asusfangui/src/settings/battery_limit.rs",
    "crates/asusfangui/src/settings/curve_canvas_view.rs",
    "crates/asusfangui/src/settings/curves_tab.rs",
    "crates/asusfangui/src/settings/general_tab.rs",
    "crates/asusfangui/src/settings/mod.rs",
    "crates/asusfangui/src/settings_store.rs",
    "crates/asusfangui/src/theme.rs",
    "crates/asusfangui/src/tray.rs",
    "crates/asusfangui/src/tray_menu.rs",
    "crates/asusfangui/src/tray_model.rs",
    "crates/asusfangui/src/update_modal.rs",
    "crates/asusfangui/src/update_modal_view.rs",
    "crates/asusfangui/src/views.rs",
    "crates/asusfangui/src/widgets.rs",
    "desktop/asusfangui.desktop.in",
];

struct CleanGuard {
    root: PathBuf,
    target_dir: PathBuf,
}

impl Drop for CleanGuard {
    fn drop(&mut self) {
        // Remove mutated asus-fan-core artifacts from the shared target dir so
        // subsequent commands in the real workspace never execute a mutated build.
        let _ = Command::new("cargo")
            .args(["clean", "--offline", "-p", "asus-fan-core"])
            .current_dir(&self.root)
            .env("CARGO_TARGET_DIR", &self.target_dir)
            .output();
    }
}

fn sha256_short_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn sha256_files(root: &Path, rel_paths: &[&str]) -> io::Result<String> {
    let mut sorted = rel_paths.to_vec();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    for rel in sorted {
        hasher.update(rel.as_bytes());
        hasher.update(fs::read(root.join(rel))?);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(out, "{byte:02x}");
    }
    Ok(out)
}

fn copy_dir_all(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_all(&entry.path(), &dst_path)?;
        } else {
            fs::copy(entry.path(), dst_path)?;
        }
    }
    Ok(())
}

fn run_mutations(
    root: &Path,
    red_dir: &Path,
    shared_target_dir: &Path,
) -> Result<(usize, usize), u8> {
    let _guard = CleanGuard {
        root: root.to_path_buf(),
        target_dir: shared_target_dir.to_path_buf(),
    };

    let mut killed = 0usize;
    let mut survived = 0usize;

    for spec in MUTATIONS {
        let tmp = TempDir::new().map_err(|err| {
            eprintln!("ERROR: failed to create temp dir: {err}");
            2u8
        })?;
        let work_root = tmp.path().join("workspace");
        fs::create_dir_all(&work_root).map_err(|err| {
            eprintln!("ERROR: failed to create workspace dir: {err}");
            2u8
        })?;
        fs::write(work_root.join("Cargo.toml"), TEMP_WORKSPACE_CARGO_TOML).map_err(|err| {
            eprintln!("ERROR: failed to write temp Cargo.toml: {err}");
            2u8
        })?;
        fs::copy(root.join("Cargo.lock"), work_root.join("Cargo.lock")).map_err(|err| {
            eprintln!("ERROR: failed to copy Cargo.lock: {err}");
            2u8
        })?;
        copy_dir_all(
            &root.join("crates/asus-fan-core"),
            &work_root.join("crates/asus-fan-core"),
        )
        .map_err(|err| {
            eprintln!("ERROR: failed to copy crates/asus-fan-core: {err}");
            2u8
        })?;

        let target_file = work_root.join(spec.rel_file);
        let original = fs::read_to_string(&target_file).map_err(|err| {
            eprintln!("ERROR: failed to read {}: {err}", target_file.display());
            2u8
        })?;
        let count = original.matches(spec.target).count();
        if count != 1 {
            eprintln!(
                "ERROR: mutation target for {} matched {count} times in {} (expected 1)",
                spec.defect_id, spec.rel_file
            );
            return Err(2);
        }
        let mutated = original.replacen(spec.target, spec.replacement, 1);
        fs::write(&target_file, mutated).map_err(|err| {
            eprintln!("ERROR: failed to write {}: {err}", target_file.display());
            2u8
        })?;

        // Clear any cached asus-fan-core artifacts from the shared target dir
        // before each mutation so Cargo can never reuse a prior build by mtime.
        let clean_status = Command::new("cargo")
            .args(["clean", "--offline", "-p", "asus-fan-core"])
            .current_dir(&work_root)
            .env("CARGO_TARGET_DIR", shared_target_dir)
            .output()
            .map_err(|err| {
                eprintln!("ERROR: failed to run cargo clean: {err}");
                2u8
            })?;
        if !clean_status.status.success() {
            eprintln!(
                "ERROR: cargo clean failed:\n{}{}",
                String::from_utf8_lossy(&clean_status.stdout),
                String::from_utf8_lossy(&clean_status.stderr)
            );
            return Err(2);
        }

        let res = Command::new("cargo")
            .args([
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
            ])
            .current_dir(&work_root)
            .env("CARGO_TARGET_DIR", shared_target_dir)
            .output()
            .map_err(|err| {
                eprintln!("ERROR: failed to run check_properties: {err}");
                2u8
            })?;

        let combined = format!(
            "{}{}",
            String::from_utf8_lossy(&res.stdout),
            String::from_utf8_lossy(&res.stderr)
        );
        let output = combined.trim();
        let expected_marker = format!("FAIL [{}]", spec.property_id);

        if !res.status.success() {
            if !output.contains(&expected_marker) {
                eprintln!(
                    "ERROR: mutation {} failed without '{expected_marker}' (possible compile error):\n{output}",
                    spec.defect_id
                );
                return Err(2);
            }
            killed += 1;
            println!(
                "KILLED [{}] -> property '{}' caught defect",
                spec.defect_id, spec.property_id
            );
            if spec.save_red {
                let digest = sha256_short_hex(output.as_bytes());
                let red_file = red_dir.join(format!("{}.txt", spec.property_id));
                let content = format!(
                    "# command: cargo run --quiet -p asus-fan-core --example check_properties -- --property {}\n\
                     # mutation: {} ({})\n\
                     # output_sha256: {digest}\n\n\
                     {output}\n",
                    spec.property_id, spec.defect_id, spec.rel_file
                );
                fs::write(&red_file, content).map_err(|err| {
                    eprintln!("ERROR: failed to write {}: {err}", red_file.display());
                    2u8
                })?;
            }
        } else {
            survived += 1;
            eprintln!(
                "SURVIVED [{}] -> property '{}' MISSED defect!",
                spec.defect_id, spec.property_id
            );
        }
    }

    Ok((killed, survived))
}

fn write_ledger(root: &Path, ledger_path: &Path) -> io::Result<()> {
    let mut lines = vec![
        "id\tkind\tstatus\tlevel\tcovers\tcode_sha256\tcommand\tred_evidence\tproperty".to_string(),
    ];

    for row in LEDGER_ROWS {
        let sha = sha256_files(root, row.covers)?;
        let cmd = format!(
            "cargo run --quiet -p asus-fan-core --example check_properties -- --property {}",
            row.id
        );
        let red_rel = format!("verify/red/{}.txt", row.id);
        lines.push(format!(
            "{}\t{}\tholds\t{}\t{}\t{sha}\t{cmd}\t{red_rel}\t{}",
            row.id,
            row.kind,
            row.level,
            row.covers.join(","),
            row.description
        ));
    }

    lines.push(format!(
        "core-io-cli-waiver\twaived\twaived\twaived\t{}\t{}\tcargo test --workspace\t-\tSensor I/O, bounded event log with UTF-8 self-healing, read-only ServiceState D-Bus watcher, error types, and CLI privilege guards verified by unit/integration tests; no BFS state-machine logic",
        CORE_ADAPTER_FILES.join(","),
        sha256_files(root, CORE_ADAPTER_FILES)?
    ));
    lines.push(format!(
        "gui-layout-waiver\twaived\twaived\twaived\t{}\t{}\tcargo test -p asusfangui\t-\tGPUI widget layout, settings/curve editor, logs viewer, update modal, D-Bus system tray backend (tray.rs, tray_model.rs), XDG autostart helper (autostart.rs), and desktop entry template verified by unit/state tests; no core curve/state logic",
        GUI_WAIVER_FILES.join(","),
        sha256_files(root, GUI_WAIVER_FILES)?
    ));

    let mut text = lines.join("\n");
    text.push('\n');
    fs::write(ledger_path, text)
}

fn main() -> ExitCode {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(root) = manifest_dir.parent().and_then(Path::parent) else {
        eprintln!("ERROR: failed to resolve repository root from {manifest_dir:?}");
        return ExitCode::from(2);
    };
    let red_dir = root.join("verify/red");
    let ledger_path = root.join("verify/ledger.tsv");
    let shared_target_dir = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));

    if let Err(err) = fs::create_dir_all(&red_dir) {
        eprintln!("ERROR: failed to create {}: {err}", red_dir.display());
        return ExitCode::from(2);
    }

    let (killed, survived) = match run_mutations(root, &red_dir, &shared_target_dir) {
        Ok(counts) => counts,
        Err(code) => return ExitCode::from(code),
    };

    // CleanGuard has dropped here, so target/ has no mutated artifacts.
    let green_res = match Command::new("cargo")
        .args([
            "run",
            "--quiet",
            "--offline",
            "-p",
            "asus-fan-core",
            "--example",
            "check_properties",
        ])
        .current_dir(root)
        .env("CARGO_TARGET_DIR", &shared_target_dir)
        .output()
    {
        Ok(out) => out,
        Err(err) => {
            eprintln!("ERROR: failed to run unmutated property check: {err}");
            return ExitCode::from(1);
        }
    };
    if !green_res.status.success() {
        eprintln!(
            "ERROR: unmutated property check failed:\n{}{}",
            String::from_utf8_lossy(&green_res.stdout),
            String::from_utf8_lossy(&green_res.stderr)
        );
        return ExitCode::from(1);
    }

    if let Err(err) = write_ledger(root, &ledger_path) {
        eprintln!("ERROR: failed to write {}: {err}", ledger_path.display());
        return ExitCode::from(1);
    }

    println!("\nMutation summary: killed={killed}, survived={survived}");
    if survived > 0 {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
