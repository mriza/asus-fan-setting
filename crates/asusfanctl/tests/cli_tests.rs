use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use asus_fan_core::error::AsusFanError;
use asus_fan_core::event_log::{EventLog, LogLevel};
use asusfanctl::{enforce_sudo_privilege_boundary, run_with, sanitize_env_map};
use serde_json::Value;
use tempfile::TempDir;

const SAMPLE_CURVE_1: [(i32, i32); 8] = [
    (20, 28),
    (48, 40),
    (51, 48),
    (54, 58),
    (57, 71),
    (61, 102),
    (65, 119),
    (98, 135),
];

const SAMPLE_CURVE_2: [(i32, i32); 8] = [
    (20, 35),
    (48, 53),
    (51, 63),
    (54, 71),
    (57, 86),
    (61, 112),
    (65, 130),
    (98, 155),
];

struct FakeSysfs {
    _tmp: TempDir,
    state_dir: PathBuf,
    hw_curve: PathBuf,
    hw_rpm: PathBuf,
    profile_file: PathBuf,
    sensor_root: PathBuf,
    pci_root: PathBuf,
}

impl FakeSysfs {
    fn new(power_mode: &str) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let root = tmp.path();

        let state_dir = root.join("state");
        let hwmon_root = root.join("hwmon_root");
        let hw_rpm = hwmon_root.join("hwmon7");
        fs::create_dir_all(&hw_rpm).unwrap();
        fs::write(hw_rpm.join("name"), "asus\n").unwrap();
        fs::write(hw_rpm.join("fan1_input"), "2400\n").unwrap();
        fs::write(hw_rpm.join("fan2_input"), "2700\n").unwrap();

        let hw_curve = hwmon_root.join("hwmon8");
        fs::create_dir_all(&hw_curve).unwrap();
        fs::write(hw_curve.join("name"), "asus_custom_fan_curve\n").unwrap();
        for (ch, pts) in [("pwm1", &SAMPLE_CURVE_1), ("pwm2", &SAMPLE_CURVE_2)] {
            for (idx, (t, p)) in pts.iter().enumerate() {
                let point = idx + 1;
                fs::write(
                    hw_curve.join(format!("{ch}_auto_point{point}_temp")),
                    format!("{t}\n"),
                )
                .unwrap();
                fs::write(
                    hw_curve.join(format!("{ch}_auto_point{point}_pwm")),
                    format!("{p}\n"),
                )
                .unwrap();
            }
            fs::write(hw_curve.join(format!("{ch}_enable")), "2\n").unwrap();
        }

        let profile_file = root.join("platform_profile");
        fs::write(&profile_file, format!("{power_mode}\n")).unwrap();

        let sensor_root = root.join("sensors");
        let cpu_sensor = sensor_root.join("hwmon0");
        fs::create_dir_all(&cpu_sensor).unwrap();
        fs::write(cpu_sensor.join("name"), "k10temp\n").unwrap();
        fs::write(cpu_sensor.join("temp1_label"), "Tctl\n").unwrap();
        fs::write(cpu_sensor.join("temp1_input"), "54000\n").unwrap();

        let pci_root = root.join("pci");
        fs::create_dir_all(&pci_root).unwrap();

        Self {
            _tmp: tmp,
            state_dir,
            hw_curve,
            hw_rpm,
            profile_file,
            sensor_root,
            pci_root,
        }
    }

    fn apply_env(&self, cmd: &mut Command) {
        cmd.env("ASUS_FAN_HWMON_DIR", &self.hw_curve)
            .env("ASUS_FAN_RPM_HWMON_DIR", &self.hw_rpm)
            .env("ASUS_FAN_PLATFORM_PROFILE_FILE", &self.profile_file)
            .env("ASUS_FAN_SENSOR_HWMON_ROOT", &self.sensor_root)
            .env("ASUS_FAN_PCI_ROOT", &self.pci_root);
    }
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_asusfanctl")
}

fn run_ctl(sysfs: &FakeSysfs, args: &[&str]) -> Output {
    let mut cmd = Command::new(bin_path());
    sysfs.apply_env(&mut cmd);
    cmd.args(args).output().expect("execute asusfanctl")
}

fn run_ctl_with_stdin(sysfs: &FakeSysfs, args: &[&str], stdin_bytes: &[u8]) -> Output {
    use std::io::Write;

    let mut cmd = Command::new(bin_path());
    sysfs.apply_env(&mut cmd);
    let mut child = cmd
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn asusfanctl");
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(stdin_bytes);
    }
    child.wait_with_output().expect("wait asusfanctl")
}

fn parse_json_stdout(output: &Output) -> Value {
    assert!(
        output.status.success(),
        "expected success, got status {:?}, stdout={}, stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("stdout must be valid JSON")
}

#[test]
fn cli_version_flag_outputs_0_10_0() {
    let out = Command::new(bin_path())
        .arg("--version")
        .output()
        .expect("execute asusfanctl --version");
    assert!(out.status.success(), "--version must exit 0");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("0.10.0"),
        "expected 0.10.0 in --version output, got: {stdout:?}"
    );
}

#[test]
fn cli_status_uninit_outputs_valid_json() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let out = run_ctl(&sysfs, &["--state-dir", &state_arg, "status"]);
    let json = parse_json_stdout(&out);

    assert_eq!(json["initialized"], Value::Bool(false));
    assert_eq!(json["version"], Value::String("0.10.0".to_string()));
    assert_eq!(json["channels"], serde_json::json!(["pwm1", "pwm2"]));
    assert!(json.get("temperatures").is_some());
    assert_eq!(json["temperatures"]["cpu_c"], serde_json::json!(54.0));
}

#[test]
fn cli_full_lifecycle_json_roundtrip() {
    let sysfs = FakeSysfs::new("power-saver");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();

    let setup = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "setup"]));
    assert_eq!(setup["ok"], Value::Bool(true));
    assert_eq!(setup["action"], Value::String("setup".to_string()));
    assert_eq!(setup["mode"], Value::String("factory".to_string()));

    let auto_res = parse_json_stdout(&run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "set-mode", "auto"],
    ));
    assert_eq!(auto_res["ok"], Value::Bool(true));
    assert_eq!(auto_res["mode"], Value::String("auto".to_string()));
    assert_eq!(
        auto_res["effective_profile"],
        Value::String("quiet".to_string())
    );

    let perf_res = parse_json_stdout(&run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "set-mode", "performance"],
    ));
    assert_eq!(perf_res["ok"], Value::Bool(true));
    assert_eq!(
        perf_res["effective_profile"],
        Value::String("performance".to_string())
    );

    // Simulate kernel drift back to enable=2
    fs::write(sysfs.hw_curve.join("pwm1_enable"), "2\n").unwrap();
    let sync_res = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "sync"]));
    assert_eq!(sync_res["ok"], Value::Bool(true));
    assert_eq!(sync_res["status"], Value::String("applied".to_string()));
    assert_eq!(
        fs::read_to_string(sysfs.hw_curve.join("pwm1_enable"))
            .unwrap()
            .trim(),
        "1"
    );

    let status = parse_json_stdout(&run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "status", "--with-curves"],
    ));
    assert_eq!(status["initialized"], Value::Bool(true));
    assert_eq!(
        status["user_mode"],
        Value::String("performance".to_string())
    );
    assert_eq!(
        status["effective_profile"],
        Value::String("performance".to_string())
    );
    assert!(status["curves"]["factory"]["pwm1"].is_array());
    assert!(status["curves"]["performance"]["pwm2"].is_array());

    let reset = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "reset"]));
    assert_eq!(reset["ok"], Value::Bool(true));
    assert_eq!(reset["action"], Value::String("reset".to_string()));
    assert_eq!(
        fs::read_to_string(sysfs.hw_curve.join("pwm1_enable"))
            .unwrap()
            .trim(),
        "2"
    );
    assert!(sysfs.state_dir.join("factory_default.json").exists());
    assert!(!sysfs.state_dir.join("config.json").exists());
}

#[test]
fn cli_invalid_mode_returns_exit_2_json_stderr() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();

    let out = run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "set-mode", "warp-speed"],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty(), "stderr-only on error");

    let err_json: Value =
        serde_json::from_slice(&out.stderr).expect("stderr must be valid JSON on error");
    assert_eq!(err_json["ok"], Value::Bool(false));
    assert_eq!(err_json["error"], Value::String("InvalidMode".to_string()));
    assert!(err_json["message"].as_str().is_some_and(|s| !s.is_empty()));
}

#[test]
fn cli_sudo_guard_rejects_state_dir_and_ignores_env_overrides() {
    let err = enforce_sudo_privilege_boundary(0, Some("alice"), true)
        .expect_err("root + non-root SUDO_USER + --state-dir must be rejected");
    assert!(matches!(err, AsusFanError::PrivilegeError(_)));

    assert!(enforce_sudo_privilege_boundary(0, Some("alice"), false).is_ok());
    assert!(enforce_sudo_privilege_boundary(1000, None, true).is_ok());
    assert!(enforce_sudo_privilege_boundary(0, None, true).is_ok());
    assert!(enforce_sudo_privilege_boundary(0, Some("root"), true).is_ok());

    let mut env = HashMap::from([
        ("PATH".to_string(), "/usr/bin".to_string()),
        ("SUDO_USER".to_string(), "alice".to_string()),
        (
            "ASUS_FAN_STATE_DIR".to_string(),
            "/tmp/evil-state".to_string(),
        ),
        (
            "ASUS_FAN_HWMON_DIR".to_string(),
            "/tmp/evil-hwmon".to_string(),
        ),
        (
            "ASUS_FAN_RPM_HWMON_DIR".to_string(),
            "/tmp/evil-rpm".to_string(),
        ),
        ("ASUS_FAN_POWER_MODE".to_string(), "quiet".to_string()),
        (
            "ASUS_FAN_PLATFORM_PROFILE_FILE".to_string(),
            "/tmp/evil-prof".to_string(),
        ),
        (
            "ASUS_FAN_SENSOR_HWMON_ROOT".to_string(),
            "/tmp/evil-sensors".to_string(),
        ),
        ("ASUS_FAN_PCI_ROOT".to_string(), "/tmp/evil-pci".to_string()),
        ("ASUS_FAN_DRY_RUN".to_string(), "1".to_string()),
    ]);

    sanitize_env_map(&mut env, 0, Some("alice"));
    assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
    assert_eq!(env.get("SUDO_USER").map(String::as_str), Some("alice"));
    for key in [
        "ASUS_FAN_STATE_DIR",
        "ASUS_FAN_HWMON_DIR",
        "ASUS_FAN_RPM_HWMON_DIR",
        "ASUS_FAN_POWER_MODE",
        "ASUS_FAN_PLATFORM_PROFILE_FILE",
        "ASUS_FAN_SENSOR_HWMON_ROOT",
        "ASUS_FAN_PCI_ROOT",
        "ASUS_FAN_DRY_RUN",
    ] {
        assert!(!env.contains_key(key), "{key} must be stripped under sudo");
    }

    // Non-root invocations keep test override variables intact.
    let mut non_root_env = HashMap::from([(
        "ASUS_FAN_STATE_DIR".to_string(),
        "/tmp/test-state".to_string(),
    )]);
    sanitize_env_map(&mut non_root_env, 1000, None);
    assert!(non_root_env.contains_key("ASUS_FAN_STATE_DIR"));

    // End-to-end run_with rejects --state-dir under sudo with exit 2.
    let exit_code = run_with(
        ["asusfanctl", "--state-dir", "/tmp/evil", "status"],
        0,
        Some("alice"),
    );
    assert_eq!(exit_code, 2);
}

#[test]
fn cli_self_update_accepts_no_url_or_path_flags() {
    let out = Command::new(bin_path())
        .args(["self-update", "--url", "http://evil"])
        .output()
        .expect("execute asusfanctl self-update --url");
    assert_eq!(out.status.code(), Some(2));

    let out_path = Command::new(bin_path())
        .args(["self-update", "--path", "/tmp/evil.tar.gz"])
        .output()
        .expect("execute asusfanctl self-update --path");
    assert_eq!(out_path.status.code(), Some(2));
}

#[test]
fn cli_self_update_requires_root_and_sudo_user() {
    if unsafe { libc::geteuid() } != 0 {
        let out = Command::new(bin_path())
            .arg("self-update")
            .output()
            .expect("execute asusfanctl self-update");
        assert_eq!(out.status.code(), Some(2));
        let err_json: Value =
            serde_json::from_slice(&out.stderr).expect("stderr must be valid JSON");
        assert_eq!(err_json["ok"], Value::Bool(false));
        assert_eq!(
            err_json["error"],
            Value::String("PrivilegeError".to_string())
        );
    }
}

#[test]
fn cli_watch_exits_cleanly_on_sigterm() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let _ = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "setup"]));

    let mut cmd = Command::new(bin_path());
    sysfs.apply_env(&mut cmd);
    let mut child = cmd
        .env("PATH", "")
        .args([
            "--state-dir",
            &state_arg,
            "watch",
            "--debounce-ms",
            "50",
            "--poll-ms",
            "100",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn watch");

    thread::sleep(Duration::from_millis(150));
    let pid = child.id() as libc::pid_t;
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }

    let deadline = Instant::now() + Duration::from_secs(3);
    let status = loop {
        if let Some(st) = child.try_wait().expect("try_wait") {
            break st;
        }
        assert!(Instant::now() < deadline, "watch did not exit on SIGTERM");
        thread::sleep(Duration::from_millis(25));
    };

    assert!(
        status.success(),
        "watch should exit 0 on SIGTERM, got {:?}",
        status.code()
    );
}

#[test]
fn cli_save_profile_valid_and_error_contracts() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let _ = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "setup"]));

    // Valid user1 curve (strictly above factory)
    let valid_payload = serde_json::json!({
        "pwm1": SAMPLE_CURVE_1
            .iter()
            .map(|(t, p)| [*t, (p + 10).min(255)])
            .collect::<Vec<_>>(),
        "pwm2": SAMPLE_CURVE_2
            .iter()
            .map(|(t, p)| [*t, (p + 10).min(255)])
            .collect::<Vec<_>>(),
    });
    let valid_bytes = serde_json::to_vec(&valid_payload).unwrap();
    let ok_out = run_ctl_with_stdin(
        &sysfs,
        &["--state-dir", &state_arg, "save-profile", "user1"],
        &valid_bytes,
    );
    let ok_json = parse_json_stdout(&ok_out);
    assert_eq!(ok_json["ok"], Value::Bool(true));
    assert_eq!(ok_json["action"], Value::String("save-profile".to_string()));
    assert_eq!(
        ok_json["effective_profile"],
        Value::String("user1".to_string())
    );

    // Built-in profile rejected with exit 2 InvalidMode
    let builtin_out = run_ctl_with_stdin(
        &sysfs,
        &["--state-dir", &state_arg, "save-profile", "balanced"],
        &valid_bytes,
    );
    assert_eq!(builtin_out.status.code(), Some(2));
    let builtin_err: Value = serde_json::from_slice(&builtin_out.stderr).unwrap();
    assert_eq!(builtin_err["ok"], Value::Bool(false));
    assert_eq!(
        builtin_err["error"],
        Value::String("InvalidMode".to_string())
    );

    // Malformed JSON rejected with exit 2 InvalidArguments
    let bad_json_out = run_ctl_with_stdin(
        &sysfs,
        &["--state-dir", &state_arg, "save-profile", "user1"],
        b"{not valid json",
    );
    assert_eq!(bad_json_out.status.code(), Some(2));
    let bad_json_err: Value = serde_json::from_slice(&bad_json_out.stderr).unwrap();
    assert_eq!(bad_json_err["ok"], Value::Bool(false));
    assert_eq!(
        bad_json_err["error"],
        Value::String("InvalidArguments".to_string())
    );

    // Oversize stdin (> 65_536 bytes) rejected with exit 2 InvalidArguments
    let oversize = vec![b' '; 65_537];
    let oversize_out = run_ctl_with_stdin(
        &sysfs,
        &["--state-dir", &state_arg, "save-profile", "user1"],
        &oversize,
    );
    assert_eq!(oversize_out.status.code(), Some(2));
    let oversize_err: Value = serde_json::from_slice(&oversize_out.stderr).unwrap();
    assert_eq!(oversize_err["ok"], Value::Bool(false));
    assert_eq!(
        oversize_err["error"],
        Value::String("InvalidArguments".to_string())
    );

    // Valid JSON 1 PWM below factory rejected with exit 1 InvalidCurve + Error log entry
    let profiles_before = fs::read_to_string(sysfs.state_dir.join("profiles.json")).unwrap();
    let hwmon_before = fs::read_to_string(sysfs.hw_curve.join("pwm1_auto_point1_pwm")).unwrap();
    let mut below_pwm1 = SAMPLE_CURVE_1;
    below_pwm1[0].1 -= 1;
    let below_payload = serde_json::json!({
        "pwm1": below_pwm1.iter().map(|(t, p)| [*t, *p]).collect::<Vec<_>>(),
        "pwm2": SAMPLE_CURVE_2.iter().map(|(t, p)| [*t, *p]).collect::<Vec<_>>(),
    });
    let below_out = run_ctl_with_stdin(
        &sysfs,
        &["--state-dir", &state_arg, "save-profile", "user1"],
        &serde_json::to_vec(&below_payload).unwrap(),
    );
    assert_eq!(below_out.status.code(), Some(1));
    let below_err: Value = serde_json::from_slice(&below_out.stderr).unwrap();
    assert_eq!(below_err["ok"], Value::Bool(false));
    assert_eq!(
        below_err["error"],
        Value::String("InvalidCurve".to_string())
    );

    let profiles_after = fs::read_to_string(sysfs.state_dir.join("profiles.json")).unwrap();
    let hwmon_after = fs::read_to_string(sysfs.hw_curve.join("pwm1_auto_point1_pwm")).unwrap();
    assert_eq!(profiles_after, profiles_before);
    assert_eq!(hwmon_after, hwmon_before);

    let events_raw = fs::read_to_string(sysfs.state_dir.join("events.log")).unwrap();
    let has_error = events_raw.lines().any(|line| {
        let entry: Value = serde_json::from_str(line).unwrap();
        entry["level"] == "error" && entry["action"] == "save-profile"
    });
    assert!(has_error, "expected error event in log:\n{events_raw}");
}

#[test]
fn cli_sync_source_and_logs_command() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let _ = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "setup"]));

    let sync_boot = parse_json_stdout(&run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "sync", "--source", "boot"],
    ));
    assert_eq!(sync_boot["ok"], Value::Bool(true));
    assert_eq!(sync_boot["status"], Value::String("applied".to_string()));

    let bogus_out = run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "sync", "--source", "bogus"],
    );
    assert_eq!(bogus_out.status.code(), Some(2));
    let bogus_err: Value = serde_json::from_slice(&bogus_out.stderr).unwrap();
    assert_eq!(bogus_err["ok"], Value::Bool(false));
    assert_eq!(
        bogus_err["error"],
        Value::String("InvalidArguments".to_string())
    );

    let logs_json = parse_json_stdout(&run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "logs", "--limit", "5"],
    ));
    assert_eq!(logs_json["ok"], Value::Bool(true));
    let entries = logs_json["entries"]
        .as_array()
        .expect("entries must be an array");
    assert!(entries.len() >= 2 && entries.len() <= 5);
    assert_eq!(entries[0]["source"], Value::String("boot".to_string()));
    assert_eq!(entries[0]["action"], Value::String("sync".to_string()));
    assert_eq!(entries[1]["action"], Value::String("setup".to_string()));
}

#[test]
fn cli_set_mode_user1_and_user2_roundtrip() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let _ = parse_json_stdout(&run_ctl(&sysfs, &["--state-dir", &state_arg, "setup"]));

    for mode in ["user1", "user2"] {
        let res = parse_json_stdout(&run_ctl(
            &sysfs,
            &["--state-dir", &state_arg, "set-mode", mode],
        ));
        assert_eq!(res["ok"], Value::Bool(true));
        assert_eq!(res["mode"], Value::String(mode.to_string()));
        assert_eq!(res["effective_profile"], Value::String(mode.to_string()));
    }

    let status = parse_json_stdout(&run_ctl(
        &sysfs,
        &["--state-dir", &state_arg, "status", "--with-curves"],
    ));
    assert_eq!(status["user_mode"], Value::String("user2".to_string()));
    assert_eq!(
        status["effective_profile"],
        Value::String("user2".to_string())
    );
    for profile in [
        "factory",
        "quiet",
        "balanced",
        "performance",
        "user1",
        "user2",
    ] {
        assert!(
            status["curves"][profile]["pwm1"].is_array(),
            "missing profile {profile} in status --with-curves"
        );
    }
}

#[test]
fn clear_logs_dry_run_preserves_entries_and_real_run_empties_file() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let event_log = EventLog::new(&sysfs.state_dir);
    event_log.append(LogLevel::Info, "cli", "setup", "seeded entry");
    assert_eq!(event_log.read_recent(10).len(), 1);

    let dry_out = run_ctl(
        &sysfs,
        &["--dry-run", "--state-dir", &state_arg, "clear-logs"],
    );
    let dry_json = parse_json_stdout(&dry_out);
    assert_eq!(dry_json["ok"], Value::Bool(true));
    assert_eq!(dry_json["action"], Value::String("clear-logs".to_string()));
    assert_eq!(dry_json["status"], Value::String("dry_run".to_string()));
    assert_eq!(dry_json["dry_run"], Value::Bool(true));
    assert_eq!(event_log.read_recent(10).len(), 1);

    let real_out = run_ctl(&sysfs, &["--state-dir", &state_arg, "clear-logs"]);
    let real_json = parse_json_stdout(&real_out);
    assert_eq!(real_json["ok"], Value::Bool(true));
    assert_eq!(real_json["action"], Value::String("clear-logs".to_string()));
    assert_eq!(real_json["status"], Value::String("cleared".to_string()));
    assert_eq!(real_json["dry_run"], Value::Bool(false));

    let log_bytes = fs::read(sysfs.state_dir.join("events.log")).expect("events.log should exist");
    assert!(
        log_bytes.is_empty(),
        "events.log must be 0 bytes after clear-logs (no self-logged entry)"
    );
    assert!(event_log.read_recent(10).is_empty());
}

#[test]
fn clear_logs_rejects_state_dir_under_sudo() {
    let exit_code = run_with(
        ["asusfanctl", "--state-dir", "/tmp/x", "clear-logs"],
        0,
        Some("alice"),
    );
    assert_eq!(exit_code, 2);
}

#[test]
fn self_update_dry_run_enforces_privilege_and_short_circuits_without_network() {
    assert_eq!(
        run_with(["asusfanctl", "--dry-run", "self-update"], 1000, None),
        2
    );
    assert_eq!(
        run_with(["asusfanctl", "--dry-run", "self-update"], 0, Some("root")),
        2
    );
    assert_eq!(
        run_with(["asusfanctl", "--dry-run", "self-update"], 0, None),
        2
    );
}

#[test]
fn cli_internal_write_and_remove_user_artifacts_roundtrip() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let dest_bin = home.join(".local/bin/asusfangui");
    let dest_cfg = home.join(".config/asusfangui/settings.json");

    // Hidden internal commands must not appear in --help.
    let help_out = Command::new(bin_path())
        .arg("--help")
        .output()
        .expect("execute --help");
    assert!(help_out.status.success());
    let help_text = String::from_utf8_lossy(&help_out.stdout);
    assert!(!help_text.contains("internal-write-user-file"));
    assert!(!help_text.contains("internal-remove-user-artifacts"));
    assert!(help_text.contains("install"));
    assert!(help_text.contains("uninstall"));

    // Write binary payload via internal-write-user-file with mode 0755.
    let mut child = Command::new(bin_path())
        .args([
            "internal-write-user-file",
            "--mode",
            "0755",
            "--dest",
            dest_bin.to_str().unwrap(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn internal-write-user-file");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"gui-binary-bytes")
        .expect("write stdin");
    let write_out = child.wait_with_output().expect("wait");
    assert!(
        write_out.status.success(),
        "internal-write-user-file failed: {}",
        String::from_utf8_lossy(&write_out.stderr)
    );
    assert_eq!(fs::read(&dest_bin).unwrap(), b"gui-binary-bytes");
    assert_eq!(
        fs::metadata(&dest_bin).unwrap().permissions().mode() & 0o777,
        0o755
    );

    // Reject invalid / special octal modes.
    for bad_mode in ["not-octal", "0888", "4755", "1777", ""] {
        let out = Command::new(bin_path())
            .args([
                "internal-write-user-file",
                "--mode",
                bad_mode,
                "--dest",
                dest_cfg.to_str().unwrap(),
            ])
            .stdin(Stdio::null())
            .output()
            .expect("spawn bad mode");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit 2 for bad mode {bad_mode:?}, got {:?} ({})",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Seed config dir, autostart, legacy local file, and unrelated file.
    let legacy_local = home.join(".local/bin/asusfangui");
    fs::create_dir_all(legacy_local.parent().unwrap()).unwrap();
    fs::write(&legacy_local, b"legacy-gui").unwrap();
    let autostart = home.join(".config/autostart/asusfangui.desktop");
    fs::create_dir_all(autostart.parent().unwrap()).unwrap();
    fs::write(&autostart, b"[Desktop Entry]\n").unwrap();
    fs::create_dir_all(dest_cfg.parent().unwrap()).unwrap();
    fs::write(&dest_cfg, b"{}").unwrap();
    let keep_file = home.join(".config/keep.txt");
    fs::write(&keep_file, b"keep").unwrap();

    // With --preserve-config, legacy .local/ files are removed while config and autostart stay.
    let preserve_out = Command::new(bin_path())
        .args([
            "internal-remove-user-artifacts",
            "--home",
            home.to_str().unwrap(),
            "--preserve-config",
        ])
        .output()
        .expect("spawn internal-remove-user-artifacts --preserve-config");
    assert!(
        preserve_out.status.success(),
        "internal-remove-user-artifacts --preserve-config failed: {}",
        String::from_utf8_lossy(&preserve_out.stderr)
    );
    assert!(!legacy_local.exists());
    assert!(dest_cfg.is_file());
    assert!(autostart.is_file());
    assert_eq!(fs::read_to_string(&keep_file).unwrap(), "keep");

    // Re-seed .local/bin/asusfangui, then run full internal-remove-user-artifacts without flag.
    fs::write(&legacy_local, b"legacy-gui").unwrap();
    let rm_out = Command::new(bin_path())
        .args([
            "internal-remove-user-artifacts",
            "--home",
            home.to_str().unwrap(),
        ])
        .output()
        .expect("spawn internal-remove-user-artifacts");
    assert!(
        rm_out.status.success(),
        "internal-remove-user-artifacts failed: {}",
        String::from_utf8_lossy(&rm_out.stderr)
    );
    assert!(!dest_bin.exists());
    assert!(!autostart.exists());
    assert!(!home.join(".config/asusfangui").exists());
    assert_eq!(fs::read_to_string(&keep_file).unwrap(), "keep");
}

#[test]
fn cli_install_accepts_flags_and_rejects_missing_payload_dir() {
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path().join("root");
    let missing_payload = tmp.path().join("missing-payload");

    let out = Command::new(bin_path())
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", "root")
        .args([
            "install",
            "--version",
            "v0.9.0",
            "--payload-dir",
            missing_payload.to_str().unwrap(),
            "--from-updater",
        ])
        .output()
        .expect("spawn asusfanctl install");
    assert!(!out.status.success());
    let err_json: Value = serde_json::from_slice(&out.stderr).expect("stderr must be JSON");
    assert_eq!(err_json["ok"], Value::Bool(false));
}

#[test]
fn cli_rejects_dry_run_on_installer_and_internal_mutating_subcommands() {
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path().join("root");
    let legacy_file = test_root.join("usr/local/bin/asusfanctl");
    fs::create_dir_all(legacy_file.parent().unwrap()).unwrap();
    fs::write(&legacy_file, b"keep").unwrap();

    let home = tmp.path().join("home");
    let user_bin = home.join(".local/bin/asusfangui");
    fs::create_dir_all(user_bin.parent().unwrap()).unwrap();
    fs::write(&user_bin, b"keep-gui").unwrap();

    type DryRunCase<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str]);
    let cases: &[DryRunCase<'_>] = &[
        (&[], &["--dry-run", "install"]),
        (&[], &["--dry-run", "uninstall"]),
        (&[("ASUS_FAN_DRY_RUN", "1")], &["install"]),
        (&[("ASUS_FAN_DRY_RUN", "1")], &["uninstall"]),
        (
            &[],
            &[
                "--dry-run",
                "internal-write-user-file",
                "--mode",
                "0755",
                "--dest",
                user_bin.to_str().unwrap(),
            ],
        ),
        (
            &[],
            &[
                "--dry-run",
                "internal-remove-user-artifacts",
                "--home",
                home.to_str().unwrap(),
            ],
        ),
    ];

    for (extra_env, args) in cases {
        let mut cmd = Command::new(bin_path());
        cmd.env("ASUS_FAN_TEST_ROOT", &test_root)
            .env_remove("ASUS_FAN_DRY_RUN")
            .stdin(Stdio::null())
            .args(*args);
        for (k, v) in *extra_env {
            cmd.env(k, v);
        }
        let out = cmd.output().expect("spawn asusfanctl");
        assert_eq!(
            out.status.code(),
            Some(2),
            "expected exit code 2 for args {args:?} env {extra_env:?}, got {:?} ({})",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let err_json: Value = serde_json::from_slice(&out.stderr).expect("stderr must be JSON");
        assert_eq!(err_json["ok"], Value::Bool(false));
        assert_eq!(err_json["error"], Value::String("InvalidArguments".into()));
    }

    assert_eq!(fs::read_to_string(&legacy_file).unwrap(), "keep");
    assert_eq!(fs::read_to_string(&user_bin).unwrap(), "keep-gui");
}

#[test]
fn cli_dry_run_rejects_battery_limit_before_reading_or_applying_stdin() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();
    let out = run_ctl_with_stdin(
        &sysfs,
        &["--dry-run", "--state-dir", &state_arg, "set-battery-limit"],
        b"101\n",
    );

    assert_eq!(out.status.code(), Some(2));
    let err_json: Value = serde_json::from_slice(&out.stderr).expect("stderr must be JSON");
    assert_eq!(err_json["error"], Value::String("InvalidArguments".into()));
    assert!(err_json["message"].as_str().unwrap().contains("--dry-run"));
    assert!(!sysfs.state_dir.join("battery_charge_limit").exists());
}

#[test]
fn cli_battery_limit_status_and_invalid_stdin_contract() {
    let sysfs = FakeSysfs::new("balanced");
    let state_arg = sysfs.state_dir.to_string_lossy().to_string();

    let status = run_ctl(&sysfs, &["--state-dir", &state_arg, "battery-limit-status"]);
    let status_json = parse_json_stdout(&status);
    assert_eq!(status_json["ok"], Value::Bool(true));
    assert!(status_json["supported_batteries"].as_u64().is_some());
    assert!(!sysfs.state_dir.join("battery_charge_limit").exists());

    for input in [b"39\n".as_slice(), b"101\n", b"eighty\n"] {
        let out = run_ctl_with_stdin(
            &sysfs,
            &["--state-dir", &state_arg, "set-battery-limit"],
            input,
        );
        assert_eq!(out.status.code(), Some(2));
        let err_json: Value = serde_json::from_slice(&out.stderr).expect("stderr must be JSON");
        assert_eq!(err_json["ok"], Value::Bool(false));
        assert_eq!(err_json["error"], Value::String("InvalidArguments".into()));
        assert!(!sysfs.state_dir.join("battery_charge_limit").exists());
    }
}
