use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use asus_fan_core::installer::{run_install, run_uninstall, InstallOptions};
use tempfile::TempDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

#[test]
fn systemd_units_point_to_asusfanctl_only() {
    let root = repo_root();
    let expected = [
        (
            "systemd/asus-fan-boot.service",
            "ExecStart=/usr/local/bin/asusfanctl sync --source boot",
        ),
        (
            "systemd/asus-fan-wake.service",
            "ExecStart=/usr/local/bin/asusfanctl sync --source wake",
        ),
        (
            "systemd/asus-fan-watch.service",
            "ExecStart=/usr/local/bin/asusfanctl watch",
        ),
    ];
    for (rel, exec_line) in expected {
        let content = fs::read_to_string(root.join(rel)).expect(rel);
        assert!(
            content.contains(exec_line),
            "{rel} missing expected `{exec_line}`"
        );
        assert!(
            !content.contains("/usr/local/bin/asus-fan-ctl"),
            "{rel} still references legacy asus-fan-ctl"
        );
    }
}

#[test]
fn desktop_template_contains_placeholders_and_keywords() {
    let root = repo_root();
    let content = fs::read_to_string(root.join("desktop/asusfangui.desktop.in"))
        .expect("read desktop/asusfangui.desktop.in");

    assert!(content.contains("Name=ASUS Fan Curve Switcher"));
    assert!(content.contains("Exec=__EXEC__"));
    assert!(content.contains("Icon=__ICON__"));
    assert!(content.contains("zenbook;vivobook;tuf;rog;zephyrus;"));
    assert!(!content.contains('~'));
}

#[test]
fn uninstall_without_target_user_cleans_system_artifacts() {
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path();
    let seeded = [
        "opt/asus-fan-ctl/uninstall.sh",
        "opt/asus-fan-ctl/bin/asusfanctl",
        "var/lib/asus-fan-ctl/config.json",
        "etc/sudoers.d/asusfanctl",
        "etc/sudoers.d/asus-fan-ctl",
        "etc/sudoers.d/rog-fan-ctl",
        "etc/sudoers.d/rog-fan-switcher",
        "etc/systemd/system/asus-fan-boot.service",
        "etc/systemd/system/asus-fan-wake.service",
        "etc/systemd/system/asus-fan-watch.service",
        "etc/systemd/system/asus-fan-ctl.service",
        "etc/systemd/system/rog-fan-control.service",
        "etc/systemd/system/multi-user.target.wants/asus-fan-watch.service",
        "usr/local/bin/asusfanctl",
        "usr/local/bin/asusfangui",
        "usr/local/bin/asus-fan-ctl",
        "usr/local/share/applications/asusfangui.desktop",
        "usr/local/share/icons/hicolor/128x128/apps/asusfangui.png",
        "usr/share/applications/asus-fan-switcher.desktop",
        "usr/local/share/applications/rog-fan-switcher.desktop",
    ];
    for rel in seeded {
        let p = test_root.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        fs::write(&p, b"old").expect("write");
    }

    let env = HashMap::from([
        (
            "ASUS_FAN_TEST_ROOT".to_string(),
            test_root.to_string_lossy().into_owned(),
        ),
        (
            "SUDO_USER".to_string(),
            "nonexistent_user_for_test".to_string(),
        ),
    ]);
    run_uninstall(&env).expect("uninstall should clean system artifacts without target user");

    for rel in seeded {
        assert!(!test_root.join(rel).exists(), "expected removed: {rel}");
    }
    assert!(!test_root.join("opt/asus-fan-ctl").exists());
    assert!(!test_root.join("var/lib/asus-fan-ctl").exists());
}

#[test]
fn run_install_and_uninstall_refuse_when_system_package_exists() {
    let tmp = TempDir::new().expect("tempdir");
    let test_root = tmp.path();
    let pkg_ctl = test_root.join("usr/bin/asusfanctl");
    fs::create_dir_all(pkg_ctl.parent().expect("parent")).expect("mkdir");
    fs::write(&pkg_ctl, b"pkg-ctl").expect("write pkg ctl");

    let opt_ctl = test_root.join("opt/asus-fan-ctl/bin/asusfanctl");
    fs::create_dir_all(opt_ctl.parent().expect("parent")).expect("mkdir opt");
    fs::write(&opt_ctl, b"keep").expect("write opt ctl");

    let env = HashMap::from([(
        "ASUS_FAN_TEST_ROOT".to_string(),
        test_root.to_string_lossy().into_owned(),
    )]);

    let install_err = run_install(&InstallOptions::default(), &env)
        .expect_err("run_install must refuse when /usr/bin/asusfanctl exists");
    let install_msg = install_err.to_string().to_lowercase();
    assert!(
        install_msg.contains("system package") || install_msg.contains("package manager"),
        "expected conflict error mentioning system package / package manager, got: {install_err}"
    );

    let uninstall_err =
        run_uninstall(&env).expect_err("run_uninstall must refuse when /usr/bin/asusfanctl exists");
    let uninstall_msg = uninstall_err.to_string().to_lowercase();
    assert!(
        uninstall_msg.contains("system package") || uninstall_msg.contains("package manager"),
        "expected conflict error mentioning system package / package manager, got: {uninstall_err}"
    );

    assert!(pkg_ctl.exists(), "seeded /usr/bin/asusfanctl must remain");
    assert!(opt_ctl.exists(), "seeded /opt/asus-fan-ctl must remain");
}

#[test]
fn install_payload_and_legacy_cleanup_include_canonical_watch_service() {
    let root = repo_root();
    let watch = fs::read_to_string(root.join("systemd/asus-fan-watch.service"))
        .expect("read watch service");
    assert!(watch.contains("ExecStart=/usr/local/bin/asusfanctl watch"));

    let installer = fs::read_to_string(root.join("crates/asus-fan-core/src/installer.rs"))
        .expect("read installer source");
    assert!(installer.contains("\"asus-fan-watch.service\""));
}

#[test]
fn active_metadata_references_v088_not_legacy_installer_assets() {
    let root = repo_root();
    let readme = fs::read_to_string(root.join("README.md")).expect("read README");
    assert!(readme.contains("v0.9.0"));
    assert!(readme.contains("./asusfanctl-linux-x86_64 install"));

    let security = fs::read_to_string(root.join("SECURITY.md")).expect("read SECURITY");
    assert!(security.contains("v0.9.0+"));

    let updater =
        fs::read_to_string(root.join("crates/asus-fan-core/src/updater.rs")).expect("read updater");
    assert!(!updater.contains("write_verified_install_script"));
    assert!(!updater.contains("pub const INSTALL_SCRIPT_ASSET_NAME"));
}

#[test]
fn release_and_ci_workflows_publish_and_guard_v088_assets() {
    let root = repo_root();
    let release = fs::read_to_string(root.join(".github/workflows/release.yml"))
        .expect("read release workflow");
    assert!(release.contains("asus-fan-setting-${{ github.ref_name }}-linux-x86_64.tar.gz"));
    assert!(release.contains("asusfanctl-linux-x86_64"));
    assert!(release.contains("SHA256SUMS.txt"));
    assert!(release.contains("grep -Eq '(^|/)[^/]+\\.(sh|py)$'"));
    assert!(release.contains("systemd/asus-fan-watch.service"));
    assert!(release.contains("desktop/asusfangui.desktop.in"));
    assert!(
        !release.contains("install.sh"),
        "v0.9.0 must not publish install.sh"
    );

    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("read ci workflow");
    assert!(ci.contains("test -z \"$(git ls-files '*.sh' '*.py')\""));
}

#[test]
fn repository_contains_no_shell_scripts_or_python_files() {
    let root = repo_root();
    assert!(
        !root.join("install.sh").exists(),
        "install.sh must be removed"
    );
    assert!(
        !root.join("uninstall.sh").exists(),
        "uninstall.sh must be removed"
    );

    let out = Command::new("git")
        .args(["ls-files", "*.sh", "*.py"])
        .current_dir(&root)
        .output()
        .expect("git ls-files");
    assert!(
        out.status.success(),
        "git ls-files failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tracked = String::from_utf8_lossy(&out.stdout);
    assert!(
        tracked.trim().is_empty(),
        "repository must not track .sh or .py files, found:\n{tracked}"
    );
}
