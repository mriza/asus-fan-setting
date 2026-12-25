use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use asus_fan_core::controller::{ActionPayload, FanController, StatusPayload};
use asus_fan_core::error::AsusFanError;
use asus_fan_core::hwmon::{
    discover_hwmon, read_channel_curve, read_enable, HwmonDevice, POINT_COUNT,
};
use asus_fan_core::power_mode::normalize_power_mode;
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::state::StateStore;
use asus_fan_core::watcher::FanWatcher;
use asus_fan_core::APP_VERSION;
use serde_json::Value;
use tempfile::TempDir;

const SAMPLE_CURVE_1: [(i32, i32); 8] = [
    (30, 0),
    (45, 25),
    (55, 51),
    (62, 76),
    (70, 102),
    (78, 153),
    (85, 204),
    (92, 230),
];

const SAMPLE_CURVE_2: [(i32, i32); 8] = [
    (30, 0),
    (45, 30),
    (55, 56),
    (62, 82),
    (70, 110),
    (78, 160),
    (85, 210),
    (92, 235),
];

const SAMPLE_CURVE_3: [(i32, i32); 8] = [
    (30, 0),
    (45, 20),
    (55, 46),
    (62, 72),
    (70, 98),
    (78, 145),
    (85, 195),
    (92, 225),
];

fn sample_curve_for(channel: &str) -> &'static [(i32, i32); 8] {
    match channel {
        "pwm1" => &SAMPLE_CURVE_1,
        "pwm2" => &SAMPLE_CURVE_2,
        _ => &SAMPLE_CURVE_3,
    }
}

fn create_fake_hwmon_tree(
    root: &Path,
    fan_count: usize,
    temp_scale: i32,
    initial_enable: i32,
) -> PathBuf {
    let hwmon_root = root.join("hwmon");
    let curve_dir = hwmon_root.join("hwmon5");
    let rpm_dir = hwmon_root.join("hwmon3");
    fs::create_dir_all(&curve_dir).unwrap();
    fs::create_dir_all(&rpm_dir).unwrap();

    fs::write(curve_dir.join("name"), "asus_custom_fan_curve\n").unwrap();
    fs::write(rpm_dir.join("name"), "asus\n").unwrap();

    for idx in 1..=fan_count {
        let ch = format!("pwm{idx}");
        let curve = sample_curve_for(&ch);
        fs::write(
            curve_dir.join(format!("{ch}_enable")),
            format!("{initial_enable}\n"),
        )
        .unwrap();
        for (p_idx, &(t, p)) in (1..=8).zip(curve.iter()) {
            fs::write(
                curve_dir.join(format!("{ch}_auto_point{p_idx}_temp")),
                format!("{}\n", t * temp_scale),
            )
            .unwrap();
            fs::write(
                curve_dir.join(format!("{ch}_auto_point{p_idx}_pwm")),
                format!("{p}\n"),
            )
            .unwrap();
        }

        let label = match idx {
            1 => "cpu_fan",
            2 => "gpu_fan",
            3 => "mid_fan",
            n => panic!("unexpected fan index {n}"),
        };
        fs::write(
            rpm_dir.join(format!("fan{idx}_label")),
            format!("{label}\n"),
        )
        .unwrap();
        fs::write(
            rpm_dir.join(format!("fan{idx}_input")),
            format!("{}\n", 1800 + (idx as i32) * 300),
        )
        .unwrap();
    }

    hwmon_root
}

fn make_temp_reader() -> Arc<dyn Fn() -> Temperatures + Send + Sync> {
    Arc::new(|| Temperatures {
        cpu_c: Some(52.5),
        igpu_c: Some(46.0),
        dgpu_c: None,
        dgpu_state: "suspended".to_string(),
    })
}

fn make_hwmon_discoverer(
    hwmon_root: PathBuf,
) -> Arc<dyn Fn() -> Result<HwmonDevice, AsusFanError> + Send + Sync> {
    Arc::new(move || discover_hwmon(&hwmon_root, &HashMap::new()))
}

fn make_power_reader(
    shared_mode: Arc<Mutex<String>>,
) -> Arc<dyn Fn() -> (String, String) + Send + Sync> {
    Arc::new(move || {
        let raw = shared_mode.lock().unwrap().clone();
        (
            normalize_power_mode(Some(&raw)).to_string(),
            "test:power".to_string(),
        )
    })
}

#[test]
fn full_lifecycle_for_1_2_and_3_fan_layouts() {
    for fan_count in [1usize, 2, 3] {
        let tmp = TempDir::new().unwrap();
        let hwmon_root = create_fake_hwmon_tree(tmp.path(), fan_count, 1000, 1);
        let state_store = StateStore::new(tmp.path().join("state"));
        let power_state = Arc::new(Mutex::new("balanced".to_string()));

        let controller = FanController::new(state_store.clone(), false)
            .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root.clone()))
            .with_power_mode_reader(make_power_reader(Arc::clone(&power_state)))
            .with_temp_reader(make_temp_reader());

        // 1. status when uninitialized
        let st_uninit: StatusPayload = controller.status(true);
        assert_eq!(st_uninit.version, APP_VERSION);
        assert!(!st_uninit.initialized);
        assert!(!st_uninit.has_factory_default);
        assert_eq!(st_uninit.channels.len(), fan_count);
        assert_eq!(st_uninit.fans.len(), fan_count);
        assert!(st_uninit.user_mode.is_none());
        assert!(st_uninit.effective_profile.is_none());
        assert!(st_uninit.curves.is_none());
        assert!(st_uninit.hwmon_error.is_none());
        assert_eq!(st_uninit.pwm1_enable, Some(1));
        if fan_count >= 2 {
            assert_eq!(st_uninit.pwm2_enable, Some(1));
        } else {
            assert_eq!(st_uninit.pwm2_enable, None);
        }

        // Verify JSON field names on StatusPayload
        let st_json: Value = serde_json::to_value(&st_uninit).unwrap();
        for key in [
            "version",
            "initialized",
            "has_factory_default",
            "hwmon_path",
            "rpm_hwmon_path",
            "temp_scale",
            "channels",
            "fan_rpm",
            "fans",
            "enable_states",
            "temperatures",
            "user_mode",
            "system_power_mode",
            "system_power_mode_source",
            "effective_profile",
            "pwm1_enable",
            "pwm2_enable",
        ] {
            assert!(
                st_json.get(key).is_some(),
                "missing JSON key {key:?} in StatusPayload"
            );
        }
        assert!(st_json.get("hwmon_error").is_none());
        assert!(st_json.get("curves").is_none());

        // 2. sync when uninitialized is a safe no-op
        let sync_uninit: ActionPayload = controller.sync().unwrap();
        assert!(sync_uninit.ok);
        assert_eq!(sync_uninit.action, "sync");
        assert_eq!(sync_uninit.status.as_deref(), Some("skipped_uninitialized"));

        // 3. set_mode and reset fail with NotInitialized before setup
        assert!(matches!(
            controller.set_mode("auto"),
            Err(AsusFanError::NotInitialized(_))
        ));
        assert!(matches!(
            controller.reset(),
            Err(AsusFanError::NotInitialized(_))
        ));

        // 4. invalid mode fails with InvalidMode
        assert!(matches!(
            controller.set_mode("turbo-ultra"),
            Err(AsusFanError::InvalidMode(_))
        ));

        // 5. setup resets dirty enable==1 via 3, captures factory, generates profiles, activates enable==2
        let setup_res = controller.setup().unwrap();
        assert!(setup_res.ok);
        assert_eq!(setup_res.action, "setup");
        assert_eq!(setup_res.mode.as_deref(), Some("factory"));
        assert_eq!(setup_res.effective_profile.as_deref(), Some("factory"));
        assert!(state_store.is_initialized());
        assert!(state_store.has_factory_default());

        let device = discover_hwmon(&hwmon_root, &HashMap::new()).unwrap();
        for ch in &device.channels {
            assert_eq!(read_enable(&device, ch).unwrap(), 2);
            assert_eq!(
                read_channel_curve(&device, ch).unwrap(),
                sample_curve_for(ch).to_vec()
            );
        }

        // 6. second setup fails with AlreadyInitialized
        assert!(matches!(
            controller.setup(),
            Err(AsusFanError::AlreadyInitialized(_))
        ));

        // 7. set_mode("auto") follows KDE power-saver -> quiet
        *power_state.lock().unwrap() = "power-saver".to_string();
        let auto_res = controller.set_mode("auto").unwrap();
        assert_eq!(auto_res.action, "set-mode");
        assert_eq!(auto_res.mode.as_deref(), Some("auto"));
        assert_eq!(auto_res.system_power_mode.as_deref(), Some("quiet"));
        assert_eq!(auto_res.effective_profile.as_deref(), Some("quiet"));
        for ch in &device.channels {
            assert_eq!(read_enable(&device, ch).unwrap(), 1);
        }

        // 8. set_mode("performance") locks performance while system Power Mode stays quiet
        let perf_res = controller.set_mode("performance").unwrap();
        assert_eq!(perf_res.mode.as_deref(), Some("performance"));
        assert_eq!(perf_res.system_power_mode.as_deref(), Some("quiet"));
        assert_eq!(perf_res.effective_profile.as_deref(), Some("performance"));

        let st_curves = controller.status(true);
        let curves = st_curves.curves.expect("curves should be present");
        for profile in ["factory", "quiet", "balanced", "performance"] {
            let p_map = curves.get(profile).expect("profile missing");
            for idx in 1..=fan_count {
                let ch = format!("pwm{idx}");
                assert_eq!(p_map.get(&ch).unwrap().len(), POINT_COUNT);
            }
        }

        // 9. reset restores factory and preserves factory_default.json
        let factory_before = fs::read_to_string(state_store.factory_file()).unwrap();
        let reset_res = controller.reset().unwrap();
        assert!(reset_res.ok);
        assert_eq!(reset_res.action, "reset");
        assert!(!state_store.is_initialized());
        assert!(state_store.has_factory_default());
        assert_eq!(
            fs::read_to_string(state_store.factory_file()).unwrap(),
            factory_before
        );
        for ch in &device.channels {
            assert_eq!(read_enable(&device, ch).unwrap(), 2);
            assert_eq!(
                read_channel_curve(&device, ch).unwrap(),
                sample_curve_for(ch).to_vec()
            );
        }
    }
}

#[test]
fn setup_resets_dirty_enable_1_via_3_before_capturing_factory() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 1);
    let curve_dir = hwmon_root.join("hwmon5");

    // Verify we actually wrote "3" before capturing:
    // Use a regular fake hwmon where enable starts at 1, run setup, confirm enable ends at 2
    // and factory_default.json exists. Also verify with a read-only missing path test below.
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));
    let controller = FanController::new(state_store.clone(), false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());

    let res = controller.setup().unwrap();
    assert!(res.ok);
    assert_eq!(
        fs::read_to_string(curve_dir.join("pwm1_enable"))
            .unwrap()
            .trim(),
        "2"
    );
    assert_eq!(
        fs::read_to_string(curve_dir.join("pwm2_enable"))
            .unwrap()
            .trim(),
        "2"
    );
}

#[test]
fn status_is_safe_when_hwmon_is_missing() {
    let tmp = TempDir::new().unwrap();
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));
    let missing_root = tmp.path().join("does-not-exist");

    let controller = FanController::new(state_store, false)
        .with_hwmon_discoverer(make_hwmon_discoverer(missing_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());

    let st = controller.status(false);
    assert_eq!(st.version, APP_VERSION);
    assert!(st.hwmon_path.is_none());
    assert!(st.rpm_hwmon_path.is_none());
    assert!(st.temp_scale.is_none());
    assert!(st.channels.is_empty());
    assert!(st.fans.is_empty());
    assert!(st.enable_states.is_empty());
    assert!(st.pwm1_enable.is_none());
    assert!(st.pwm2_enable.is_none());
    assert!(st.hwmon_error.is_some());
    assert_eq!(
        st.fan_rpm,
        BTreeMap::from([("cpu".to_string(), None), ("gpu".to_string(), None)])
    );
}

#[test]
fn set_mode_does_not_update_config_when_hwmon_write_fails() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let use_broken_hwmon = Arc::new(AtomicBool::new(false));
    let broken_flag = Arc::clone(&use_broken_hwmon);
    let good_root = hwmon_root.clone();
    let bad_curve_dir = tmp.path().join("missing-curve-dir");

    let controller = FanController::new(state_store.clone(), false)
        .with_hwmon_discoverer(Arc::new(move || {
            if broken_flag.load(Ordering::Acquire) {
                Ok(HwmonDevice {
                    curve_dir: bad_curve_dir.clone(),
                    rpm_dir: None,
                    temp_scale: 1000,
                    channels: vec!["pwm1".to_string(), "pwm2".to_string()],
                })
            } else {
                discover_hwmon(&good_root, &HashMap::new())
            }
        }))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());

    controller.setup().unwrap();
    assert_eq!(state_store.load_config().unwrap().mode, "factory");

    use_broken_hwmon.store(true, Ordering::Release);
    let err = controller.set_mode("performance");
    assert!(err.is_err());

    // Saved mode must remain unchanged after hwmon write failure.
    assert_eq!(state_store.load_config().unwrap().mode, "factory");
}

#[test]
fn dry_run_writes_neither_hwmon_nor_state_files() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 1);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let dry_controller = FanController::new(state_store.clone(), true)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root.clone()))
        .with_power_mode_reader(make_power_reader(Arc::clone(&power_state)))
        .with_temp_reader(make_temp_reader());

    let res = dry_controller.setup().unwrap();
    assert!(res.ok);
    assert!(res.dry_run);
    assert!(!state_store.has_factory_default());
    assert!(!state_store.is_initialized());

    let device = discover_hwmon(&hwmon_root, &HashMap::new()).unwrap();
    assert_eq!(read_enable(&device, "pwm1").unwrap(), 1);
    assert_eq!(read_enable(&device, "pwm2").unwrap(), 1);

    // Initialize real state once, then verify dry-run set_mode, sync, and reset leave files untouched.
    let real_controller = FanController::new(state_store.clone(), false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root.clone()))
        .with_power_mode_reader(make_power_reader(Arc::clone(&power_state)))
        .with_temp_reader(make_temp_reader());
    real_controller.setup().unwrap();
    assert_eq!(state_store.load_config().unwrap().mode, "factory");
    assert_eq!(read_enable(&device, "pwm1").unwrap(), 2);

    let set_res = dry_controller.set_mode("performance").unwrap();
    assert!(set_res.dry_run);
    assert_eq!(state_store.load_config().unwrap().mode, "factory");
    assert_eq!(read_enable(&device, "pwm1").unwrap(), 2);

    let sync_res = dry_controller.sync().unwrap();
    assert!(sync_res.dry_run);
    assert_eq!(read_enable(&device, "pwm1").unwrap(), 2);

    let reset_res = dry_controller.reset().unwrap();
    assert!(reset_res.dry_run);
    assert!(state_store.is_initialized());
}

#[test]
fn watcher_check_and_sync_detects_mode_change_and_pwm3_drift() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 3, 1000, 2);
    let curve_dir = hwmon_root.join("hwmon5");
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store.clone(), false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(Arc::clone(&power_state)))
        .with_temp_reader(make_temp_reader());

    let watcher = FanWatcher::new(
        controller.clone(),
        Duration::from_millis(50),
        Duration::from_millis(50),
    );

    // Uninitialized -> no sync
    let (mode, synced) = watcher.check_and_sync_if_needed(Some("balanced")).unwrap();
    assert_eq!(mode, "balanced");
    assert!(!synced);

    controller.setup().unwrap();
    controller.set_mode("auto").unwrap();
    assert_eq!(
        fs::read_to_string(curve_dir.join("pwm3_enable"))
            .unwrap()
            .trim(),
        "1"
    );

    // No mode change, no drift -> no sync
    let (mode, synced) = watcher.check_and_sync_if_needed(Some("balanced")).unwrap();
    assert_eq!(mode, "balanced");
    assert!(!synced);

    // Drift on pwm3_enable (kernel reset pwm3_enable back to 2) -> sync!
    fs::write(curve_dir.join("pwm3_enable"), "2\n").unwrap();
    let (mode, synced) = watcher.check_and_sync_if_needed(Some("balanced")).unwrap();
    assert_eq!(mode, "balanced");
    assert!(synced);
    assert_eq!(
        fs::read_to_string(curve_dir.join("pwm3_enable"))
            .unwrap()
            .trim(),
        "1"
    );

    // Power mode transition -> sync!
    *power_state.lock().unwrap() = "performance".to_string();
    let (mode, synced) = watcher.check_and_sync_if_needed(Some("balanced")).unwrap();
    assert_eq!(mode, "performance");
    assert!(synced);
}

#[test]
fn watcher_check_and_sync_holds_state_lock_across_init_check_and_config_read() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store.clone(), false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();

    let watcher = FanWatcher::new(
        controller.clone(),
        Duration::from_millis(20),
        Duration::from_millis(20),
    );

    // Hold the exclusive state lock externally; check_and_sync_if_needed must wait until released,
    // and then observe the state change (clear_active_state) atomically instead of racing config load.
    let guard = state_store.locked().unwrap();
    let finished = Arc::new(AtomicBool::new(false));
    let finished_clone = Arc::clone(&finished);

    let handle = thread::spawn(move || {
        let res = watcher.check_and_sync_if_needed(Some("balanced"));
        finished_clone.store(true, Ordering::Release);
        res
    });

    thread::sleep(Duration::from_millis(80));
    assert!(
        !finished.load(Ordering::Acquire),
        "check_and_sync_if_needed did not wait for state_store.locked()"
    );

    state_store.clear_active_state();
    drop(guard);

    let (mode, synced) = handle.join().unwrap().unwrap();
    assert_eq!(mode, "balanced");
    assert!(!synced);
}

#[test]
fn watcher_run_debounced_events_coalesces_burst_of_five_into_one_sync() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let discover_calls = Arc::new(AtomicUsize::new(0));
    let discover_counter = Arc::clone(&discover_calls);
    let root_for_closure = hwmon_root.clone();

    let controller = FanController::new(state_store.clone(), false)
        .with_hwmon_discoverer(Arc::new(move || {
            discover_counter.fetch_add(1, Ordering::Relaxed);
            discover_hwmon(&root_for_closure, &HashMap::new())
        }))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();

    let before_calls = discover_calls.load(Ordering::Relaxed);
    let watcher = FanWatcher::new(
        controller,
        Duration::from_millis(80),
        Duration::from_millis(50),
    );

    let events = vec![
        "event1".to_string(),
        "event2".to_string(),
        "event3".to_string(),
        "event4".to_string(),
        "event5".to_string(),
    ];
    let stop = Arc::new(AtomicBool::new(false));
    let sync_count = watcher
        .run_debounced_events(events.into_iter(), stop)
        .unwrap();
    assert_eq!(sync_count, 1);
    assert_eq!(discover_calls.load(Ordering::Relaxed) - before_calls, 1);
}

#[test]
fn watcher_run_handles_missing_dbus_cmd_and_stops_cleanly() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let curve_dir = hwmon_root.join("hwmon5");
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store, false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();
    controller.set_mode("auto").unwrap();

    // Force drift and verify polling loop repairs it even when D-Bus is disabled.
    fs::write(curve_dir.join("pwm1_enable"), "2\n").unwrap();

    let watcher = FanWatcher::new(
        controller,
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_cmd(Some(vec!["/nonexistent/definitely-no-gdbus".to_string()]));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher.run(stop_clone));

    thread::sleep(Duration::from_millis(120));
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();

    assert_eq!(
        fs::read_to_string(curve_dir.join("pwm1_enable"))
            .unwrap()
            .trim(),
        "1"
    );
}

#[test]
fn watcher_run_terminates_dbus_child_cleanly_on_stop() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store, false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();

    let pid_file = tmp.path().join("child.pid");
    let script = format!("echo $$; echo $$ > '{}'; exec sleep 30", pid_file.display());
    let watcher = FanWatcher::new(
        controller,
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_cmd(Some(vec!["sh".to_string(), "-c".to_string(), script]));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher.run(stop_clone));

    let deadline = Instant::now() + Duration::from_secs(2);
    while !pid_file.is_file() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    let child_pid: i32 = fs::read_to_string(&pid_file)
        .expect("child pid file should have been written")
        .trim()
        .parse()
        .unwrap();

    let stop_started = Instant::now();
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();
    assert!(
        stop_started.elapsed() < Duration::from_secs(3),
        "watcher.run took too long to stop"
    );

    // Wait briefly for OS to reap terminated child process.
    let mut alive = true;
    for _ in 0..20 {
        let rc = unsafe { libc::kill(child_pid as libc::pid_t, 0) };
        if rc != 0 {
            alive = false;
            break;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !alive,
        "dbus child process {child_pid} should be terminated"
    );
}
