use std::collections::BTreeMap;

use asus_fan_core::controller::{CurvePointJson, StatusPayload};
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::updater::{UpdateCheckResult, UpdateRelation};
use asusfangui::app::{
    build_curve_preview_rows, build_privileged_cmd, build_privileged_cmd_with_override,
    channel_header, format_gpu_temp, MODE_OPTIONS, WINDOW_INITIAL_HEIGHT_PX, WINDOW_MIN_HEIGHT_PX,
    WINDOW_WIDTH_PX,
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
        version: "0.3.0".to_string(),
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
        current_version: "0.3.0".to_string(),
        latest_version: "0.4.0".to_string(),
        update_available: true,
        relation: UpdateRelation::Outdated,
        release_url: "https://github.com/mriza/asus-fan-setting/releases/tag/v0.4.0".to_string(),
        release_notes: "Performance improvements and bug fixes.".to_string(),
        asset_name: "asus-fan-setting-v0.4.0-linux-x86_64.tar.gz".to_string(),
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
        UpdateModalState::Updating { ref target_version } if target_version == "0.4.0"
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
    up_to_date.latest_version = "0.3.0".to_string();
    let (next, _) = UpdateModalState::Checking.transition(UpdateEvent::CheckSucceeded(up_to_date));
    assert!(matches!(next, UpdateModalState::UpToDate { current } if current == "0.3.0"));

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
    const { assert!(WINDOW_INITIAL_HEIGHT_PX >= 720.0) };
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
