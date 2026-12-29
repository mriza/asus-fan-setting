use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use asus_fan_core::battery::{
    apply_charge_limit, read_charge_status, BatteryChargeStatus, MAX_BATTERY_CHARGE_LIMIT,
    MIN_BATTERY_CHARGE_LIMIT,
};
use asus_fan_core::state::StateStore;
use tempfile::TempDir;

fn write_threshold(root: &Path, battery: &str, value: &str) -> PathBuf {
    let path = root.join(battery).join("charge_control_end_threshold");
    fs::create_dir_all(path.parent().expect("threshold parent")).expect("create battery dir");
    fs::write(&path, value).expect("write threshold");
    path
}

#[test]
fn read_charge_status_discovers_supported_batteries_without_assuming_bat0() {
    let tmp = TempDir::new().expect("tempdir");
    write_threshold(tmp.path(), "BATX", "80\n");
    fs::create_dir_all(tmp.path().join("AC")).expect("create AC dir");

    let status = read_charge_status(tmp.path()).expect("read status");

    assert_eq!(
        status,
        BatteryChargeStatus {
            supported_batteries: 1,
            current_threshold: Some(80),
            saved_threshold: None,
        }
    );
}

#[test]
fn read_charge_status_reports_no_supported_batteries_for_empty_or_missing_root() {
    let tmp = TempDir::new().expect("tempdir");

    assert_eq!(
        read_charge_status(tmp.path()).expect("empty root is unsupported"),
        BatteryChargeStatus {
            supported_batteries: 0,
            current_threshold: None,
            saved_threshold: None,
        }
    );
    assert_eq!(
        read_charge_status(&tmp.path().join("missing")).expect("missing root is unsupported"),
        BatteryChargeStatus {
            supported_batteries: 0,
            current_threshold: None,
            saved_threshold: None,
        }
    );
}

#[test]
fn read_charge_status_does_not_report_a_single_value_for_mixed_batteries() {
    let tmp = TempDir::new().expect("tempdir");
    write_threshold(tmp.path(), "BAT0", "80\n");
    write_threshold(tmp.path(), "BAT1", "60\n");

    let status = read_charge_status(tmp.path()).expect("read mixed status");

    assert_eq!(status.supported_batteries, 2);
    assert_eq!(status.current_threshold, None);
}

#[test]
fn apply_charge_limit_writes_and_verifies_each_supported_battery() {
    let tmp = TempDir::new().expect("tempdir");
    write_threshold(tmp.path(), "BAT0", "100\n");
    write_threshold(tmp.path(), "BAT1", "100\n");

    let status = apply_charge_limit(tmp.path(), 80).expect("apply limit");

    assert_eq!(status.supported_batteries, 2);
    assert_eq!(status.current_threshold, Some(80));
    assert_eq!(
        fs::read_to_string(tmp.path().join("BAT0/charge_control_end_threshold")).unwrap(),
        "80\n"
    );
    assert_eq!(
        fs::read_to_string(tmp.path().join("BAT1/charge_control_end_threshold")).unwrap(),
        "80\n"
    );
}

#[test]
fn apply_charge_limit_rejects_out_of_range_values_without_mutating_sysfs() {
    let tmp = TempDir::new().expect("tempdir");
    let threshold = write_threshold(tmp.path(), "BAT0", "100\n");

    assert!(apply_charge_limit(tmp.path(), MIN_BATTERY_CHARGE_LIMIT - 1).is_err());
    assert!(apply_charge_limit(tmp.path(), MAX_BATTERY_CHARGE_LIMIT + 1).is_err());
    assert_eq!(fs::read_to_string(threshold).unwrap(), "100\n");
}

#[test]
fn apply_charge_limit_fails_when_any_supported_battery_cannot_be_written() {
    let tmp = TempDir::new().expect("tempdir");
    write_threshold(tmp.path(), "BAT0", "100\n");
    let failing = tmp.path().join("BAT1/charge_control_end_threshold");
    fs::create_dir_all(failing.parent().unwrap()).expect("create second battery");
    symlink("/proc/version", &failing).expect("create failing sysfs attribute");

    assert!(apply_charge_limit(tmp.path(), 80).is_err());
}

#[test]
fn state_store_persists_only_valid_battery_charge_limits() {
    let tmp = TempDir::new().expect("tempdir");
    let store = StateStore::new(tmp.path());

    assert_eq!(store.load_battery_charge_limit().unwrap(), None);
    store
        .save_battery_charge_limit(MIN_BATTERY_CHARGE_LIMIT)
        .expect("save minimum");
    assert_eq!(store.load_battery_charge_limit().unwrap(), Some(40));
    store
        .save_battery_charge_limit(MAX_BATTERY_CHARGE_LIMIT)
        .expect("save maximum");
    assert_eq!(store.load_battery_charge_limit().unwrap(), Some(100));
    assert!(store
        .save_battery_charge_limit(MIN_BATTERY_CHARGE_LIMIT - 1)
        .is_err());
    assert!(store
        .save_battery_charge_limit(MAX_BATTERY_CHARGE_LIMIT + 1)
        .is_err());
    assert_eq!(store.load_battery_charge_limit().unwrap(), Some(100));
}

#[test]
fn state_store_rejects_corrupt_or_out_of_range_battery_charge_limit_state() {
    let tmp = TempDir::new().expect("tempdir");
    let store = StateStore::new(tmp.path());
    fs::write(store.battery_charge_limit_file(), "not-a-number\n").unwrap();
    assert!(store.load_battery_charge_limit().is_err());

    fs::write(store.battery_charge_limit_file(), "101\n").unwrap();
    assert!(store.load_battery_charge_limit().is_err());
}
