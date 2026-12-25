use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use asus_fan_core::controller::{CurvePointJson, StatusPayload};
use asus_fan_core::event_log::{LogEntry, LogLevel};
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::updater::{UpdateCheckResult, UpdateRelation};
use asusfangui::app::{
    build_curve_preview_rows, build_privileged_cmd, build_privileged_cmd_with_override,
    channel_header, effective_cli_mode, format_gpu_temp, manual_profile_label, split_user_mode,
    MainModeChoice, LOGS_WINDOW_HEIGHT_PX, LOGS_WINDOW_WIDTH_PX, MANUAL_PROFILE_OPTIONS,
    MODE_OPTIONS, SETTINGS_WINDOW_HEIGHT_PX, SETTINGS_WINDOW_WIDTH_PX, WINDOW_INITIAL_HEIGHT_PX,
    WINDOW_MIN_HEIGHT_PX, WINDOW_WIDTH_PX,
};
use asusfangui::curve_editor::CurveEditorDraft;
use asusfangui::logs_model::{
    filter_entries, format_timestamp_short, latest_alert_level, LogFilter,
};
use asusfangui::settings_store::{
    load_settings, save_settings, GuiSettings, DEFAULT_POLL_INTERVAL_SECS, MAX_POLL_INTERVAL_SECS,
    MIN_POLL_INTERVAL_SECS, POLL_PRESETS,
};
use asusfangui::update_modal::{
    truncate_release_notes, UpdateAction, UpdateEvent, UpdateModalState,
};

fn make_status(channels: &[&str], system_power_mode: &str) -> StatusPayload {
    let channel_vec: Vec<String> = channels.iter().map(|c| c.to_string()).collect();
    let mut profile_curves = BTreeMap::new();
    for (idx, ch) in channels.iter().enumerate() {
        let base_pct = 20 + (idx as i32) * 5;
        let pts = (0..8)
            .map(|p| CurvePointJson {
                temp_c: 30 + p * 8,
                pwm: (base_pct + p * 10) * 255 / 100,
                pct: base_pct + p * 10,
            })
            .collect();
        profile_curves.insert(ch.to_string(), pts);
    }

    let mut curves = BTreeMap::new();
    curves.insert("balanced".to_string(), profile_curves);

    StatusPayload {
        version: "0.4.0".to_string(),
        initialized: true,
        has_factory_default: true,
        hwmon_path: Some("/sys/class/hwmon/hwmon5".to_string()),
        rpm_hwmon_path: None,
        temp_scale: Some(1),
        channels: channel_vec,
        fan_rpm: BTreeMap::new(),
        fans: Vec::new(),
        enable_states: BTreeMap::new(),
        temperatures: Temperatures {
            cpu_c: Some(55.0),
            igpu_c: Some(46.0),
            dgpu_c: None,
            dgpu_state: "suspended".to_string(),
        },
        user_mode: Some("balanced".to_string()),
        system_power_mode: system_power_mode.to_string(),
        system_power_mode_source: "test".to_string(),
        effective_profile: Some("balanced".to_string()),
        pwm1_enable: Some(1),
        pwm2_enable: Some(1),
        hwmon_error: None,
        curves: Some(curves),
    }
}

fn sample_update_info() -> UpdateCheckResult {
    UpdateCheckResult {
        current_version: "0.4.0".to_string(),
        latest_version: "0.5.0".to_string(),
        update_available: true,
        relation: UpdateRelation::Outdated,
        release_url: "https://github.com/mriza/asus-fan-setting/releases/tag/v0.5.0".to_string(),
        release_notes: "Performance improvements and bug fixes.".to_string(),
        asset_name: "asus-fan-setting-v0.5.0-linux-x86_64.tar.gz".to_string(),
        published_at: Some("2026-12-30T12:00:00Z".to_string()),
    }
}

#[test]
fn format_gpu_temp_cases() {
    let dgpu_and_igpu = Temperatures {
        cpu_c: Some(60.0),
        igpu_c: Some(45.5),
        dgpu_c: Some(52.0),
        dgpu_state: "active".to_string(),
    };
    assert_eq!(
        format_gpu_temp(&dgpu_and_igpu),
        "52.0°C (dGPU) · iGPU 45.5°C"
    );

    let dgpu_only = Temperatures {
        cpu_c: Some(60.0),
        igpu_c: None,
        dgpu_c: Some(61.2),
        dgpu_state: "active".to_string(),
    };
    assert_eq!(format_gpu_temp(&dgpu_only), "61.2°C (dGPU)");

    let suspended_with_igpu = Temperatures {
        cpu_c: Some(48.0),
        igpu_c: Some(41.0),
        dgpu_c: None,
        dgpu_state: "suspended".to_string(),
    };
    assert_eq!(
        format_gpu_temp(&suspended_with_igpu),
        "Sleeping (iGPU 41.0°C)"
    );

    let suspended_only = Temperatures {
        cpu_c: Some(48.0),
        igpu_c: None,
        dgpu_c: None,
        dgpu_state: "suspended".to_string(),
    };
    assert_eq!(format_gpu_temp(&suspended_only), "Sleeping");

    let igpu_only = Temperatures {
        cpu_c: Some(48.0),
        igpu_c: Some(42.3),
        dgpu_c: None,
        dgpu_state: "unavailable".to_string(),
    };
    assert_eq!(format_gpu_temp(&igpu_only), "42.3°C (iGPU)");

    let none = Temperatures {
        cpu_c: None,
        igpu_c: None,
        dgpu_c: None,
        dgpu_state: "unavailable".to_string(),
    };
    assert_eq!(format_gpu_temp(&none), "N/A");
}

#[test]
fn curve_preview_adapts_to_1_2_3_fans() {
    assert_eq!(channel_header("pwm1"), "CPU (pwm1)");
    assert_eq!(channel_header("pwm2"), "GPU (pwm2)");
    assert_eq!(channel_header("pwm3"), "Mid (pwm3)");
    assert_eq!(channel_header("pwm4"), "PWM4 (pwm4)");

    // Balanced radio label must use literal '&' (no doubled '&&').
    let balanced_label = MODE_OPTIONS
        .iter()
        .find(|(id, _)| *id == "balanced")
        .map(|(_, label)| *label)
        .expect("balanced mode option");
    assert_eq!(balanced_label, "Balanced — Manual lock (cool & smooth)");
    assert!(!balanced_label.contains("&&"));
    assert_eq!(MODE_OPTIONS.len(), 5);

    // 1 fan: ["pwm1"]
    let st1 = make_status(&["pwm1"], "balanced");
    let (title1, headers1, rows1) = build_curve_preview_rows(&st1, "balanced");
    assert!(title1.contains("balanced") && title1.contains("CPU"));
    assert_eq!(headers1, vec!["Temp", "CPU (pwm1)"]);
    assert_eq!(rows1.len(), 8);
    assert_eq!(rows1[0], vec!["30°C", "20%"]);
    assert_eq!(rows1[7], vec!["86°C", "90%"]);

    // 2 fans: ["pwm1", "pwm2"]
    let st2 = make_status(&["pwm1", "pwm2"], "balanced");
    let (title2, headers2, rows2) = build_curve_preview_rows(&st2, "auto");
    assert!(title2.contains("balanced") && title2.contains("CPU / GPU"));
    assert_eq!(headers2, vec!["Temp", "CPU (pwm1)", "GPU (pwm2)"]);
    assert_eq!(rows2.len(), 8);
    assert_eq!(rows2[0], vec!["30°C", "20%", "25%"]);

    // 3 fans: ["pwm1", "pwm2", "pwm3"]
    let st3 = make_status(&["pwm1", "pwm2", "pwm3"], "balanced");
    let (title3, headers3, rows3) = build_curve_preview_rows(&st3, "balanced");
    assert!(title3.contains("balanced") && title3.contains("CPU / GPU / Mid"));
    assert_eq!(
        headers3,
        vec!["Temp", "CPU (pwm1)", "GPU (pwm2)", "Mid (pwm3)"]
    );
    assert_eq!(rows3.len(), 8);
    assert_eq!(rows3[0], vec!["30°C", "20%", "25%", "30%"]);
}

#[test]
fn update_modal_state_never_starts_update_before_confirm() {
    let mut dispatched: Vec<Vec<String>> = Vec::new();
    let mut state = UpdateModalState::Hidden;

    // Hidden -> Checking: dispatches metadata check only, never self-update.
    let (next, action) = state.transition(UpdateEvent::OpenAndCheck);
    state = next;
    assert!(matches!(state, UpdateModalState::Checking));
    assert_eq!(action, UpdateAction::CheckLatest);

    // Checking -> Available: zero subprocess calls.
    let info = sample_update_info();
    let (next, action) = state.transition(UpdateEvent::CheckSucceeded(info.clone()));
    state = next;
    assert!(matches!(state, UpdateModalState::Available { .. }));
    assert_eq!(action, UpdateAction::None);
    assert!(dispatched.is_empty());

    // ConfirmUpdate before Available must be a no-op.
    let (_, premature_action) = UpdateModalState::Checking.transition(UpdateEvent::ConfirmUpdate);
    assert_eq!(premature_action, UpdateAction::None);

    // Available + ConfirmUpdate -> Updating, dispatching ["self-update"].
    let (next, action) = state.transition(UpdateEvent::ConfirmUpdate);
    state = next;
    assert!(matches!(
        state,
        UpdateModalState::Updating { ref target_version } if target_version == "0.5.0"
    ));
    match action {
        UpdateAction::RunSelfUpdate(args) => {
            dispatched.push(args.iter().map(|s| s.to_string()).collect());
        }
        other => panic!("expected RunSelfUpdate, got {other:?}"),
    }
    assert_eq!(dispatched, vec![vec!["self-update".to_string()]]);

    // Cancel from Available returns to Hidden with zero subprocess calls.
    let (cancelled, cancel_action) =
        UpdateModalState::Available { info }.transition(UpdateEvent::Close);
    assert!(matches!(cancelled, UpdateModalState::Hidden));
    assert_eq!(cancel_action, UpdateAction::None);

    // Check UpToDate / Ahead / Error transitions.
    let mut up_to_date = sample_update_info();
    up_to_date.update_available = false;
    up_to_date.relation = UpdateRelation::UpToDate;
    up_to_date.latest_version = "0.4.0".to_string();
    let (next, _) = UpdateModalState::Checking.transition(UpdateEvent::CheckSucceeded(up_to_date));
    assert!(matches!(next, UpdateModalState::UpToDate { current } if current == "0.4.0"));

    let mut ahead = sample_update_info();
    ahead.update_available = false;
    ahead.relation = UpdateRelation::Ahead;
    ahead.current_version = "0.5.0".to_string();
    ahead.latest_version = "0.4.0".to_string();
    let (next, _) = UpdateModalState::Checking.transition(UpdateEvent::CheckSucceeded(ahead));
    assert!(matches!(
        next,
        UpdateModalState::Ahead { current, latest } if current == "0.5.0" && latest == "0.4.0"
    ));

    let (err_state, _) =
        UpdateModalState::Checking.transition(UpdateEvent::CheckFailed("offline".to_string()));
    assert!(matches!(err_state, UpdateModalState::Error { message } if message == "offline"));

    // Release notes truncation keeps output clean.
    let long_notes = "line\n".repeat(120);
    let truncated = truncate_release_notes(&long_notes, 100);
    assert!(truncated.len() <= 104);
    assert!(truncated.ends_with('…'));
}

#[test]
fn window_dimensions_fit_initialized_view() {
    assert_eq!(WINDOW_WIDTH_PX, 500.0);
    assert_eq!(WINDOW_INITIAL_HEIGHT_PX, 440.0);
    assert_eq!(WINDOW_MIN_HEIGHT_PX, 360.0);
    assert_eq!(SETTINGS_WINDOW_WIDTH_PX, 660.0);
    assert_eq!(SETTINGS_WINDOW_HEIGHT_PX, 600.0);
    assert_eq!(LOGS_WINDOW_WIDTH_PX, 640.0);
    assert_eq!(LOGS_WINDOW_HEIGHT_PX, 480.0);
    const { assert!(WINDOW_INITIAL_HEIGHT_PX >= WINDOW_MIN_HEIGHT_PX) };
}

#[test]
fn build_privileged_cmd_uses_sudo_n_and_respects_override() {
    assert_eq!(
        build_privileged_cmd_with_override(&["set-mode", "balanced"], None),
        vec![
            "sudo",
            "-n",
            "/usr/local/bin/asusfanctl",
            "set-mode",
            "balanced"
        ]
    );
    assert_eq!(
        build_privileged_cmd_with_override(&["self-update"], Some("")),
        vec!["sudo", "-n", "/usr/local/bin/asusfanctl", "self-update"]
    );
    assert_eq!(
        build_privileged_cmd_with_override(&["setup"], Some("/opt/test/fake-ctl --dry-run")),
        vec!["sudo", "-n", "/opt/test/fake-ctl", "--dry-run", "setup"]
    );

    // Ensure the env-reading wrapper also matches when called with current env.
    let cmd = build_privileged_cmd(&["reset"]);
    assert_eq!(cmd[0], "sudo");
    assert_eq!(cmd[1], "-n");
    assert_eq!(cmd.last().map(String::as_str), Some("reset"));
}

struct TempTestDir(PathBuf);

impl TempTestDir {
    fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "asusfangui-test-{name}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp test dir");
        Self(path)
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_entry(timestamp: &str, level: LogLevel, action: &str, message: &str) -> LogEntry {
    LogEntry {
        timestamp: timestamp.to_string(),
        level,
        source: "cli".to_string(),
        action: action.to_string(),
        message: message.to_string(),
    }
}

#[test]
fn settings_store_default_clamp_and_atomic_roundtrip() {
    assert_eq!(DEFAULT_POLL_INTERVAL_SECS, 2);
    assert_eq!(MIN_POLL_INTERVAL_SECS, 1);
    assert_eq!(MAX_POLL_INTERVAL_SECS, 30);
    assert_eq!(POLL_PRESETS, [1, 2, 3, 5, 10]);

    let tmp = TempTestDir::new("settings");
    let path = tmp.path().join("nested").join("settings.json");

    // Missing file defaults to 2s.
    let missing = load_settings(&path);
    assert_eq!(missing.poll_interval_secs, 2);
    assert_eq!(missing.version, 1);

    // Corrupt JSON defaults to 2s.
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, "{not-valid-json").expect("write corrupt");
    assert_eq!(load_settings(&path).poll_interval_secs, 2);

    // Low and high values clamp to 1..=30 on load.
    fs::write(&path, r#"{"version":1,"poll_interval_secs":0}"#).expect("write zero");
    assert_eq!(load_settings(&path).poll_interval_secs, 1);

    fs::write(&path, r#"{"version":1,"poll_interval_secs":99}"#).expect("write high");
    assert_eq!(load_settings(&path).poll_interval_secs, 30);

    // Save clamps out-of-range values as well.
    save_settings(
        &path,
        &GuiSettings {
            version: 1,
            poll_interval_secs: 0,
        },
    )
    .expect("save clamped low");
    assert_eq!(load_settings(&path).poll_interval_secs, 1);

    // Roundtrip valid value and verify file mode 0644.
    let settings = GuiSettings {
        version: 1,
        poll_interval_secs: 5,
    };
    save_settings(&path, &settings).expect("save valid");
    assert_eq!(load_settings(&path), settings);

    let mode = fs::metadata(&path).expect("metadata").permissions().mode() & 0o777;
    assert_eq!(mode, 0o644);
}

fn pt(temp_c: i32, pwm: i32, pct: i32) -> CurvePointJson {
    CurvePointJson { temp_c, pwm, pct }
}

#[test]
fn curve_editor_ceiling_clamps_hot_factory_and_validates_floor() {
    let factory_pts = vec![
        pt(30, 0, 0),
        pt(40, 51, 20),
        pt(50, 128, 50),
        pt(58, 195, 76),
        pt(65, 217, 85),
        pt(72, 230, 90),
        pt(80, 242, 95),
        pt(88, 255, 100),
    ];
    // Raw rounded pct for pwm=195 is 76 (pct_to_pwm(76)=194 < 195).
    // CurveEditorDraft must ceiling-clamp to 77 (pct_to_pwm(77)=196 >= 195).
    let user1_pts = factory_pts.clone();
    let balanced_pts = vec![
        pt(30, 51, 20),
        pt(40, 77, 30),
        pt(50, 128, 50),
        pt(58, 195, 76),
        pt(65, 230, 90),
        pt(72, 242, 95),
        pt(80, 255, 100),
        pt(88, 255, 100),
    ];

    let mut curves = BTreeMap::new();
    curves.insert(
        "factory".to_string(),
        BTreeMap::from([("pwm1".to_string(), factory_pts)]),
    );
    curves.insert(
        "user1".to_string(),
        BTreeMap::from([("pwm1".to_string(), user1_pts)]),
    );
    curves.insert(
        "balanced".to_string(),
        BTreeMap::from([("pwm1".to_string(), balanced_pts)]),
    );

    let mut status = make_status(&["pwm1"], "balanced");
    status.user_mode = Some("user1".to_string());
    status.curves = Some(curves);

    let mut draft = CurveEditorDraft::from_status("user1", &status).expect("draft");
    assert_eq!(draft.channels(), &["pwm1".to_string()]);
    assert_eq!(draft.factory_floor_pct("pwm1", 3), Some(77));
    assert_eq!(draft.points("pwm1").expect("pts")[3], (58, 77));
    assert!(!draft.has_any_violation());
    assert!(draft.to_pwm_curves(&status).is_ok());

    // Negative step_pct stops at max(prev_pct, factory_floor_pct).
    draft.step_pct("pwm1", 3, -20);
    assert_eq!(draft.points("pwm1").expect("pts")[3].1, 77);

    // Step temp respects monotonic neighbors (idx 2 cannot go below 40 or above 58).
    draft.step_temp("pwm1", 2, -30);
    assert_eq!(draft.points("pwm1").expect("pts")[2].0, 40);
    draft.step_temp("pwm1", 2, 50);
    assert_eq!(draft.points("pwm1").expect("pts")[2].0, 58);

    // At temp 58, factory floor is 77% while pct is still 50%: must flag violation.
    assert!(draft.row_violation("pwm1", 2).is_some());
    assert!(draft.has_any_violation());
    assert!(draft.to_pwm_curves(&status).is_err());

    // Reset from builtin restores ceiling-clamped seed cleanly.
    assert!(draft.reset_from_builtin("balanced", &status));
    assert_eq!(draft.points("pwm1").expect("pts")[0], (30, 20));
    assert_eq!(draft.points("pwm1").expect("pts")[3], (58, 77));
    assert!(!draft.has_any_violation());
    assert!(draft.to_pwm_curves(&status).is_ok());

    // Unknown builtin returns false without corrupting draft.
    assert!(!draft.reset_from_builtin("nonexistent", &status));
    assert_eq!(draft.points("pwm1").expect("pts")[3], (58, 77));

    // Positive step_pct clamps to next neighbor (and 100 for last point).
    draft.step_pct("pwm1", 0, 50);
    assert_eq!(draft.points("pwm1").expect("pts")[0].1, 30);
    draft.step_pct("pwm1", 7, 50);
    assert_eq!(draft.points("pwm1").expect("pts")[7].1, 100);
}

#[test]
fn logs_model_filters_alert_badge_and_timestamp() {
    let entries = vec![
        make_entry(
            "2026-12-25T12:40:12.123456+00:00",
            LogLevel::Error,
            "sync",
            "hwmon write failed",
        ),
        make_entry(
            "2026-12-25T12:39:00+00:00",
            LogLevel::Warn,
            "watch",
            "dbus exited",
        ),
        make_entry(
            "2026-12-25T12:38:00+00:00",
            LogLevel::Info,
            "set-mode",
            "applied balanced",
        ),
        make_entry(
            "2026-12-25T12:37:00+00:00",
            LogLevel::Info,
            "self-update",
            "updated",
        ),
        make_entry(
            "2026-12-25T12:36:00+00:00",
            LogLevel::Info,
            "save-profile",
            "saved user1",
        ),
    ];

    assert_eq!(filter_entries(&entries, LogFilter::All).len(), 5);

    let alerts = filter_entries(&entries, LogFilter::WarningsAndErrors);
    assert_eq!(alerts.len(), 2);
    assert_eq!(alerts[0].level, LogLevel::Error);
    assert_eq!(alerts[1].level, LogLevel::Warn);

    let changes = filter_entries(&entries, LogFilter::ProfileChanges);
    let change_actions: Vec<&str> = changes.iter().map(|e| e.action.as_str()).collect();
    assert_eq!(
        change_actions,
        vec!["sync", "set-mode", "self-update", "save-profile"]
    );

    assert_eq!(latest_alert_level(&[]), None);
    assert_eq!(latest_alert_level(&entries[2..]), None);
    assert_eq!(latest_alert_level(&entries[1..]), Some(LogLevel::Warn));
    assert_eq!(latest_alert_level(&entries), Some(LogLevel::Error));

    assert_eq!(
        format_timestamp_short("2026-12-25T12:40:12.123456+00:00"),
        "2026-12-25 12:40:12"
    );
    assert_eq!(format_timestamp_short("not-a-timestamp"), "not-a-timestamp");
}

#[test]
fn three_mode_mapping_roundtrips_all_seven_modes() {
    assert_eq!(MANUAL_PROFILE_OPTIONS.len(), 5);
    assert_eq!(manual_profile_label("quiet"), "Quiet");
    assert_eq!(manual_profile_label("balanced"), "Balanced");
    assert_eq!(manual_profile_label("performance"), "Performance");
    assert_eq!(manual_profile_label("user1"), "User 1 (Custom)");
    assert_eq!(manual_profile_label("user2"), "User 2 (Custom)");

    let cases = [
        ("factory", MainModeChoice::Factory, "balanced"),
        ("auto", MainModeChoice::Auto, "balanced"),
        ("quiet", MainModeChoice::Manual, "quiet"),
        ("balanced", MainModeChoice::Manual, "balanced"),
        ("performance", MainModeChoice::Manual, "performance"),
        ("user1", MainModeChoice::Manual, "user1"),
        ("user2", MainModeChoice::Manual, "user2"),
    ];

    for (mode, expected_choice, expected_manual) in cases {
        let (choice, manual) = split_user_mode(Some(mode), "balanced");
        assert_eq!(choice, expected_choice, "mode={mode}");
        assert_eq!(manual, expected_manual, "mode={mode}");
        assert_eq!(effective_cli_mode(choice, &manual), mode);
    }

    assert_eq!(
        split_user_mode(None, "user1"),
        (MainModeChoice::Factory, "user1".to_string())
    );
    assert_eq!(
        split_user_mode(Some("auto"), "user2"),
        (MainModeChoice::Auto, "user2".to_string())
    );
    assert_eq!(
        split_user_mode(Some("unknown"), "invalid"),
        (MainModeChoice::Factory, "balanced".to_string())
    );
}
