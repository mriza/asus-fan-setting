use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use asus_fan_core::installer::BASE_SUDOERS_COMMANDS;
use tempfile::TempDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_asusfanctl")
}

fn current_user_and_home() -> (String, String) {
    let user_out = Command::new("id").arg("-un").output().expect("id -un");
    assert!(user_out.status.success(), "id -un failed");
    let user = String::from_utf8(user_out.stdout)
        .expect("utf8 user")
        .trim()
        .to_string();
    assert!(
        !user.is_empty() && user != "root",
        "test must run as non-root"
    );

    let passwd_out = Command::new("getent")
        .args(["passwd", &user])
        .output()
        .expect("getent passwd");
    assert!(passwd_out.status.success(), "getent passwd failed");
    let line = String::from_utf8(passwd_out.stdout).expect("utf8 passwd");
    let home = line
        .trim()
        .split(':')
        .nth(5)
        .expect("home field in getent")
        .to_string();
    assert!(home.starts_with('/'), "expected absolute home: {home}");
    (user, home)
}

fn build_payload_dir(dir: &Path) -> PathBuf {
    let root = repo_root();
    let payload_dir = dir.join("payload");
    fs::create_dir_all(payload_dir.join("systemd")).expect("mkdir systemd");
    fs::create_dir_all(payload_dir.join("desktop")).expect("mkdir desktop");
    fs::create_dir_all(payload_dir.join("assets")).expect("mkdir assets");

    // Copy the real compiled asusfanctl binary so internal-* helper calls execute end-to-end.
    let dst_ctl = payload_dir.join("asusfanctl");
    fs::copy(bin_path(), &dst_ctl).expect("copy asusfanctl");
    fs::set_permissions(&dst_ctl, fs::Permissions::from_mode(0o755)).expect("chmod ctl");

    let dst_gui = payload_dir.join("asusfangui");
    fs::write(&dst_gui, b"DUMMY_GUI_BINARY").expect("write dummy gui");
    fs::set_permissions(&dst_gui, fs::Permissions::from_mode(0o755)).expect("chmod gui");

    for unit in [
        "asus-fan-boot.service",
        "asus-fan-wake.service",
        "asus-fan-watch.service",
    ] {
        fs::copy(
            root.join("systemd").join(unit),
            payload_dir.join("systemd").join(unit),
        )
        .expect("copy systemd unit");
    }
    fs::copy(
        root.join("desktop/asusfangui.desktop.in"),
        payload_dir.join("desktop/asusfangui.desktop.in"),
    )
    .expect("copy desktop template");
    fs::copy(
        root.join("assets/asus-icon.png"),
        payload_dir.join("assets/asus-icon.png"),
    )
    .expect("copy icon");

    payload_dir
}

#[test]
fn install_and_uninstall_preserve_state_and_clean_all_legacy_artifacts() {
    let (user, home) = current_user_and_home();
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path().join("test_root");
    let payload_dir = build_payload_dir(tmp.path());
    let user_home_in_root = test_root.join(home.trim_start_matches('/'));
    fs::create_dir_all(&user_home_in_root).expect("mkdir user home");

    // Seed existing JSON state that install must preserve.
    let state_dir = test_root.join("var/lib/asus-fan-ctl");
    fs::create_dir_all(&state_dir).expect("mkdir state");
    fs::write(
        state_dir.join("config.json"),
        r#"{"active_mode":"balanced"}"#,
    )
    .expect("write config.json");
    fs::write(
        state_dir.join("factory_default.json"),
        r#"{"channels":["pwm1"]}"#,
    )
    .expect("write factory_default.json");

    // Seed legacy v1/v2 state files.
    fs::write(state_dir.join("factory_backup.env"), "V1").expect("write v1 backup");
    fs::write(state_dir.join("mode"), "balanced").expect("write v1 mode");

    // Seed legacy v1–v7 system files.
    let legacy_install_removed = [
        "opt/asus-fan-ctl/asus_fan/mod.py",
        "opt/asus-fan-ctl/assets/asus-rog.png",
        "opt/asus-fan-ctl/desktop/asus-fan-switcher.desktop",
        "opt/asus-fan-ctl/bin/asus-fan-ctl",
        "opt/asus-fan-ctl/bin/asus-fan-switcher",
        "opt/asus-fan-ctl/bin/rog-fan-switcher",
        "opt/asus-fan-ctl/asus-fan-ctl",
        "opt/asus-fan-ctl/asus-fan-service",
        "opt/asus-fan-ctl/rog-fan-switcher.py",
        "opt/asus-fan-ctl/uninstall.sh",
        "usr/local/bin/asus-fan-ctl",
        "usr/local/bin/asus-fan-switcher",
        "usr/local/bin/rog-fan-switcher",
        "usr/local/bin/asus-fan-service",
        "usr/local/bin/asus-fan-watcher",
        "etc/sudoers.d/asus-fan-ctl",
        "usr/share/applications/asus-fan-switcher.desktop",
        "usr/share/applications/rog-fan-switcher.desktop",
        "usr/local/share/applications/asus-fan-switcher.desktop",
        "usr/local/share/applications/rog-fan-switcher.desktop",
        "etc/systemd/system/asus-fan-service.service",
        "etc/systemd/system/asus-fan-watcher.service",
        "etc/systemd/system/asus-fan-ctl.service",
    ];
    let legacy_uninstall_removed = [
        "etc/sudoers.d/rog-fan-ctl",
        "etc/sudoers.d/rog-fan-switcher",
        "etc/systemd/system/rog-fan-control.service",
        "etc/systemd/system/multi-user.target.wants/asus-fan-watch.service",
        "etc/systemd/system/multi-user.target.wants/rog-fan-control.service",
    ];
    for rel in legacy_install_removed
        .iter()
        .chain(legacy_uninstall_removed.iter())
    {
        let p = test_root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(&p, b"legacy").expect("write legacy");
    }

    // Seed legacy user artifacts including asus-rog.png, settings.json, and autostart desktop.
    let legacy_user_files = [
        ".local/bin/asusfangui",
        ".local/bin/asus-fan-switcher",
        ".local/bin/rog-fan-switcher",
        ".local/share/applications/asusfangui.desktop",
        ".local/share/applications/asus-fan-switcher.desktop",
        ".local/share/applications/rog-fan-switcher.desktop",
        ".local/share/icons/hicolor/128x128/apps/asusfangui.png",
        ".local/share/icons/hicolor/128x128/apps/asus-fan-switcher.png",
        ".local/share/icons/hicolor/128x128/apps/asus-rog.png",
    ];
    for rel in legacy_user_files {
        let p = user_home_in_root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(&p, b"legacy-user").expect("write legacy user");
    }
    let user_settings_path = user_home_in_root.join(".config/asusfangui/settings.json");
    let user_settings_json = r#"{"poll_interval_secs":5}"#;
    fs::create_dir_all(user_settings_path.parent().expect("parent")).expect("mkdir settings");
    fs::write(&user_settings_path, user_settings_json).expect("write settings.json");

    let autostart_path = user_home_in_root.join(".config/autostart/asusfangui.desktop");
    fs::create_dir_all(autostart_path.parent().expect("parent")).expect("mkdir autostart");
    let legacy_autostart = format!(
        "[Desktop Entry]\nType=Application\nName=ASUS Fan Curve Switcher\nExec={home}/.local/bin/asusfangui --minimized\nIcon={home}/.local/share/icons/hicolor/128x128/apps/asusfangui.png\n"
    );
    fs::write(&autostart_path, &legacy_autostart).expect("write autostart");

    // Run pure-Rust install.
    let install_out = Command::new(bin_path())
        .args(["install", "--payload-dir", payload_dir.to_str().unwrap()])
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .output()
        .expect("run asusfanctl install");
    assert!(
        install_out.status.success(),
        "install failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&install_out.stdout),
        String::from_utf8_lossy(&install_out.stderr)
    );

    // Upgrade preserves JSON state and archives v1 files.
    assert_eq!(
        fs::read_to_string(state_dir.join("config.json")).expect("read config.json"),
        r#"{"active_mode":"balanced"}"#
    );
    assert_eq!(
        fs::read_to_string(state_dir.join("factory_default.json"))
            .expect("read factory_default.json"),
        r#"{"channels":["pwm1"]}"#
    );
    assert!(state_dir
        .join("legacy-v1-backup/factory_backup.env")
        .exists());
    assert!(state_dir.join("legacy-v1-backup/mode").exists());

    // Legacy Python/v1/v2 artifacts and uninstall.sh are cleaned on install.
    for rel in legacy_install_removed {
        assert!(
            !test_root.join(rel).exists(),
            "legacy artifact was not removed on install: {rel}"
        );
    }

    // Installed system-wide binaries and symlinks match spec.
    let installed_ctl = test_root.join("opt/asus-fan-ctl/bin/asusfanctl");
    assert_eq!(
        fs::metadata(&installed_ctl)
            .expect("ctl metadata")
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    let installed_gui = test_root.join("opt/asus-fan-ctl/bin/asusfangui");
    assert_eq!(
        fs::read(&installed_gui).expect("read gui"),
        b"DUMMY_GUI_BINARY"
    );
    assert_eq!(
        fs::metadata(&installed_gui)
            .expect("gui metadata")
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    for bin_name in ["asusfanctl", "asusfangui"] {
        let link = test_root.join("usr/local/bin").join(bin_name);
        assert!(
            fs::symlink_metadata(&link)
                .expect("bin symlink metadata")
                .file_type()
                .is_symlink(),
            "expected symlink at /usr/local/bin/{bin_name}"
        );
    }

    // Sudoers policy contains %asusfan (18 cmds) and admin group(s) or fallback user (19 cmds).
    let sudoers_path = test_root.join("etc/sudoers.d/asusfanctl");
    assert_eq!(
        fs::metadata(&sudoers_path)
            .expect("sudoers metadata")
            .permissions()
            .mode()
            & 0o777,
        0o440
    );
    let sudoers = fs::read_to_string(&sudoers_path).expect("read sudoers");
    assert!(!sudoers.contains('*'));
    assert!(!sudoers.contains("--state-dir"));
    let lines: Vec<&str> = sudoers.lines().collect();
    assert!(
        lines.len() >= 2,
        "expected at least admin/fallback + %asusfan lines, got:\n{sudoers}"
    );
    let asusfan_line = lines
        .iter()
        .find(|line| line.starts_with("%asusfan ALL=(root) NOPASSWD: "))
        .expect("missing %asusfan sudoers line");
    let asusfan_cmds: Vec<&str> = asusfan_line
        .split_once("NOPASSWD: ")
        .expect("NOPASSWD")
        .1
        .split(", ")
        .collect();
    assert_eq!(asusfan_cmds.len(), BASE_SUDOERS_COMMANDS.len());
    assert!(!asusfan_line.contains("self-update"));
    for line in &lines {
        if *line != *asusfan_line {
            let cmds: Vec<&str> = line
                .split_once("NOPASSWD: ")
                .expect("NOPASSWD")
                .1
                .split(", ")
                .collect();
            assert_eq!(cmds.len(), BASE_SUDOERS_COMMANDS.len() + 1);
            assert!(line.contains("/usr/local/bin/asusfanctl self-update"));
        }
    }

    // System-wide desktop entry and icon match spec.
    let sys_icon = test_root.join("usr/local/share/icons/hicolor/128x128/apps/asusfangui.png");
    assert!(sys_icon.is_file(), "expected system-wide icon");
    assert_eq!(
        fs::metadata(&sys_icon)
            .expect("icon metadata")
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    let sys_desktop = test_root.join("usr/local/share/applications/asusfangui.desktop");
    assert_eq!(
        fs::metadata(&sys_desktop)
            .expect("desktop metadata")
            .permissions()
            .mode()
            & 0o777,
        0o644
    );
    let desktop_txt = fs::read_to_string(&sys_desktop).expect("read desktop");
    assert!(desktop_txt.contains("Exec=/usr/local/bin/asusfangui\n"));
    assert!(desktop_txt.contains("Icon=asusfangui\n"));
    assert!(!desktop_txt.contains("__EXEC__"));
    assert!(!desktop_txt.contains("__ICON__"));
    assert!(!desktop_txt.contains('~'));

    // Legacy per-user GUI files are deleted (no symlink), settings.json preserved, autostart rewritten.
    let legacy_gui_bin = user_home_in_root.join(".local/bin/asusfangui");
    assert!(
        fs::symlink_metadata(&legacy_gui_bin).is_err(),
        "legacy ~/.local/bin/asusfangui must be deleted with no compatibility symlink"
    );
    for rel in legacy_user_files {
        assert!(
            fs::symlink_metadata(user_home_in_root.join(rel)).is_err(),
            "legacy per-user artifact was not removed on install: {rel}"
        );
    }
    assert_eq!(
        fs::read_to_string(&user_settings_path).expect("read preserved settings.json"),
        user_settings_json,
        "~/.config/asusfangui/settings.json must be byte-for-byte preserved on install"
    );
    let migrated_autostart = fs::read_to_string(&autostart_path).expect("read autostart");
    assert!(migrated_autostart.contains("Exec=/usr/local/bin/asusfangui --minimized\n"));
    assert!(migrated_autostart.contains("Icon=asusfangui\n"));
    assert!(!migrated_autostart.contains(".local/bin/asusfangui"));

    for unit in [
        "asus-fan-boot.service",
        "asus-fan-wake.service",
        "asus-fan-watch.service",
    ] {
        let link = test_root.join("etc/systemd/system").join(unit);
        assert!(
            fs::symlink_metadata(&link)
                .expect("symlink metadata")
                .file_type()
                .is_symlink(),
            "expected symlink for {unit}"
        );
    }

    // Run pure-Rust uninstall and confirm ALL current + legacy artifacts are removed.
    let uninstall_out = Command::new(bin_path())
        .arg("uninstall")
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .output()
        .expect("run asusfanctl uninstall");
    assert!(
        uninstall_out.status.success(),
        "uninstall failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&uninstall_out.stdout),
        String::from_utf8_lossy(&uninstall_out.stderr)
    );

    for rel in legacy_install_removed
        .iter()
        .chain(legacy_uninstall_removed.iter())
    {
        assert!(
            !test_root.join(rel).exists(),
            "expected removed on uninstall: {rel}"
        );
    }
    assert!(!test_root.join("opt/asus-fan-ctl").exists());
    assert!(!test_root.join("var/lib/asus-fan-ctl").exists());
    assert!(!test_root.join("usr/local/bin/asusfanctl").exists());
    assert!(!test_root.join("usr/local/bin/asusfangui").exists());
    assert!(!test_root
        .join("usr/local/share/applications/asusfangui.desktop")
        .exists());
    assert!(!test_root
        .join("usr/local/share/icons/hicolor/128x128/apps/asusfangui.png")
        .exists());
    assert!(!test_root.join("etc/sudoers.d/asusfanctl").exists());
    for rel in legacy_user_files {
        assert!(
            !user_home_in_root.join(rel).exists(),
            "expected user artifact removed on uninstall: {rel}"
        );
    }
    assert!(!autostart_path.exists());
    assert!(!user_home_in_root.join(".config/asusfangui").exists());
}

#[test]
fn install_unlinks_user_symlinks_without_following_canary() {
    let (user, home) = current_user_and_home();
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path().join("test_root");
    let payload_dir = build_payload_dir(tmp.path());

    let canary = tmp.path().join("canary.txt");
    let canary_content = "CANARY_MUST_REMAIN_UNTOUCHED\n";
    fs::write(&canary, canary_content).expect("write canary");

    let target_home = test_root.join(home.trim_start_matches('/'));
    let legacy_links = [
        target_home.join(".local/bin/asusfangui"),
        target_home.join(".local/share/icons/hicolor/128x128/apps/asusfangui.png"),
        target_home.join(".local/share/applications/asusfangui.desktop"),
        target_home.join(".config/autostart/asusfangui.desktop"),
    ];
    for link in &legacy_links {
        fs::create_dir_all(link.parent().expect("parent")).expect("mkdir");
        std::os::unix::fs::symlink(&canary, link).expect("symlink canary");
    }

    let out = Command::new(bin_path())
        .args(["install", "--payload-dir", payload_dir.to_str().unwrap()])
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .output()
        .expect("run asusfanctl install");
    assert!(
        out.status.success(),
        "install failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    assert_eq!(
        fs::read_to_string(&canary).expect("read canary"),
        canary_content,
        "canary file outside home must remain untouched"
    );
    // Legacy .local/ symlinks were unlinked cleanly without following the target.
    for link in &legacy_links[..3] {
        assert!(
            fs::symlink_metadata(link).is_err(),
            "legacy symlink should be removed: {}",
            link.display()
        );
    }
    // Autostart symlink must NOT be followed or rewritten into the canary.
    assert!(
        fs::symlink_metadata(&legacy_links[3])
            .expect("autostart symlink still exists")
            .file_type()
            .is_symlink(),
        "symlinked autostart file must not be followed/replaced"
    );
    // System-wide GUI binary was installed.
    assert!(test_root.join("opt/asus-fan-ctl/bin/asusfangui").is_file());
    assert!(test_root.join("usr/local/bin/asusfangui").exists());
}

#[test]
fn uninstall_without_target_user_cleans_system_artifacts_and_warns() {
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path().join("test_root");
    let seeded = [
        "opt/asus-fan-ctl/bin/asusfanctl",
        "opt/asus-fan-ctl/uninstall.sh",
        "var/lib/asus-fan-ctl/config.json",
        "etc/sudoers.d/asusfanctl",
        "etc/sudoers.d/rog-fan-ctl",
        "etc/sudoers.d/rog-fan-switcher",
        "etc/systemd/system/asus-fan-ctl.service",
        "etc/systemd/system/rog-fan-control.service",
        "usr/local/bin/asusfanctl",
    ];
    for rel in seeded {
        let p = test_root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(&p, b"old").expect("write");
    }

    let out = Command::new(bin_path())
        .arg("uninstall")
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env_remove("TARGET_USER")
        .env("SUDO_USER", "nonexistent_user_for_test")
        .output()
        .expect("run asusfanctl uninstall");
    assert!(
        out.status.success(),
        "uninstall failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("Warning:"),
        "expected warning on stderr when target user cannot be resolved, got: {stderr:?}"
    );

    for rel in seeded {
        assert!(!test_root.join(rel).exists(), "expected removed: {rel}");
    }
    assert!(!test_root.join("opt/asus-fan-ctl").exists());
    assert!(!test_root.join("var/lib/asus-fan-ctl").exists());
}
