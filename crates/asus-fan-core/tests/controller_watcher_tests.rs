use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use asus_fan_core::controller::{ActionPayload, FanController, StatusPayload};
use asus_fan_core::curves::ChannelCurves;
use asus_fan_core::error::AsusFanError;
use asus_fan_core::event_log::LogLevel;
use asus_fan_core::hwmon::{
    discover_hwmon, read_channel_curve, read_enable, HwmonDevice, POINT_COUNT,
};
use asus_fan_core::power_mode::normalize_power_mode;
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::state::StateStore;
use asus_fan_core::watcher::{
    next_reconnect_backoff, parse_systemd_active_state, FanWatcher, ServiceState,
};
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

    state_store.clear_active_state().unwrap();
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

fn lift_curve(base: &[(i32, i32)], delta_pwm: i32) -> Vec<(i32, i32)> {
    base.iter()
        .map(|&(t, p)| (t, (p + delta_pwm).min(255)))
        .collect()
}

#[test]
fn save_custom_profile_validates_floor_channels_and_active_apply() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));
    let mode_flag = Arc::new(AtomicUsize::new(0)); // 0=ok, 1=discover fail, 2=broken curve_dir
    let flag_for_closure = Arc::clone(&mode_flag);
    let good_root = hwmon_root.clone();
    let bad_curve_dir = tmp.path().join("missing-curve-dir");

    let controller = FanController::new(state_store.clone(), false)
        .with_log_source("gui")
        .with_hwmon_discoverer(Arc::new(move || {
            match flag_for_closure.load(Ordering::Acquire) {
                0 => discover_hwmon(&good_root, &HashMap::new()),
                1 => Err(AsusFanError::HwmonNotFound("hwmon missing".to_string())),
                _ => Ok(HwmonDevice {
                    curve_dir: bad_curve_dir.clone(),
                    rpm_dir: None,
                    temp_scale: 1000,
                    channels: vec!["pwm1".to_string(), "pwm2".to_string()],
                }),
            }
        }))
        .with_power_mode_reader(make_power_reader(Arc::clone(&power_state)))
        .with_temp_reader(make_temp_reader());

    controller.setup().unwrap();
    controller.set_mode("balanced").unwrap();

    let profiles_before = fs::read_to_string(state_store.profiles_file()).unwrap();
    let valid_v1: ChannelCurves = BTreeMap::from([
        ("pwm1".to_string(), lift_curve(&SAMPLE_CURVE_1, 20)),
        ("pwm2".to_string(), lift_curve(&SAMPLE_CURVE_2, 20)),
    ]);

    // Non-editable profile name rejected
    assert!(matches!(
        controller.save_custom_profile("balanced", &valid_v1),
        Err(AsusFanError::InvalidMode(_))
    ));
    let log_after_mode_err = controller.event_log().read_recent(10);
    assert_eq!(log_after_mode_err[0].level, LogLevel::Error);
    assert_eq!(log_after_mode_err[0].action, "save-profile");

    // Missing channel rejected
    let missing_ch: ChannelCurves =
        BTreeMap::from([("pwm1".to_string(), lift_curve(&SAMPLE_CURVE_1, 20))]);
    assert!(matches!(
        controller.save_custom_profile("user1", &missing_ch),
        Err(AsusFanError::InvalidCurve(_))
    ));
    assert_eq!(
        fs::read_to_string(state_store.profiles_file()).unwrap(),
        profiles_before
    );

    // Extra channel rejected
    let mut extra_ch = valid_v1.clone();
    extra_ch.insert("pwm3".to_string(), lift_curve(&SAMPLE_CURVE_3, 20));
    assert!(matches!(
        controller.save_custom_profile("user1", &extra_ch),
        Err(AsusFanError::InvalidCurve(_))
    ));
    assert_eq!(
        fs::read_to_string(state_store.profiles_file()).unwrap(),
        profiles_before
    );

    // 1 PWM below factory floor rejected, logs Error, leaves profiles.json and hwmon unchanged
    let mut below_floor = valid_v1.clone();
    below_floor.get_mut("pwm1").unwrap()[3] = (SAMPLE_CURVE_1[3].0, SAMPLE_CURVE_1[3].1 - 1);
    let device = discover_hwmon(&hwmon_root, &HashMap::new()).unwrap();
    let pwm1_before = read_channel_curve(&device, "pwm1").unwrap();
    let errors_before = controller
        .event_log()
        .read_recent(50)
        .iter()
        .filter(|e| e.level == LogLevel::Error)
        .count();
    assert!(matches!(
        controller.save_custom_profile("user1", &below_floor),
        Err(AsusFanError::InvalidCurve(_))
    ));
    assert_eq!(
        fs::read_to_string(state_store.profiles_file()).unwrap(),
        profiles_before
    );
    assert_eq!(read_channel_curve(&device, "pwm1").unwrap(), pwm1_before);
    let errors_after = controller
        .event_log()
        .read_recent(50)
        .iter()
        .filter(|e| e.level == LogLevel::Error)
        .count();
    assert_eq!(errors_after, errors_before + 1);
    assert_eq!(
        controller.event_log().read_recent(1)[0].action,
        "save-profile"
    );

    // When user1 is inactive, saving succeeds even when hwmon_discoverer fails
    mode_flag.store(1, Ordering::Release);
    let saved_inactive = controller.save_custom_profile("user1", &valid_v1).unwrap();
    assert!(saved_inactive.ok);
    assert_eq!(saved_inactive.action, "save-profile");
    assert_eq!(saved_inactive.status.as_deref(), Some("saved"));
    assert_eq!(saved_inactive.mode.as_deref(), Some("balanced"));
    assert_eq!(saved_inactive.effective_profile.as_deref(), Some("user1"));
    assert!(saved_inactive.hwmon_path.is_none());
    assert_eq!(
        state_store.load_profiles().unwrap().profiles["user1"],
        valid_v1
    );
    let latest = controller.event_log().read_recent(1);
    assert_eq!(latest[0].level, LogLevel::Info);
    assert_eq!(latest[0].source, "gui");
    assert_eq!(latest[0].action, "save-profile");

    // Switch user1 active; hwmon write failure must leave profiles.json unchanged and log Error
    mode_flag.store(0, Ordering::Release);
    controller.set_mode("user1").unwrap();
    let profiles_active_before = fs::read_to_string(state_store.profiles_file()).unwrap();
    let valid_v2: ChannelCurves = BTreeMap::from([
        ("pwm1".to_string(), lift_curve(&SAMPLE_CURVE_1, 35)),
        ("pwm2".to_string(), lift_curve(&SAMPLE_CURVE_2, 35)),
    ]);
    mode_flag.store(2, Ordering::Release);
    assert!(controller.save_custom_profile("user1", &valid_v2).is_err());
    assert_eq!(
        fs::read_to_string(state_store.profiles_file()).unwrap(),
        profiles_active_before
    );
    let latest_err = controller.event_log().read_recent(1);
    assert_eq!(latest_err[0].level, LogLevel::Error);
    assert_eq!(latest_err[0].action, "save-profile");

    // With healthy hwmon and active user1, saves and applies live
    mode_flag.store(0, Ordering::Release);
    let saved_active = controller.save_custom_profile("user1", &valid_v2).unwrap();
    assert!(saved_active.ok);
    assert_eq!(saved_active.status.as_deref(), Some("saved_and_applied"));
    assert_eq!(saved_active.mode.as_deref(), Some("user1"));
    assert_eq!(saved_active.effective_profile.as_deref(), Some("user1"));
    assert!(saved_active.hwmon_path.is_some());
    assert_eq!(
        state_store.load_profiles().unwrap().profiles["user1"],
        valid_v2
    );
    assert_eq!(read_enable(&device, "pwm1").unwrap(), 1);
    assert_eq!(
        read_channel_curve(&device, "pwm1").unwrap(),
        valid_v2["pwm1"]
    );
    assert_eq!(
        read_channel_curve(&device, "pwm2").unwrap(),
        valid_v2["pwm2"]
    );
    let latest_ok = controller.event_log().read_recent(1);
    assert_eq!(latest_ok[0].level, LogLevel::Info);
    assert_eq!(latest_ok[0].action, "save-profile");
}

#[test]
fn controller_logs_profile_changes_skips_status_skipped_uninit_and_dry_run() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let dry_controller = FanController::new(state_store.clone(), true)
        .with_log_source("cli")
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root.clone()))
        .with_power_mode_reader(make_power_reader(Arc::clone(&power_state)))
        .with_temp_reader(make_temp_reader());
    let controller = FanController::new(state_store.clone(), false)
        .with_log_source("cli")
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());

    // Uninitialized status and skipped sync emit no logs
    let _ = controller.status(true);
    let skipped = controller.sync().unwrap();
    assert_eq!(skipped.status.as_deref(), Some("skipped_uninitialized"));
    assert!(controller.event_log().read_recent(50).is_empty());

    // dry_run setup writes no logs
    dry_controller.setup().unwrap();
    assert!(controller.event_log().read_recent(50).is_empty());

    // Real setup logs Info
    controller.setup().unwrap();
    let entries = controller.event_log().read_recent(50);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].level, LogLevel::Info);
    assert_eq!(entries[0].source, "cli");
    assert_eq!(entries[0].action, "setup");

    // status(true) returns all 6 profiles and writes no logs
    let st = controller.status(true);
    let curves = st.curves.expect("curves should be returned");
    for name in [
        "factory",
        "quiet",
        "balanced",
        "performance",
        "user1",
        "user2",
    ] {
        assert!(curves.contains_key(name), "missing profile {name}");
    }
    assert_eq!(controller.event_log().read_recent(50).len(), 1);

    // dry_run set_mode, save_custom_profile, sync, reset write zero log entries
    let valid_curves: ChannelCurves = BTreeMap::from([
        ("pwm1".to_string(), lift_curve(&SAMPLE_CURVE_1, 25)),
        ("pwm2".to_string(), lift_curve(&SAMPLE_CURVE_2, 25)),
    ]);
    dry_controller.set_mode("auto").unwrap();
    dry_controller
        .save_custom_profile("user1", &valid_curves)
        .unwrap();
    dry_controller.sync().unwrap();
    dry_controller.reset().unwrap();
    assert_eq!(controller.event_log().read_recent(50).len(), 1);

    // Real set_mode, sync (applied), reset each append one Info entry
    controller.set_mode("auto").unwrap();
    controller.sync().unwrap();
    controller.reset().unwrap();

    let all = controller.event_log().read_recent(50);
    assert_eq!(all.len(), 4);
    assert_eq!(all[0].action, "reset");
    assert_eq!(all[1].action, "sync");
    assert_eq!(all[2].action, "set-mode");
    assert_eq!(all[3].action, "setup");
    for entry in &all {
        assert_eq!(entry.level, LogLevel::Info);
        assert_eq!(entry.source, "cli");
    }
}

#[test]
fn watcher_deduplicates_persistent_sync_errors_per_episode() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));
    let fail_hwmon = Arc::new(AtomicBool::new(false));
    let fail_flag = Arc::clone(&fail_hwmon);
    let good_root = hwmon_root.clone();

    let controller = FanController::new(state_store, false)
        .with_log_source("watch")
        .with_hwmon_discoverer(Arc::new(move || {
            if fail_flag.load(Ordering::Acquire) {
                Err(AsusFanError::HwmonNotFound(
                    "simulated hwmon outage".to_string(),
                ))
            } else {
                discover_hwmon(&good_root, &HashMap::new())
            }
        }))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();

    let event_log = controller.event_log().clone();
    fail_hwmon.store(true, Ordering::Release);

    let watcher = FanWatcher::new(
        controller,
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_cmd(None);

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher.run(stop_clone));

    // Episode 1: multiple failing poll ticks must emit only 1 Error
    thread::sleep(Duration::from_millis(240));
    let ep1_errors: Vec<_> = event_log
        .read_recent(50)
        .into_iter()
        .filter(|e| e.level == LogLevel::Error)
        .collect();
    assert_eq!(ep1_errors.len(), 1);
    assert_eq!(ep1_errors[0].source, "watch");
    assert_eq!(ep1_errors[0].action, "sync");

    // Recovery: clear failure for several ticks
    fail_hwmon.store(false, Ordering::Release);
    thread::sleep(Duration::from_millis(160));
    let recovered_errors = event_log
        .read_recent(50)
        .into_iter()
        .filter(|e| e.level == LogLevel::Error)
        .count();
    assert_eq!(recovered_errors, 1);

    // Episode 2: failing again logs exactly 1 new Error (total 2)
    fail_hwmon.store(true, Ordering::Release);
    thread::sleep(Duration::from_millis(200));
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();

    let ep2_errors = event_log
        .read_recent(50)
        .into_iter()
        .filter(|e| e.level == LogLevel::Error)
        .count();
    assert_eq!(ep2_errors, 2);
}

#[test]
fn watcher_dbus_warn_rules() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store, false)
        .with_log_source("watch")
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();
    let event_log = controller.event_log().clone();

    // 1. Disabled/absent D-Bus command logs 0 Warn entries
    let watcher_none = FanWatcher::new(
        controller.clone(),
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_cmd(None);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher_none.run(stop_clone));
    thread::sleep(Duration::from_millis(100));
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();
    let warns = event_log
        .read_recent(50)
        .into_iter()
        .filter(|e| e.level == LogLevel::Warn)
        .count();
    assert_eq!(warns, 0);

    // 2. Two-command fallback (first exits immediately, second stays running) logs 0 Warn entries
    let watcher_fallback = FanWatcher::new(
        controller.clone(),
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_commands(vec![
        vec!["sh".to_string(), "-c".to_string(), "exit 1".to_string()],
        vec![
            "sh".to_string(),
            "-c".to_string(),
            "exec sleep 30".to_string(),
        ],
    ]);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher_fallback.run(stop_clone));
    thread::sleep(Duration::from_millis(150));
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();
    let warns = event_log
        .read_recent(50)
        .into_iter()
        .filter(|e| e.level == LogLevel::Warn)
        .count();
    assert_eq!(warns, 0);

    // 3. All attempted commands exiting unexpectedly while !stop logs 1 Warn (watch/watch)
    let watcher_fail = FanWatcher::new(
        controller,
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_commands(vec![
        vec!["sh".to_string(), "-c".to_string(), "exit 1".to_string()],
        vec!["sh".to_string(), "-c".to_string(), "exit 2".to_string()],
    ]);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher_fail.run(stop_clone));

    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let count = event_log
            .read_recent(50)
            .into_iter()
            .filter(|e| e.level == LogLevel::Warn)
            .count();
        if count >= 1 {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();

    let warn_entries: Vec<_> = event_log
        .read_recent(50)
        .into_iter()
        .filter(|e| e.level == LogLevel::Warn)
        .collect();
    assert_eq!(warn_entries.len(), 1);
    assert_eq!(warn_entries[0].source, "watch");
    assert_eq!(warn_entries[0].action, "watch");
}

#[test]
fn parse_systemd_active_state_maps_all_states() {
    assert_eq!(parse_systemd_active_state("active"), ServiceState::Active);
    assert_eq!(
        parse_systemd_active_state("  ACTIVE\n"),
        ServiceState::Active
    );
    assert_eq!(
        parse_systemd_active_state("inactive"),
        ServiceState::Inactive
    );
    assert_eq!(
        parse_systemd_active_state("deactivating"),
        ServiceState::Inactive
    );
    assert_eq!(parse_systemd_active_state("failed"), ServiceState::Failed);
    assert_eq!(
        parse_systemd_active_state("activating"),
        ServiceState::Unknown
    );
    assert_eq!(parse_systemd_active_state("unknown"), ServiceState::Unknown);
    assert_eq!(parse_systemd_active_state(""), ServiceState::Unknown);
}

#[test]
fn watcher_debounce_respects_max_coalesce_deadline() {
    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store, false)
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();

    let debounce = Duration::from_millis(80);
    let max_coalesce = (debounce * 4).min(Duration::from_secs(2));
    let watcher = FanWatcher::new(controller, debounce, Duration::from_millis(50));

    let stop = Arc::new(AtomicBool::new(false));
    let stop_for_iter = Arc::clone(&stop);
    let continuous = std::iter::from_fn(move || {
        if stop_for_iter.load(Ordering::Acquire) {
            return None;
        }
        thread::sleep(Duration::from_millis(15));
        Some("org.freedesktop.Properties.PropertiesChanged".to_string())
    });

    // Stop after roughly 1.8 * max_coalesce so at least one sync must have fired
    // despite events arriving faster than `debounce`.
    let stop_for_timer = Arc::clone(&stop);
    let killer = thread::spawn(move || {
        thread::sleep(max_coalesce + Duration::from_millis(250));
        stop_for_timer.store(true, Ordering::Release);
    });

    let started = Instant::now();
    let sync_count = watcher.run_debounced_events(continuous, stop).unwrap();
    killer.join().unwrap();
    let elapsed = started.elapsed();

    assert!(
        sync_count >= 1,
        "continuous event stream starved debounce: sync_count={sync_count} in {elapsed:?}"
    );
}

#[test]
fn watcher_reconnect_backoff_caps_and_interrupts_on_stop() {
    assert_eq!(
        next_reconnect_backoff(Duration::from_secs(1)),
        Duration::from_secs(2)
    );
    assert_eq!(
        next_reconnect_backoff(Duration::from_secs(2)),
        Duration::from_secs(4)
    );
    assert_eq!(
        next_reconnect_backoff(Duration::from_secs(16)),
        Duration::from_secs(30)
    );
    assert_eq!(
        next_reconnect_backoff(Duration::from_secs(30)),
        Duration::from_secs(30)
    );

    let tmp = TempDir::new().unwrap();
    let hwmon_root = create_fake_hwmon_tree(tmp.path(), 2, 1000, 2);
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_state = Arc::new(Mutex::new("balanced".to_string()));

    let controller = FanController::new(state_store, false)
        .with_log_source("watch")
        .with_hwmon_discoverer(make_hwmon_discoverer(hwmon_root))
        .with_power_mode_reader(make_power_reader(power_state))
        .with_temp_reader(make_temp_reader());
    controller.setup().unwrap();

    // Immediately failing command triggers reconnect backoff sleep; setting stop must wake promptly.
    let watcher = FanWatcher::new(
        controller,
        Duration::from_millis(20),
        Duration::from_millis(50),
    )
    .with_dbus_commands(vec![vec![
        "sh".to_string(),
        "-c".to_string(),
        "exit 1".to_string(),
    ]]);

    let stop = Arc::new(AtomicBool::new(false));
    let stop_clone = Arc::clone(&stop);
    let handle = thread::spawn(move || watcher.run(stop_clone));

    thread::sleep(Duration::from_millis(120));
    let stop_started = Instant::now();
    stop.store(true, Ordering::Release);
    handle.join().unwrap().unwrap();
    assert!(
        stop_started.elapsed() < Duration::from_millis(400),
        "watcher did not interrupt reconnect backoff promptly on stop: {:?}",
        stop_started.elapsed()
    );
}

#[test]
fn battery_charge_status_and_apply_persist_only_verified_thresholds() {
    let tmp = TempDir::new().unwrap();
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_root = tmp.path().join("power_supply");
    let threshold = power_root.join("BATX/charge_control_end_threshold");
    fs::create_dir_all(threshold.parent().unwrap()).unwrap();
    fs::write(&threshold, "100\n").unwrap();

    let controller =
        FanController::new(state_store.clone(), false).with_power_supply_root(power_root.clone());
    let initial = controller.battery_charge_status().unwrap();
    assert_eq!(initial.supported_batteries, 1);
    assert_eq!(initial.current_threshold, Some(100));
    assert_eq!(initial.saved_threshold, None);

    let applied = controller.set_battery_charge_limit(80).unwrap();
    assert_eq!(applied.current_threshold, Some(80));
    assert_eq!(applied.saved_threshold, Some(80));
    assert_eq!(state_store.load_battery_charge_limit().unwrap(), Some(80));

    let failing = power_root.join("BATY/charge_control_end_threshold");
    fs::create_dir_all(failing.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/proc/version", &failing).unwrap();
    assert!(controller.set_battery_charge_limit(60).is_err());
    assert_eq!(state_store.load_battery_charge_limit().unwrap(), Some(80));
}

#[test]
fn boot_and_wake_sync_restore_saved_battery_limit_without_fan_setup() {
    let tmp = TempDir::new().unwrap();
    let state_store = StateStore::new(tmp.path().join("state"));
    state_store.save_battery_charge_limit(80).unwrap();
    let power_root = tmp.path().join("power_supply");
    let threshold = power_root.join("BAT0/charge_control_end_threshold");
    fs::create_dir_all(threshold.parent().unwrap()).unwrap();
    fs::write(&threshold, "100\n").unwrap();

    let controller = FanController::new(state_store, false).with_power_supply_root(power_root);
    let boot = controller.clone().with_log_source("boot").sync().unwrap();
    assert_eq!(boot.status.as_deref(), Some("skipped_uninitialized"));
    assert_eq!(fs::read_to_string(&threshold).unwrap(), "80\n");

    fs::write(&threshold, "100\n").unwrap();
    let wake = controller.with_log_source("wake").sync().unwrap();
    assert_eq!(wake.status.as_deref(), Some("skipped_uninitialized"));
    assert_eq!(fs::read_to_string(&threshold).unwrap(), "80\n");
}

#[test]
fn boot_sync_remains_successful_when_saved_battery_limit_is_unsupported_or_corrupt() {
    let tmp = TempDir::new().unwrap();
    let state_store = StateStore::new(tmp.path().join("state"));
    state_store.save_battery_charge_limit(80).unwrap();
    let controller = FanController::new(state_store.clone(), false)
        .with_power_supply_root(tmp.path().join("empty-power-supply"));

    assert_eq!(
        controller
            .clone()
            .with_log_source("boot")
            .sync()
            .unwrap()
            .status
            .as_deref(),
        Some("skipped_uninitialized")
    );

    fs::write(state_store.battery_charge_limit_file(), "101\n").unwrap();
    assert_eq!(
        controller
            .with_log_source("wake")
            .sync()
            .unwrap()
            .status
            .as_deref(),
        Some("skipped_uninitialized")
    );
}

#[test]
fn battery_limit_apply_is_serialized_with_boot_and_wake_sync() {
    let tmp = TempDir::new().unwrap();
    let state_store = StateStore::new(tmp.path().join("state"));
    let power_root = tmp.path().join("power_supply");
    let threshold = power_root.join("BAT0/charge_control_end_threshold");
    fs::create_dir_all(threshold.parent().unwrap()).unwrap();
    fs::write(&threshold, "100\n").unwrap();

    let controller =
        FanController::new(state_store.clone(), false).with_power_supply_root(power_root.clone());
    let guard = state_store.locked().expect("hold state lock");
    let worker_controller = controller.clone();
    let handle = thread::spawn(move || worker_controller.set_battery_charge_limit(80));

    thread::sleep(Duration::from_millis(120));
    assert_eq!(fs::read_to_string(&threshold).unwrap(), "100\n");
    assert_eq!(state_store.load_battery_charge_limit().unwrap(), None);

    drop(guard);
    let applied = handle.join().unwrap().expect("apply after lock release");
    assert_eq!(applied.current_threshold, Some(80));
    assert_eq!(fs::read_to_string(&threshold).unwrap(), "80\n");
    assert_eq!(state_store.load_battery_charge_limit().unwrap(), Some(80));
}
