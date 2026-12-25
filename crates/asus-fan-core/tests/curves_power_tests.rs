use std::collections::{BTreeMap, HashMap};
use std::fs;

use asus_fan_core::curves::{
    base_curve_for_channel, generate_custom_profiles, interpolate_pwm, min_allowed_pct_for_pwm,
    parse_and_validate_profile_import, pct_to_pwm, pwm_to_pct, serialize_profile_export,
    validate_curve, validate_curve_above_factory, ChannelCurves, ExportedProfile,
    ALL_CUSTOM_PROFILE_NAMES, BUILTIN_CUSTOM_PROFILES, EDITABLE_PROFILE_NAMES, EXPORT_FORMAT_ID,
    EXPORT_FORMAT_VERSION, MAX_IMPORT_FILE_BYTES, PROFILE_NAMES,
};
use asus_fan_core::error::AsusFanError;
use asus_fan_core::power_mode::{
    display_power_mode_label, normalize_power_mode, read_system_power_mode, resolve_target_profile,
    MANUAL_PROFILE_NAMES, SYSTEM_POWER_MODES, USER_MODES,
};
use tempfile::TempDir;

#[test]
fn profile_constants_and_base_tables_match_spec() {
    assert_eq!(
        PROFILE_NAMES,
        [
            "factory",
            "quiet",
            "balanced",
            "performance",
            "user1",
            "user2",
        ]
    );
    assert_eq!(
        BUILTIN_CUSTOM_PROFILES,
        ["quiet", "balanced", "performance"]
    );
    assert_eq!(EDITABLE_PROFILE_NAMES, ["user1", "user2"]);
    assert_eq!(
        ALL_CUSTOM_PROFILE_NAMES,
        ["quiet", "balanced", "performance", "user1", "user2"]
    );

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

    // Duplicate temperature at index 0 returns the highest PWM at that exact temp.
    let dup_start = vec![
        (30, 50),
        (30, 120),
        (45, 140),
        (55, 160),
        (65, 180),
        (75, 200),
        (85, 230),
        (95, 255),
    ];
    assert_eq!(interpolate_pwm(&dup_start, 20).unwrap(), 50);
    assert_eq!(interpolate_pwm(&dup_start, 30).unwrap(), 120);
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
    assert_eq!(profiles.len(), 5);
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
    for prof in ALL_CUSTOM_PROFILE_NAMES {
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
    for prof in ALL_CUSTOM_PROFILE_NAMES {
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
    for prof in ALL_CUSTOM_PROFILE_NAMES {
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
        [
            "factory",
            "auto",
            "quiet",
            "balanced",
            "performance",
            "user1",
            "user2",
        ]
    );
    assert_eq!(
        MANUAL_PROFILE_NAMES,
        ["quiet", "balanced", "performance", "user1", "user2"]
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

#[test]
fn generate_custom_profiles_seeds_user1_and_user2() {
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
    let fixtures = [
        BTreeMap::from([("pwm1".to_string(), base_fac.clone())]),
        BTreeMap::from([
            ("pwm1".to_string(), base_fac.clone()),
            ("pwm2".to_string(), base_fac.clone()),
        ]),
        BTreeMap::from([
            ("pwm1".to_string(), base_fac.clone()),
            ("pwm2".to_string(), base_fac.clone()),
            ("pwm3".to_string(), base_fac),
        ]),
    ];

    for fixture in fixtures {
        let profiles = generate_custom_profiles(&fixture).unwrap();
        assert_eq!(profiles["user1"], profiles["balanced"]);
        assert_eq!(profiles["user2"], profiles["performance"]);
    }
}

#[test]
fn validate_curve_above_factory_enforces_strict_floor() {
    let factory = vec![
        (30, 50),
        (40, 70),
        (50, 100),
        (60, 130),
        (70, 160),
        (80, 195),
        (85, 220),
        (95, 255),
    ];

    // Exact factory curve succeeds.
    assert_eq!(
        validate_curve_above_factory(&factory, &factory).unwrap(),
        factory
    );

    // 1 PWM below factory at any point returns InvalidCurve mentioning point index and floor.
    for idx in 0..factory.len() {
        let mut candidate = factory.clone();
        let floor = candidate[idx].1;
        candidate[idx].1 = floor - 1;
        let err = validate_curve_above_factory(&candidate, &factory).unwrap_err();
        match err {
            AsusFanError::InvalidCurve(msg) => {
                assert!(
                    msg.contains(&format!("#{}", idx + 1)),
                    "missing point index #{} in {msg:?}",
                    idx + 1
                );
                assert!(
                    msg.contains(&floor.to_string()),
                    "missing floor {floor} in {msg:?}"
                );
            }
            other => panic!("expected InvalidCurve, got {other:?}"),
        }
    }

    // Non-monotonic candidate fails.
    let mut non_mono = factory.clone();
    non_mono[4].1 = non_mono[3].1 - 1;
    assert!(matches!(
        validate_curve_above_factory(&non_mono, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Duplicate-temp factory curve uses highest PWM at that exact temp.
    let dup_factory = vec![
        (30, 50),
        (50, 120),
        (50, 160),
        (60, 180),
        (70, 200),
        (80, 220),
        (85, 240),
        (95, 255),
    ];
    let mut dup_below = vec![
        (30, 50),
        (50, 159),
        (55, 175),
        (60, 180),
        (70, 200),
        (80, 220),
        (85, 240),
        (95, 255),
    ];
    let err = validate_curve_above_factory(&dup_below, &dup_factory).unwrap_err();
    match err {
        AsusFanError::InvalidCurve(msg) => {
            assert!(msg.contains("#2"), "missing point index #2 in {msg:?}");
            assert!(msg.contains("160"), "missing floor 160 in {msg:?}");
        }
        other => panic!("expected InvalidCurve, got {other:?}"),
    }
    dup_below[1].1 = 160;
    assert!(validate_curve_above_factory(&dup_below, &dup_factory).is_ok());

    // Duplicate-temp factory curve at index 0 also uses highest PWM at that exact temp.
    let dup_start_factory = vec![
        (30, 50),
        (30, 120),
        (45, 140),
        (60, 180),
        (70, 200),
        (80, 220),
        (85, 240),
        (95, 255),
    ];
    let mut dup_start_below = vec![
        (30, 80),
        (40, 135),
        (45, 140),
        (60, 180),
        (70, 200),
        (80, 220),
        (85, 240),
        (95, 255),
    ];
    let err = validate_curve_above_factory(&dup_start_below, &dup_start_factory).unwrap_err();
    match err {
        AsusFanError::InvalidCurve(msg) => {
            assert!(msg.contains("#1"), "missing point index #1 in {msg:?}");
            assert!(msg.contains("120"), "missing floor 120 in {msg:?}");
        }
        other => panic!("expected InvalidCurve, got {other:?}"),
    }
    dup_start_below[0].1 = 120;
    assert!(validate_curve_above_factory(&dup_start_below, &dup_start_factory).is_ok());
}

#[test]
fn min_allowed_pct_for_pwm_avoids_rounding_drop() {
    for floor in 0..=255 {
        let min_pct = min_allowed_pct_for_pwm(floor);
        assert!(
            (0..=100).contains(&min_pct),
            "min_pct out of range for floor {floor}: {min_pct}"
        );
        assert!(
            pct_to_pwm(min_pct).unwrap() >= floor,
            "pct_to_pwm({min_pct}) < {floor}"
        );
        if min_pct > 0 {
            assert!(
                pct_to_pwm(min_pct - 1).unwrap() < floor,
                "min_pct {min_pct} not minimal for floor {floor}"
            );
        }
    }

    assert_eq!(min_allowed_pct_for_pwm(195), 77);
    assert_eq!(min_allowed_pct_for_pwm(210), 83);
}

#[test]
fn resolve_target_profile_supports_user1_and_user2() {
    for sys_mode in SYSTEM_POWER_MODES {
        assert_eq!(resolve_target_profile("user1", sys_mode).unwrap(), "user1");
        assert_eq!(resolve_target_profile("user2", sys_mode).unwrap(), "user2");
    }
}

fn sample_factory_curves(fan_count: usize) -> (Vec<String>, ChannelCurves) {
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
    let mut channels = Vec::with_capacity(fan_count);
    let mut factory = BTreeMap::new();
    for idx in 1..=fan_count {
        let ch = format!("pwm{idx}");
        channels.push(ch.clone());
        factory.insert(ch, base_fac.clone());
    }
    (channels, factory)
}

#[test]
fn export_import_round_trip_for_1_2_3_fans() {
    assert_eq!(EXPORT_FORMAT_ID, "asus-fan-setting-profile");
    assert_eq!(EXPORT_FORMAT_VERSION, 1);
    assert_eq!(MAX_IMPORT_FILE_BYTES, 65_536);

    for fan_count in [1usize, 2, 3] {
        let (channels, factory) = sample_factory_curves(fan_count);
        let generated = generate_custom_profiles(&factory).unwrap();
        let balanced = &generated["balanced"];

        let bytes = serialize_profile_export("user1", &channels, balanced).unwrap();
        let raw_json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(raw_json["format"], EXPORT_FORMAT_ID);
        assert_eq!(raw_json["version"], 1);
        assert_eq!(raw_json["name"], "user1");

        let imported = parse_and_validate_profile_import(&bytes, &channels, &factory).unwrap();
        assert_eq!(
            imported,
            ExportedProfile {
                format: EXPORT_FORMAT_ID.to_string(),
                version: EXPORT_FORMAT_VERSION,
                name: "user1".to_string(),
                channels: channels.clone(),
                curves: balanced.clone(),
            }
        );
    }

    // Reordered `profile.channels` in JSON is normalized to `expected_channels` order.
    let (channels, factory) = sample_factory_curves(2);
    let generated = generate_custom_profiles(&factory).unwrap();
    let balanced = &generated["balanced"];
    let reversed_profile = ExportedProfile {
        format: EXPORT_FORMAT_ID.to_string(),
        version: EXPORT_FORMAT_VERSION,
        name: "user2".to_string(),
        channels: vec!["pwm2".to_string(), "pwm1".to_string()],
        curves: balanced.clone(),
    };
    let bytes = serde_json::to_vec_pretty(&reversed_profile).unwrap();
    let imported = parse_and_validate_profile_import(&bytes, &channels, &factory).unwrap();
    assert_eq!(imported.channels, vec!["pwm1", "pwm2"]);
    assert_eq!(imported.curves, *balanced);
}

#[test]
fn import_rejects_oversized_wrong_format_version_channels_and_invalid_curves() {
    let (channels, factory) = sample_factory_curves(2);
    let generated = generate_custom_profiles(&factory).unwrap();
    let valid_curves = generated["balanced"].clone();

    let valid_profile = ExportedProfile {
        format: EXPORT_FORMAT_ID.to_string(),
        version: EXPORT_FORMAT_VERSION,
        name: "user1".to_string(),
        channels: channels.clone(),
        curves: valid_curves.clone(),
    };

    // Oversized payload (> MAX_IMPORT_FILE_BYTES)
    let oversized = vec![b' '; MAX_IMPORT_FILE_BYTES + 1];
    assert!(matches!(
        parse_and_validate_profile_import(&oversized, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Invalid JSON bytes
    assert!(matches!(
        parse_and_validate_profile_import(b"{not valid json", &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Wrong format string
    let mut wrong_format = valid_profile.clone();
    wrong_format.format = "other-app-profile".to_string();
    let bytes = serde_json::to_vec(&wrong_format).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Wrong version
    let mut wrong_version = valid_profile.clone();
    wrong_version.version = 2;
    let bytes = serde_json::to_vec(&wrong_version).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Missing channel (only pwm1 when expecting pwm1, pwm2)
    let mut missing_channel = valid_profile.clone();
    missing_channel.channels = vec!["pwm1".to_string()];
    missing_channel.curves.remove("pwm2");
    let bytes = serde_json::to_vec(&missing_channel).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Extra channel (pwm3 when expecting pwm1, pwm2)
    let mut extra_channel = valid_profile.clone();
    extra_channel.channels.push("pwm3".to_string());
    extra_channel
        .curves
        .insert("pwm3".to_string(), valid_curves["pwm1"].clone());
    let bytes = serde_json::to_vec(&extra_channel).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // profile.channels mismatching profile.curves.keys()
    let mut mismatched_keys = valid_profile.clone();
    mismatched_keys.curves.remove("pwm2");
    let bytes = serde_json::to_vec(&mismatched_keys).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(msg)) if msg.contains("curves contain")
    ));

    // Duplicate channel in profile.channels
    let mut dup_channels = valid_profile.clone();
    dup_channels.channels = vec!["pwm1".to_string(), "pwm1".to_string()];
    let bytes = serde_json::to_vec(&dup_channels).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Non-monotonic temperature
    let mut non_mono_temp = valid_profile.clone();
    non_mono_temp.curves.get_mut("pwm1").unwrap()[3].0 = non_mono_temp.curves["pwm1"][2].0 - 1;
    let bytes = serde_json::to_vec(&non_mono_temp).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Non-monotonic PWM
    let mut non_mono_pwm = valid_profile.clone();
    non_mono_pwm.curves.get_mut("pwm2").unwrap()[3].1 = non_mono_pwm.curves["pwm2"][2].1 - 1;
    let bytes = serde_json::to_vec(&non_mono_pwm).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Single point 1 PWM below interpolated factory floor
    let mut below_factory = valid_profile;
    let pt_temp = below_factory.curves["pwm1"][0].0;
    let floor = interpolate_pwm(&factory["pwm1"], pt_temp).unwrap();
    below_factory.curves.get_mut("pwm1").unwrap()[0].1 = floor - 1;
    let bytes = serde_json::to_vec(&below_factory).unwrap();
    assert!(matches!(
        parse_and_validate_profile_import(&bytes, &channels, &factory),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Export validation errors
    assert!(matches!(
        serialize_profile_export("user1", &[], &valid_curves),
        Err(AsusFanError::InvalidCurve(_))
    ));
    assert!(matches!(
        serialize_profile_export(
            "user1",
            &["pwm1".to_string(), "pwm3".to_string()],
            &valid_curves
        ),
        Err(AsusFanError::InvalidCurve(_))
    ));
}
