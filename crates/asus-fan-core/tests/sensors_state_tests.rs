use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use asus_fan_core::error::AsusFanError;
use asus_fan_core::sensors::{
    detect_nvidia_gpu_runtime_status, read_cpu_and_igpu_temps, read_cpu_temp_c, read_dgpu_temp_c,
    read_igpu_temp_c, read_temperatures, Temperatures,
};
use asus_fan_core::state::{StateStore, DEFAULT_STATE_DIR};
use tempfile::TempDir;

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

fn sample_curve(base_temp: i32, base_pwm: i32) -> Vec<(i32, i32)> {
    (0..8)
        .map(|i| (base_temp + i * 7, (base_pwm + i * 25).min(255)))
        .collect()
}

#[test]
fn sensors_cpu_priority_and_igpu_edge() {
    let tmp = TempDir::new().unwrap();
    let hwmon = tmp.path().join("hwmon");

    // acpitz (lowest priority)
    let h0 = hwmon.join("hwmon0");
    write_file(&h0.join("name"), "acpitz\n");
    write_file(&h0.join("temp1_input"), "51000\n");

    // coretemp (medium priority) with Package id 0 at temp2
    let h1 = hwmon.join("hwmon1");
    write_file(&h1.join("name"), "coretemp\n");
    write_file(&h1.join("temp1_label"), "Core 0\n");
    write_file(&h1.join("temp1_input"), "48000\n");
    write_file(&h1.join("temp2_label"), "Package id 0\n");
    write_file(&h1.join("temp2_input"), "62340\n");

    // amdgpu iGPU with edge label at temp2
    let h2 = hwmon.join("hwmon2");
    write_file(&h2.join("name"), "amdgpu\n");
    write_file(&h2.join("temp1_label"), "junction\n");
    write_file(&h2.join("temp1_input"), "59000\n");
    write_file(&h2.join("temp2_label"), "edge\n");
    write_file(&h2.join("temp2_input"), "49560\n");

    // Before k10temp exists, coretemp Package wins over acpitz and Core 0.
    assert_eq!(read_cpu_temp_c(&hwmon), Some(62.3));
    assert_eq!(read_igpu_temp_c(&hwmon), Some(49.6));
    assert_eq!(read_cpu_and_igpu_temps(&hwmon), (Some(62.3), Some(49.6)));

    // Add k10temp (highest priority) with Tctl at temp3, plus degree value (< 200).
    let h3 = hwmon.join("hwmon3");
    write_file(&h3.join("name"), "k10temp\n");
    write_file(&h3.join("temp1_label"), "Tccd1\n");
    write_file(&h3.join("temp1_input"), "54000\n");
    write_file(&h3.join("temp3_label"), "Tctl\n");
    write_file(&h3.join("temp3_input"), "71450\n");

    assert_eq!(read_cpu_temp_c(&hwmon), Some(71.4));

    // Values < 200 are treated as whole Celsius degrees.
    write_file(&h3.join("temp3_input"), "68\n");
    assert_eq!(read_cpu_temp_c(&hwmon), Some(68.0));

    // Check read_temperatures with env overrides and unavailable PCI root.
    let pci = tmp.path().join("pci");
    fs::create_dir_all(&pci).unwrap();
    let mut env = HashMap::new();
    env.insert(
        "ASUS_FAN_SENSOR_HWMON_ROOT".to_string(),
        hwmon.display().to_string(),
    );
    env.insert("ASUS_FAN_PCI_ROOT".to_string(), pci.display().to_string());

    let temps = read_temperatures(None, None, &env);
    assert_eq!(
        temps,
        Temperatures {
            cpu_c: Some(68.0),
            igpu_c: Some(49.6),
            dgpu_c: None,
            dgpu_state: "unavailable".to_string(),
        }
    );
}

#[test]
fn sensors_nvidia_suspended_never_invokes_runner() {
    let tmp = TempDir::new().unwrap();
    let pci = tmp.path().join("pci");
    let gpu = pci.join("0000:01:00.0");
    write_file(&gpu.join("vendor"), "0x10de\n");
    write_file(&gpu.join("class"), "0x030000\n");
    write_file(&gpu.join("power/runtime_status"), "suspended\n");

    assert_eq!(
        detect_nvidia_gpu_runtime_status(&pci).as_deref(),
        Some("suspended")
    );

    let calls = AtomicUsize::new(0);
    let (temp, state) = read_dgpu_temp_c(&pci, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("49\n".to_string())
    });

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(temp, None);
    assert_eq!(state, "suspended");
}

#[test]
fn sensors_nvidia_active_parses_temp() {
    let tmp = TempDir::new().unwrap();
    let pci = tmp.path().join("pci");
    let gpu = pci.join("0000:01:00.0");
    write_file(&gpu.join("vendor"), "0x10de\n");
    write_file(&gpu.join("class"), "0x030200\n");
    write_file(&gpu.join("power/runtime_status"), "active\n");

    let calls = AtomicUsize::new(0);
    let (temp, state) = read_dgpu_temp_c(&pci, || {
        calls.fetch_add(1, Ordering::SeqCst);
        Some("45\n".to_string())
    });

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(temp, Some(45.0));
    assert_eq!(state, "active");
}

#[test]
fn state_atomic_roundtrip_and_clear_preserves_factory() {
    assert_eq!(DEFAULT_STATE_DIR, "/var/lib/asus-fan-ctl");

    let tmp = TempDir::new().unwrap();
    let store = StateStore::new(tmp.path().join("state"));
    assert!(!store.has_factory_default());
    assert!(!store.is_initialized());

    let mut factory_curves = BTreeMap::new();
    factory_curves.insert("pwm1".to_string(), sample_curve(30, 20));
    factory_curves.insert("pwm2".to_string(), sample_curve(30, 30));

    let saved_factory = store
        .save_factory_default(&factory_curves, 1000, "balanced")
        .unwrap();
    assert_eq!(saved_factory.version, 1);
    assert_eq!(saved_factory.temp_scale, 1000);
    assert_eq!(saved_factory.system_power_mode_at_capture, "balanced");
    assert_eq!(saved_factory.channels, vec!["pwm1", "pwm2"]);
    assert_eq!(saved_factory.curves["pwm1"], factory_curves["pwm1"]);
    assert_eq!(saved_factory.curves["pwm2"], factory_curves["pwm2"]);
    assert!(store.has_factory_default());
    assert!(!store.is_initialized());

    let mut profiles = BTreeMap::new();
    for (idx, name) in ["quiet", "balanced", "performance", "user1", "user2"]
        .iter()
        .enumerate()
    {
        let mut ch_map = BTreeMap::new();
        ch_map.insert("pwm1".to_string(), sample_curve(30, 10 + (idx as i32) * 15));
        ch_map.insert("pwm2".to_string(), sample_curve(30, 15 + (idx as i32) * 15));
        profiles.insert((*name).to_string(), ch_map);
    }
    let saved_profiles = store.save_profiles(&profiles).unwrap();
    assert_eq!(saved_profiles.channels, vec!["pwm1", "pwm2"]);
    assert_eq!(
        saved_profiles.profiles["quiet"]["pwm1"],
        profiles["quiet"]["pwm1"]
    );

    let saved_cfg = store.save_config("auto").unwrap();
    assert_eq!(saved_cfg.mode, "auto");
    assert_eq!(store.load_config().unwrap().mode, "auto");
    assert!(store.is_initialized());

    // All persisted files must have 0644 permissions.
    for file in [
        tmp.path().join("state/factory_default.json"),
        tmp.path().join("state/profiles.json"),
        tmp.path().join("state/config.json"),
    ] {
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644, "unexpected mode for {}", file.display());
    }

    // clear_active_state removes config.json & profiles.json while preserving factory_default.json.
    store.clear_active_state().expect("clear active state");
    assert!(store.has_factory_default());
    assert!(!store.is_initialized());
    assert!(!tmp.path().join("state/config.json").exists());
    assert!(!tmp.path().join("state/profiles.json").exists());
    assert_eq!(
        store.load_factory_default().unwrap().channels,
        vec!["pwm1", "pwm2"]
    );
}

#[test]
fn state_loads_legacy_v2_factory_without_channels_field() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join("state");
    let legacy_json = r#"{
  "version": 2,
  "captured_at": "2026-01-01T00:00:00+00:00",
  "temp_scale": 1000,
  "system_power_mode_at_capture": "balanced",
  "pwm2": [[30, 10], [40, 20], [50, 40], [60, 60], [70, 80], [80, 120], [85, 180], [90, 255]],
  "pwm1": [[30, 0], [40, 15], [50, 35], [60, 55], [70, 75], [80, 110], [85, 170], [90, 255]]
}
"#;
    write_file(&state_dir.join("factory_default.json"), legacy_json);

    let store = StateStore::new(&state_dir);
    let loaded = store.load_factory_default().unwrap();
    assert_eq!(loaded.version, 2);
    assert_eq!(loaded.channels, vec!["pwm1", "pwm2"]);
    assert_eq!(loaded.curves["pwm1"][0], (30, 0));
    assert_eq!(loaded.curves["pwm2"][0], (30, 10));
}

#[test]
fn state_supports_single_and_three_fan_and_rejects_mismatch() {
    let tmp = TempDir::new().unwrap();
    let store = StateStore::new(tmp.path().join("state"));

    // Single-fan (pwm1 only)
    let mut single_profiles = BTreeMap::new();
    for name in ["quiet", "balanced", "performance", "user1", "user2"] {
        let mut ch_map = BTreeMap::new();
        ch_map.insert("pwm1".to_string(), sample_curve(30, 20));
        single_profiles.insert(name.to_string(), ch_map);
    }
    let loaded_single = store.save_profiles(&single_profiles).unwrap();
    assert_eq!(loaded_single.channels, vec!["pwm1"]);

    // Three-fan (pwm1, pwm2, pwm3)
    let mut three_profiles = BTreeMap::new();
    for name in ["quiet", "balanced", "performance", "user1", "user2"] {
        let mut ch_map = BTreeMap::new();
        ch_map.insert("pwm1".to_string(), sample_curve(30, 15));
        ch_map.insert("pwm2".to_string(), sample_curve(30, 20));
        ch_map.insert("pwm3".to_string(), sample_curve(30, 25));
        three_profiles.insert(name.to_string(), ch_map);
    }
    let loaded_three = store.save_profiles(&three_profiles).unwrap();
    assert_eq!(loaded_three.channels, vec!["pwm1", "pwm2", "pwm3"]);

    // Channel mismatch across profiles is rejected
    let mut mismatch = three_profiles.clone();
    mismatch.get_mut("performance").unwrap().remove("pwm3");
    let err = store.save_profiles(&mismatch).unwrap_err();
    assert!(matches!(err, AsusFanError::InvalidCurve(_)));

    // Invalid user mode is rejected
    let mode_err = store.save_config("turbo").unwrap_err();
    assert!(matches!(mode_err, AsusFanError::InvalidMode(_)));
}

#[test]
fn state_loads_legacy_v03_profiles_without_user_slots() {
    let tmp = TempDir::new().unwrap();
    let state_dir = tmp.path().join("state");
    let legacy_json = r#"{
  "version": 1,
  "generated_at": "2026-06-01T00:00:00+00:00",
  "channels": ["pwm1", "pwm2"],
  "profiles": {
    "quiet": {
      "pwm1": [[30, 0], [40, 15], [50, 35], [60, 55], [70, 75], [80, 110], [85, 170], [90, 230]],
      "pwm2": [[30, 0], [40, 20], [50, 40], [60, 60], [70, 80], [80, 120], [85, 180], [90, 235]]
    },
    "balanced": {
      "pwm1": [[30, 51], [40, 71], [50, 97], [60, 128], [70, 166], [80, 199], [85, 230], [90, 255]],
      "pwm2": [[30, 51], [40, 71], [50, 97], [60, 133], [70, 173], [80, 204], [85, 235], [90, 255]]
    },
    "performance": {
      "pwm1": [[30, 77], [40, 107], [50, 140], [60, 173], [70, 204], [80, 230], [85, 245], [90, 255]],
      "pwm2": [[30, 77], [40, 107], [50, 148], [60, 179], [70, 209], [80, 235], [85, 250], [90, 255]]
    }
  }
}
"#;
    let profiles_path = state_dir.join("profiles.json");
    write_file(&profiles_path, legacy_json);

    let store = StateStore::new(&state_dir);
    let loaded = store.load_profiles().unwrap();
    assert_eq!(loaded.profiles.len(), 5);
    assert_eq!(loaded.profiles["user1"], loaded.profiles["balanced"]);
    assert_eq!(loaded.profiles["user2"], loaded.profiles["performance"]);

    // Present invalid user1 curve fails validation.
    let bad_user1 = r#"{
  "version": 1,
  "generated_at": "2026-06-01T00:00:00+00:00",
  "channels": ["pwm1", "pwm2"],
  "profiles": {
    "quiet": {
      "pwm1": [[30, 0], [40, 15], [50, 35], [60, 55], [70, 75], [80, 110], [85, 170], [90, 230]],
      "pwm2": [[30, 0], [40, 20], [50, 40], [60, 60], [70, 80], [80, 120], [85, 180], [90, 235]]
    },
    "balanced": {
      "pwm1": [[30, 51], [40, 71], [50, 97], [60, 128], [70, 166], [80, 199], [85, 230], [90, 255]],
      "pwm2": [[30, 51], [40, 71], [50, 97], [60, 133], [70, 173], [80, 204], [85, 235], [90, 255]]
    },
    "performance": {
      "pwm1": [[30, 77], [40, 107], [50, 140], [60, 173], [70, 204], [80, 230], [85, 245], [90, 255]],
      "pwm2": [[30, 77], [40, 107], [50, 148], [60, 179], [70, 209], [80, 235], [85, 250], [90, 255]]
    },
    "user1": {
      "pwm1": [[30, 100], [40, 50], [50, 97], [60, 128], [70, 166], [80, 199], [85, 230], [90, 255]],
      "pwm2": [[30, 51], [40, 71], [50, 97], [60, 133], [70, 173], [80, 204], [85, 235], [90, 255]]
    }
  }
}
"#;
    write_file(&profiles_path, bad_user1);
    assert!(matches!(
        store.load_profiles().unwrap_err(),
        AsusFanError::InvalidCurve(_)
    ));

    // Present user2 with mismatched channels fails validation.
    let bad_user2 = r#"{
  "version": 1,
  "generated_at": "2026-06-01T00:00:00+00:00",
  "channels": ["pwm1", "pwm2"],
  "profiles": {
    "quiet": {
      "pwm1": [[30, 0], [40, 15], [50, 35], [60, 55], [70, 75], [80, 110], [85, 170], [90, 230]],
      "pwm2": [[30, 0], [40, 20], [50, 40], [60, 60], [70, 80], [80, 120], [85, 180], [90, 235]]
    },
    "balanced": {
      "pwm1": [[30, 51], [40, 71], [50, 97], [60, 128], [70, 166], [80, 199], [85, 230], [90, 255]],
      "pwm2": [[30, 51], [40, 71], [50, 97], [60, 133], [70, 173], [80, 204], [85, 235], [90, 255]]
    },
    "performance": {
      "pwm1": [[30, 77], [40, 107], [50, 140], [60, 173], [70, 204], [80, 230], [85, 245], [90, 255]],
      "pwm2": [[30, 77], [40, 107], [50, 148], [60, 179], [70, 209], [80, 235], [85, 250], [90, 255]]
    },
    "user2": {
      "pwm1": [[30, 77], [40, 107], [50, 140], [60, 173], [70, 204], [80, 230], [85, 245], [90, 255]]
    }
  }
}
"#;
    write_file(&profiles_path, bad_user2);
    assert!(matches!(
        store.load_profiles().unwrap_err(),
        AsusFanError::InvalidCurve(_)
    ));
}

#[test]
fn state_lock_serializes_concurrent_threads() {
    let tmp = TempDir::new().unwrap();
    let store = Arc::new(StateStore::new(tmp.path().join("state")));
    let active_in_cs = Arc::new(AtomicUsize::new(0));
    let max_concurrent = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(2));

    let mut handles = Vec::new();
    for _ in 0..2 {
        let store = Arc::clone(&store);
        let active = Arc::clone(&active_in_cs);
        let max_c = Arc::clone(&max_concurrent);
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            let _guard = store.locked().unwrap();
            let prev = active.fetch_add(1, Ordering::SeqCst);
            max_c.fetch_max(prev + 1, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(40));
            active.fetch_sub(1, Ordering::SeqCst);
        }));
    }

    for h in handles {
        h.join().unwrap();
    }

    assert_eq!(max_concurrent.load(Ordering::SeqCst), 1);
}

#[test]
fn clear_active_state_propagates_non_not_found_error() {
    let tmp = TempDir::new().unwrap();
    let store = StateStore::new(tmp.path().join("state"));
    let blocker = store.config_file();
    fs::create_dir_all(blocker.join("nested")).unwrap();

    let err = store.clear_active_state().unwrap_err();
    assert!(matches!(err, AsusFanError::Io(_)));
}
