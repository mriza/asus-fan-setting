use std::collections::{BTreeMap, HashMap};
use std::fs;

use asus_fan_core::curves::{
    base_curve_for_channel, generate_custom_profiles, interpolate_pwm, pct_to_pwm, pwm_to_pct,
    validate_curve, CUSTOM_PROFILE_NAMES, PROFILE_NAMES,
};
use asus_fan_core::error::AsusFanError;
use asus_fan_core::power_mode::{
    display_power_mode_label, normalize_power_mode, read_system_power_mode, resolve_target_profile,
    SYSTEM_POWER_MODES, USER_MODES,
};
use tempfile::TempDir;

#[test]
fn profile_constants_and_base_tables_match_spec() {
    assert_eq!(
        PROFILE_NAMES,
        ["factory", "quiet", "balanced", "performance"]
    );
    assert_eq!(CUSTOM_PROFILE_NAMES, ["quiet", "balanced", "performance"]);

    let expected_quiet_pwm1 = [
        (30, 0),
        (45, 12),
        (55, 22),
        (62, 32),
        (70, 45),
        (78, 60),
        (85, 75),
        (92, 90),
    ];
    let expected_quiet_pwm2 = [
        (30, 0),
        (45, 12),
        (55, 22),
        (62, 34),
        (70, 48),
        (78, 62),
        (85, 78),
        (92, 90),
    ];
    let expected_quiet_pwm3 = [
        (30, 0),
        (45, 10),
        (55, 20),
        (62, 30),
        (70, 42),
        (78, 56),
        (85, 72),
        (92, 88),
    ];

    let expected_balanced_pwm1 = [
        (30, 20),
        (45, 28),
        (52, 38),
        (58, 50),
        (64, 65),
        (70, 78),
        (78, 90),
        (85, 100),
    ];
    let expected_balanced_pwm2 = [
        (30, 20),
        (45, 28),
        (52, 38),
        (58, 52),
        (64, 68),
        (70, 80),
        (78, 92),
        (85, 100),
    ];
    let expected_balanced_pwm3 = [
        (30, 18),
        (45, 26),
        (52, 36),
        (58, 48),
        (64, 62),
        (70, 76),
        (78, 88),
        (85, 100),
    ];

    let expected_perf_pwm1 = [
        (30, 30),
        (45, 42),
        (52, 55),
        (58, 68),
        (65, 80),
        (72, 90),
        (78, 96),
        (82, 100),
    ];
    let expected_perf_pwm2 = [
        (30, 30),
        (45, 42),
        (52, 58),
        (58, 70),
        (65, 82),
        (72, 92),
        (78, 98),
        (82, 100),
    ];
    let expected_perf_pwm3 = [
        (30, 28),
        (45, 40),
        (52, 54),
        (58, 66),
        (65, 78),
        (72, 88),
        (78, 95),
        (82, 100),
    ];

    assert_eq!(
        base_curve_for_channel("quiet", "pwm1").unwrap(),
        &expected_quiet_pwm1
    );
    assert_eq!(
        base_curve_for_channel("quiet", "pwm2").unwrap(),
        &expected_quiet_pwm2
    );
    assert_eq!(
        base_curve_for_channel("quiet", "pwm3").unwrap(),
        &expected_quiet_pwm3
    );
    assert_eq!(
        base_curve_for_channel("quiet", "pwm4").unwrap(),
        &expected_quiet_pwm3
    );

    assert_eq!(
        base_curve_for_channel("balanced", "pwm1").unwrap(),
        &expected_balanced_pwm1
    );
    assert_eq!(
        base_curve_for_channel("balanced", "pwm2").unwrap(),
        &expected_balanced_pwm2
    );
    assert_eq!(
        base_curve_for_channel("balanced", "pwm3").unwrap(),
        &expected_balanced_pwm3
    );
    assert_eq!(
        base_curve_for_channel("balanced", "pwm4").unwrap(),
        &expected_balanced_pwm3
    );

    assert_eq!(
        base_curve_for_channel("performance", "pwm1").unwrap(),
        &expected_perf_pwm1
    );
    assert_eq!(
        base_curve_for_channel("performance", "pwm2").unwrap(),
        &expected_perf_pwm2
    );
    assert_eq!(
        base_curve_for_channel("performance", "pwm3").unwrap(),
        &expected_perf_pwm3
    );
    assert_eq!(
        base_curve_for_channel("performance", "pwm4").unwrap(),
        &expected_perf_pwm3
    );

    assert!(base_curve_for_channel("unknown", "pwm1").is_err());
}

#[test]
fn pct_pwm_rounding_parity_and_bounds() {
    // (pct * 255 + 50) / 100
    assert_eq!(pct_to_pwm(0).unwrap(), 0);
    assert_eq!(pct_to_pwm(12).unwrap(), 31);
    assert_eq!(pct_to_pwm(20).unwrap(), 51);
    assert_eq!(pct_to_pwm(25).unwrap(), 64);
    assert_eq!(pct_to_pwm(38).unwrap(), 97);
    assert_eq!(pct_to_pwm(50).unwrap(), 128);
    assert_eq!(pct_to_pwm(75).unwrap(), 191);
    assert_eq!(pct_to_pwm(78).unwrap(), 199);
    assert_eq!(pct_to_pwm(90).unwrap(), 230);
    assert_eq!(pct_to_pwm(100).unwrap(), 255);

    // (pwm * 100 + 127) / 255
    assert_eq!(pwm_to_pct(0).unwrap(), 0);
    assert_eq!(pwm_to_pct(51).unwrap(), 20);
    assert_eq!(pwm_to_pct(128).unwrap(), 50);
    assert_eq!(pwm_to_pct(255).unwrap(), 100);

    for bad in [-1, 101, i32::MIN, i32::MAX] {
        assert!(matches!(
            pct_to_pwm(bad),
            Err(AsusFanError::InvalidCurve(_))
        ));
    }
    for bad in [-1, 256, i32::MIN, i32::MAX] {
        assert!(matches!(
            pwm_to_pct(bad),
            Err(AsusFanError::InvalidCurve(_))
        ));
    }
}

#[test]
fn validate_curve_rejects_invalid_inputs() {
    let valid = vec![
        (30, 0),
        (45, 30),
        (55, 56),
        (62, 82),
        (70, 115),
        (78, 153),
        (85, 191),
        (92, 230),
    ];
    assert_eq!(validate_curve(&valid).unwrap(), valid);

    // Wrong length (too short / too long)
    assert!(matches!(
        validate_curve(&valid[..7]),
        Err(AsusFanError::InvalidCurve(_))
    ));
    let mut too_long = valid.clone();
    too_long.push((95, 255));
    assert!(matches!(
        validate_curve(&too_long),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Temp out of bounds (< 0, > 105)
    let mut neg_temp = valid.clone();
    neg_temp[0] = (-1, 0);
    assert!(matches!(
        validate_curve(&neg_temp),
        Err(AsusFanError::InvalidCurve(_))
    ));
    let mut hot_temp = valid.clone();
    hot_temp[7] = (106, 230);
    assert!(matches!(
        validate_curve(&hot_temp),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // PWM out of bounds (< 0, > 255)
    let mut neg_pwm = valid.clone();
    neg_pwm[0] = (30, -1);
    assert!(matches!(
        validate_curve(&neg_pwm),
        Err(AsusFanError::InvalidCurve(_))
    ));
    let mut high_pwm = valid.clone();
    high_pwm[7] = (92, 256);
    assert!(matches!(
        validate_curve(&high_pwm),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Non-monotonic temp
    let mut bad_temp = valid.clone();
    bad_temp[3] = (50, 82);
    assert!(matches!(
        validate_curve(&bad_temp),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Non-monotonic pwm
    let mut bad_pwm = valid.clone();
    bad_pwm[3] = (62, 50);
    assert!(matches!(
        validate_curve(&bad_pwm),
        Err(AsusFanError::InvalidCurve(_))
    ));
}

#[test]
fn interpolate_pwm_clamps_interpolates_and_breaks_ties() {
    let curve = vec![
        (30, 50),
        (50, 150),
        (50, 170),
        (70, 210),
        (75, 220),
        (80, 230),
        (85, 240),
        (90, 255),
    ];
    assert_eq!(interpolate_pwm(&curve, 20).unwrap(), 50);
    assert_eq!(interpolate_pwm(&curve, 30).unwrap(), 50);
    assert_eq!(interpolate_pwm(&curve, 40).unwrap(), 100);
    assert_eq!(interpolate_pwm(&curve, 50).unwrap(), 170);
    assert_eq!(interpolate_pwm(&curve, 95).unwrap(), 255);

    // Banker's rounding parity with Python round(): 50 + 0.5 * (51 - 50) = 50.5 -> 50 (even)
    // and 51 + 0.5 * (52 - 51) = 51.5 -> 52 (even).
    let tie_curve = vec![
        (30, 50),
        (32, 51),
        (34, 52),
        (40, 60),
        (50, 80),
        (60, 100),
        (70, 120),
        (80, 140),
    ];
    assert_eq!(interpolate_pwm(&tie_curve, 31).unwrap(), 50);
    assert_eq!(interpolate_pwm(&tie_curve, 33).unwrap(), 52);
}

#[test]
fn generate_custom_profiles_ga401iv_and_auto_lift() {
    let ga401iv_factory = BTreeMap::from([
        (
            "pwm1".to_string(),
            vec![
                (20, 28),
                (48, 40),
                (51, 48),
                (54, 58),
                (57, 71),
                (61, 102),
                (65, 119),
                (98, 135),
            ],
        ),
        (
            "pwm2".to_string(),
            vec![
                (20, 35),
                (48, 53),
                (51, 63),
                (54, 71),
                (57, 86),
                (61, 112),
                (65, 130),
                (98, 155),
            ],
        ),
    ]);

    let profiles = generate_custom_profiles(&ga401iv_factory).unwrap();
    assert_eq!(profiles.len(), 3);
    for ch in ["pwm1", "pwm2"] {
        let expected_quiet: Vec<(i32, i32)> = base_curve_for_channel("quiet", ch)
            .unwrap()
            .iter()
            .map(|&(t, pct)| (t, pct_to_pwm(pct).unwrap()))
            .collect();
        assert_eq!(profiles["quiet"][ch], expected_quiet);

        for &(t, pwm) in &profiles["balanced"][ch] {
            assert!(pwm > interpolate_pwm(&ga401iv_factory[ch], t).unwrap());
        }
        for &(t, pwm) in &profiles["performance"][ch] {
            assert!(pwm > interpolate_pwm(&ga401iv_factory[ch], t).unwrap());
            assert!(pwm >= interpolate_pwm(&profiles["balanced"][ch], t).unwrap());
        }
    }

    // Auto-lift safety floor when factory exceeds baseline
    let hot_factory = BTreeMap::from([
        (
            "pwm1".to_string(),
            vec![
                (20, 100),
                (45, 150),
                (52, 180),
                (58, 200),
                (64, 210),
                (70, 220),
                (78, 240),
                (95, 255),
            ],
        ),
        (
            "pwm2".to_string(),
            vec![
                (20, 100),
                (45, 150),
                (52, 180),
                (58, 200),
                (64, 210),
                (70, 220),
                (78, 240),
                (95, 255),
            ],
        ),
    ]);
    let lifted = generate_custom_profiles(&hot_factory).unwrap();
    for ch in ["pwm1", "pwm2"] {
        let bal = validate_curve(&lifted["balanced"][ch]).unwrap();
        let perf = validate_curve(&lifted["performance"][ch]).unwrap();
        for &(t, pwm) in &bal {
            assert!(pwm >= interpolate_pwm(&hot_factory[ch], t).unwrap());
        }
        for &(t, pwm) in &perf {
            assert!(pwm >= interpolate_pwm(&hot_factory[ch], t).unwrap());
            assert!(pwm >= interpolate_pwm(&bal, t).unwrap());
        }
    }
}

#[test]
fn generate_custom_profiles_fan_counts_and_empty_error() {
    let base_fac = vec![
        (20, 28),
        (48, 40),
        (51, 48),
        (54, 58),
        (57, 71),
        (61, 102),
        (65, 119),
        (98, 135),
    ];

    let one_fan =
        generate_custom_profiles(&BTreeMap::from([("pwm1".to_string(), base_fac.clone())]))
            .unwrap();
    for prof in CUSTOM_PROFILE_NAMES {
        assert_eq!(
            one_fan[prof].keys().cloned().collect::<Vec<_>>(),
            vec!["pwm1"]
        );
    }

    let three_fan = generate_custom_profiles(&BTreeMap::from([
        ("pwm1".to_string(), base_fac.clone()),
        ("pwm2".to_string(), base_fac.clone()),
        ("pwm3".to_string(), base_fac.clone()),
    ]))
    .unwrap();
    for prof in CUSTOM_PROFILE_NAMES {
        assert_eq!(
            three_fan[prof].keys().cloned().collect::<Vec<_>>(),
            vec!["pwm1", "pwm2", "pwm3"]
        );
        validate_curve(&three_fan[prof]["pwm3"]).unwrap();
    }

    let four_fan = generate_custom_profiles(&BTreeMap::from([
        ("pwm1".to_string(), base_fac.clone()),
        ("pwm2".to_string(), base_fac.clone()),
        ("pwm3".to_string(), base_fac.clone()),
        ("pwm4".to_string(), base_fac),
    ]))
    .unwrap();
    for prof in CUSTOM_PROFILE_NAMES {
        assert_eq!(four_fan[prof]["pwm4"], four_fan[prof]["pwm3"]);
    }

    assert!(matches!(
        generate_custom_profiles(&BTreeMap::new()),
        Err(AsusFanError::InvalidCurve(_))
    ));
}

#[test]
fn power_mode_normalization_and_labels() {
    for raw in [
        "power-saver",
        "Power Save",
        "powersave",
        "low-power",
        "quiet",
        "laptop-battery-powersave",
        "  POWER SAVE  ",
    ] {
        assert_eq!(
            normalize_power_mode(Some(raw)),
            "quiet",
            "failed for {raw:?}"
        );
    }

    for raw in ["balanced", "Balanced", "mystery-profile", "", "   "] {
        assert_eq!(
            normalize_power_mode(Some(raw)),
            "balanced",
            "failed for {raw:?}"
        );
    }
    assert_eq!(normalize_power_mode(None), "balanced");

    for raw in [
        "performance",
        "Performance",
        "turbo",
        "overboost",
        "throughput-performance",
    ] {
        assert_eq!(
            normalize_power_mode(Some(raw)),
            "performance",
            "failed for {raw:?}"
        );
    }

    assert_eq!(display_power_mode_label("quiet"), "Power Save (quiet)");
    assert_eq!(display_power_mode_label("balanced"), "Balanced");
    assert_eq!(display_power_mode_label("performance"), "Performance");
}

#[test]
fn read_system_power_mode_precedence_and_read_only() {
    let tmp = TempDir::new().unwrap();
    let sysfs_file = tmp.path().join("profile");
    fs::write(&sysfs_file, "power-saver\n").unwrap();
    let before_meta = fs::metadata(&sysfs_file).unwrap().modified().unwrap();

    let sysfs_slice = std::slice::from_ref(&sysfs_file);
    // Sysfs candidate file
    let (mode, src) = read_system_power_mode(&HashMap::new(), Some(sysfs_slice));
    assert_eq!(mode, "quiet");
    assert_eq!(src, sysfs_file.display().to_string());
    assert_eq!(fs::read_to_string(&sysfs_file).unwrap(), "power-saver\n");
    assert_eq!(
        fs::metadata(&sysfs_file).unwrap().modified().unwrap(),
        before_meta
    );

    // ASUS_FAN_PLATFORM_PROFILE_FILE takes precedence over sysfs candidate list
    let override_file = tmp.path().join("override_profile");
    fs::write(&override_file, "turbo\n").unwrap();
    let env_file = HashMap::from([(
        "ASUS_FAN_PLATFORM_PROFILE_FILE".to_string(),
        override_file.display().to_string(),
    )]);
    let (mode_file, src_file) = read_system_power_mode(&env_file, Some(sysfs_slice));
    assert_eq!(mode_file, "performance");
    assert_eq!(src_file, override_file.display().to_string());

    // ASUS_FAN_POWER_MODE takes highest precedence
    let mut env_both = env_file;
    env_both.insert("ASUS_FAN_POWER_MODE".to_string(), "balanced".to_string());
    let (mode_env, src_env) = read_system_power_mode(&env_both, Some(sysfs_slice));
    assert_eq!(mode_env, "balanced");
    assert_eq!(src_env, "env:ASUS_FAN_POWER_MODE");
}

#[test]
fn resolve_target_profile_matrix_and_invalid_mode() {
    assert_eq!(
        USER_MODES,
        ["factory", "auto", "quiet", "balanced", "performance"]
    );
    assert_eq!(SYSTEM_POWER_MODES, ["quiet", "balanced", "performance"]);

    for sys_mode in SYSTEM_POWER_MODES {
        assert_eq!(
            resolve_target_profile("factory", sys_mode).unwrap(),
            "factory"
        );
        assert_eq!(resolve_target_profile("auto", sys_mode).unwrap(), sys_mode);
        assert_eq!(resolve_target_profile("quiet", sys_mode).unwrap(), "quiet");
        assert_eq!(
            resolve_target_profile("balanced", sys_mode).unwrap(),
            "balanced"
        );
        assert_eq!(
            resolve_target_profile("performance", sys_mode).unwrap(),
            "performance"
        );
    }

    assert_eq!(
        resolve_target_profile("auto", "Power Save").unwrap(),
        "quiet"
    );
    assert!(matches!(
        resolve_target_profile("turbo", "balanced"),
        Err(AsusFanError::InvalidMode(_))
    ));
}
