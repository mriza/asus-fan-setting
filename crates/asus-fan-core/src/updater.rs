//! Release update checking, SHA-256 verification, and `install.sh` handoff.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::AsusFanError;
use crate::APP_VERSION;

pub const GITHUB_LATEST_API_URL: &str =
    "https://api.github.com/repos/mriza/asus-fan-setting/releases/latest";
pub const GITHUB_DOWNLOAD_PREFIX: &str =
    "https://github.com/mriza/asus-fan-setting/releases/download/";
pub const INSTALL_SCRIPT_ASSET_NAME: &str = "install.sh";
pub const RELEASE_ASSET_SUFFIX: &str = "-linux-x86_64.tar.gz";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";

const MAX_REDIRECTS: usize = 5;
const HTTP_TIMEOUT_SECS: u64 = 10;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Version ordering between the installed build and the latest GitHub Release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateRelation {
    Outdated,
    UpToDate,
    Ahead,
}

/// Parsed GitHub Release metadata for an `asus-fan-setting` tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub release_url: String,
    pub release_notes: String,
    pub published_at: Option<String>,
    pub asset_name: String,
    pub install_script_url: String,
    pub checksums_url: String,
}

/// JSON result returned by `check_latest_release` and `asusfanctl check-update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub relation: UpdateRelation,
    pub release_url: String,
    pub release_notes: String,
    pub asset_name: String,
    pub published_at: Option<String>,
}

/// JSON result returned by `run_self_update_via_installer` and `asusfanctl self-update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfUpdateResult {
    pub ok: bool,
    pub status: String,
    pub updated_from: String,
    pub updated_to: String,
}

#[derive(Debug, Deserialize)]
struct GitHubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GitHubReleasePayload {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

fn parse_semver(raw: &str, label: &str) -> Result<Version, AsusFanError> {
    let trimmed = raw.strip_prefix('v').unwrap_or(raw);
    Version::parse(trimmed).map_err(|err| {
        AsusFanError::UpdateFailed(format!(
            "Invalid semantic version for {label} ({raw:?}): {err}"
        ))
    })
}

/// Compares `current` against `latest_tag` (allowing an optional leading `v`).
pub fn compare_versions(current: &str, latest_tag: &str) -> Result<UpdateRelation, AsusFanError> {
    let current_ver = parse_semver(current, "current version")?;
    let latest_ver = parse_semver(latest_tag, "latest release")?;
    if latest_ver > current_ver {
        Ok(UpdateRelation::Outdated)
    } else if latest_ver == current_ver {
        Ok(UpdateRelation::UpToDate)
    } else {
        Ok(UpdateRelation::Ahead)
    }
}

fn extract_https_host(url: &str) -> Result<String, AsusFanError> {
    if url.is_empty()
        || url
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        || url.contains('\\')
    {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid URL syntax: {url}"
        )));
    }

    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| AsusFanError::UpdateFailed(format!("Refusing non-HTTPS URL: {url}")))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('[')
        || authority.contains(']')
    {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid HTTPS authority in URL: {url}"
        )));
    }

    let host = match authority.split_once(':') {
        Some((h, port)) => {
            if port.is_empty()
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return Err(AsusFanError::UpdateFailed(format!(
                    "Invalid port in URL: {url}"
                )));
            }
            h
        }
        None => authority,
    };

    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid host in URL: {url}"
        )));
    }

    Ok(host.to_ascii_lowercase())
}

/// Validates that an initial download URL uses HTTPS and the official release download prefix.
pub fn validate_initial_download_url(url: &str) -> Result<(), AsusFanError> {
    validate_redirect_url(url)?;
    let suffix = url.strip_prefix(GITHUB_DOWNLOAD_PREFIX).ok_or_else(|| {
        AsusFanError::UpdateFailed(format!(
            "Download URL does not match official release prefix: {url}"
        ))
    })?;
    if suffix.is_empty()
        || suffix.contains('?')
        || suffix.contains('#')
        || suffix
            .split('/')
            .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid download path in URL: {url}"
        )));
    }
    Ok(())
}

/// Validates that a redirect target uses HTTPS and a `github.com` or `*.githubusercontent.com` host.
pub fn validate_redirect_url(url: &str) -> Result<(), AsusFanError> {
    let host = extract_https_host(url)?;
    if host == "github.com" || host.ends_with(".githubusercontent.com") {
        Ok(())
    } else {
        Err(AsusFanError::UpdateFailed(format!(
            "Refusing redirect to untrusted host {host:?}: {url}"
        )))
    }
}

fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Extracts the expected SHA-256 hex digest for `asset_name` from `SHA256SUMS.txt`.
pub fn parse_sha256_for_asset(
    checksums_text: &str,
    asset_name: &str,
) -> Result<String, AsusFanError> {
    if asset_name.is_empty() || asset_name.contains('/') || asset_name.contains('\\') {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid asset name for checksum lookup: {asset_name:?}"
        )));
    }

    let mut matched: Option<String> = None;
    for raw_line in checksums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((digest_part, name_part)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        if !is_valid_sha256_hex(digest_part) {
            continue;
        }
        let cleaned_name = name_part
            .trim()
            .strip_prefix('*')
            .unwrap_or_else(|| name_part.trim());
        let cleaned_name = cleaned_name.strip_prefix("./").unwrap_or(cleaned_name);
        if cleaned_name == asset_name {
            let lower = digest_part.to_ascii_lowercase();
            if let Some(prev) = &matched {
                if prev != &lower {
                    return Err(AsusFanError::UpdateFailed(format!(
                        "Conflicting SHA-256 entries found for {asset_name}"
                    )));
                }
            }
            matched = Some(lower);
        }
    }

    matched.ok_or_else(|| {
        AsusFanError::UpdateFailed(format!("Missing SHA-256 checksum entry for {asset_name}"))
    })
}

/// Verifies `data` against an expected 64-character SHA-256 hex digest.
pub fn verify_sha256_bytes(data: &[u8], expected_hex: &str) -> Result<(), AsusFanError> {
    if !is_valid_sha256_hex(expected_hex) {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid SHA-256 hex digest format: {expected_hex:?}"
        )));
    }

    let digest = Sha256::digest(data);
    let actual_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let expected_lower = expected_hex.to_ascii_lowercase();
    if actual_hex != expected_lower {
        return Err(AsusFanError::UpdateFailed(format!(
            "SHA-256 checksum mismatch: expected {expected_lower}, got {actual_hex}"
        )));
    }
    Ok(())
}

/// Verifies `script_bytes` against `install.sh` in `checksums_text` before writing `dest_dir/install.sh` with mode `0o700`.
pub fn write_verified_install_script(
    script_bytes: &[u8],
    checksums_text: &str,
    dest_dir: &Path,
) -> Result<PathBuf, AsusFanError> {
    let expected = parse_sha256_for_asset(checksums_text, INSTALL_SCRIPT_ASSET_NAME)?;
    verify_sha256_bytes(script_bytes, &expected)?;

    let dest_path = dest_dir.join(INSTALL_SCRIPT_ASSET_NAME);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&dest_path)?;
    file.write_all(script_bytes)?;
    file.sync_all()?;
    fs::set_permissions(&dest_path, Permissions::from_mode(0o700))?;
    Ok(dest_path)
}

fn http_get_bytes(
    initial_url: &str,
    accept: Option<&str>,
    enforce_download_prefix: bool,
) -> Result<Vec<u8>, AsusFanError> {
    if enforce_download_prefix {
        validate_initial_download_url(initial_url)?;
    } else if initial_url != GITHUB_LATEST_API_URL {
        return Err(AsusFanError::UpdateFailed(format!(
            "Refusing unapproved GitHub API URL: {initial_url}"
        )));
    }

    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .timeout_read(Duration::from_secs(HTTP_TIMEOUT_SECS))
        .build();

    let user_agent = format!("asusfangui/{APP_VERSION}");
    let mut current_url = initial_url.to_string();

    for hop in 0..=MAX_REDIRECTS {
        let mut req = agent.get(&current_url).set("User-Agent", &user_agent);
        if let Some(accept_header) = accept {
            req = req.set("Accept", accept_header);
        }

        let resp = match req.call() {
            Ok(resp) => resp,
            Err(ureq::Error::Status(code, _)) => {
                return Err(AsusFanError::UpdateFailed(format!(
                    "HTTP {code} while fetching {current_url}"
                )));
            }
            Err(ureq::Error::Transport(err)) => {
                return Err(AsusFanError::UpdateFailed(format!(
                    "Network error while fetching {current_url}: {err}"
                )));
            }
        };

        let status = resp.status();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err(AsusFanError::UpdateFailed(format!(
                    "Exceeded maximum of {MAX_REDIRECTS} HTTP redirects"
                )));
            }
            let location = resp.header("location").ok_or_else(|| {
                AsusFanError::UpdateFailed(format!(
                    "HTTP {status} redirect missing Location header from {current_url}"
                ))
            })?;
            validate_redirect_url(location)?;
            current_url = location.to_string();
            continue;
        }

        if (200..=299).contains(&status) {
            let mut buf = Vec::new();
            resp.into_reader()
                .take((MAX_RESPONSE_BYTES + 1) as u64)
                .read_to_end(&mut buf)?;
            if buf.len() > MAX_RESPONSE_BYTES {
                return Err(AsusFanError::UpdateFailed(format!(
                    "Response from {current_url} exceeded maximum allowed size ({MAX_RESPONSE_BYTES} bytes)"
                )));
            }
            return Ok(buf);
        }

        return Err(AsusFanError::UpdateFailed(format!(
            "Unexpected HTTP status {status} from {current_url}"
        )));
    }

    Err(AsusFanError::UpdateFailed(format!(
        "Exceeded maximum of {MAX_REDIRECTS} HTTP redirects"
    )))
}

fn validate_tag_name(tag_name: &str) -> Result<Version, AsusFanError> {
    if tag_name.is_empty()
        || tag_name.contains('/')
        || tag_name.contains('\\')
        || tag_name.contains('?')
        || tag_name.contains('#')
        || tag_name.contains("..")
        || tag_name
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(AsusFanError::UpdateFailed(format!(
            "Invalid release tag name: {tag_name:?}"
        )));
    }
    parse_semver(tag_name, "release tag")
}

fn parse_release_payload(raw_json: &[u8]) -> Result<ReleaseInfo, AsusFanError> {
    let payload: GitHubReleasePayload = serde_json::from_slice(raw_json).map_err(|err| {
        AsusFanError::UpdateFailed(format!("Failed to parse GitHub release JSON: {err}"))
    })?;

    let version = validate_tag_name(&payload.tag_name)?;
    validate_redirect_url(&payload.html_url)?;

    let expected_tarball = format!(
        "asus-fan-setting-{}{RELEASE_ASSET_SUFFIX}",
        payload.tag_name
    );
    let install_script_url = format!(
        "{GITHUB_DOWNLOAD_PREFIX}{}/{INSTALL_SCRIPT_ASSET_NAME}",
        payload.tag_name
    );
    let checksums_url = format!(
        "{GITHUB_DOWNLOAD_PREFIX}{}/{CHECKSUMS_ASSET_NAME}",
        payload.tag_name
    );
    validate_initial_download_url(&install_script_url)?;
    validate_initial_download_url(&checksums_url)?;

    let mut asset_name = expected_tarball.clone();
    for asset in &payload.assets {
        if asset.name == expected_tarball {
            validate_initial_download_url(&asset.browser_download_url)?;
            asset_name = asset.name.clone();
        } else if asset.name == INSTALL_SCRIPT_ASSET_NAME || asset.name == CHECKSUMS_ASSET_NAME {
            validate_initial_download_url(&asset.browser_download_url)?;
        }
    }

    Ok(ReleaseInfo {
        tag_name: payload.tag_name,
        version: version.to_string(),
        release_url: payload.html_url,
        release_notes: payload.body.unwrap_or_default(),
        published_at: payload.published_at,
        asset_name,
        install_script_url,
        checksums_url,
    })
}

fn fetch_latest_release() -> Result<ReleaseInfo, AsusFanError> {
    let body = http_get_bytes(
        GITHUB_LATEST_API_URL,
        Some("application/vnd.github+json"),
        false,
    )?;
    parse_release_payload(&body)
}

/// Checks GitHub Releases `latest` against `current_version` without modifying files.
pub fn check_latest_release(current_version: &str) -> Result<UpdateCheckResult, AsusFanError> {
    let current_ver = parse_semver(current_version, "current version")?;
    let release = fetch_latest_release()?;
    let relation = compare_versions(current_version, &release.tag_name)?;

    Ok(UpdateCheckResult {
        current_version: current_ver.to_string(),
        latest_version: release.version,
        update_available: relation == UpdateRelation::Outdated,
        relation,
        release_url: release.release_url,
        release_notes: release.release_notes,
        asset_name: release.asset_name,
        published_at: release.published_at,
    })
}

fn validate_sudo_user(sudo_user: &str) -> Result<(), AsusFanError> {
    if sudo_user.trim().is_empty()
        || sudo_user != sudo_user.trim()
        || sudo_user == "root"
        || sudo_user
            .bytes()
            .any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'/' || b == 0)
    {
        return Err(AsusFanError::PrivilegeError(
            "self-update requires a valid non-root SUDO_USER".to_string(),
        ));
    }
    Ok(())
}

/// Downloads and SHA-256-verifies the latest release's `install.sh`, then runs `install.sh --from-updater`.
pub fn run_self_update_via_installer(
    current_version: &str,
    sudo_user: &str,
) -> Result<SelfUpdateResult, AsusFanError> {
    validate_sudo_user(sudo_user)?;
    let current_ver = parse_semver(current_version, "current version")?;
    let release = fetch_latest_release()?;
    let relation = compare_versions(current_version, &release.tag_name)?;

    match relation {
        UpdateRelation::UpToDate => {
            return Ok(SelfUpdateResult {
                ok: true,
                status: "up_to_date".to_string(),
                updated_from: current_ver.to_string(),
                updated_to: current_ver.to_string(),
            });
        }
        UpdateRelation::Ahead => {
            return Ok(SelfUpdateResult {
                ok: true,
                status: "ahead".to_string(),
                updated_from: current_ver.to_string(),
                updated_to: current_ver.to_string(),
            });
        }
        UpdateRelation::Outdated => {}
    }

    let checksums_bytes = http_get_bytes(&release.checksums_url, None, true)?;
    let checksums_text = String::from_utf8(checksums_bytes).map_err(|err| {
        AsusFanError::UpdateFailed(format!("SHA256SUMS.txt is not valid UTF-8: {err}"))
    })?;
    let script_bytes = http_get_bytes(&release.install_script_url, None, true)?;

    let temp_dir = tempfile::Builder::new()
        .prefix("asus-fan-update-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;

    let script_path =
        write_verified_install_script(&script_bytes, &checksums_text, temp_dir.path())?;

    let output = Command::new("bash")
        .arg(&script_path)
        .arg("--from-updater")
        .env("TARGET_USER", sudo_user)
        .env("ASUS_FAN_VERSION", &release.tag_name)
        .output()?;

    drop(temp_dir);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if !stderr.trim().is_empty() {
            stderr.trim()
        } else {
            stdout.trim()
        };
        return Err(AsusFanError::UpdateFailed(format!(
            "install.sh --from-updater failed ({}): {detail}",
            output.status
        )));
    }

    Ok(SelfUpdateResult {
        ok: true,
        status: "updated".to_string(),
        updated_from: current_ver.to_string(),
        updated_to: release.version,
    })
}
