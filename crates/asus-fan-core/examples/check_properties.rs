//! 100x explicit-state BFS property checker driving real `asus-fan-core` code.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use asus_fan_core::controller::FanController;
use asus_fan_core::curves::{
    generate_custom_profiles, interpolate_pwm, parse_and_validate_profile_import, pct_to_pwm,
    serialize_profile_export, validate_curve, validate_curve_above_factory,
};
use asus_fan_core::error::AsusFanError;
use asus_fan_core::event_log::{EventLog, LogLevel, MAX_LOG_ENTRIES};
use asus_fan_core::hwmon::{discover_hwmon, read_channel_curve, read_enable};
use asus_fan_core::power_mode::{
    normalize_power_mode, read_system_power_mode, resolve_target_profile, SYSTEM_POWER_MODES,
    USER_MODES,
};
use asus_fan_core::state::StateStore;
use asus_fan_core::updater::{
    parse_sha256_for_asset, validate_initial_download_url, validate_redirect_url,
    verify_sha256_bytes, write_verified_install_script, GITHUB_DOWNLOAD_PREFIX,
    INSTALL_SCRIPT_ASSET_NAME,
};
use sha2::{Digest, Sha256};

const FACTORY_PWM1: [(i32, i32); 8] = [
    (20, 28),
    (48, 40),
    (51, 48),
    (54, 58),
    (57, 71),
    (61, 102),
    (65, 119),
    (98, 135),
];
const FACTORY_PWM2: [(i32, i32); 8] = [
    (20, 35),
    (48, 53),
    (51, 63),
    (54, 71),
    (57, 86),
    (61, 112),
    (65, 130),
    (98, 155),
];
const HOT_FACTORY_PWM: [(i32, i32); 8] = [
    (20, 90),
    (45, 140),
    (52, 175),
    (58, 195),
    (64, 210),
    (70, 225),
    (78, 240),
    (95, 255),
];
const DIRTY_CUSTOM_PWM1: [(i32, i32); 8] = [
    (30, 80),
    (45, 120),
    (52, 150),
    (58, 180),
    (64, 200),
    (70, 220),
    (78, 240),
    (85, 255),
];
const DIRTY_CUSTOM_PWM2: [(i32, i32); 8] = [
    (30, 85),
    (45, 125),
    (52, 155),
    (58, 185),
    (64, 205),
    (70, 225),
    (78, 245),
    (85, 255),
];

const PROPERTY_IDS: [&str; 6] = [
    "state-domains",
    "transition-coverage",
    "strict-preconditions",
    "pinned-postconditions",
    "core-invariants",
    "system-liveness",
];

type ProfileMap = BTreeMap<String, BTreeMap<String, Vec<(i32, i32)>>>;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct ModelState {
    initialized: bool,
    factory_exists: bool,
    user_mode: Option<String>,
    system_power_mode: String,
    hwmon_enable: i32,
    applied_profile: String,
}

struct Sandbox {
    hw_dir: PathBuf,
    profile_file: PathBuf,
    store: StateStore,
    ctl: FanController,
}

fn factory_curves_2fan() -> BTreeMap<String, Vec<(i32, i32)>> {
    BTreeMap::from([
        ("pwm1".to_string(), FACTORY_PWM1.to_vec()),
        ("pwm2".to_string(), FACTORY_PWM2.to_vec()),
    ])
}

fn setup_sandbox(base_dir: &Path, state: &ModelState, profiles: &ProfileMap) -> Sandbox {
    if base_dir.exists() {
        fs::remove_dir_all(base_dir).expect("remove sandbox dir");
    }
    let hwmon_root = base_dir.join("hwmon");
    let hw_dir = hwmon_root.join("hwmon8");
    fs::create_dir_all(&hw_dir).expect("create hwmon8");
    fs::write(hw_dir.join("name"), "asus_custom_fan_curve\n").expect("write name");

    let state_dir = base_dir.join("state");
    let store = StateStore::new(&state_dir);

    let factory_curves = factory_curves_2fan();

    if state.factory_exists {
        store
            .save_factory_default(&factory_curves, 1, &state.system_power_mode)
            .expect("save factory default");
    }
    if state.initialized {
        store.save_profiles(profiles).expect("save profiles");
        let mode = state
            .user_mode
            .as_deref()
            .expect("initialized state has user_mode");
        store.save_config(mode).expect("save config");
    }

    let hw_curves = match state.applied_profile.as_str() {
        "quiet" | "balanced" | "performance" | "user1" | "user2" => {
            profiles[&state.applied_profile].clone()
        }
        "dirty" => BTreeMap::from([
            ("pwm1".to_string(), DIRTY_CUSTOM_PWM1.to_vec()),
            ("pwm2".to_string(), DIRTY_CUSTOM_PWM2.to_vec()),
        ]),
        _ => factory_curves,
    };

    for ch in ["pwm1", "pwm2"] {
        for (idx, &(temp_c, pwm_val)) in hw_curves[ch].iter().enumerate() {
            let point = idx + 1;
            fs::write(
                hw_dir.join(format!("{ch}_auto_point{point}_temp")),
                format!("{temp_c}\n"),
            )
            .expect("write temp point");
            fs::write(
                hw_dir.join(format!("{ch}_auto_point{point}_pwm")),
                format!("{pwm_val}\n"),
            )
            .expect("write pwm point");
        }
        fs::write(
            hw_dir.join(format!("{ch}_enable")),
            format!("{}\n", state.hwmon_enable),
        )
        .expect("write enable");
    }

    let profile_file = base_dir.join("platform_profile");
    fs::write(&profile_file, format!("{}\n", state.system_power_mode))
        .expect("write platform_profile");

    let hw_env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        hw_dir.display().to_string(),
    )]);
    let pm_env = HashMap::from([(
        "ASUS_FAN_PLATFORM_PROFILE_FILE".to_string(),
        profile_file.display().to_string(),
    )]);
    let hwmon_root_clone = hwmon_root.clone();

    let ctl = FanController::new(store.clone(), false)
        .with_hwmon_discoverer(Arc::new(move || discover_hwmon(&hwmon_root_clone, &hw_env)))
        .with_power_mode_reader(Arc::new(move || read_system_power_mode(&pm_env, None)));

    Sandbox {
        hw_dir,
        profile_file,
        store,
        ctl,
    }
}

fn classify_hwmon_profile(hw_dir: &Path, profiles: &ProfileMap) -> Result<String, String> {
    let env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        hw_dir.display().to_string(),
    )]);
    let hwmon_root = hw_dir.parent().unwrap_or(hw_dir);
    let dev = discover_hwmon(hwmon_root, &env).map_err(|e| e.to_string())?;
    let p1 = read_channel_curve(&dev, "pwm1").map_err(|e| e.to_string())?;
    let p2 = read_channel_curve(&dev, "pwm2").map_err(|e| e.to_string())?;
    if p1 == FACTORY_PWM1 && p2 == FACTORY_PWM2 {
        return Ok("factory".to_string());
    }
    for name in ["quiet", "balanced", "performance", "user1", "user2"] {
        if p1 == profiles[name]["pwm1"] && p2 == profiles[name]["pwm2"] {
            return Ok(name.to_string());
        }
    }
    Ok("dirty".to_string())
}

fn observe_state(sb: &Sandbox, profiles: &ProfileMap) -> Result<ModelState, String> {
    let initialized = sb.store.is_initialized();
    let factory_exists = sb.store.has_factory_default();
    let user_mode = if initialized {
        Some(sb.store.load_config().map_err(|e| e.to_string())?.mode)
    } else {
        None
    };
    let pm_env = HashMap::from([(
        "ASUS_FAN_PLATFORM_PROFILE_FILE".to_string(),
        sb.profile_file.display().to_string(),
    )]);
    let (sys_mode, _) = read_system_power_mode(&pm_env, None);

    let hw_env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        sb.hw_dir.display().to_string(),
    )]);
    let hwmon_root = sb.hw_dir.parent().unwrap_or(&sb.hw_dir);
    let dev = discover_hwmon(hwmon_root, &hw_env).map_err(|e| e.to_string())?;
    let e1 = read_enable(&dev, "pwm1").map_err(|e| e.to_string())?;
    let e2 = read_enable(&dev, "pwm2").map_err(|e| e.to_string())?;
    if e1 != e2 {
        return Err(format!("Divergent channel enables: pwm1={e1}, pwm2={e2}"));
    }
    let applied_profile = classify_hwmon_profile(&sb.hw_dir, profiles)?;

    Ok(ModelState {
        initialized,
        factory_exists,
        user_mode,
        system_power_mode: sys_mode,
        hwmon_enable: e1,
        applied_profile,
    })
}

fn push_failure(failures: &mut BTreeMap<&'static str, Vec<String>>, id: &'static str, msg: String) {
    failures.entry(id).or_default().push(msg);
}

fn classify_action_error(
    failures: &mut BTreeMap<&'static str, Vec<String>>,
    action: &str,
    cur: &ModelState,
    err: &AsusFanError,
) {
    let text = err.to_string();
    if text.contains("Invalid enable value") {
        push_failure(
            failures,
            "state-domains",
            format!("{action} attempted invalid enable domain in {cur:?}: {text}"),
        );
    } else {
        push_failure(
            failures,
            "pinned-postconditions",
            format!("{action} unexpectedly failed in {cur:?}: {text}"),
        );
    }
}

fn check_domain_and_curve_invariants(failures: &mut BTreeMap<&'static str, Vec<String>>) {
    // Value boundaries for pct_to_pwm
    for bad in [-1, 101, -100, 255] {
        if pct_to_pwm(bad).is_ok() {
            push_failure(
                failures,
                "strict-preconditions",
                format!("pct_to_pwm accepted invalid value {bad}"),
            );
        }
    }
    if pct_to_pwm(0).ok() != Some(0) || pct_to_pwm(100).ok() != Some(255) {
        push_failure(
            failures,
            "pinned-postconditions",
            "pct_to_pwm boundary mismatch for 0/100".to_string(),
        );
    }

    // KDE Power Save & alias normalization
    for (raw, expected) in [
        ("Power Save", "quiet"),
        ("power-saver", "quiet"),
        ("powersave", "quiet"),
        ("low-power", "quiet"),
        ("quiet", "quiet"),
        ("balanced", "balanced"),
        ("performance", "performance"),
    ] {
        let got = normalize_power_mode(Some(raw));
        if got != expected {
            push_failure(
                failures,
                "core-invariants",
                format!("normalize_power_mode({raw:?}) returned {got:?}, expected {expected:?}"),
            );
        }
    }

    // Auto-lift safety floor check across 1-fan, 2-fan (GA401IV), 3-fan, and hot factory curves
    let configs = [
        (
            "one-fan",
            BTreeMap::from([("pwm1".to_string(), FACTORY_PWM1.to_vec())]),
        ),
        ("ga401iv", factory_curves_2fan()),
        (
            "three-fan",
            BTreeMap::from([
                ("pwm1".to_string(), FACTORY_PWM1.to_vec()),
                ("pwm2".to_string(), FACTORY_PWM2.to_vec()),
                ("pwm3".to_string(), FACTORY_PWM1.to_vec()),
            ]),
        ),
        (
            "hot",
            BTreeMap::from([
                ("pwm1".to_string(), HOT_FACTORY_PWM.to_vec()),
                ("pwm2".to_string(), HOT_FACTORY_PWM.to_vec()),
            ]),
        ),
    ];

    for (label, fac) in configs {
        let profs = match generate_custom_profiles(&fac) {
            Ok(p) => p,
            Err(err) => {
                push_failure(
                    failures,
                    "core-invariants",
                    format!("generate_custom_profiles({label}) failed: {err}"),
                );
                continue;
            }
        };
        for (ch, fac_curve) in &fac {
            let bal = match validate_curve(&profs["balanced"][ch]) {
                Ok(c) => c,
                Err(err) => {
                    push_failure(
                        failures,
                        "core-invariants",
                        format!("invalid balanced curve ({label}/{ch}): {err}"),
                    );
                    continue;
                }
            };
            let perf = match validate_curve(&profs["performance"][ch]) {
                Ok(c) => c,
                Err(err) => {
                    push_failure(
                        failures,
                        "core-invariants",
                        format!("invalid performance curve ({label}/{ch}): {err}"),
                    );
                    continue;
                }
            };
            for &(t, p) in &bal {
                let floor = interpolate_pwm(fac_curve, t).unwrap_or(i32::MAX);
                if p < floor {
                    push_failure(
                        failures,
                        "core-invariants",
                        format!(
                            "Auto-lift invariant broken ({label}/{ch}): balanced({t}C)={p} < factory({floor})"
                        ),
                    );
                }
            }
            for &(t, p) in &perf {
                let fac_floor = interpolate_pwm(fac_curve, t).unwrap_or(i32::MAX);
                let bal_floor = interpolate_pwm(&bal, t).unwrap_or(i32::MAX);
                if p < fac_floor || p < bal_floor {
                    push_failure(
                        failures,
                        "core-invariants",
                        format!(
                            "Auto-lift invariant broken ({label}/{ch}): performance({t}C)={p} < floor({fac_floor}/{bal_floor})"
                        ),
                    );
                }
            }
        }
    }

    // Strict factory-floor validation for custom profiles (rejects 1 PWM below floor)
    let factory_ref = FACTORY_PWM1.to_vec();
    if validate_curve_above_factory(&factory_ref, &factory_ref).is_err() {
        push_failure(
            failures,
            "core-invariants",
            "validate_curve_above_factory rejected exact factory curve".to_string(),
        );
    }
    let mut below_factory = factory_ref.clone();
    below_factory[0].1 -= 1;
    if validate_curve_above_factory(&below_factory, &factory_ref).is_ok() {
        push_failure(
            failures,
            "core-invariants",
            "validate_curve_above_factory accepted curve 1 PWM below factory floor".to_string(),
        );
    }

    // JSON profile import floor validation (rejects 1 PWM below factory floor)
    let import_channels = vec!["pwm1".to_string()];
    let factory_map = BTreeMap::from([("pwm1".to_string(), factory_ref.clone())]);
    let below_factory_map = BTreeMap::from([("pwm1".to_string(), below_factory.clone())]);
    match serialize_profile_export("user1", &import_channels, &below_factory_map) {
        Ok(json_bytes) => {
            if parse_and_validate_profile_import(&json_bytes, &import_channels, &factory_map)
                .is_ok()
            {
                push_failure(
                    failures,
                    "core-invariants",
                    "parse_and_validate_profile_import accepted curve 1 PWM below factory floor"
                        .to_string(),
                );
            }
        }
        Err(err) => push_failure(
            failures,
            "core-invariants",
            format!("serialize_profile_export failed for below-factory monotonic curve: {err}"),
        ),
    }

    // EventLog cap and dry_run write suppression check
    let log_tmp = tempfile::tempdir().expect("create event log tempdir");
    let event_log = EventLog::new(log_tmp.path());
    for i in 0..(MAX_LOG_ENTRIES + 5) {
        event_log.append(LogLevel::Info, "verify", "cap", format!("entry {i}"));
    }
    let recent = event_log.read_recent(MAX_LOG_ENTRIES + 50);
    if recent.len() != MAX_LOG_ENTRIES {
        push_failure(
            failures,
            "core-invariants",
            format!(
                "EventLog retained {} entries, expected cap {MAX_LOG_ENTRIES}",
                recent.len()
            ),
        );
    } else {
        let expected_newest = format!("entry {}", MAX_LOG_ENTRIES + 4);
        if recent[0].message != expected_newest {
            push_failure(
                failures,
                "core-invariants",
                format!(
                    "EventLog newest entry mismatch: got {:?}, expected {expected_newest:?}",
                    recent[0].message
                ),
            );
        }
    }

    let dry_tmp = tempfile::tempdir().expect("create dry_run tempdir");
    let dry_hw_root = dry_tmp.path().join("hwmon");
    let dry_hw_dir = dry_hw_root.join("hwmon8");
    fs::create_dir_all(&dry_hw_dir).expect("create dry hwmon8");
    fs::write(dry_hw_dir.join("name"), "asus_custom_fan_curve\n").expect("write dry name");
    for (idx, &(t, p)) in FACTORY_PWM1.iter().enumerate() {
        let pt = idx + 1;
        fs::write(
            dry_hw_dir.join(format!("pwm1_auto_point{pt}_temp")),
            format!("{t}\n"),
        )
        .expect("write dry temp");
        fs::write(
            dry_hw_dir.join(format!("pwm1_auto_point{pt}_pwm")),
            format!("{p}\n"),
        )
        .expect("write dry pwm");
    }
    fs::write(dry_hw_dir.join("pwm1_enable"), "2\n").expect("write dry enable");
    let dry_profile_file = dry_tmp.path().join("platform_profile");
    fs::write(&dry_profile_file, "balanced\n").expect("write dry platform_profile");
    let dry_hw_env = HashMap::from([(
        "ASUS_FAN_HWMON_DIR".to_string(),
        dry_hw_dir.display().to_string(),
    )]);
    let dry_pm_env = HashMap::from([(
        "ASUS_FAN_PLATFORM_PROFILE_FILE".to_string(),
        dry_profile_file.display().to_string(),
    )]);
    let dry_store = StateStore::new(dry_tmp.path().join("state"));
    let dry_ctl = FanController::new(dry_store, true)
        .with_hwmon_discoverer(Arc::new(move || discover_hwmon(&dry_hw_root, &dry_hw_env)))
        .with_power_mode_reader(Arc::new(move || read_system_power_mode(&dry_pm_env, None)));
    let _ = dry_ctl.setup();
    let _ = dry_ctl.set_mode("balanced");
    let _ = dry_ctl.sync();
    let _ = dry_ctl.reset();
    if dry_ctl.event_log().log_file().exists() {
        push_failure(
            failures,
            "core-invariants",
            "EventLog wrote events.log while dry_run=true".to_string(),
        );
    }
}

fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn check_updater_invariants(failures: &mut BTreeMap<&'static str, Vec<String>>) {
    let valid_url = format!("{GITHUB_DOWNLOAD_PREFIX}v0.4.0/{INSTALL_SCRIPT_ASSET_NAME}");
    if let Err(err) = validate_initial_download_url(&valid_url) {
        push_failure(
            failures,
            "core-invariants",
            format!("validate_initial_download_url rejected valid URL {valid_url}: {err}"),
        );
    }

    for bad_url in [
        "http://github.com/mriza/asus-fan-setting/releases/download/v0.4.0/install.sh",
        "https://evil.example/mriza/asus-fan-setting/releases/download/v0.4.0/install.sh",
        "https://github.com/other/repo/releases/download/v0.4.0/install.sh",
        "https://github.com/mriza/asus-fan-setting/releases/download/v0.4.0/../evil/install.sh",
    ] {
        if validate_initial_download_url(bad_url).is_ok() {
            push_failure(
                failures,
                "core-invariants",
                format!("validate_initial_download_url accepted unsafe URL {bad_url}"),
            );
        }
    }

    for allowed_redirect in [
        "https://github.com/mriza/asus-fan-setting/releases/download/v0.4.0/install.sh",
        "https://objects.githubusercontent.com/github-production-release-asset/12345",
    ] {
        if let Err(err) = validate_redirect_url(allowed_redirect) {
            push_failure(
                failures,
                "core-invariants",
                format!("validate_redirect_url rejected valid host {allowed_redirect}: {err}"),
            );
        }
    }

    for bad_redirect in [
        "http://github.com/mriza/asus-fan-setting/releases/download/v0.4.0/install.sh",
        "http://objects.githubusercontent.com/asset",
        "https://evil.example/install.sh",
        "https://github.com.evil.example/install.sh",
    ] {
        if validate_redirect_url(bad_redirect).is_ok() {
            push_failure(
                failures,
                "core-invariants",
                format!("validate_redirect_url accepted untrusted redirect {bad_redirect}"),
            );
        }
    }

    // SHA-256 verification and verified install script write gate
    let good_script = b"#!/usr/bin/env bash\necho ok\n";
    let good_digest = sha256_hex(good_script);
    let checksums = format!(
        "{good_digest}  {INSTALL_SCRIPT_ASSET_NAME}\n{}  asus-fan-setting-v0.4.0-linux-x86_64.tar.gz\n",
        "0".repeat(64)
    );

    if parse_sha256_for_asset(&checksums, INSTALL_SCRIPT_ASSET_NAME)
        .ok()
        .as_deref()
        != Some(good_digest.as_str())
    {
        push_failure(
            failures,
            "core-invariants",
            "parse_sha256_for_asset failed to return expected digest".to_string(),
        );
    }
    if verify_sha256_bytes(good_script, &good_digest).is_err() {
        push_failure(
            failures,
            "core-invariants",
            "verify_sha256_bytes rejected valid bytes".to_string(),
        );
    }
    if verify_sha256_bytes(b"#!/usr/bin/env bash\necho tampered\n", &good_digest).is_ok() {
        push_failure(
            failures,
            "core-invariants",
            "verify_sha256_bytes accepted tampered bytes".to_string(),
        );
    }
    if parse_sha256_for_asset(
        &format!("{}  other.tar.gz\n", "a".repeat(64)),
        INSTALL_SCRIPT_ASSET_NAME,
    )
    .is_ok()
    {
        push_failure(
            failures,
            "core-invariants",
            "parse_sha256_for_asset accepted missing install.sh entry".to_string(),
        );
    }

    let tmp_good = tempfile::tempdir().expect("create tempdir");
    match write_verified_install_script(good_script, &checksums, tmp_good.path()) {
        Ok(path) => {
            let mode = fs::metadata(&path)
                .map(|m| m.permissions().mode() & 0o777)
                .unwrap_or(0);
            if mode != 0o700 {
                push_failure(
                    failures,
                    "core-invariants",
                    format!("verified install.sh mode is {mode:o}, expected 700"),
                );
            }
        }
        Err(err) => push_failure(
            failures,
            "core-invariants",
            format!("write_verified_install_script failed for valid script: {err}"),
        ),
    }

    let tmp_bad = tempfile::tempdir().expect("create tempdir");
    if write_verified_install_script(b"evil", &checksums, tmp_bad.path()).is_ok() {
        push_failure(
            failures,
            "core-invariants",
            "write_verified_install_script wrote unverified script bytes".to_string(),
        );
    } else if tmp_bad.path().join(INSTALL_SCRIPT_ASSET_NAME).exists() {
        push_failure(
            failures,
            "core-invariants",
            "write_verified_install_script left install.sh on disk after checksum failure"
                .to_string(),
        );
    }

    let conflicting = format!(
        "{good_digest}  {INSTALL_SCRIPT_ASSET_NAME}\n{}  {INSTALL_SCRIPT_ASSET_NAME}\n",
        "f".repeat(64)
    );
    if parse_sha256_for_asset(&conflicting, INSTALL_SCRIPT_ASSET_NAME).is_ok() {
        push_failure(
            failures,
            "core-invariants",
            "parse_sha256_for_asset accepted conflicting duplicate entries".to_string(),
        );
    }
}

fn run_verification(target_property: Option<&str>) -> i32 {
    if let Some(pid) = target_property {
        if !PROPERTY_IDS.contains(&pid) {
            eprintln!("ERROR: unknown property {pid:?}");
            return 2;
        }
    }

    let mut failures: BTreeMap<&'static str, Vec<String>> =
        PROPERTY_IDS.iter().map(|&id| (id, Vec::new())).collect();

    check_domain_and_curve_invariants(&mut failures);
    check_updater_invariants(&mut failures);

    let mut base_profiles =
        generate_custom_profiles(&factory_curves_2fan()).expect("generate base profiles");
    // Give user1/user2 distinct valid curves above the factory floor so hwmon
    // classification uniquely identifies all 7 user modes.
    for name in ["user1", "user2"] {
        if let Some(pwm1) = base_profiles.get_mut(name).and_then(|m| m.get_mut("pwm1")) {
            pwm1[0].1 += 1;
        }
    }

    let mut init_states = Vec::new();
    for factory_exists in [false, true] {
        for sys_mode in SYSTEM_POWER_MODES {
            init_states.push(ModelState {
                initialized: false,
                factory_exists,
                user_mode: None,
                system_power_mode: sys_mode.to_string(),
                hwmon_enable: 2,
                applied_profile: "factory".to_string(),
            });
        }
    }

    let mut visited: BTreeSet<ModelState> = init_states.iter().cloned().collect();
    let mut queue: VecDeque<ModelState> = init_states.into_iter().collect();
    let mut edges: BTreeMap<ModelState, BTreeMap<String, ModelState>> = BTreeMap::new();
    let mut transition_count: usize = 0;
    let mut seen_actions: BTreeSet<String> = BTreeSet::new();

    let tmp_dir = tempfile::tempdir().expect("create sandbox tempdir");
    let sandbox_dir = tmp_dir.path().join("sandbox");

    while let Some(cur) = queue.pop_front() {
        edges.entry(cur.clone()).or_default();

        // Validate state domains
        if !SYSTEM_POWER_MODES.contains(&cur.system_power_mode.as_str()) {
            push_failure(
                &mut failures,
                "state-domains",
                format!("Invalid system_power_mode: {cur:?}"),
            );
        }
        if cur.initialized {
            match cur.user_mode.as_deref() {
                Some(m) if USER_MODES.contains(&m) => {}
                _ => push_failure(
                    &mut failures,
                    "state-domains",
                    format!("Invalid user_mode when initialized: {cur:?}"),
                ),
            }
        } else if cur.user_mode.is_some() {
            push_failure(
                &mut failures,
                "state-domains",
                format!("Uninitialized state has user_mode: {cur:?}"),
            );
        }
        if cur.hwmon_enable != 1 && cur.hwmon_enable != 2 {
            push_failure(
                &mut failures,
                "state-domains",
                format!("Invalid hwmon_enable: {cur:?}"),
            );
        }

        // Build full action list including valid & invalid inputs
        let mut actions: Vec<(String, Option<&str>)> = vec![
            ("setup".to_string(), None),
            ("sync".to_string(), None),
            ("reset".to_string(), None),
        ];
        for m in USER_MODES.iter().copied().chain(["invalid", ""]) {
            actions.push((format!("set_mode:{m}"), Some(m)));
        }
        for pm in SYSTEM_POWER_MODES {
            actions.push((format!("sys_power:{pm}"), Some(pm)));
        }

        for (action_name, arg) in actions {
            transition_count += 1;
            seen_actions.insert(action_name.clone());
            let sb = setup_sandbox(&sandbox_dir, &cur, &base_profiles);
            let before_sys_mode = cur.system_power_mode.clone();

            if action_name == "setup" {
                if cur.initialized {
                    match sb.ctl.setup() {
                        Err(AsusFanError::AlreadyInitialized(_)) => {}
                        Ok(_) => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("setup allowed when already initialized: {cur:?}"),
                        ),
                        Err(other) => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("setup returned wrong error when initialized: {other}"),
                        ),
                    }
                    match observe_state(&sb, &base_profiles) {
                        Ok(after) if after != cur => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("Refused setup mutated state: {cur:?} -> {after:?}"),
                        ),
                        Err(err) => push_failure(&mut failures, "state-domains", err),
                        Ok(_) => {}
                    }
                } else {
                    match sb.ctl.setup() {
                        Ok(res) => match observe_state(&sb, &base_profiles) {
                            Ok(after) => {
                                if !(after.initialized
                                    && after.factory_exists
                                    && after.user_mode.as_deref() == Some("factory")
                                    && after.hwmon_enable == 2
                                    && after.applied_profile == "factory"
                                    && res.mode.as_deref() == Some("factory"))
                                {
                                    push_failure(
                                        &mut failures,
                                        "pinned-postconditions",
                                        format!("setup postcondition failed: {cur:?} -> {after:?}"),
                                    );
                                }
                                if after.system_power_mode != before_sys_mode {
                                    push_failure(
                                        &mut failures,
                                        "core-invariants",
                                        format!(
                                            "setup mutated system_power_mode: {before_sys_mode} -> {}",
                                            after.system_power_mode
                                        ),
                                    );
                                }
                                edges
                                    .entry(cur.clone())
                                    .or_default()
                                    .insert(action_name.clone(), after.clone());
                                if visited.insert(after.clone()) {
                                    queue.push_back(after);
                                }
                            }
                            Err(err) => push_failure(&mut failures, "state-domains", err),
                        },
                        Err(err) => classify_action_error(&mut failures, "setup", &cur, &err),
                    }
                }
            } else if action_name.starts_with("set_mode:") {
                let mode_arg = arg.unwrap_or("");
                let allowed = cur.initialized && USER_MODES.contains(&mode_arg);
                if !allowed {
                    let expect_invalid = !USER_MODES.contains(&mode_arg);
                    match sb.ctl.set_mode(mode_arg) {
                        Err(AsusFanError::InvalidMode(_)) if expect_invalid => {}
                        Err(AsusFanError::NotInitialized(_)) if !expect_invalid => {}
                        Ok(_) => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("set_mode({mode_arg:?}) allowed in state {cur:?}"),
                        ),
                        Err(other) => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!(
                                "set_mode({mode_arg:?}) returned wrong error in {cur:?}: {other}"
                            ),
                        ),
                    }
                    match observe_state(&sb, &base_profiles) {
                        Ok(after) if after != cur => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!(
                                "Refused set_mode({mode_arg:?}) mutated state: {cur:?} -> {after:?}"
                            ),
                        ),
                        Err(err) => push_failure(&mut failures, "state-domains", err),
                        Ok(_) => {}
                    }
                } else {
                    match sb.ctl.set_mode(mode_arg) {
                        Ok(res) => match observe_state(&sb, &base_profiles) {
                            Ok(after) => {
                                let exp_profile =
                                    resolve_target_profile(mode_arg, &cur.system_power_mode)
                                        .unwrap_or_default();
                                let exp_enable = if exp_profile == "factory" { 2 } else { 1 };
                                if !(after.initialized
                                    && after.factory_exists
                                    && after.user_mode.as_deref() == Some(mode_arg)
                                    && after.applied_profile == exp_profile
                                    && after.hwmon_enable == exp_enable
                                    && res.effective_profile.as_deref()
                                        == Some(exp_profile.as_str()))
                                {
                                    push_failure(
                                        &mut failures,
                                        "pinned-postconditions",
                                        format!(
                                            "set_mode({mode_arg}) postcondition failed: {cur:?} -> {after:?}"
                                        ),
                                    );
                                }
                                if after.system_power_mode != before_sys_mode {
                                    push_failure(
                                        &mut failures,
                                        "core-invariants",
                                        format!("set_mode({mode_arg}) mutated system_power_mode!"),
                                    );
                                }
                                edges
                                    .entry(cur.clone())
                                    .or_default()
                                    .insert(action_name.clone(), after.clone());
                                if visited.insert(after.clone()) {
                                    queue.push_back(after);
                                }
                            }
                            Err(err) => push_failure(&mut failures, "state-domains", err),
                        },
                        Err(err) => classify_action_error(
                            &mut failures,
                            &format!("set_mode({mode_arg})"),
                            &cur,
                            &err,
                        ),
                    }
                }
            } else if action_name == "sync" {
                match sb.ctl.sync() {
                    Ok(res) => match observe_state(&sb, &base_profiles) {
                        Ok(after) => {
                            if !cur.initialized {
                                if res.status.as_deref() != Some("skipped_uninitialized")
                                    || after != cur
                                {
                                    push_failure(
                                        &mut failures,
                                        "pinned-postconditions",
                                        format!(
                                            "sync uninitialized changed state or status: {cur:?} -> {after:?}, res={res:?}"
                                        ),
                                    );
                                }
                            } else {
                                let exp_profile = resolve_target_profile(
                                    cur.user_mode.as_deref().unwrap_or("factory"),
                                    &cur.system_power_mode,
                                )
                                .unwrap_or_default();
                                let exp_enable = if exp_profile == "factory" { 2 } else { 1 };
                                if !(after.initialized
                                    && after.user_mode == cur.user_mode
                                    && after.applied_profile == exp_profile
                                    && after.hwmon_enable == exp_enable
                                    && res.status.as_deref() == Some("applied"))
                                {
                                    push_failure(
                                        &mut failures,
                                        "pinned-postconditions",
                                        format!("sync postcondition failed: {cur:?} -> {after:?}"),
                                    );
                                }
                            }
                            if after.system_power_mode != before_sys_mode {
                                push_failure(
                                    &mut failures,
                                    "core-invariants",
                                    "sync mutated system_power_mode!".to_string(),
                                );
                            }
                            edges
                                .entry(cur.clone())
                                .or_default()
                                .insert(action_name.clone(), after.clone());
                            if visited.insert(after.clone()) {
                                queue.push_back(after);
                            }
                        }
                        Err(err) => push_failure(&mut failures, "state-domains", err),
                    },
                    Err(err) => classify_action_error(&mut failures, "sync", &cur, &err),
                }
            } else if action_name == "reset" {
                if !cur.initialized {
                    match sb.ctl.reset() {
                        Err(AsusFanError::NotInitialized(_)) => {}
                        Ok(_) => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("reset allowed when uninitialized: {cur:?}"),
                        ),
                        Err(other) => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("reset returned wrong error when uninitialized: {other}"),
                        ),
                    }
                    match observe_state(&sb, &base_profiles) {
                        Ok(after) if after != cur => push_failure(
                            &mut failures,
                            "strict-preconditions",
                            format!("Refused reset mutated state: {cur:?} -> {after:?}"),
                        ),
                        Err(err) => push_failure(&mut failures, "state-domains", err),
                        Ok(_) => {}
                    }
                } else {
                    match sb.ctl.reset() {
                        Ok(_) => match observe_state(&sb, &base_profiles) {
                            Ok(after) => {
                                if !(!after.initialized
                                    && after.factory_exists
                                    && after.user_mode.is_none()
                                    && after.hwmon_enable == 2
                                    && after.applied_profile == "factory")
                                {
                                    push_failure(
                                        &mut failures,
                                        "pinned-postconditions",
                                        format!("reset postcondition failed: {cur:?} -> {after:?}"),
                                    );
                                }
                                if after.system_power_mode != before_sys_mode {
                                    push_failure(
                                        &mut failures,
                                        "core-invariants",
                                        "reset mutated system_power_mode!".to_string(),
                                    );
                                }
                                edges
                                    .entry(cur.clone())
                                    .or_default()
                                    .insert(action_name.clone(), after.clone());
                                if visited.insert(after.clone()) {
                                    queue.push_back(after);
                                }
                            }
                            Err(err) => push_failure(&mut failures, "state-domains", err),
                        },
                        Err(err) => classify_action_error(&mut failures, "reset", &cur, &err),
                    }
                }
            } else if action_name.starts_with("sys_power:") {
                let new_pm = arg.unwrap_or("balanced");
                // External KDE/kernel switch changes platform_profile and resets hwmon_enable=2
                let nxt = ModelState {
                    initialized: cur.initialized,
                    factory_exists: cur.factory_exists,
                    user_mode: cur.user_mode.clone(),
                    system_power_mode: new_pm.to_string(),
                    hwmon_enable: 2,
                    applied_profile: "factory".to_string(),
                };
                edges
                    .entry(cur.clone())
                    .or_default()
                    .insert(action_name.clone(), nxt.clone());
                if visited.insert(nxt.clone()) {
                    queue.push_back(nxt);
                }
            }
        }

        // Invariant: once factory_exists is true, it stays true in all outgoing transitions
        if cur.factory_exists {
            if let Some(cur_edges) = edges.get(&cur) {
                for (act, nxt) in cur_edges {
                    if !nxt.factory_exists {
                        push_failure(
                            &mut failures,
                            "core-invariants",
                            format!("factory_default.json lost on {act}: {cur:?} -> {nxt:?}"),
                        );
                    }
                }
            }
        }
    }

    // Transition coverage check
    let expected_user_modes: BTreeSet<&str> = [
        "factory",
        "auto",
        "quiet",
        "balanced",
        "performance",
        "user1",
        "user2",
    ]
    .into_iter()
    .collect();
    let actual_user_modes: BTreeSet<&str> = USER_MODES.into_iter().collect();
    if actual_user_modes != expected_user_modes {
        push_failure(
            &mut failures,
            "transition-coverage",
            format!("USER_MODES drift: got {USER_MODES:?}, expected {expected_user_modes:?}"),
        );
    }

    let mut expected_actions: BTreeSet<String> = ["setup", "sync", "reset"]
        .into_iter()
        .map(str::to_string)
        .collect();
    for m in expected_user_modes.iter().copied().chain(["invalid", ""]) {
        expected_actions.insert(format!("set_mode:{m}"));
    }
    for pm in SYSTEM_POWER_MODES {
        expected_actions.insert(format!("sys_power:{pm}"));
    }
    let missing_actions: Vec<String> = expected_actions
        .difference(&seen_actions)
        .cloned()
        .collect();
    if !missing_actions.is_empty() {
        push_failure(
            &mut failures,
            "transition-coverage",
            format!("Unexercised actions: {missing_actions:?}"),
        );
    }

    // Liveness checks over the explored transition graph
    for st in &visited {
        let cur_edges = edges.get(st);
        if !st.initialized {
            let ok = cur_edges
                .and_then(|e| e.get("setup"))
                .is_some_and(|nxt| nxt.initialized);
            if !ok {
                push_failure(
                    &mut failures,
                    "system-liveness",
                    format!(
                        "Liveness failed: uninitialized {st:?} did not reach initialized via setup"
                    ),
                );
            }
        } else {
            let exp_prof = resolve_target_profile(
                st.user_mode.as_deref().unwrap_or("factory"),
                &st.system_power_mode,
            )
            .unwrap_or_default();
            let exp_en = if exp_prof == "factory" { 2 } else { 1 };
            let sync_ok = cur_edges
                .and_then(|e| e.get("sync"))
                .is_some_and(|nxt| nxt.applied_profile == exp_prof && nxt.hwmon_enable == exp_en);
            if !sync_ok {
                push_failure(
                    &mut failures,
                    "system-liveness",
                    format!("Liveness failed: {st:?} did not converge via sync"),
                );
            }
            let reset_ok = cur_edges
                .and_then(|e| e.get("reset"))
                .is_some_and(|nxt| !nxt.initialized && nxt.hwmon_enable == 2);
            if !reset_ok {
                push_failure(
                    &mut failures,
                    "system-liveness",
                    format!("Liveness failed: {st:?} did not restore factory via reset"),
                );
            }
        }
    }

    let ids_to_report: Vec<&'static str> = match target_property {
        Some(pid) => PROPERTY_IDS
            .iter()
            .copied()
            .filter(|&id| id == pid)
            .collect(),
        None => PROPERTY_IDS.to_vec(),
    };

    let mut any_failed = false;
    for pid in ids_to_report {
        let errs = &failures[pid];
        if !errs.is_empty() {
            any_failed = true;
            println!("FAIL [{pid}] ({} issues):", errs.len());
            for err in errs.iter().take(5) {
                println!("  - {err}");
            }
        } else {
            println!(
                "PASS [{pid}] exhaustive over {} states, {} transitions",
                visited.len(),
                transition_count
            );
        }
    }

    if any_failed {
        1
    } else {
        0
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut target_property: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--property" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("ERROR: --property requires a value");
                    std::process::exit(2);
                };
                target_property = Some(val.clone());
                i += 2;
            }
            other if other.starts_with("--property=") => {
                target_property = Some(other.trim_start_matches("--property=").to_string());
                i += 1;
            }
            other => {
                eprintln!("ERROR: unknown argument {other:?}");
                std::process::exit(2);
            }
        }
    }

    let code = run_verification(target_property.as_deref());
    std::process::exit(code);
}
