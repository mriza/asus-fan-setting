use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256};
use tempfile::TempDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn write_executable(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, content).expect("write script");
    let mut perms = fs::metadata(path).expect("metadata").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod 0755");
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

fn create_release_fixtures(
    dir: &Path,
    tag: &str,
    ctl_bytes: &[u8],
    gui_bytes: &[u8],
) -> (PathBuf, PathBuf, PathBuf) {
    let root = repo_root();
    let stage_name = format!("asus-fan-setting-{tag}-linux-x86_64");
    let stage_dir = dir.join(&stage_name);
    fs::create_dir_all(stage_dir.join("systemd")).unwrap();
    fs::create_dir_all(stage_dir.join("desktop")).unwrap();
    fs::create_dir_all(stage_dir.join("assets")).unwrap();

    fs::write(stage_dir.join("asusfanctl"), ctl_bytes).unwrap();
    fs::set_permissions(
        stage_dir.join("asusfanctl"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::write(stage_dir.join("asusfangui"), gui_bytes).unwrap();
    fs::set_permissions(
        stage_dir.join("asusfangui"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();

    for unit in [
        "asus-fan-boot.service",
        "asus-fan-wake.service",
        "asus-fan-watch.service",
    ] {
        fs::copy(
            root.join("systemd").join(unit),
            stage_dir.join("systemd").join(unit),
        )
        .unwrap();
    }
    fs::copy(
        root.join("desktop/asusfangui.desktop.in"),
        stage_dir.join("desktop/asusfangui.desktop.in"),
    )
    .unwrap();
    fs::copy(
        root.join("assets/asus-rog.png"),
        stage_dir.join("assets/asus-rog.png"),
    )
    .unwrap();
    fs::copy(root.join("uninstall.sh"), stage_dir.join("uninstall.sh")).unwrap();
    fs::write(stage_dir.join("LICENSE"), "MIT\n").unwrap();
    fs::write(stage_dir.join("README.md"), "# asus-fan-setting\n").unwrap();

    let tarball_name = format!("{stage_name}.tar.gz");
    let tarball_path = dir.join(&tarball_name);
    let tar_status = Command::new("tar")
        .args(["-czf"])
        .arg(&tarball_path)
        .arg("-C")
        .arg(dir)
        .arg(&stage_name)
        .status()
        .expect("run tar");
    assert!(tar_status.success(), "tar failed");

    let tarball_bytes = fs::read(&tarball_path).unwrap();
    let tarball_sha = sha256_hex(&tarball_bytes);
    let install_sha = sha256_hex(&fs::read(root.join("install.sh")).unwrap());
    let checksums_path = dir.join("SHA256SUMS.txt");
    fs::write(
        &checksums_path,
        format!("{tarball_sha}  {tarball_name}\n{install_sha}  install.sh\n"),
    )
    .unwrap();

    let api_json_path = dir.join("latest.json");
    fs::write(&api_json_path, format!(r#"{{"tag_name": "{tag}"}}"#)).unwrap();

    (tarball_path, checksums_path, api_json_path)
}

fn setup_mock_curl_and_uname(
    mock_bin: &Path,
    arch: &str,
    api_json: &Path,
    checksums: &Path,
    tarball: &Path,
) {
    write_executable(
        &mock_bin.join("uname"),
        &format!(
            "#!/usr/bin/env bash\nif [[ \"${{1:-}}\" == \"-m\" ]]; then\n  echo \"{arch}\"\nelse\n  /usr/bin/uname \"$@\"\nfi\n"
        ),
    );

    let curl_script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
out=""
url=""
proto=""
proto_redir=""
tlsv12=0
connect_timeout=""
max_time=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    -o)
      out="$2"
      shift 2
      ;;
    -H)
      shift 2
      ;;
    --proto)
      proto="$2"
      shift 2
      ;;
    --proto-redir)
      proto_redir="$2"
      shift 2
      ;;
    --tlsv1.2)
      tlsv12=1
      shift
      ;;
    --connect-timeout)
      connect_timeout="$2"
      shift 2
      ;;
    --max-time)
      max_time="$2"
      shift 2
      ;;
    -f|-s|-S|-L|-fsSL)
      shift
      ;;
    http://*|https://*)
      url="$1"
      shift
      ;;
    *)
      shift
      ;;
  esac
done
if [[ "$proto" != "=https" || "$proto_redir" != "=https" || "$tlsv12" -ne 1 ]]; then
  echo "Missing strict HTTPS flags on curl: proto=$proto proto_redir=$proto_redir tlsv12=$tlsv12" >&2
  exit 23
fi
if [[ ! "$connect_timeout" =~ ^[0-9]+$ || "$connect_timeout" -le 0 || ! "$max_time" =~ ^[0-9]+$ || "$max_time" -le 0 ]]; then
  echo "Missing timeout flags on curl: connect_timeout=$connect_timeout max_time=$max_time" >&2
  exit 24
fi
src=""
if [[ "$url" == *"/releases/latest" ]]; then
  src="{api}"
elif [[ "$url" == *"/SHA256SUMS.txt" ]]; then
  src="{sums}"
elif [[ "$url" == *".tar.gz" ]]; then
  src="{tar}"
else
  echo "Unexpected curl URL: $url" >&2
  exit 22
fi
if [[ -n "$out" ]]; then
  cp "$src" "$out"
else
  cat "$src"
fi
"#,
        api = api_json.display(),
        sums = checksums.display(),
        tar = tarball.display(),
    );
    write_executable(&mock_bin.join("curl"), &curl_script);
}

fn setup_mock_systemctl_and_visudo(mock_bin: &Path, log_file: &Path, visudo_should_fail: bool) {
    write_executable(
        &mock_bin.join("systemctl"),
        &format!(
            "#!/usr/bin/env bash\necho \"systemctl $*\" >> \"{}\"\nexit 0\n",
            log_file.display()
        ),
    );

    let visudo_exit = if visudo_should_fail { 1 } else { 0 };
    write_executable(
        &mock_bin.join("visudo"),
        &format!(
            "#!/usr/bin/env bash\necho \"visudo $*\" >> \"{}\"\nexit {visudo_exit}\n",
            log_file.display()
        ),
    );
}

fn path_with_mock(mock_bin: &Path) -> String {
    let base = std::env::var("PATH").unwrap_or_default();
    format!("{}:{base}", mock_bin.display())
}

#[test]
fn scripts_pass_bash_syntax_check_and_are_executable() {
    let root = repo_root();
    for script in ["install.sh", "uninstall.sh"] {
        let path = root.join(script);
        assert!(path.is_file(), "missing {script}");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0, "{script} must be executable");

        let out = Command::new("bash")
            .arg("-n")
            .arg(&path)
            .output()
            .expect("bash -n");
        assert!(
            out.status.success(),
            "bash -n {script} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let uninstall_content = fs::read_to_string(root.join("uninstall.sh")).expect("uninstall.sh");
    assert!(
        !uninstall_content.contains("releases/latest/download/uninstall.sh"),
        "uninstall.sh must not reference nonexistent release asset URL"
    );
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
fn install_sh_has_no_distro_package_managers_python_or_piped_exec_sudo() {
    let root = repo_root();
    let content = fs::read_to_string(root.join("install.sh")).expect("read install.sh");

    for forbidden in [
        "dnf ",
        "apt ",
        "apt-get ",
        "pacman ",
        "zypper ",
        "python3",
        "PySide6",
        "exec sudo bash \"$0\"",
        "exec sudo ",
    ] {
        assert!(
            !content.contains(forbidden),
            "install.sh must not contain `{forbidden}`"
        );
    }

    assert!(content.contains("getent passwd"));
    assert!(content.contains("visudo -cf"));
    assert!(content.contains("--from-updater"));
    assert!(content.contains("--proto-redir '=https'"));

    let curl_lines: Vec<&str> = content
        .lines()
        .filter(|line| line.contains("curl "))
        .collect();
    assert_eq!(
        curl_lines.len(),
        3,
        "expected 3 curl invocations in install.sh"
    );
    for line in curl_lines {
        assert!(
            line.contains("--connect-timeout 15") && line.contains("--max-time "),
            "curl invocation missing timeout flags: {line}"
        );
    }
}

#[test]
fn piped_curl_bash_downloads_and_verifies_as_non_root_before_sudo() {
    let root = repo_root();
    let (user, _) = current_user_and_home();
    let tmp = TempDir::new().unwrap();
    let fixtures_dir = tmp.path().join("fixtures");
    fs::create_dir_all(&fixtures_dir).unwrap();

    let (tarball, checksums, api_json) =
        create_release_fixtures(&fixtures_dir, "v0.3.0", b"NEW_CTL", b"NEW_GUI");

    let mock_bin = tmp.path().join("mock_bin");
    setup_mock_curl_and_uname(&mock_bin, "x86_64", &api_json, &checksums, &tarball);

    let sudo_log = tmp.path().join("sudo.log");
    let sudo_script = format!(
        r#"#!/usr/bin/env bash
set -euo pipefail
echo "TARGET_USER=${{TARGET_USER:-}} ARGS=$*" >> "{log}"
exit 0
"#,
        log = sudo_log.display()
    );
    write_executable(&mock_bin.join("sudo"), &sudo_script);

    let install_bytes = fs::read(root.join("install.sh")).unwrap();

    // Case 1: valid piped install (curl ... | bash)
    let mut child = Command::new("bash")
        .arg("-s")
        .env("PATH", path_with_mock(&mock_bin))
        .env_remove("ASUS_FAN_TEST_ROOT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bash -s");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&install_bytes)
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "piped install failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let logged = fs::read_to_string(&sudo_log).expect("sudo log");
    assert!(
        logged.contains(&format!("TARGET_USER={user}")),
        "expected TARGET_USER={user} passed to sudo, got: {logged}"
    );

    // Case 2: SHA-256 mismatch in piped mode must fail BEFORE calling sudo
    fs::remove_file(&sudo_log).unwrap();
    let bad_tarball = fixtures_dir.join("bad.tar.gz");
    fs::write(&bad_tarball, b"corrupted-archive").unwrap();
    setup_mock_curl_and_uname(&mock_bin, "x86_64", &api_json, &checksums, &bad_tarball);

    let mut bad_child = Command::new("bash")
        .arg("-s")
        .env("PATH", path_with_mock(&mock_bin))
        .env_remove("ASUS_FAN_TEST_ROOT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bash -s");
    bad_child
        .stdin
        .take()
        .unwrap()
        .write_all(&install_bytes)
        .unwrap();
    let bad_out = bad_child.wait_with_output().unwrap();
    assert!(!bad_out.status.success(), "corrupted tarball must fail");
    assert!(
        !sudo_log.exists(),
        "sudo must NOT be called when SHA-256 verification fails"
    );

    // Case 3: non-x86_64 architecture must fail early
    setup_mock_curl_and_uname(&mock_bin, "aarch64", &api_json, &checksums, &tarball);
    let mut arch_child = Command::new("bash")
        .arg("-s")
        .env("PATH", path_with_mock(&mock_bin))
        .env_remove("ASUS_FAN_TEST_ROOT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn bash -s");
    arch_child
        .stdin
        .take()
        .unwrap()
        .write_all(&install_bytes)
        .unwrap();
    let arch_out = arch_child.wait_with_output().unwrap();
    assert!(!arch_out.status.success(), "aarch64 must be rejected");
    assert!(!sudo_log.exists(), "sudo must not run on aarch64");
}

#[test]
fn from_updater_verifies_sha256_before_stopping_watch_and_restarts_on_mid_replace_failure() {
    let root = repo_root();
    let (user, home) = current_user_and_home();
    let tmp = TempDir::new().unwrap();
    let fixtures_dir = tmp.path().join("fixtures");
    let test_root = tmp.path().join("test_root");
    let mock_bin = tmp.path().join("mock_bin");
    fs::create_dir_all(&fixtures_dir).unwrap();
    fs::create_dir_all(test_root.join("opt/asus-fan-ctl/bin")).unwrap();
    fs::create_dir_all(test_root.join("var/lib/asus-fan-ctl")).unwrap();
    let user_home_in_root = test_root.join(home.trim_start_matches('/'));
    fs::create_dir_all(user_home_in_root.join(".local/bin")).unwrap();

    fs::write(
        test_root.join("opt/asus-fan-ctl/bin/asusfanctl"),
        b"OLD_CTL",
    )
    .unwrap();
    fs::write(user_home_in_root.join(".local/bin/asusfangui"), b"OLD_GUI").unwrap();
    fs::write(
        test_root.join("var/lib/asus-fan-ctl/factory_default.json"),
        r#"{"channels":["pwm1"]}"#,
    )
    .unwrap();
    fs::write(
        test_root.join("var/lib/asus-fan-ctl/config.json"),
        r#"{"active_mode":"balanced"}"#,
    )
    .unwrap();

    let (tarball, checksums, api_json) =
        create_release_fixtures(&fixtures_dir, "v0.3.1", b"NEW_CTL_031", b"NEW_GUI_031");
    let bad_tarball = fixtures_dir.join("corrupt.tar.gz");
    fs::write(&bad_tarball, b"tampered").unwrap();

    // Case A: SHA-256 mismatch must fail BEFORE stopping asus-fan-watch.service
    let log_a = tmp.path().join("sys_a.log");
    setup_mock_curl_and_uname(&mock_bin, "x86_64", &api_json, &checksums, &bad_tarball);
    setup_mock_systemctl_and_visudo(&mock_bin, &log_a, false);

    let out_a = Command::new("bash")
        .arg(root.join("install.sh"))
        .arg("--from-updater")
        .env("PATH", path_with_mock(&mock_bin))
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .env("ASUS_FAN_VERSION", "v0.3.1")
        .output()
        .unwrap();
    assert!(!out_a.status.success(), "tampered tarball must fail");
    assert!(
        !log_a.exists(),
        "systemctl must NOT be invoked on SHA-256 mismatch"
    );
    assert_eq!(
        fs::read(test_root.join("opt/asus-fan-ctl/bin/asusfanctl")).unwrap(),
        b"OLD_CTL"
    );

    // Case B: mid-replace failure (visudo -cf fails) after stopping asus-fan-watch.service
    // must trigger ERR trap to restart asus-fan-watch.service and preserve state.
    let log_b = tmp.path().join("sys_b.log");
    setup_mock_curl_and_uname(&mock_bin, "x86_64", &api_json, &checksums, &tarball);
    setup_mock_systemctl_and_visudo(&mock_bin, &log_b, true);

    let out_b = Command::new("bash")
        .arg(root.join("install.sh"))
        .arg("--from-updater")
        .env("PATH", path_with_mock(&mock_bin))
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .env("ASUS_FAN_VERSION", "v0.3.1")
        .output()
        .unwrap();
    assert!(!out_b.status.success(), "visudo failure must fail install");
    let sys_log_b = fs::read_to_string(&log_b).expect("sys_b log");
    assert!(
        sys_log_b.contains("systemctl stop asus-fan-watch.service"),
        "expected stop before replace: {sys_log_b}"
    );
    assert!(
        sys_log_b.contains("systemctl start asus-fan-watch.service"),
        "ERR trap must restart asus-fan-watch.service on mid-replace failure: {sys_log_b}"
    );
    assert!(
        !test_root.join("etc/sudoers.d/asusfanctl").exists(),
        "invalid sudoers file must not be moved into place"
    );
    assert_eq!(
        fs::read(test_root.join("opt/asus-fan-ctl/bin/asusfanctl")).unwrap(),
        b"OLD_CTL",
        "previous asusfanctl binary must remain intact when visudo fails"
    );
    assert_eq!(
        fs::read(user_home_in_root.join(".local/bin/asusfangui")).unwrap(),
        b"OLD_GUI",
        "previous asusfangui binary must remain intact when visudo fails"
    );
    assert_eq!(
        fs::read_to_string(test_root.join("var/lib/asus-fan-ctl/config.json")).unwrap(),
        r#"{"active_mode":"balanced"}"#
    );
    assert!(test_root
        .join("var/lib/asus-fan-ctl/factory_default.json")
        .exists());

    // Case C: clean --from-updater success
    let log_c = tmp.path().join("sys_c.log");
    setup_mock_systemctl_and_visudo(&mock_bin, &log_c, false);
    let out_c = Command::new("bash")
        .arg(root.join("install.sh"))
        .arg("--from-updater")
        .env("PATH", path_with_mock(&mock_bin))
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .env("ASUS_FAN_VERSION", "v0.3.1")
        .output()
        .unwrap();
    assert!(
        out_c.status.success(),
        "--from-updater failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&out_c.stdout),
        String::from_utf8_lossy(&out_c.stderr)
    );

    assert_eq!(
        fs::read(test_root.join("opt/asus-fan-ctl/bin/asusfanctl")).unwrap(),
        b"NEW_CTL_031"
    );
    let installed_uninstall = test_root.join("opt/asus-fan-ctl/uninstall.sh");
    assert!(
        installed_uninstall.is_file(),
        "uninstall.sh must be installed in /opt/asus-fan-ctl/"
    );
    assert_eq!(
        fs::metadata(&installed_uninstall)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert_eq!(
        fs::read(user_home_in_root.join(".local/bin/asusfangui")).unwrap(),
        b"NEW_GUI_031"
    );
    assert_eq!(
        fs::read_to_string(test_root.join("var/lib/asus-fan-ctl/config.json")).unwrap(),
        r#"{"active_mode":"balanced"}"#
    );
    assert_eq!(
        fs::read_to_string(test_root.join("var/lib/asus-fan-ctl/factory_default.json")).unwrap(),
        r#"{"channels":["pwm1"]}"#
    );

    let sudoers_path = test_root.join("etc/sudoers.d/asusfanctl");
    let sudoers_mode = fs::metadata(&sudoers_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(sudoers_mode, 0o440);
    let sudoers = fs::read_to_string(&sudoers_path).unwrap();
    let expected_sudoers = format!(
        "{user} ALL=(root) NOPASSWD: \
         /usr/local/bin/asusfanctl status, \
         /usr/local/bin/asusfanctl status --with-curves, \
         /usr/local/bin/asusfanctl setup, \
         /usr/local/bin/asusfanctl set-mode factory, \
         /usr/local/bin/asusfanctl set-mode auto, \
         /usr/local/bin/asusfanctl set-mode quiet, \
         /usr/local/bin/asusfanctl set-mode balanced, \
         /usr/local/bin/asusfanctl set-mode performance, \
         /usr/local/bin/asusfanctl set-mode user1, \
         /usr/local/bin/asusfanctl set-mode user2, \
         /usr/local/bin/asusfanctl save-profile user1, \
         /usr/local/bin/asusfanctl save-profile user2, \
         /usr/local/bin/asusfanctl clear-logs, \
         /usr/local/bin/asusfanctl sync, \
         /usr/local/bin/asusfanctl reset, \
         /usr/local/bin/asusfanctl check-update, \
         /usr/local/bin/asusfanctl self-update"
    );
    assert_eq!(sudoers.trim(), expected_sudoers);
    let commands_part = sudoers
        .trim()
        .split_once("NOPASSWD: ")
        .expect("NOPASSWD prefix")
        .1;
    let command_count = commands_part.split(", ").count();
    assert_eq!(command_count, 17);
    assert!(!sudoers.contains("--state-dir"));
    assert!(!sudoers.contains('*'));

    let sys_log_c = fs::read_to_string(&log_c).unwrap();
    assert!(sys_log_c.contains("systemctl stop asus-fan-watch.service"));
    assert!(sys_log_c.contains("systemctl daemon-reload"));
    assert!(sys_log_c.contains("systemctl start asus-fan-watch.service"));
}

#[test]
fn local_install_migrates_v1_v2_and_cleans_legacy_python_artifacts() {
    let root = repo_root();
    let (user, home) = current_user_and_home();
    let tmp = TempDir::new().unwrap();
    let payload_dir = tmp.path().join("local_payload");
    let test_root = tmp.path().join("test_root");
    let mock_bin = tmp.path().join("mock_bin");
    let sys_log = tmp.path().join("sys.log");

    fs::create_dir_all(payload_dir.join("systemd")).unwrap();
    fs::create_dir_all(payload_dir.join("desktop")).unwrap();
    fs::create_dir_all(payload_dir.join("assets")).unwrap();
    fs::copy(root.join("install.sh"), payload_dir.join("install.sh")).unwrap();
    fs::set_permissions(
        payload_dir.join("install.sh"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    write_executable(
        &payload_dir.join("asusfanctl"),
        "#!/bin/sh\necho '{\"ok\":true}'\n",
    );
    write_executable(&payload_dir.join("asusfangui"), "#!/bin/sh\nexit 0\n");
    for unit in [
        "asus-fan-boot.service",
        "asus-fan-wake.service",
        "asus-fan-watch.service",
    ] {
        fs::copy(
            root.join("systemd").join(unit),
            payload_dir.join("systemd").join(unit),
        )
        .unwrap();
    }
    fs::copy(
        root.join("desktop/asusfangui.desktop.in"),
        payload_dir.join("desktop/asusfangui.desktop.in"),
    )
    .unwrap();
    fs::copy(
        root.join("assets/asus-rog.png"),
        payload_dir.join("assets/asus-rog.png"),
    )
    .unwrap();

    // Seed legacy Python v1 & v2 artifacts in test_root
    let legacy_files = [
        "opt/asus-fan-ctl/asus_fan/mod.py",
        "opt/asus-fan-ctl/assets/asus-rog.png",
        "opt/asus-fan-ctl/desktop/asus-fan-switcher.desktop",
        "opt/asus-fan-ctl/bin/asus-fan-ctl",
        "opt/asus-fan-ctl/bin/asus-fan-switcher",
        "opt/asus-fan-ctl/bin/rog-fan-switcher",
        "opt/asus-fan-ctl/asus-fan-ctl",
        "opt/asus-fan-ctl/asus-fan-service",
        "opt/asus-fan-ctl/rog-fan-switcher.py",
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
    ];
    for rel in legacy_files {
        let p = test_root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, "legacy").unwrap();
    }

    fs::create_dir_all(test_root.join("var/lib/asus-fan-ctl")).unwrap();
    fs::write(
        test_root.join("var/lib/asus-fan-ctl/factory_backup.env"),
        "V1",
    )
    .unwrap();
    fs::write(test_root.join("var/lib/asus-fan-ctl/mode"), "balanced").unwrap();
    let user_home_in_root = test_root.join(home.trim_start_matches('/'));
    fs::create_dir_all(&user_home_in_root).unwrap();

    write_executable(
        &mock_bin.join("uname"),
        "#!/usr/bin/env bash\nif [[ \"${1:-}\" == \"-m\" ]]; then echo x86_64; else /usr/bin/uname \"$@\"; fi\n",
    );
    setup_mock_systemctl_and_visudo(&mock_bin, &sys_log, false);

    let out = Command::new("bash")
        .arg(payload_dir.join("install.sh"))
        .env("PATH", path_with_mock(&mock_bin))
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "local install failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    for rel in legacy_files {
        assert!(
            !test_root.join(rel).exists(),
            "legacy artifact was not removed: {rel}"
        );
    }
    assert!(test_root
        .join("var/lib/asus-fan-ctl/legacy-v1-backup/factory_backup.env")
        .exists());
    assert!(test_root
        .join("var/lib/asus-fan-ctl/legacy-v1-backup/mode")
        .exists());

    let desktop_file = user_home_in_root.join(".local/share/applications/asusfangui.desktop");
    let desktop_txt = fs::read_to_string(&desktop_file).unwrap();
    let expected_exec = format!("Exec={}/.local/bin/asusfangui", user_home_in_root.display());
    let expected_icon = format!(
        "Icon={}/.local/share/icons/hicolor/128x128/apps/asusfangui.png",
        user_home_in_root.display()
    );
    assert!(desktop_txt.contains(&expected_exec), "got:\n{desktop_txt}");
    assert!(desktop_txt.contains(&expected_icon), "got:\n{desktop_txt}");
    assert!(!desktop_txt.contains("__EXEC__"));
    assert!(!desktop_txt.contains("__ICON__"));
    assert!(!desktop_txt.contains('~'));

    for unit in [
        "asus-fan-boot.service",
        "asus-fan-wake.service",
        "asus-fan-watch.service",
    ] {
        let link = test_root.join("etc/systemd/system").join(unit);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "expected symlink for {unit}"
        );
    }
}

#[test]
fn uninstall_sh_resets_factory_and_removes_all_artifacts() {
    let root = repo_root();
    let (user, home) = current_user_and_home();
    let tmp = TempDir::new().unwrap();
    let test_root = tmp.path().join("test_root");
    let mock_bin = tmp.path().join("mock_bin");
    let sys_log = tmp.path().join("sys.log");
    let ctl_log = tmp.path().join("ctl.log");

    let user_home_in_root = test_root.join(home.trim_start_matches('/'));
    fs::create_dir_all(test_root.join("opt/asus-fan-ctl/bin")).unwrap();
    fs::create_dir_all(test_root.join("opt/asus-fan-ctl/asus_fan")).unwrap();
    fs::create_dir_all(test_root.join("var/lib/asus-fan-ctl/legacy-v1-backup")).unwrap();
    fs::create_dir_all(test_root.join("etc/systemd/system/multi-user.target.wants")).unwrap();
    fs::create_dir_all(test_root.join("etc/sudoers.d")).unwrap();
    fs::create_dir_all(test_root.join("usr/local/bin")).unwrap();
    fs::create_dir_all(test_root.join("usr/share/applications")).unwrap();
    fs::create_dir_all(test_root.join("usr/local/share/applications")).unwrap();
    fs::create_dir_all(user_home_in_root.join(".local/bin")).unwrap();
    fs::create_dir_all(user_home_in_root.join(".local/share/icons/hicolor/128x128/apps")).unwrap();
    fs::create_dir_all(user_home_in_root.join(".local/share/applications")).unwrap();

    // Order-aware mock systemctl logging into ctl_log too so we can assert stop precedes reset
    write_executable(
        &mock_bin.join("systemctl"),
        &format!(
            "#!/usr/bin/env bash\necho \"systemctl $*\" >> \"{}\"\necho \"systemctl $*\" >> \"{}\"\n",
            sys_log.display(),
            ctl_log.display()
        ),
    );
    write_executable(
        &test_root.join("usr/local/bin/asusfanctl"),
        &format!(
            "#!/usr/bin/env bash\necho \"asusfanctl $*\" >> \"{}\"\n",
            ctl_log.display()
        ),
    );

    let seeded_files = [
        "opt/asus-fan-ctl/uninstall.sh",
        "opt/asus-fan-ctl/asus_fan/mod.py",
        "opt/asus-fan-ctl/rog-fan-switcher.py",
        "var/lib/asus-fan-ctl/config.json",
        "var/lib/asus-fan-ctl/events.log",
        "var/lib/asus-fan-ctl/legacy-v1-backup/factory_backup.env",
        "etc/sudoers.d/asusfanctl",
        "etc/sudoers.d/asus-fan-ctl",
        "etc/sudoers.d/rog-fan-ctl",
        "etc/sudoers.d/rog-fan-switcher",
        "etc/systemd/system/asus-fan-watch.service",
        "etc/systemd/system/asus-fan-service.service",
        "etc/systemd/system/asus-fan-watcher.service",
        "etc/systemd/system/asus-fan-ctl.service",
        "etc/systemd/system/rog-fan-control.service",
        "etc/systemd/system/multi-user.target.wants/asus-fan-watch.service",
        "etc/systemd/system/multi-user.target.wants/asus-fan-service.service",
        "etc/systemd/system/multi-user.target.wants/rog-fan-control.service",
        "usr/local/bin/asus-fan-ctl",
        "usr/local/bin/asus-fan-service",
        "usr/local/bin/asus-fan-watcher",
        "usr/local/bin/asus-fan-switcher",
        "usr/local/bin/rog-fan-switcher",
        "usr/share/applications/asus-fan-switcher.desktop",
        "usr/share/applications/rog-fan-switcher.desktop",
        "usr/local/share/applications/asus-fan-switcher.desktop",
        "usr/local/share/applications/rog-fan-switcher.desktop",
    ];
    for rel in seeded_files {
        let path = test_root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "legacy").unwrap();
    }

    let seeded_user_files = [
        ".local/bin/asusfangui",
        ".local/bin/asus-fan-switcher",
        ".local/bin/rog-fan-switcher",
        ".local/share/applications/asusfangui.desktop",
        ".local/share/applications/asus-fan-switcher.desktop",
        ".local/share/applications/rog-fan-switcher.desktop",
        ".local/share/icons/hicolor/128x128/apps/asusfangui.png",
        ".local/share/icons/hicolor/128x128/apps/asus-fan-switcher.png",
        ".local/share/icons/hicolor/128x128/apps/asus-rog.png",
        ".config/autostart/asusfangui.desktop",
        ".config/asusfangui/settings.json",
    ];
    for rel in seeded_user_files {
        let path = user_home_in_root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "legacy").unwrap();
    }

    let out = Command::new("bash")
        .arg(root.join("uninstall.sh"))
        .env("PATH", path_with_mock(&mock_bin))
        .env("ASUS_FAN_TEST_ROOT", &test_root)
        .env("TARGET_USER", &user)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "uninstall.sh failed: stdout={}, stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let timeline = fs::read_to_string(&ctl_log).expect("timeline log");
    let stop_pos = timeline
        .find("systemctl stop asus-fan-watch.service")
        .expect("watcher stop must run");
    let reset_pos = timeline
        .find("asusfanctl reset")
        .expect("factory reset must run");
    assert!(
        stop_pos < reset_pos,
        "watcher must stop before factory reset; log:\n{timeline}"
    );

    let sys_calls = fs::read_to_string(&sys_log).expect("sys log");
    assert!(sys_calls.contains("systemctl disable --now asus-fan-watch.service"));
    assert!(sys_calls.contains("systemctl disable --now rog-fan-control.service"));
    assert!(sys_calls.contains("systemctl daemon-reload"));

    for rel in seeded_files {
        assert!(!test_root.join(rel).exists(), "expected removed: {rel}");
    }
    assert!(!test_root.join("opt/asus-fan-ctl").exists());
    assert!(!test_root.join("var/lib/asus-fan-ctl").exists());
    assert!(!test_root.join("usr/local/bin/asusfanctl").exists());
    for rel in seeded_user_files {
        assert!(
            !user_home_in_root.join(rel).exists(),
            "expected user artifact removed: {rel}"
        );
    }
    assert!(!user_home_in_root.join(".config/asusfangui").exists());
}
