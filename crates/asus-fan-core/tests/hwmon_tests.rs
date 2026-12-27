use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use asus_fan_core::error::AsusFanError;
use asus_fan_core::hwmon::{
    detect_channels, discover_hwmon, fan_rpm_from_sensors, read_channel_curve, read_enable,
    read_fan_rpm, read_fan_sensors, read_text_safe, reset_channel_to_factory_buffer,
    sort_channel_names, sorted_hwmon_dirs, write_channel_curve, FanSensor, POINT_COUNT,
};
use tempfile::TempDir;

fn make_fake_curve_hwmon(path: &Path, channels: &[&str], temp_scale: i32, enable: i32) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join("name"), "asus_custom_fan_curve\n").unwrap();
    let temps = [20, 48, 51, 54, 57, 61, 65, 98];
    let pwms = [28, 40, 48, 58, 71, 102, 119, 135];
    for ch in channels {
        for i in 1..=POINT_COUNT {
            fs::write(
                path.join(format!("{ch}_auto_point{i}_temp")),
                format!("{}\n", temps[i - 1] * temp_scale),
            )
            .unwrap();
            fs::write(
                path.join(format!("{ch}_auto_point{i}_pwm")),
                format!("{}\n", pwms[i - 1]),
            )
            .unwrap();
        }
        fs::write(path.join(format!("{ch}_enable")), format!("{enable}\n")).unwrap();
    }
}

#[test]
fn discover_single_fan_zenbook() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let hw_rpm = root.join("hwmon5");
    fs::create_dir_all(&hw_rpm).unwrap();
    fs::write(hw_rpm.join("name"), "asus\n").unwrap();
    fs::write(hw_rpm.join("fan1_label"), "cpu_fan\n").unwrap();
    fs::write(hw_rpm.join("fan1_input"), "2100\n").unwrap();

    let hw_curve = root.join("hwmon6");
    make_fake_curve_hwmon(&hw_curve, &["pwm1"], 1, 2);

    let dev = discover_hwmon(root, &HashMap::new()).unwrap();
    assert_eq!(dev.curve_dir, hw_curve);
    assert_eq!(dev.rpm_dir.as_deref(), Some(hw_rpm.as_path()));
    assert_eq!(dev.temp_scale, 1);
    assert_eq!(dev.channels, vec!["pwm1"]);

    let rpm = read_fan_rpm(&dev);
    assert_eq!(
        rpm,
        BTreeMap::from([("cpu".to_string(), Some(2100)), ("gpu".to_string(), None),])
    );

    assert!(read_enable(&dev, "pwm2").is_err());
}

#[test]
fn discover_two_fan_millidegree_scale() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let hw_c = root.join("hwmon1");
    make_fake_curve_hwmon(&hw_c, &["pwm1", "pwm2"], 1, 2);

    let hw_mc_root = root.join("mc_root");
    let hw_mc = hw_mc_root.join("hwmon2");
    make_fake_curve_hwmon(&hw_mc, &["pwm1", "pwm2"], 1000, 2);

    let dev_c = discover_hwmon(root, &HashMap::new()).unwrap();
    assert_eq!(dev_c.temp_scale, 1);
    assert_eq!(dev_c.channels, vec!["pwm1", "pwm2"]);

    let dev_mc = discover_hwmon(&hw_mc_root, &HashMap::new()).unwrap();
    assert_eq!(dev_mc.temp_scale, 1000);
    assert_eq!(dev_mc.channels, vec!["pwm1", "pwm2"]);

    let target = vec![
        (30, 51),
        (45, 71),
        (52, 97),
        (58, 128),
        (64, 166),
        (70, 199),
        (78, 230),
        (85, 255),
    ];
    write_channel_curve(&dev_c, "pwm1", &target, 1, false).unwrap();
    write_channel_curve(&dev_mc, "pwm1", &target, 1, false).unwrap();

    assert_eq!(
        read_text_safe(&hw_c.join("pwm1_auto_point2_temp")).as_deref(),
        Some("45")
    );
    assert_eq!(
        read_text_safe(&hw_mc.join("pwm1_auto_point2_temp")).as_deref(),
        Some("45000")
    );
    assert_eq!(read_channel_curve(&dev_c, "pwm1").unwrap(), target);
    assert_eq!(read_channel_curve(&dev_mc, "pwm1").unwrap(), target);
    assert_eq!(read_enable(&dev_c, "pwm1").unwrap(), 1);
    assert_eq!(read_enable(&dev_mc, "pwm1").unwrap(), 1);
}

#[test]
fn discover_three_fan_model_and_rpm_labels() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    // Ensure numerical ordering (hwmon2 before hwmon10).
    let hw10 = root.join("hwmon10");
    make_fake_curve_hwmon(&hw10, &["pwm1"], 1, 2);

    let hw_rpm = root.join("hwmon7");
    fs::create_dir_all(&hw_rpm).unwrap();
    fs::write(hw_rpm.join("name"), "asus\n").unwrap();
    for (idx, (label, rpm)) in [("cpu_fan", 2600), ("gpu_fan", 2900), ("mid_fan", 1800)]
        .into_iter()
        .enumerate()
    {
        let n = idx + 1;
        fs::write(hw_rpm.join(format!("fan{n}_label")), format!("{label}\n")).unwrap();
        fs::write(hw_rpm.join(format!("fan{n}_input")), format!("{rpm}\n")).unwrap();
    }

    let hw_curve = root.join("hwmon2");
    make_fake_curve_hwmon(&hw_curve, &["pwm1", "pwm2", "pwm3"], 1, 2);

    let dirs = sorted_hwmon_dirs(root);
    let names: Vec<_> = dirs
        .iter()
        .map(|p| p.file_name().unwrap().to_str().unwrap())
        .collect();
    assert_eq!(names, vec!["hwmon2", "hwmon7", "hwmon10"]);

    let dev = discover_hwmon(root, &HashMap::new()).unwrap();
    assert_eq!(dev.curve_dir, hw_curve);
    assert_eq!(dev.channels, vec!["pwm1", "pwm2", "pwm3"]);
    assert_eq!(
        read_fan_rpm(&dev),
        BTreeMap::from([
            ("cpu".to_string(), Some(2600)),
            ("gpu".to_string(), Some(2900)),
            ("mid".to_string(), Some(1800)),
        ])
    );

    let sensors = read_fan_sensors(&dev);
    assert_eq!(
        sensors,
        vec![
            FanSensor {
                index: 1,
                channel: "pwm1".to_string(),
                label: "cpu_fan".to_string(),
                rpm: Some(2600),
            },
            FanSensor {
                index: 2,
                channel: "pwm2".to_string(),
                label: "gpu_fan".to_string(),
                rpm: Some(2900),
            },
            FanSensor {
                index: 3,
                channel: "pwm3".to_string(),
                label: "mid_fan".to_string(),
                rpm: Some(1800),
            },
        ]
    );
}

#[test]
fn discover_missing_returns_hwmon_not_found() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let hw_rpm = root.join("hwmon7");
    fs::create_dir_all(&hw_rpm).unwrap();
    fs::write(hw_rpm.join("name"), "asus\n").unwrap();

    let err = discover_hwmon(root, &HashMap::new()).unwrap_err();
    assert!(matches!(err, AsusFanError::HwmonNotFound(_)));
}

#[test]
fn discover_uses_override_env_dir() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let custom_curve = tmp.path().join("custom_curve");
    make_fake_curve_hwmon(&custom_curve, &["pwm1", "pwm2"], 1000, 2);

    let custom_rpm = tmp.path().join("custom_rpm");
    fs::create_dir_all(&custom_rpm).unwrap();
    fs::write(custom_rpm.join("name"), "asus\n").unwrap();
    fs::write(custom_rpm.join("fan1_input"), "3100\n").unwrap();

    let env = HashMap::from([
        (
            "ASUS_FAN_HWMON_DIR".to_string(),
            custom_curve.to_string_lossy().into_owned(),
        ),
        (
            "ASUS_FAN_RPM_HWMON_DIR".to_string(),
            custom_rpm.to_string_lossy().into_owned(),
        ),
    ]);

    let dev = discover_hwmon(root, &env).unwrap();
    assert_eq!(dev.curve_dir, custom_curve);
    assert_eq!(dev.rpm_dir.as_deref(), Some(custom_rpm.as_path()));
    assert_eq!(dev.temp_scale, 1000);
    assert_eq!(
        read_fan_rpm(&dev),
        BTreeMap::from([("cpu".to_string(), Some(3100)), ("gpu".to_string(), None),])
    );

    let bad_env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        tmp.path().join("missing").to_string_lossy().into_owned(),
    )]);
    let err = discover_hwmon(root, &bad_env).unwrap_err();
    assert!(matches!(err, AsusFanError::HwmonNotFound(_)));
}

#[test]
fn write_channel_curve_writes_all_16_points_before_enable() {
    let tmp = TempDir::new().unwrap();
    let hw = tmp.path().join("hwmon8");
    make_fake_curve_hwmon(&hw, &["pwm1", "pwm2"], 1, 2);

    let env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        hw.to_string_lossy().into_owned(),
    )]);
    let dev = discover_hwmon(tmp.path(), &env).unwrap();
    let before_curve = read_channel_curve(&dev, "pwm1").unwrap();
    let before_enable = read_enable(&dev, "pwm1").unwrap();

    let target = vec![
        (30, 51),
        (45, 71),
        (52, 97),
        (58, 128),
        (64, 166),
        (70, 199),
        (78, 230),
        (85, 255),
    ];

    // dry_run leaves curve and pwm1_enable unchanged.
    write_channel_curve(&dev, "pwm1", &target, 1, true).unwrap();
    assert_eq!(read_channel_curve(&dev, "pwm1").unwrap(), before_curve);
    assert_eq!(read_enable(&dev, "pwm1").unwrap(), before_enable);

    // Reject enable not in {1, 2}.
    assert!(matches!(
        write_channel_curve(&dev, "pwm1", &target, 3, false),
        Err(AsusFanError::InvalidCurve(_))
    ));
    assert!(matches!(
        write_channel_curve(&dev, "pwm1", &target, 0, false),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Reject points.len() != 8.
    assert!(matches!(
        write_channel_curve(&dev, "pwm1", &target[..7], 1, false),
        Err(AsusFanError::InvalidCurve(_))
    ));

    // Verify all 16 points are written strictly before pwm1_enable by making pwm1_enable read-only.
    let enable_path = hw.join("pwm1_enable");
    let mut perms = fs::metadata(&enable_path).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&enable_path, perms).unwrap();

    let write_res = write_channel_curve(&dev, "pwm1", &target, 1, false);
    // Restore permissions so TempDir cleans up cleanly.
    fs::set_permissions(&enable_path, fs::Permissions::from_mode(0o644)).unwrap();

    assert!(write_res.is_err());
    // All 16 point files must already reflect the new target curve.
    assert_eq!(read_channel_curve(&dev, "pwm1").unwrap(), target);
    // And pwm1_enable remained untouched.
    assert_eq!(read_enable(&dev, "pwm1").unwrap(), 2);

    // Sanity check helper APIs as well.
    assert_eq!(detect_channels(&hw), vec!["pwm1", "pwm2"]);
    assert_eq!(
        sort_channel_names(&["pwm10".into(), "pwm2".into(), "pwm1".into()]).unwrap(),
        vec!["pwm1", "pwm2", "pwm10"]
    );
    assert!(sort_channel_names(&["invalid".into()]).is_err());
}

#[test]
fn reset_channel_to_factory_buffer_writes_3() {
    let tmp = TempDir::new().unwrap();
    let hw = tmp.path().join("hwmon8");
    make_fake_curve_hwmon(&hw, &["pwm1", "pwm2"], 1, 1);

    let env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        hw.to_string_lossy().into_owned(),
    )]);
    let dev = discover_hwmon(tmp.path(), &env).unwrap();

    // dry_run does not write.
    reset_channel_to_factory_buffer(&dev, "pwm1", true).unwrap();
    assert_eq!(read_enable(&dev, "pwm1").unwrap(), 1);

    // Real reset writes 3.
    reset_channel_to_factory_buffer(&dev, "pwm1", false).unwrap();
    assert_eq!(read_enable(&dev, "pwm1").unwrap(), 3);

    // Write errors wrap as FactoryResetRefused.
    let pwm2_enable = hw.join("pwm2_enable");
    let mut perms = fs::metadata(&pwm2_enable).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&pwm2_enable, perms).unwrap();

    let res = reset_channel_to_factory_buffer(&dev, "pwm2", false);
    fs::set_permissions(&pwm2_enable, fs::Permissions::from_mode(0o644)).unwrap();

    assert!(matches!(res, Err(AsusFanError::FactoryResetRefused(_))));
}

#[test]
fn fan_rpm_from_sensors_maps_labels_and_channels_without_rescan() {
    let sensors = vec![
        FanSensor {
            index: 1,
            channel: "pwm1".to_string(),
            label: "cpu_fan".to_string(),
            rpm: Some(2400),
        },
        FanSensor {
            index: 3,
            channel: "pwm3".to_string(),
            label: "mid_fan".to_string(),
            rpm: Some(1500),
        },
        FanSensor {
            index: 4,
            channel: "pwm4".to_string(),
            label: "aux_fan".to_string(),
            rpm: None,
        },
    ];
    let mapped = fan_rpm_from_sensors(&sensors);
    assert_eq!(
        mapped,
        BTreeMap::from([
            ("cpu".to_string(), Some(2400)),
            ("gpu".to_string(), None),
            ("mid".to_string(), Some(1500)),
            ("fan4".to_string(), None),
        ])
    );
}
