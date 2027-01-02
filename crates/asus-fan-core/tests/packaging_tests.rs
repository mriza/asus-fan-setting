use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use asus_fan_core::installer::{
    render_package_sudoers, run_install, run_uninstall, InstallOptions,
};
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
fn active_metadata_references_v010_not_legacy_installer_assets() {
    let root = repo_root();
    let readme = fs::read_to_string(root.join("README.md")).expect("read README");
    for required in [
        "## TL;DR",
        ".deb",
        ".rpm",
        ".tar.gz",
        "usermod -aG asusfan",
        "Flatpak",
        "v0.10.0",
        "./asusfanctl-linux-x86_64 install",
    ] {
        assert!(readme.contains(required), "README.md missing `{required}`");
    }

    let security = fs::read_to_string(root.join("SECURITY.md")).expect("read SECURITY");
    for required in ["0.10.x", "%asusfan", "18", "19"] {
        assert!(
            security.contains(required),
            "SECURITY.md missing `{required}`"
        );
    }

    let changelog = fs::read_to_string(root.join("CHANGELOG.md")).expect("read CHANGELOG");
    assert!(
        changelog.contains("## [0.10.0]"),
        "CHANGELOG.md missing `## [0.10.0]`"
    );

    let updater =
        fs::read_to_string(root.join("crates/asus-fan-core/src/updater.rs")).expect("read updater");
    assert!(!updater.contains("write_verified_install_script"));
    assert!(!updater.contains("pub const INSTALL_SCRIPT_ASSET_NAME"));
}

#[test]
fn release_and_ci_workflows_publish_and_guard_v010_assets() {
    let root = repo_root();
    let release = fs::read_to_string(root.join(".github/workflows/release.yml"))
        .expect("read release workflow");
    assert!(release.contains("asus-fan-setting_${{ steps.version.outputs.version }}_amd64.deb"));
    assert!(release.contains("asus-fan-setting-${{ steps.version.outputs.version }}-1.x86_64.rpm"));
    assert!(release.contains("asus-fan-setting-${{ github.ref_name }}-linux-x86_64.tar.gz"));
    assert!(release.contains("asusfanctl-linux-x86_64"));
    assert!(release.contains("SHA256SUMS.txt"));
    assert!(release.contains("sha256sum \"${DEB_FILE}\" \"${RPM_FILE}\" \"${TARBALL}\" asusfanctl-linux-x86_64 > SHA256SUMS.txt"));
    assert!(release.contains("visudo -cf packaging/deb/sudoers"));
    assert!(release.contains("visudo -cf packaging/rpm/sudoers"));
    assert!(release
        .contains("sed 's|ExecStart=/usr/local/bin/asusfanctl|ExecStart=/usr/bin/asusfanctl|g'"));
    assert!(release.contains("Exec=/usr/bin/asusfangui"));
    assert!(release.contains("Icon=asusfangui"));
    assert!(release.contains("dpkg-deb --root-owner-group --build"));
    assert!(release.contains("dpkg-deb --info"));
    assert!(release.contains("dpkg-deb --contents"));
    assert!(release.contains("rpmbuild"));
    assert!(release.contains("app_version ${VERSION}"));
    assert!(release.contains("rpm -qp --requires"));
    assert!(release.contains("rpm -qpl"));
    assert!(release.contains("rpm -qp --scripts"));
    assert!(release.contains("chmod 0440"));
    assert!(release.contains("@VERSION@"));
    assert!(release.contains("@DEPENDS@"));
    assert!(release.contains("umask 0022"));
    assert!(release.contains("ENVIRON[\"VER\"]"));
    assert!(release.contains("ENVIRON[\"DEPS\"]"));
    assert!(!release.contains("s|@DEPENDS@|"));
    assert!(!release.contains("s|@VERSION@|"));
    assert!(release.contains("grep -Eq '(^|/)[^/]+\\.(sh|py)$'"));
    assert!(release.contains("systemd/asus-fan-watch.service"));
    assert!(release.contains("desktop/asusfangui.desktop.in"));
    assert!(
        !release.contains("install.sh"),
        "v0.10.0 must not publish install.sh"
    );

    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("read ci workflow");
    assert!(ci.contains("rpm"));
    assert!(ci.contains("visudo -cf packaging/deb/sudoers"));
    assert!(ci.contains("visudo -cf packaging/rpm/sudoers"));
    assert!(
        ci.contains("sed 's|ExecStart=/usr/local/bin/asusfanctl|ExecStart=/usr/bin/asusfanctl|g'")
    );
    assert!(ci.contains("Exec=/usr/bin/asusfangui"));
    assert!(ci.contains("Icon=asusfangui"));
    assert!(ci.contains("dpkg-deb --root-owner-group --build"));
    assert!(ci.contains("dpkg-deb --info"));
    assert!(ci.contains("dpkg-deb --contents"));
    assert!(ci.contains("rpmbuild"));
    assert!(ci.contains("app_version ${VERSION}"));
    assert!(ci.contains("rpm -qp --requires"));
    assert!(ci.contains("rpm -qpl"));
    assert!(ci.contains("rpm -qp --scripts"));
    assert!(ci.contains("umask 0022"));
    assert!(ci.contains("ENVIRON[\"VER\"]"));
    assert!(ci.contains("ENVIRON[\"DEPS\"]"));
    assert!(!ci.contains("s|@DEPENDS@|"));
    assert!(!ci.contains("s|@VERSION@|"));
    assert!(ci.contains("grep -Eq '(^|/)[^/]+\\.(sh|py)$'"));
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

fn extract_rpm_section<'a>(spec: &'a str, header: &str) -> &'a str {
    let start = spec
        .lines()
        .position(|line| line.trim() == header)
        .unwrap_or_else(|| panic!("missing RPM section header {header}"));
    let mut offset = 0usize;
    for line in spec.lines().take(start + 1) {
        offset += line.len() + 1;
    }
    let rest = spec.get(offset..).unwrap_or("");
    let end = rest
        .lines()
        .position(|line| {
            let t = line.trim();
            t == "%pre"
                || t == "%post"
                || t == "%preun"
                || t == "%postun"
                || t == "%files"
                || t == "%install"
                || t == "%build"
                || t == "%prep"
                || t == "%description"
                || t == "%changelog"
        })
        .map(|line_idx| {
            rest.lines()
                .take(line_idx)
                .map(|l| l.len() + 1)
                .sum::<usize>()
        })
        .unwrap_or(rest.len());
    &rest[..end]
}

#[test]
fn packaged_sudoers_match_core_renderer_byte_for_byte() {
    let root = repo_root();
    let deb_expected =
        render_package_sudoers("sudo", "/usr/bin/asusfanctl").expect("render deb sudoers");
    let deb_actual =
        fs::read_to_string(root.join("packaging/deb/sudoers")).expect("read packaging/deb/sudoers");
    assert_eq!(deb_actual, deb_expected);

    let rpm_expected =
        render_package_sudoers("wheel", "/usr/bin/asusfanctl").expect("render rpm sudoers");
    let rpm_actual =
        fs::read_to_string(root.join("packaging/rpm/sudoers")).expect("read packaging/rpm/sudoers");
    assert_eq!(rpm_actual, rpm_expected);

    assert!(!deb_actual.contains("self-update"));
    assert!(!rpm_actual.contains("self-update"));
}

#[test]
fn debian_maintainer_scripts_pass_sh_syntax_and_guard_conflicts() {
    use std::os::unix::fs::PermissionsExt;

    let root = repo_root();
    for script in ["preinst", "postinst", "prerm", "postrm"] {
        let path = root.join("packaging/deb").join(script);
        let meta =
            fs::metadata(&path).unwrap_or_else(|e| panic!("missing {}: {e}", path.display()));
        assert!(
            meta.permissions().mode() & 0o111 != 0,
            "{} must be executable",
            path.display()
        );
        let content = fs::read_to_string(&path).expect("read deb script");
        assert!(
            content.starts_with("#!/bin/sh\n"),
            "{} must start with #!/bin/sh",
            path.display()
        );
        let status = Command::new("sh")
            .args(["-n"])
            .arg(&path)
            .status()
            .expect("run sh -n");
        assert!(status.success(), "sh -n failed for {}", path.display());
    }

    let preinst = fs::read_to_string(root.join("packaging/deb/preinst")).expect("read preinst");
    assert!(preinst.contains("install"));
    for conflict in [
        "/opt/asus-fan-ctl",
        "/usr/local/bin/asusfanctl",
        "/usr/local/bin/asus-fan-ctl",
    ] {
        assert!(
            preinst.contains(conflict),
            "preinst missing conflict check for {conflict}"
        );
    }
    assert!(preinst.contains("/var/lib/asus-fan-ctl"));
    assert!(preinst.contains("sudo /usr/local/bin/asusfanctl uninstall"));

    let postinst = fs::read_to_string(root.join("packaging/deb/postinst")).expect("read postinst");
    assert!(postinst.contains("getent group asusfan >/dev/null || groupadd -r asusfan || true"));
    assert!(postinst.contains("[ -d /run/systemd/system ]"));
    assert!(postinst.contains("command -v update-desktop-database"));
    assert!(postinst.contains("command -v gtk-update-icon-cache"));
    assert!(postinst.contains("command -v touch"));

    let prerm = fs::read_to_string(root.join("packaging/deb/prerm")).expect("read prerm");
    assert!(prerm.contains("upgrade"));
    assert!(prerm.contains("remove"));
    assert!(prerm.contains("[ -d /run/systemd/system ]"));
    assert!(prerm.contains("/usr/bin/asusfanctl reset"));

    let postrm = fs::read_to_string(root.join("packaging/deb/postrm")).expect("read postrm");
    assert_eq!(
        postrm.matches("/var/lib/asus-fan-ctl").count(),
        1,
        "postrm must reference /var/lib/asus-fan-ctl exactly once (inside purge)"
    );
    let purge_pos = postrm.find("purge").expect("postrm must handle purge");
    let rm_pos = postrm
        .find("rm -rf /var/lib/asus-fan-ctl")
        .expect("postrm must remove /var/lib/asus-fan-ctl on purge");
    assert!(
        rm_pos > purge_pos,
        "postrm must remove /var/lib/asus-fan-ctl only inside purge branch"
    );
    assert!(postrm.contains("command -v update-desktop-database"));
    assert!(postrm.contains("command -v gtk-update-icon-cache"));
    assert!(postrm.contains("command -v touch"));
}

#[test]
fn rpm_spec_guards_upgrade_ordering_conflicts_and_sudoers() {
    let root = repo_root();
    let spec = fs::read_to_string(root.join("packaging/rpm/asus-fan-setting.spec"))
        .expect("read rpm spec");

    assert!(spec.contains("%define app_version"));
    assert!(spec.contains("AutoReq: yes"));
    assert!(spec.contains("Requires: sudo, systemd"));
    assert!(spec.contains("%attr(0440,root,root) /etc/sudoers.d/asusfanctl"));
    assert!(
        !spec.contains("noreplace"),
        "RPM spec must not mark /etc/sudoers.d/asusfanctl as noreplace"
    );

    let pre = extract_rpm_section(&spec, "%pre");
    assert!(pre.contains("[ \"$1\" -eq 1 ]"));
    for conflict in [
        "/opt/asus-fan-ctl",
        "/usr/local/bin/asusfanctl",
        "/usr/local/bin/asus-fan-ctl",
    ] {
        assert!(
            pre.contains(conflict),
            "RPM %pre missing conflict check for {conflict}"
        );
    }
    assert!(pre.contains("/var/lib/asus-fan-ctl"));
    assert!(pre.contains("sudo /usr/local/bin/asusfanctl uninstall"));

    let post = extract_rpm_section(&spec, "%post");
    assert!(post.contains("getent group asusfan >/dev/null || groupadd -r asusfan || true"));
    assert!(post.contains("[ -d /run/systemd/system ]"));
    assert!(post.contains("command -v update-desktop-database"));
    assert!(post.contains("command -v gtk-update-icon-cache"));
    assert!(post.contains("command -v touch"));

    let preun = extract_rpm_section(&spec, "%preun");
    assert!(preun.contains("[ \"$1\" -eq 0 ]"));
    assert!(
        !preun.contains("-ge 1") && !preun.contains("-gt 0"),
        "RPM %preun must not act on upgrades ($1 -ge 1)"
    );
    assert!(preun.contains("[ -d /run/systemd/system ]"));
    assert!(preun.contains(
        "systemctl stop asus-fan-boot.service asus-fan-wake.service asus-fan-watch.service"
    ));
    assert!(preun.contains(
        "systemctl disable asus-fan-boot.service asus-fan-wake.service asus-fan-watch.service"
    ));
    assert!(preun.contains("/usr/bin/asusfanctl reset"));

    let postun = extract_rpm_section(&spec, "%postun");
    assert!(
        !postun.contains("/var/lib/asus-fan-ctl"),
        "RPM %postun must never delete /var/lib/asus-fan-ctl"
    );
    assert!(postun.contains("command -v update-desktop-database"));
    assert!(postun.contains("command -v gtk-update-icon-cache"));
    assert!(postun.contains("command -v touch"));
}
