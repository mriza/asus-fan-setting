use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use asus_fan_core::controller::{CurvePointJson, StatusPayload};
use asus_fan_core::curves::{
    interpolate_pwm, parse_and_validate_profile_import, pct_to_pwm, ChannelCurves,
};
use asus_fan_core::event_log::{LogEntry, LogLevel};
use asus_fan_core::installer::InstallOrigin;
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::updater::{UpdateCheckResult, UpdateRelation};
use asusfangui::app::{
    apply_telemetry_into, build_privileged_cmd, build_privileged_cmd_with_override, channel_header,
    effective_cli_mode, format_gpu_temp, manual_profile_label, split_user_mode, MainModeChoice,
    LOGS_WINDOW_HEIGHT_PX, LOGS_WINDOW_WIDTH_PX, MANUAL_PROFILE_OPTIONS, SETTINGS_WINDOW_HEIGHT_PX,
    SETTINGS_WINDOW_WIDTH_PX, WINDOW_INITIAL_HEIGHT_PX, WINDOW_MIN_HEIGHT_PX, WINDOW_WIDTH_PX,
};
use asusfangui::autostart::{
    render_autostart_desktop, resolve_autostart_path, sync_autostart_file,
};
use asusfangui::backend::{
    build_privileged_cmd_with_origin_and_override, default_ctl_bin_for_origin,
};
use asusfangui::curve_canvas::{
    compute_plot_rect, data_to_plot, factory_reference_polyline, forbidden_floor_polygon,
    hit_test_point, plot_to_data, HIT_RADIUS_PX, PCT_MAX, PCT_MIN, PLOT_PAD_BOTTOM, PLOT_PAD_LEFT,
    PLOT_PAD_RIGHT, PLOT_PAD_TOP, TEMP_MAX, TEMP_MIN,
};
use asusfangui::curve_editor::{
    factory_curves_fingerprint, format_save_profile_feedback, CurveEditorDraft,
};
use asusfangui::logs_model::{
    can_clear_logs, filter_entries, format_entries_for_copy, latest_alert_level, LogFilter,
};
use asusfangui::settings_store::{
    load_settings, save_settings, GuiSettings, ThemeMode, DEFAULT_POLL_INTERVAL_SECS,
    MAX_POLL_INTERVAL_SECS, MIN_POLL_INTERVAL_SECS, POLL_PRESETS,
};
use asusfangui::theme::{resolve_theme, ResolvedTheme, ThemePalette};
use asusfangui::tray_model::{
    build_tray_menu_items, decode_png_to_argb32, format_tray_tooltip, should_minimize_on_close,
    TrayCommand, TrayMenuEntry, TraySnapshot,
};
use asusfangui::update_modal::{
    truncate_release_notes, UpdateAction, UpdateEvent, UpdateModalState,
    PACKAGE_MANAGED_UPDATE_COPY,
};
use asusfangui::views::{format_read_only_banner, READ_ONLY_BANNER_COPY};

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
fn channel_header_formats_known_and_unknown_channels() {
    assert_eq!(channel_header("pwm1"), "CPU (pwm1)");
    assert_eq!(channel_header("pwm2"), "GPU (pwm2)");
    assert_eq!(channel_header("pwm3"), "Mid (pwm3)");
    assert_eq!(channel_header("pwm4"), "PWM4 (pwm4)");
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
    let (cancelled, cancel_action) = UpdateModalState::Available {
        info,
        self_update_supported: true,
    }
    .transition(UpdateEvent::Close);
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
fn update_modal_three_button_transitions() {
    let info = sample_update_info();

    // Available + OpenAndCheck -> (Checking, CheckLatest).
    let (next, action) = UpdateModalState::Available {
        info: info.clone(),
        self_update_supported: true,
    }
    .transition(UpdateEvent::OpenAndCheck);
    assert_eq!(next, UpdateModalState::Checking);
    assert_eq!(action, UpdateAction::CheckLatest);

    // Checking + Close ([Cancel]) -> (Hidden, None).
    let (next, action) = UpdateModalState::Checking.transition(UpdateEvent::Close);
    assert_eq!(next, UpdateModalState::Hidden);
    assert_eq!(action, UpdateAction::None);

    // Checking + OpenAndCheck -> no-op.
    let (next, action) = UpdateModalState::Checking.transition(UpdateEvent::OpenAndCheck);
    assert_eq!(next, UpdateModalState::Checking);
    assert_eq!(action, UpdateAction::None);

    // UpToDate / Ahead / Error ignore ConfirmUpdate and re-check on OpenAndCheck.
    let non_updatable = [
        UpdateModalState::UpToDate {
            current: "0.5.0".to_string(),
        },
        UpdateModalState::Ahead {
            current: "0.6.0".to_string(),
            latest: "0.5.0".to_string(),
        },
        UpdateModalState::Error {
            message: "network error".to_string(),
        },
    ];
    for state in non_updatable {
        let (after_confirm, confirm_action) = state.clone().transition(UpdateEvent::ConfirmUpdate);
        assert_eq!(after_confirm, state);
        assert_eq!(confirm_action, UpdateAction::None);

        let (after_recheck, recheck_action) = state.transition(UpdateEvent::OpenAndCheck);
        assert_eq!(after_recheck, UpdateModalState::Checking);
        assert_eq!(recheck_action, UpdateAction::CheckLatest);
    }

    // Updating ignores Close and OpenAndCheck.
    let updating = UpdateModalState::Updating {
        target_version: "0.6.0".to_string(),
    };
    let (after_close, close_action) = updating.clone().transition(UpdateEvent::Close);
    assert_eq!(after_close, updating);
    assert_eq!(close_action, UpdateAction::None);

    let (after_open, open_action) = updating.clone().transition(UpdateEvent::OpenAndCheck);
    assert_eq!(after_open, updating);
    assert_eq!(open_action, UpdateAction::None);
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

    // Missing file defaults to 2s and tray defaults (true, false).
    let missing = load_settings(&path);
    assert_eq!(missing.poll_interval_secs, 2);
    assert_eq!(missing.version, 1);
    assert!(missing.minimize_to_tray);
    assert!(!missing.start_minimized);

    // Corrupt JSON defaults to 2s and tray defaults (true, false).
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(&path, "{not-valid-json").expect("write corrupt");
    let corrupt = load_settings(&path);
    assert_eq!(corrupt.poll_interval_secs, 2);
    assert!(corrupt.minimize_to_tray);
    assert!(!corrupt.start_minimized);

    // Legacy v0.5.0 JSON lacking tray fields defaults cleanly to (true, false).
    fs::write(&path, r#"{"version":1,"poll_interval_secs":5}"#).expect("write legacy");
    let legacy = load_settings(&path);
    assert_eq!(legacy.poll_interval_secs, 5);
    assert!(legacy.minimize_to_tray);
    assert!(!legacy.start_minimized);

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
            minimize_to_tray: true,
            start_minimized: false,
            theme: ThemeMode::default(),
        },
    )
    .expect("save clamped low");
    assert_eq!(load_settings(&path).poll_interval_secs, 1);

    // Roundtrip valid value including (false, true) and verify file mode 0644.
    let settings = GuiSettings {
        version: 1,
        poll_interval_secs: 5,
        minimize_to_tray: false,
        start_minimized: true,
        theme: ThemeMode::Dark,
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

#[test]
fn curve_canvas_coordinate_transforms_hit_test_and_forbidden_polygon() {
    assert_eq!(TEMP_MIN, 0.0);
    assert_eq!(TEMP_MAX, 105.0);
    assert_eq!(PCT_MIN, 0.0);
    assert_eq!(PCT_MAX, 100.0);
    assert_eq!(PLOT_PAD_LEFT, 40.0);
    assert_eq!(PLOT_PAD_RIGHT, 16.0);
    assert_eq!(PLOT_PAD_TOP, 14.0);
    assert_eq!(PLOT_PAD_BOTTOM, 26.0);
    assert_eq!(HIT_RADIUS_PX, 14.0);

    let plot = compute_plot_rect(10.0, 20.0, 596.0, 250.0);
    assert_eq!(plot.x, 50.0);
    assert_eq!(plot.y, 34.0);
    assert_eq!(plot.w, 540.0);
    assert_eq!(plot.h, 210.0);

    let tiny = compute_plot_rect(5.0, 6.0, 10.0, 10.0);
    assert!(tiny.w >= 1.0 && tiny.h >= 1.0);
    assert_eq!(tiny.w, 1.0);
    assert_eq!(tiny.h, 1.0);

    // Corners
    let (bl_x, bl_y) = data_to_plot(plot, 0.0, 0.0);
    assert!((bl_x - plot.x).abs() < 1e-4);
    assert!((bl_y - (plot.y + plot.h)).abs() < 1e-4);

    let (tr_x, tr_y) = data_to_plot(plot, 105.0, 100.0);
    assert!((tr_x - (plot.x + plot.w)).abs() < 1e-4);
    assert!((tr_y - plot.y).abs() < 1e-4);

    // Round-trip corners and exact midpoint
    for (t, p) in [(0, 0), (42, 50), (63, 75), (105, 100)] {
        let (px, py) = data_to_plot(plot, t as f32, p as f32);
        assert_eq!(plot_to_data(plot, px, py), (t, p));
    }

    // Clamp out-of-bounds pixels
    assert_eq!(
        plot_to_data(plot, plot.x - 100.0, plot.y + plot.h + 100.0),
        (0, 0)
    );
    assert_eq!(
        plot_to_data(plot, plot.x + plot.w + 100.0, plot.y - 100.0),
        (105, 100)
    );

    // Hit testing: inside radius, outside radius, closest wins, tie-break lowest index
    let pts = [(30, 20), (50, 50), (50, 50), (80, 90)];
    let (p0x, p0y) = data_to_plot(plot, 30.0, 20.0);
    assert_eq!(hit_test_point(plot, &pts, p0x + 10.0, p0y), Some(0));
    assert_eq!(hit_test_point(plot, &pts, p0x + 15.0, p0y), None);

    let (p1x, p1y) = data_to_plot(plot, 50.0, 50.0);
    assert_eq!(hit_test_point(plot, &pts, p1x, p1y), Some(1));

    let (p3x, p3y) = data_to_plot(plot, 80.0, 90.0);
    assert_eq!(hit_test_point(plot, &pts, p3x - 2.0, p3y + 1.0), Some(3));

    // Forbidden floor polygon
    let factory = [(30, 51), (60, 128), (88, 255)];
    let poly = forbidden_floor_polygon(plot, &factory);
    assert_eq!(poly.len(), 7);
    assert_eq!(poly[0], (plot.x, plot.y + plot.h));
    let expected_start = data_to_plot(plot, 0.0, 51.0 * 100.0 / 255.0);
    assert!((poly[1].0 - expected_start.0).abs() < 1e-4);
    assert!((poly[1].1 - expected_start.1).abs() < 1e-4);
    let expected_mid = data_to_plot(plot, 60.0, 128.0 * 100.0 / 255.0);
    assert!((poly[3].0 - expected_mid.0).abs() < 1e-4);
    assert!((poly[3].1 - expected_mid.1).abs() < 1e-4);
    let expected_end = data_to_plot(plot, 105.0, 100.0);
    assert!((poly[5].0 - expected_end.0).abs() < 1e-4);
    assert!((poly[5].1 - expected_end.1).abs() < 1e-4);
    assert_eq!(poly[6], (plot.x + plot.w, plot.y + plot.h));
    assert!(forbidden_floor_polygon(plot, &[]).is_empty());
}

#[test]
fn factory_reference_polyline_clamps_endpoints_to_0_and_105() {
    let plot = compute_plot_rect(0.0, 0.0, 400.0, 220.0);
    let factory = [(30, 51), (60, 128), (88, 255)];
    let line = factory_reference_polyline(plot, &factory);
    assert_eq!(line.len(), 5);

    let expected_start = data_to_plot(plot, TEMP_MIN, 51.0 * 100.0 / 255.0);
    let expected_mid = data_to_plot(plot, 60.0, 128.0 * 100.0 / 255.0);
    let expected_end = data_to_plot(plot, TEMP_MAX, 100.0);
    assert!((line[0].0 - expected_start.0).abs() < 1e-4);
    assert!((line[0].1 - expected_start.1).abs() < 1e-4);
    assert!((line[2].0 - expected_mid.0).abs() < 1e-4);
    assert!((line[2].1 - expected_mid.1).abs() < 1e-4);
    assert!((line[4].0 - expected_end.0).abs() < 1e-4);
    assert!((line[4].1 - expected_end.1).abs() < 1e-4);

    assert!(factory_reference_polyline(plot, &[]).is_empty());

    // Exact boundary endpoints must not duplicate 0 or 105.
    let bounded = [(0, 0), (105, 255)];
    assert_eq!(factory_reference_polyline(plot, &bounded).len(), 2);
}

fn make_editor_status() -> StatusPayload {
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
    let user1_pts = vec![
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

    let mut status = make_status(&["pwm1"], "balanced");
    status.user_mode = Some("user1".to_string());
    status.curves = Some(curves);
    status
}

#[test]
fn set_point_clamped_enforces_monotonic_temp_and_sloped_factory_floor() {
    let status = make_editor_status();
    let mut draft = CurveEditorDraft::from_status("user1", &status).expect("draft");
    assert_eq!(
        draft.factory_points("pwm1"),
        Some(
            &[
                (30, 0),
                (40, 51),
                (50, 128),
                (58, 195),
                (65, 217),
                (72, 230),
                (80, 242),
                (88, 255),
            ][..]
        )
    );

    // Drag temp beyond neighbor bounds: idx 1 clamped to [30..=50].
    assert!(draft.set_point_clamped("pwm1", 1, 10, 30));
    assert_eq!(draft.points("pwm1").expect("pts")[1], (30, 30));

    // Drag along rising factory slope: moving idx 1 to temp 48°C (floor > 30%) lifts pct.
    assert!(draft.set_point_clamped("pwm1", 1, 48, 30));
    let (new_t, new_p) = draft.points("pwm1").expect("pts")[1];
    assert_eq!(new_t, 48);
    let expected_floor = draft.factory_floor_pct("pwm1", 1).expect("floor");
    assert!(expected_floor > 30);
    assert_eq!(new_p, expected_floor);
    assert!(!draft.has_any_violation());

    // Guard against floor_pct(new_t) > pts[idx + 1].1 (e.g. if neighbor was dragged/stepped
    // into a violating state where floor(58) = 77% > pts[2].1 = 50%).
    assert!(draft.set_point_clamped("pwm1", 1, 40, 30));
    draft.step_temp("pwm1", 2, 8); // moves idx 2 from 50°C to 58°C while pct remains 50%
    assert!(draft.row_violation("pwm1", 2).is_some());
    let before = draft.points("pwm1").expect("pts")[1];
    assert_eq!(before, (40, 30));
    assert!(!draft.set_point_clamped("pwm1", 1, 55, 40));
    assert_eq!(draft.points("pwm1").expect("pts")[1], before);
    assert!(draft.row_violation("pwm1", 1).is_none());
}

#[test]
fn from_imported_curves_rejects_below_factory_and_handles_rounding_lift() {
    let status = make_editor_status();
    let factory_pwm = vec![
        (30, 0),
        (40, 51),
        (50, 128),
        (58, 195),
        (65, 217),
        (72, 230),
        (80, 242),
        (88, 255),
    ];

    // Below-factory PWM import must be rejected.
    let mut bad = ChannelCurves::new();
    bad.insert(
        "pwm1".to_string(),
        vec![
            (30, 0),
            (40, 51),
            (50, 120), // below 128
            (58, 195),
            (65, 217),
            (72, 230),
            (80, 242),
            (88, 255),
        ],
    );
    assert!(CurveEditorDraft::from_imported_curves(&bad, &status).is_err());

    // Exact factory PWM import succeeds and lifts rounding-sensitive point (pwm=195 -> 77%).
    let mut exact = ChannelCurves::new();
    exact.insert("pwm1".to_string(), factory_pwm.clone());
    let draft = CurveEditorDraft::from_imported_curves(&exact, &status).expect("valid import");
    let pts = draft.points("pwm1").expect("pts");
    assert_eq!(pts[3], (58, 77));
    for &(temp_c, pct) in pts {
        let floor_pwm = interpolate_pwm(&factory_pwm, temp_c).expect("floor");
        let actual_pwm = pct_to_pwm(pct).expect("pwm");
        assert!(
            actual_pwm >= floor_pwm,
            "temp={temp_c} pct={pct} actual_pwm={actual_pwm} < floor_pwm={floor_pwm}"
        );
    }
    assert!(!draft.has_any_violation());

    // to_export_payload round-trips through core parser & validator.
    let bytes = draft
        .to_export_payload("user1", &status)
        .expect("export payload");
    let factory_map = ChannelCurves::from([("pwm1".to_string(), factory_pwm)]);
    let parsed = parse_and_validate_profile_import(&bytes, &["pwm1".to_string()], &factory_map)
        .expect("core import validation");
    assert_eq!(parsed.name, "user1");
    assert_eq!(parsed.channels, vec!["pwm1".to_string()]);
    assert_eq!(parsed.curves["pwm1"][3], (58, 196));
}

#[test]
fn save_profile_feedback_and_factory_fingerprint() {
    let applied =
        format_save_profile_feedback("User 1", r#"{"ok":true,"status":"saved_and_applied"}"#)
            .expect("ok applied");
    assert!(applied.contains("applied"), "got: {applied}");

    let saved_only = format_save_profile_feedback("User 1", r#"{"ok":true,"status":"saved"}"#)
        .expect("ok saved");
    assert!(
        saved_only.contains("not currently active"),
        "got: {saved_only}"
    );

    let fallback = format_save_profile_feedback("User 1", "non-json").expect("non-json fallback");
    assert_eq!(fallback, "Saved User 1 curve successfully.");

    let rejected =
        format_save_profile_feedback("User 1", r#"{"ok":false,"message":"floor violation"}"#)
            .expect_err("ok:false must return Err");
    assert!(rejected.contains("floor violation"), "got: {rejected}");

    let rejected_no_msg =
        format_save_profile_feedback("User 1", r#"{"ok":false}"#).expect_err("ok:false no message");
    assert!(!rejected_no_msg.is_empty());

    let mut status = make_editor_status();
    let fp1 = factory_curves_fingerprint(&status).expect("fp1");

    // Mutate one factory point -> fingerprint changes.
    status
        .curves
        .as_mut()
        .unwrap()
        .get_mut("factory")
        .unwrap()
        .get_mut("pwm1")
        .unwrap()[0]
        .pwm = 10;
    let fp2 = factory_curves_fingerprint(&status).expect("fp2");
    assert_ne!(fp1, fp2);

    // Uninitialized or missing factory curve -> None.
    status.initialized = false;
    assert_eq!(factory_curves_fingerprint(&status), None);

    status.initialized = true;
    status.curves = None;
    assert_eq!(factory_curves_fingerprint(&status), None);
}

#[test]
fn logs_model_copy_formatter_and_clear_enable_guard() {
    assert_eq!(format_entries_for_copy(&[], |s| s.to_string()), "");

    let e1 = make_entry("2026-12-25T10:00:00Z", LogLevel::Error, "sync", "boom");
    let e2 = make_entry("2026-12-25T09:59:00Z", LogLevel::Warn, "watch", "slow");
    let text = format_entries_for_copy(&[&e1, &e2], |ts| format!("LOCAL({ts})"));
    assert_eq!(
        text,
        "LOCAL(2026-12-25T10:00:00Z) [ERROR] cli sync: boom\nLOCAL(2026-12-25T09:59:00Z) [WARN] cli watch: slow"
    );

    assert!(!can_clear_logs(true, None, false));
    assert!(!can_clear_logs(true, Some(0), false));
    assert!(can_clear_logs(true, Some(42), false));
    assert!(!can_clear_logs(false, Some(42), true));
    assert!(can_clear_logs(false, None, false));
}

#[test]
fn tray_model_tooltip_menu_argb32_and_close_guard() {
    let active = TraySnapshot {
        initialized: true,
        user_mode: Some("performance".to_string()),
        effective_profile: Some("performance".to_string()),
        system_power_mode: "performance".to_string(),
        cpu_temp_c: Some(46),
        cpu_rpm: Some(4400),
        gpu_label: "39°C".to_string(),
        gpu_rpm: Some(3600),
        alert_level: None,
        busy: false,
        can_control_hardware: true,
    };
    let tip = format_tray_tooltip(&active);
    assert!(tip.contains("Performance"), "tip={tip}");
    assert!(tip.contains("46°C 4400 RPM"), "tip={tip}");
    assert!(tip.contains("39°C 3600 RPM"), "tip={tip}");
    assert!(
        !tip.contains("[WARN]") && !tip.contains("[ERROR]"),
        "tip={tip}"
    );

    let sleeping = TraySnapshot {
        gpu_label: "Sleeping".to_string(),
        gpu_rpm: None,
        alert_level: Some(LogLevel::Warn),
        ..active.clone()
    };
    let sleeping_tip = format_tray_tooltip(&sleeping);
    assert!(sleeping_tip.contains("Sleeping"), "tip={sleeping_tip}");
    assert!(sleeping_tip.ends_with(" [WARN]"), "tip={sleeping_tip}");

    let err_snap = TraySnapshot {
        alert_level: Some(LogLevel::Error),
        ..active.clone()
    };
    assert!(format_tray_tooltip(&err_snap).ends_with(" [ERROR]"));

    let uninit = TraySnapshot {
        initialized: false,
        user_mode: None,
        effective_profile: None,
        system_power_mode: "unknown".to_string(),
        cpu_temp_c: None,
        cpu_rpm: None,
        gpu_label: "N/A".to_string(),
        gpu_rpm: None,
        alert_level: None,
        busy: false,
        can_control_hardware: true,
    };
    assert_eq!(
        format_tray_tooltip(&uninit),
        "ASUS Fan Curve Switcher — Not initialized"
    );

    // Menu entries for active snapshot.
    let items = build_tray_menu_items(&active);
    assert!(matches!(items.first(), Some(TrayMenuEntry::Label { .. })));
    assert!(matches!(
        items.get(1),
        Some(TrayMenuEntry::Separator { .. })
    ));

    let mode_entries: Vec<(&str, bool, Option<bool>)> = items
        .iter()
        .filter_map(|e| match e {
            TrayMenuEntry::Action {
                enabled,
                checked,
                command: TrayCommand::SelectMode(mode),
                ..
            } => Some((mode.as_str(), *enabled, *checked)),
            _ => None,
        })
        .collect();
    assert_eq!(
        mode_entries,
        vec![
            ("factory", true, Some(false)),
            ("auto", true, Some(false)),
            ("quiet", true, Some(false)),
            ("balanced", true, Some(false)),
            ("performance", true, Some(true)),
            ("user1", true, Some(false)),
            ("user2", true, Some(false)),
        ]
    );

    let utility_labels_and_cmds: Vec<(&str, &TrayCommand)> = items
        .iter()
        .filter_map(|e| match e {
            TrayMenuEntry::Action {
                text,
                command:
                    cmd @ (TrayCommand::ShowMainWindow
                    | TrayCommand::OpenSettings
                    | TrayCommand::OpenLogs
                    | TrayCommand::OpenCheckUpdate
                    | TrayCommand::Quit),
                ..
            } => Some((text.as_str(), cmd)),
            _ => None,
        })
        .collect();
    assert_eq!(
        utility_labels_and_cmds,
        vec![
            ("Open Switcher", &TrayCommand::ShowMainWindow),
            ("Settings…", &TrayCommand::OpenSettings),
            ("Logs…", &TrayCommand::OpenLogs),
            ("Check for Updates…", &TrayCommand::OpenCheckUpdate),
            ("Quit", &TrayCommand::Quit),
        ]
    );

    // Mode items must be disabled when uninitialized or busy.
    for snap in [
        uninit,
        TraySnapshot {
            busy: true,
            ..active.clone()
        },
    ] {
        let disabled_items = build_tray_menu_items(&snap);
        for entry in disabled_items {
            if let TrayMenuEntry::Action {
                enabled,
                command: TrayCommand::SelectMode(_),
                ..
            } = entry
            {
                assert!(!enabled);
            }
        }
    }

    // 2x1 8-bit RGBA PNG with pixels [0x11, 0x22, 0x33, 0x44] and [0xaa, 0xbb, 0xcc, 0xdd].
    const PNG_2X1_RGBA: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0xf4,
        0x22, 0x7f, 0x8a, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x10,
        0x54, 0x32, 0x76, 0x59, 0xb5, 0xfb, 0xcc, 0x5d, 0x00, 0x0b, 0x53, 0x03, 0xb9, 0x82, 0x9a,
        0xa0, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let (w, h, argb) = decode_png_to_argb32(PNG_2X1_RGBA).expect("decode valid PNG");
    assert_eq!((w, h), (2, 1));
    assert_eq!(argb, vec![0x44, 0x11, 0x22, 0x33, 0xdd, 0xaa, 0xbb, 0xcc]);
    assert!(decode_png_to_argb32(b"not-a-png").is_err());

    // Verify RGB, Grayscale, and GrayscaleAlpha PNG variants decode to ARGB32.
    let encode_png = |color: png::ColorType, data: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 1, 1);
            enc.set_color(color);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header()
                .expect("write png header")
                .write_image_data(data)
                .expect("write png data");
        }
        out
    };
    let rgb_png = encode_png(png::ColorType::Rgb, &[0x10, 0x20, 0x30]);
    assert_eq!(
        decode_png_to_argb32(&rgb_png).expect("decode rgb"),
        (1, 1, vec![0xff, 0x10, 0x20, 0x30])
    );
    let gray_png = encode_png(png::ColorType::Grayscale, &[0x7a]);
    assert_eq!(
        decode_png_to_argb32(&gray_png).expect("decode gray"),
        (1, 1, vec![0xff, 0x7a, 0x7a, 0x7a])
    );
    let gray_alpha_png = encode_png(png::ColorType::GrayscaleAlpha, &[0x55, 0x99]);
    assert_eq!(
        decode_png_to_argb32(&gray_alpha_png).expect("decode gray+alpha"),
        (1, 1, vec![0x99, 0x55, 0x55, 0x55])
    );

    // Auto mode tooltip includes effective profile, and only 'auto' is checked in menu.
    let auto_snap = TraySnapshot {
        user_mode: Some("auto".to_string()),
        effective_profile: Some("quiet".to_string()),
        ..active
    };
    let auto_tip = format_tray_tooltip(&auto_snap);
    assert!(auto_tip.contains("Auto (Quiet)"), "got: {auto_tip}");
    let auto_checked: Vec<String> = build_tray_menu_items(&auto_snap)
        .into_iter()
        .filter_map(|entry| match entry {
            TrayMenuEntry::Action {
                checked: Some(true),
                command: TrayCommand::SelectMode(mode),
                ..
            } => Some(mode),
            _ => None,
        })
        .collect();
    assert_eq!(auto_checked, vec!["auto".to_string()]);

    // Close guard truth table.
    assert!(should_minimize_on_close(true, true));
    assert!(!should_minimize_on_close(true, false));
    assert!(!should_minimize_on_close(false, true));
    assert!(!should_minimize_on_close(false, false));
}

#[test]
fn autostart_render_and_atomic_sync_lifecycle() {
    let exec_path = PathBuf::from("/home/u/.local/bin/asusfangui");
    let icon_path = PathBuf::from("/home/u/.local/share/icons/hicolor/128x128/apps/asusfangui.png");

    let desktop = render_autostart_desktop(&exec_path, &icon_path);
    assert!(desktop.contains("[Desktop Entry]\n"));
    assert!(desktop.contains("Exec=/home/u/.local/bin/asusfangui --minimized\n"));
    assert!(
        desktop.contains("Icon=/home/u/.local/share/icons/hicolor/128x128/apps/asusfangui.png\n")
    );
    assert!(desktop.contains("X-GNOME-Autostart-enabled=true\n"));

    let spaced = render_autostart_desktop(
        &PathBuf::from("/home/my user/bin/asus%fan\"app"),
        &icon_path,
    );
    assert!(
        spaced.contains("Exec=\"/home/my user/bin/asus%%fan\\\"app\" --minimized\n"),
        "unexpected Exec line: {spaced}"
    );

    let tmp = TempTestDir::new("autostart");
    let autostart_path = tmp.path().join("autostart").join("asusfangui.desktop");

    // Enable creates parent dirs and writes mode 0644.
    sync_autostart_file(&autostart_path, true, &exec_path, &icon_path).expect("enable autostart");
    assert!(autostart_path.exists());
    assert_eq!(fs::read_to_string(&autostart_path).expect("read"), desktop);
    let mode = fs::metadata(&autostart_path)
        .expect("metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o644);

    // Disable removes the file; disabling again when missing is Ok(()).
    sync_autostart_file(&autostart_path, false, &exec_path, &icon_path).expect("disable");
    assert!(!autostart_path.exists());
    sync_autostart_file(&autostart_path, false, &exec_path, &icon_path)
        .expect("disable idempotent");

    // Verify resolve_autostart_path returns None or ends with autostart/asusfangui.desktop.
    if let Some(resolved) = resolve_autostart_path() {
        assert!(resolved.ends_with("autostart/asusfangui.desktop"));
    }
}

#[test]
fn settings_without_theme_field_defaults_to_system_and_roundtrips() {
    let tmp = TempTestDir::new("theme_settings");
    let path = tmp.path().join("settings.json");

    fs::write(&path, r#"{"version":1,"poll_interval_secs":5}"#).expect("write legacy");
    let loaded = load_settings(&path);
    assert_eq!(loaded.theme, ThemeMode::System);
    assert_eq!(loaded.poll_interval_secs, 5);

    for mode in [ThemeMode::Light, ThemeMode::Dark, ThemeMode::System] {
        let settings = GuiSettings {
            version: 1,
            poll_interval_secs: 5,
            minimize_to_tray: true,
            start_minimized: false,
            theme: mode,
        };
        save_settings(&path, &settings).expect("save settings");
        let reloaded = load_settings(&path);
        assert_eq!(reloaded.theme, mode);
    }
}

#[test]
fn resolve_theme_maps_all_modes_and_appearances() {
    use gpui::WindowAppearance;

    assert_eq!(
        resolve_theme(ThemeMode::System, WindowAppearance::Light),
        ResolvedTheme::Light
    );
    assert_eq!(
        resolve_theme(ThemeMode::System, WindowAppearance::VibrantLight),
        ResolvedTheme::Light
    );
    assert_eq!(
        resolve_theme(ThemeMode::System, WindowAppearance::Dark),
        ResolvedTheme::Dark
    );
    assert_eq!(
        resolve_theme(ThemeMode::System, WindowAppearance::VibrantDark),
        ResolvedTheme::Dark
    );

    for appearance in [
        WindowAppearance::Light,
        WindowAppearance::VibrantLight,
        WindowAppearance::Dark,
        WindowAppearance::VibrantDark,
    ] {
        assert_eq!(
            resolve_theme(ThemeMode::Light, appearance),
            ResolvedTheme::Light
        );
        assert_eq!(
            resolve_theme(ThemeMode::Dark, appearance),
            ResolvedTheme::Dark
        );
    }
}

#[test]
fn theme_palettes_use_asus_corporate_blue_and_high_contrast_on_accent() {
    use gpui::WindowAppearance;

    let light = ThemePalette::light();
    let dark = ThemePalette::dark();

    for palette in [light, dark] {
        assert_eq!(palette.bg_btn_primary, 0x00539b);
        assert_eq!(palette.text_on_accent, 0xffffff);
        assert_ne!(palette.text_on_accent, palette.bg_btn_primary);
        assert_ne!(palette.text_on_accent, palette.bg_btn_danger);
        assert_ne!(palette.text_primary, palette.bg_root);
    }

    assert_ne!(light.bg_root, dark.bg_root);
    assert_eq!(
        ThemePalette::for_mode(ThemeMode::System, WindowAppearance::Light),
        light
    );
    assert_eq!(
        ThemePalette::for_mode(ThemeMode::System, WindowAppearance::Dark),
        dark
    );
    assert_eq!(
        ThemePalette::for_mode(ThemeMode::Light, WindowAppearance::Dark),
        light
    );
    assert_eq!(
        ThemePalette::for_mode(ThemeMode::Dark, WindowAppearance::Light),
        dark
    );
}

#[test]
fn apply_telemetry_syncs_external_cli_change_without_clobbering_pending_choice() {
    // 1. Unapplied radio/dropdown choice must survive routine telemetry polls where
    //    `user_mode` and `initialized` have not changed.
    let mut current = make_status(&["pwm1", "pwm2"], "balanced");
    current.user_mode = Some("balanced".to_string());
    let mut mode_choice = MainModeChoice::Manual;
    let mut manual_profile = "performance".to_string();

    let mut routine = make_status(&["pwm1", "pwm2"], "performance");
    routine.user_mode = Some("balanced".to_string());
    routine.curves = None;
    routine.temperatures.cpu_c = Some(72.0);
    apply_telemetry_into(&mut current, &mut mode_choice, &mut manual_profile, routine);
    assert_eq!(mode_choice, MainModeChoice::Manual);
    assert_eq!(manual_profile, "performance");
    assert_eq!(current.temperatures.cpu_c, Some(72.0));
    assert_eq!(current.system_power_mode, "performance");
    assert!(
        current.curves.is_some(),
        "poll with curves=None must keep cached curves"
    );

    // 2. External CLI `set-mode quiet` updates `user_mode` and syncs radio/dropdown.
    let mut external_mode = make_status(&["pwm1", "pwm2"], "balanced");
    external_mode.user_mode = Some("quiet".to_string());
    external_mode.curves = None;
    apply_telemetry_into(
        &mut current,
        &mut mode_choice,
        &mut manual_profile,
        external_mode,
    );
    assert_eq!(current.user_mode.as_deref(), Some("quiet"));
    assert_eq!(mode_choice, MainModeChoice::Manual);
    assert_eq!(manual_profile, "quiet");

    // 3. External CLI `reset` / uninitialized state flips `initialized`, updates
    //    `has_factory_default`, clears stale curves, and resets mode_choice via split_user_mode.
    let mut external_reset = make_status(&["pwm1", "pwm2"], "balanced");
    external_reset.initialized = false;
    external_reset.has_factory_default = false;
    external_reset.user_mode = None;
    external_reset.curves = None;
    apply_telemetry_into(
        &mut current,
        &mut mode_choice,
        &mut manual_profile,
        external_reset,
    );
    assert!(!current.initialized);
    assert!(!current.has_factory_default);
    assert_eq!(current.user_mode, None);
    assert!(current.curves.is_none());
    assert_eq!(mode_choice, MainModeChoice::Factory);
}

fn decode_png_rgba8(path: &std::path::Path) -> (u32, u32, Vec<u8>) {
    let file = fs::File::open(path).expect("open png file");
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().expect("read png info");
    let buf_size = reader
        .output_buffer_size()
        .expect("png output buffer size within limits");
    let mut buf = vec![0u8; buf_size];
    let info = reader.next_frame(&mut buf).expect("decode png frame");
    assert_eq!(info.color_type, png::ColorType::Rgba, "expected RGBA PNG");
    assert_eq!(info.bit_depth, png::BitDepth::Eight, "expected 8-bit PNG");
    buf.truncate(info.buffer_size());
    (info.width, info.height, buf)
}

#[test]
fn brand_assets_match_asus_corporate_blue_spec() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root");
    assert!(
        !root.join("assets/asus-rog.png").exists(),
        "legacy assets/asus-rog.png must be deleted"
    );

    let px = |buf: &[u8], w: u32, x: u32, y: u32| -> [u8; 4] {
        let idx = ((y * w + x) * 4) as usize;
        [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
    };

    let (icon_w, icon_h, icon_px) = decode_png_rgba8(&root.join("assets/asus-icon.png"));
    assert_eq!((icon_w, icon_h), (128, 128));
    assert_eq!(
        px(&icon_px, icon_w, 0, 0)[3],
        0,
        "icon corner must be transparent"
    );
    assert_eq!(
        px(&icon_px, icon_w, 12, 64),
        [0x00, 0x53, 0x9b, 255],
        "icon squircle edge sample must be solid ASUS Corporate Blue #00539B"
    );

    let (logo_w, logo_h, logo_px) = decode_png_rgba8(&root.join("assets/asus-logotype.png"));
    assert_eq!((logo_w, logo_h), (256, 56));
    assert_eq!(
        px(&logo_px, logo_w, 0, 0)[3],
        0,
        "logotype corner must be transparent"
    );
    let mut opaque_count = 0usize;
    for chunk in logo_px.as_chunks::<4>().0 {
        if chunk[3] > 0 {
            opaque_count += 1;
            assert_eq!(
                [chunk[0], chunk[1], chunk[2]],
                [0x00, 0x53, 0x9b],
                "non-transparent logotype pixel must be RGB #00539B, got {:?}",
                chunk
            );
        }
    }
    assert!(opaque_count > 100, "logotype must contain visible pixels");
}

#[test]
fn build_privileged_cmd_uses_origin_default_and_honors_override() {
    assert_eq!(
        default_ctl_bin_for_origin(InstallOrigin::SystemPackage),
        "/usr/bin/asusfanctl"
    );
    assert_eq!(
        default_ctl_bin_for_origin(InstallOrigin::ManualTarball),
        "/usr/local/bin/asusfanctl"
    );
    assert_eq!(
        build_privileged_cmd_with_origin_and_override(
            &["set-mode", "balanced"],
            InstallOrigin::SystemPackage,
            None,
        ),
        vec!["sudo", "-n", "/usr/bin/asusfanctl", "set-mode", "balanced"]
    );
    assert_eq!(
        build_privileged_cmd_with_origin_and_override(
            &["set-mode", "balanced"],
            InstallOrigin::ManualTarball,
            None,
        ),
        vec![
            "sudo",
            "-n",
            "/usr/local/bin/asusfanctl",
            "set-mode",
            "balanced"
        ]
    );
    for origin in [InstallOrigin::SystemPackage, InstallOrigin::ManualTarball] {
        assert_eq!(
            build_privileged_cmd_with_origin_and_override(
                &["set-mode", "quiet"],
                origin,
                Some("/tmp/mock-ctl"),
            ),
            vec!["sudo", "-n", "/tmp/mock-ctl", "set-mode", "quiet"]
        );
    }
}

#[test]
fn update_modal_hides_and_blocks_self_update_on_system_package() {
    assert!(
        PACKAGE_MANAGED_UPDATE_COPY.contains(".deb")
            && PACKAGE_MANAGED_UPDATE_COPY.contains(".rpm"),
        "unexpected package-managed copy: {PACKAGE_MANAGED_UPDATE_COPY}"
    );

    let info = sample_update_info();
    let (state, action) = UpdateModalState::Checking
        .transition_with_policy(UpdateEvent::CheckSucceeded(info.clone()), false);
    assert_eq!(action, UpdateAction::None);
    assert_eq!(
        state,
        UpdateModalState::Available {
            info: info.clone(),
            self_update_supported: false,
        }
    );

    let (after_confirm, confirm_action) =
        state.transition_with_policy(UpdateEvent::ConfirmUpdate, false);
    assert_eq!(confirm_action, UpdateAction::None);
    assert_eq!(
        after_confirm,
        UpdateModalState::Available {
            info: info.clone(),
            self_update_supported: false,
        }
    );

    // Even if policy flips to true, an Available state marked unsupported must refuse ConfirmUpdate.
    let (still_blocked, blocked_action) =
        after_confirm.transition_with_policy(UpdateEvent::ConfirmUpdate, true);
    assert_eq!(blocked_action, UpdateAction::None);
    assert!(matches!(
        still_blocked,
        UpdateModalState::Available {
            self_update_supported: false,
            ..
        }
    ));

    let (manual_state, _) =
        UpdateModalState::Checking.transition_with_policy(UpdateEvent::CheckSucceeded(info), true);
    assert!(matches!(
        manual_state,
        UpdateModalState::Available {
            self_update_supported: true,
            ..
        }
    ));
    let (updating, update_action) =
        manual_state.transition_with_policy(UpdateEvent::ConfirmUpdate, true);
    assert_eq!(
        updating,
        UpdateModalState::Updating {
            target_version: "0.5.0".to_string(),
        }
    );
    assert_eq!(
        update_action,
        UpdateAction::RunSelfUpdate(vec!["self-update"])
    );
}

#[test]
fn tray_menu_disables_mode_actions_when_read_only() {
    let read_only = TraySnapshot {
        initialized: true,
        user_mode: Some("balanced".to_string()),
        effective_profile: Some("balanced".to_string()),
        system_power_mode: "balanced".to_string(),
        cpu_temp_c: Some(50),
        cpu_rpm: Some(2500),
        gpu_label: "45°C".to_string(),
        gpu_rpm: Some(2200),
        alert_level: None,
        busy: false,
        can_control_hardware: false,
    };

    let items = build_tray_menu_items(&read_only);
    let mut mode_count = 0usize;
    let mut utility_labels = Vec::new();
    for entry in items {
        if let TrayMenuEntry::Action {
            text,
            enabled,
            command,
            ..
        } = entry
        {
            match command {
                TrayCommand::SelectMode(_) => {
                    mode_count += 1;
                    assert!(
                        !enabled,
                        "mode action '{text}' must be disabled in read-only mode"
                    );
                }
                TrayCommand::ShowMainWindow
                | TrayCommand::OpenSettings
                | TrayCommand::OpenLogs
                | TrayCommand::OpenCheckUpdate
                | TrayCommand::Quit => {
                    assert!(enabled, "utility action '{text}' must remain enabled");
                    utility_labels.push(text);
                }
                TrayCommand::ToggleMainWindow
                | TrayCommand::WatcherLost
                | TrayCommand::WatcherAvailable => {}
            }
        }
    }
    assert_eq!(mode_count, 7);
    assert_eq!(
        utility_labels,
        vec![
            "Open Switcher",
            "Settings…",
            "Logs…",
            "Check for Updates…",
            "Quit",
        ]
    );
}

#[test]
fn read_only_banner_includes_usermod_command_and_formats_username() {
    assert!(READ_ONLY_BANNER_COPY.contains("sudo usermod -aG asusfan"));
    assert!(READ_ONLY_BANNER_COPY.contains("<username>"));

    let with_user = format_read_only_banner(Some("alice"));
    assert!(with_user.contains("sudo usermod -aG asusfan alice"));
    assert!(!with_user.contains("<username>"));

    let fallback = format_read_only_banner(Some("  "));
    assert_eq!(fallback, READ_ONLY_BANNER_COPY);
    assert_eq!(format_read_only_banner(None), READ_ONLY_BANNER_COPY);
}
