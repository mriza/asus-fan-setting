use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use sha2::{Digest, Sha256};
use tempfile::TempDir;

use asus_fan_core::error::AsusFanError;
use asus_fan_core::updater::{
    compare_versions, download_and_extract_release_payload, extract_verified_tarball,
    parse_sha256_for_asset, run_self_update_via_installer, validate_initial_download_url,
    validate_redirect_url, verify_sha256_bytes, UpdateRelation, CHECKSUMS_ASSET_NAME,
    GITHUB_DOWNLOAD_PREFIX, GITHUB_LATEST_API_URL, INSTALL_SCRIPT_ASSET_NAME, MAX_TARBALL_BYTES,
    RELEASE_ASSET_SUFFIX, STANDALONE_CTL_ASSET_NAME,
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
    assert_eq!(STANDALONE_CTL_ASSET_NAME, "asusfanctl-linux-x86_64");
    assert_eq!(RELEASE_ASSET_SUFFIX, "-linux-x86_64.tar.gz");
    assert_eq!(CHECKSUMS_ASSET_NAME, "SHA256SUMS.txt");
    assert_eq!(MAX_TARBALL_BYTES, 64 * 1024 * 1024);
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

fn create_test_tarball(top_dir_name: &str, files: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let staging = TempDir::new().expect("staging tempdir");
    let top_dir = staging.path().join(top_dir_name);
    fs::create_dir_all(&top_dir).expect("mkdir top_dir");
    for (rel, contents, mode) in files {
        let p = top_dir.join(rel);
        fs::create_dir_all(p.parent().expect("parent")).expect("mkdir parent");
        fs::write(&p, contents).expect("write file");
        fs::set_permissions(&p, fs::Permissions::from_mode(*mode)).expect("chmod file");
    }

    let archive_path = staging.path().join("payload.tar.gz");
    let status = Command::new("tar")
        .arg("-czf")
        .arg(&archive_path)
        .arg("-C")
        .arg(staging.path())
        .arg(top_dir_name)
        .status()
        .expect("run tar -czf");
    assert!(status.success(), "tar -czf failed");
    fs::read(&archive_path).expect("read tarball")
}

#[test]
fn validate_release_archive_rejects_traversal_and_symlinks() {
    let staging = TempDir::new().expect("staging tempdir");

    assert!(
        asus_fan_core::updater::validate_release_archive_path(std::path::Path::new("../evil"))
            .is_err()
    );
    assert!(
        asus_fan_core::updater::validate_release_archive_path(std::path::Path::new("/tmp/evil"))
            .is_err()
    );

    let symlink_archive = staging.path().join("symlink.tar.gz");
    let gz = flate2::GzBuilder::new().write(
        fs::File::create(&symlink_archive).unwrap(),
        flate2::Compression::default(),
    );
    let mut builder = tar::Builder::new(gz);
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Symlink);
    header.set_size(0);
    header.set_link_name("/tmp/evil").unwrap();
    header.set_mode(0o777);
    header.set_cksum();
    builder.append(&header, &mut &[][..]).unwrap();
    builder.finish().unwrap();

    let symlink = fs::read(&symlink_archive).unwrap();
    let result = asus_fan_core::updater::validate_release_archive(&symlink);
    assert!(result.is_err(), "symlink archive entry must be rejected");
}

#[test]
fn extract_verified_tarball_refuses_tampered_archive_and_extracts_on_match() {
    let asset_name = "asus-fan-setting-v0.8.8-linux-x86_64.tar.gz";
    let top_dir_name = "asus-fan-setting-v0.8.8-linux-x86_64";
    let valid_tarball = create_test_tarball(
        top_dir_name,
        &[
            ("asusfanctl", b"fake-ctl-bin", 0o755),
            ("asusfangui", b"fake-gui-bin", 0o755),
            ("assets/asus-icon.png", b"fake-png", 0o644),
        ],
    );
    let valid_digest = sha256_hex(&valid_tarball);
    let checksums = format!(
        "{valid_digest}  {asset_name}\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  {STANDALONE_CTL_ASSET_NAME}\n"
    );

    let bad_dir = TempDir::new().unwrap();
    let mut tampered = valid_tarball.clone();
    if let Some(last) = tampered.last_mut() {
        *last ^= 0xff;
    }
    let err = extract_verified_tarball(&tampered, asset_name, &checksums, bad_dir.path())
        .expect_err("tampered tarball must be rejected");
    assert!(matches!(err, AsusFanError::UpdateFailed(_)));
    assert!(
        fs::read_dir(bad_dir.path()).unwrap().next().is_none(),
        "no files should be extracted when SHA-256 verification fails"
    );

    let missing_entry_err = extract_verified_tarball(
        &valid_tarball,
        asset_name,
        "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb  other.tar.gz\n",
        bad_dir.path(),
    )
    .expect_err("missing checksum entry must be rejected");
    assert!(matches!(missing_entry_err, AsusFanError::UpdateFailed(_)));
    assert!(fs::read_dir(bad_dir.path()).unwrap().next().is_none());

    let good_dir = TempDir::new().unwrap();
    let extracted_dir =
        extract_verified_tarball(&valid_tarball, asset_name, &checksums, good_dir.path())
            .expect("matching tarball must extract cleanly");
    assert_eq!(extracted_dir, good_dir.path().join(top_dir_name));
    assert_eq!(
        fs::read(extracted_dir.join("asusfanctl")).unwrap(),
        b"fake-ctl-bin"
    );
    assert_eq!(
        fs::read(extracted_dir.join("asusfangui")).unwrap(),
        b"fake-gui-bin"
    );
    assert_eq!(
        fs::read(extracted_dir.join("assets/asus-icon.png")).unwrap(),
        b"fake-png"
    );
    let ctl_mode = fs::metadata(extracted_dir.join("asusfanctl"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(ctl_mode, 0o755);
}

#[test]
fn download_and_extract_release_payload_rejects_invalid_tags() {
    let dest = TempDir::new().unwrap();
    for bad_tag in ["", "../evil", "v0.8.0/extra", "not-a-tag", "v0.8"] {
        let err = download_and_extract_release_payload(Some(bad_tag), dest.path())
            .expect_err(&format!("expected rejection for tag={bad_tag:?}"));
        assert!(
            matches!(err, AsusFanError::UpdateFailed(_)),
            "expected UpdateFailed for {bad_tag:?}, got {err:?}"
        );
    }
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
