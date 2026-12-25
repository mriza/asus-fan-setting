use std::fs;
use std::os::unix::fs::PermissionsExt;

use sha2::{Digest, Sha256};
use tempfile::TempDir;

use asus_fan_core::error::AsusFanError;
use asus_fan_core::updater::{
    compare_versions, parse_sha256_for_asset, run_self_update_via_installer,
    validate_initial_download_url, validate_redirect_url, verify_sha256_bytes,
    write_verified_install_script, UpdateRelation, CHECKSUMS_ASSET_NAME, GITHUB_DOWNLOAD_PREFIX,
    GITHUB_LATEST_API_URL, INSTALL_SCRIPT_ASSET_NAME, RELEASE_ASSET_SUFFIX,
};
use asus_fan_core::APP_VERSION;

fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn constants_match_hardcoded_github_endpoints() {
    assert_eq!(
        GITHUB_LATEST_API_URL,
        "https://api.github.com/repos/mriza/asus-fan-setting/releases/latest"
    );
    assert_eq!(
        GITHUB_DOWNLOAD_PREFIX,
        "https://github.com/mriza/asus-fan-setting/releases/download/"
    );
    assert_eq!(INSTALL_SCRIPT_ASSET_NAME, "install.sh");
    assert_eq!(RELEASE_ASSET_SUFFIX, "-linux-x86_64.tar.gz");
    assert_eq!(CHECKSUMS_ASSET_NAME, "SHA256SUMS.txt");
}

#[test]
fn compare_versions_handles_v_prefix_and_all_relations() {
    assert_eq!(
        compare_versions("0.3.0", "v0.3.1").unwrap(),
        UpdateRelation::Outdated
    );
    assert_eq!(
        compare_versions("0.3.0", "v0.3.0").unwrap(),
        UpdateRelation::UpToDate
    );
    assert_eq!(
        compare_versions("v0.3.0", "0.3.0").unwrap(),
        UpdateRelation::UpToDate
    );
    assert_eq!(
        compare_versions("0.3.0", "v0.2.9").unwrap(),
        UpdateRelation::Ahead
    );
    assert_eq!(
        compare_versions("0.3.1-rc.1", "v0.3.1").unwrap(),
        UpdateRelation::Outdated
    );

    assert!(matches!(
        compare_versions("not-a-version", "v0.3.1"),
        Err(AsusFanError::UpdateFailed(_))
    ));
    assert!(matches!(
        compare_versions("0.3.0", "v0.3"),
        Err(AsusFanError::UpdateFailed(_))
    ));
    assert!(matches!(
        compare_versions("0.3.0", ""),
        Err(AsusFanError::UpdateFailed(_))
    ));
}

#[test]
fn url_allowlist_rejects_http_and_foreign_hosts() {
    let valid_initial =
        "https://github.com/mriza/asus-fan-setting/releases/download/v0.3.1/install.sh";
    assert!(validate_initial_download_url(valid_initial).is_ok());
    assert!(validate_redirect_url(valid_initial).is_ok());

    assert!(validate_redirect_url(
        "https://objects.githubusercontent.com/github-production-release-asset-123/install.sh"
    )
    .is_ok());
    assert!(validate_redirect_url(
        "https://release-assets.githubusercontent.com/github-production-release-asset-123/install.sh"
    )
    .is_ok());

    let bad_initial = [
        "http://github.com/mriza/asus-fan-setting/releases/download/v0.3.1/install.sh",
        "https://evil.example/install.sh",
        "https://github.com/other/repo/releases/download/v0.3.1/install.sh",
        "https://github.com/mriza/asus-fan-setting/releases/download/",
        "https://github.com/mriza/asus-fan-setting/releases/download/../evil",
    ];
    for url in bad_initial {
        assert!(
            matches!(
                validate_initial_download_url(url),
                Err(AsusFanError::UpdateFailed(_))
            ),
            "expected initial url rejection for {url}"
        );
    }

    let bad_redirects = [
        "http://github.com/mriza/asus-fan-setting/releases/download/v0.3.1/install.sh",
        "http://objects.githubusercontent.com/asset/install.sh",
        "https://evil.example/install.sh",
        "https://evil.githubusercontent.com.attacker.com/install.sh",
        "https://evilgithubusercontent.com/install.sh",
        "https://github.com@evil.example/install.sh",
        "https://.githubusercontent.com/install.sh",
        "/relative/redirect/install.sh",
    ];
    for url in bad_redirects {
        assert!(
            matches!(
                validate_redirect_url(url),
                Err(AsusFanError::UpdateFailed(_))
            ),
            "expected redirect url rejection for {url}"
        );
    }
}

#[test]
fn sha256_verification_rejects_mismatch_and_missing_entry() {
    let payload = b"#!/usr/bin/env bash\necho ok\n";
    let digest = sha256_hex(payload);
    let upper_digest = digest.to_ascii_uppercase();

    assert!(verify_sha256_bytes(payload, &digest).is_ok());
    assert!(verify_sha256_bytes(payload, &upper_digest).is_ok());

    let tampered = b"#!/usr/bin/env bash\necho pwned\n";
    assert!(matches!(
        verify_sha256_bytes(tampered, &digest),
        Err(AsusFanError::UpdateFailed(_))
    ));
    assert!(matches!(
        verify_sha256_bytes(payload, "not-a-hex-digest"),
        Err(AsusFanError::UpdateFailed(_))
    ));

    let checksums = format!(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  asus-fan-setting-v0.3.1-linux-x86_64.tar.gz\n{digest}  install.sh\n"
    );
    assert_eq!(
        parse_sha256_for_asset(&checksums, "install.sh").unwrap(),
        digest
    );

    let binary_mode_checksums = format!("{upper_digest} *install.sh\n");
    assert_eq!(
        parse_sha256_for_asset(&binary_mode_checksums, "install.sh").unwrap(),
        digest
    );

    assert!(matches!(
        parse_sha256_for_asset(
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  other.tar.gz\n",
            "install.sh"
        ),
        Err(AsusFanError::UpdateFailed(_))
    ));
}

#[test]
fn write_verified_install_script_refuses_tampered_script_and_writes_0700_on_match() {
    let valid_script = b"#!/usr/bin/env bash\nset -euo pipefail\necho updated\n";
    let valid_digest = sha256_hex(valid_script);
    let checksums = format!(
        "{valid_digest}  install.sh\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  asus-fan-setting-v0.3.1-linux-x86_64.tar.gz\n"
    );

    let bad_dir = TempDir::new().unwrap();
    let tampered_script = b"#!/usr/bin/env bash\nrm -rf /\n";
    let err = write_verified_install_script(tampered_script, &checksums, bad_dir.path())
        .expect_err("tampered script must be rejected");
    assert!(matches!(err, AsusFanError::UpdateFailed(_)));
    assert!(
        !bad_dir.path().join("install.sh").exists(),
        "no file should be written when SHA-256 verification fails"
    );

    let missing_entry_err = write_verified_install_script(
        valid_script,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  other.tar.gz\n",
        bad_dir.path(),
    )
    .expect_err("missing checksum entry must be rejected");
    assert!(matches!(missing_entry_err, AsusFanError::UpdateFailed(_)));
    assert!(!bad_dir.path().join("install.sh").exists());

    let good_dir = TempDir::new().unwrap();
    let written_path = write_verified_install_script(valid_script, &checksums, good_dir.path())
        .expect("matching script must succeed");
    assert_eq!(written_path, good_dir.path().join("install.sh"));
    assert_eq!(fs::read(&written_path).unwrap(), valid_script);

    let mode = fs::metadata(&written_path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
}

#[test]
fn self_update_rejects_empty_or_root_sudo_user() {
    for invalid_user in ["", "   ", "root", "bad/user", "user with space"] {
        let err = run_self_update_via_installer(APP_VERSION, invalid_user)
            .expect_err(&format!("expected error for sudo_user={invalid_user:?}"));
        assert!(
            matches!(err, AsusFanError::PrivilegeError(_)),
            "expected PrivilegeError for {invalid_user:?}, got {err:?}"
        );
    }
}
