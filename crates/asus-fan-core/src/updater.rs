//! Release update checking, SHA-256 verification, and pure-Rust tarball self-update.

use std::fs::{self, Permissions};
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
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
pub const STANDALONE_CTL_ASSET_NAME: &str = "asusfanctl-linux-x86_64";
pub const RELEASE_ASSET_SUFFIX: &str = "-linux-x86_64.tar.gz";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
pub const MAX_TARBALL_BYTES: usize = 64 * 1024 * 1024;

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
struct ReleaseInfo {
    tag_name: String,
    version: String,
    release_url: String,
    release_notes: String,
    published_at: Option<String>,
    asset_name: String,
    tarball_url: String,
    checksums_url: String,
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

const MAX_EXTRACTED_PAYLOAD_BYTES: u64 = 128 * 1024 * 1024;

pub fn validate_release_archive_path(path: &Path) -> Result<(), AsusFanError> {
    if path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(AsusFanError::UpdateFailed(format!(
            "Release tarball contains unsafe path: {}",
            path.display()
        )));
    }
    Ok(())
}

/// Prevalidates a gzip/tar release archive before any filesystem extraction.
pub fn validate_release_archive(tarball_bytes: &[u8]) -> Result<(), AsusFanError> {
    let decoder = flate2::read::GzDecoder::new(tarball_bytes);
    let mut archive = tar::Archive::new(decoder);
    let mut top_dirs = std::collections::HashSet::new();
    let mut seen = std::collections::HashSet::new();
    let mut total_bytes = 0u64;

    for entry in archive.entries().map_err(|err| {
        AsusFanError::UpdateFailed(format!("Failed to read release tarball: {err}"))
    })? {
        let mut entry = entry.map_err(|err| {
            AsusFanError::UpdateFailed(format!("Failed to read release tarball entry: {err}"))
        })?;
        let kind = entry.header().entry_type();
        if !kind.is_file() && !kind.is_dir() {
            return Err(AsusFanError::UpdateFailed(format!(
                "Release tarball contains unsafe entry type: {:?}",
                kind
            )));
        }

        let path = entry.path().map_err(|err| {
            AsusFanError::UpdateFailed(format!("Release tarball contains invalid path: {err}"))
        })?;
        validate_release_archive_path(&path)?;

        let path_text = path.to_str().ok_or_else(|| {
            AsusFanError::UpdateFailed(format!(
                "Release tarball contains non-UTF-8 path: {}",
                path.display()
            ))
        })?;
        if !seen.insert(path_text.to_string()) {
            return Err(AsusFanError::UpdateFailed(format!(
                "Release tarball contains duplicate path: {}",
                path.display()
            )));
        }

        let mut components = path.components();
        let first = components.next();
        let top = first
            .and_then(|component| component.as_os_str().to_str())
            .ok_or_else(|| {
                AsusFanError::UpdateFailed(format!(
                    "Release tarball contains non-UTF-8 top-level path: {}",
                    path.display()
                ))
            })?;
        top_dirs.insert(top.to_string());

        if kind.is_file() {
            total_bytes = total_bytes.saturating_add(entry.size());
            if total_bytes > MAX_EXTRACTED_PAYLOAD_BYTES {
                return Err(AsusFanError::UpdateFailed(format!(
                    "Release payload exceeds maximum allowed size ({MAX_EXTRACTED_PAYLOAD_BYTES} bytes)"
                )));
            }
            let mut consumed = 0u64;
            let mut sink = std::io::sink();
            std::io::copy(&mut entry, &mut sink)
                .map(|count| consumed = count)
                .map_err(|err| {
                    AsusFanError::UpdateFailed(format!(
                        "Failed to validate release tarball data: {err}"
                    ))
                })?;
            let _ = consumed;
        }
    }

    if top_dirs.len() != 1 {
        return Err(AsusFanError::UpdateFailed(format!(
            "Expected exactly 1 top-level directory, found {}",
            top_dirs.len()
        )));
    }

    Ok(())
}

/// Verifies `tarball_bytes` against `expected_asset_name` in `checksums_text`,
/// prevalidates it, extracts it into `dest_dir`, and returns the single top-level directory.
pub fn extract_verified_tarball(
    tarball_bytes: &[u8],
    expected_asset_name: &str,
    checksums_text: &str,
    dest_dir: &Path,
) -> Result<PathBuf, AsusFanError> {
    let expected_sha = parse_sha256_for_asset(checksums_text, expected_asset_name)?;
    verify_sha256_bytes(tarball_bytes, &expected_sha)?;
    validate_release_archive(tarball_bytes)?;

    fs::create_dir_all(dest_dir)?;
    fs::set_permissions(dest_dir, Permissions::from_mode(0o700))?;
    if fs::read_dir(dest_dir)?.next().is_some() {
        return Err(AsusFanError::UpdateFailed(
            "Release extraction destination must be empty".to_string(),
        ));
    }

    let decoder = flate2::read::GzDecoder::new(tarball_bytes);
    let mut archive = tar::Archive::new(decoder);
    archive.unpack(dest_dir).map_err(|err| {
        AsusFanError::UpdateFailed(format!("Failed to extract release tarball: {err}"))
    })?;

    let mut top_dirs = Vec::new();
    for entry in fs::read_dir(dest_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            return Err(AsusFanError::UpdateFailed(
                "Release tarball must contain a single top-level directory".to_string(),
            ));
        }
        top_dirs.push(entry.path());
    }
    if top_dirs.len() != 1 {
        return Err(AsusFanError::UpdateFailed(format!(
            "Expected exactly 1 top-level directory in release tarball, found {}",
            top_dirs.len()
        )));
    }
    top_dirs.pop().ok_or_else(|| {
        AsusFanError::UpdateFailed("Release tarball extracted no directories".to_string())
    })
}

fn http_get_bytes(
    initial_url: &str,
    accept: Option<&str>,
    enforce_download_prefix: bool,
    max_bytes: usize,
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
                .take(max_bytes.saturating_add(1) as u64)
                .read_to_end(&mut buf)?;
            if buf.len() > max_bytes {
                return Err(AsusFanError::UpdateFailed(format!(
                    "Response from {current_url} exceeded maximum allowed size ({max_bytes} bytes)"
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
    let tarball_url = format!(
        "{GITHUB_DOWNLOAD_PREFIX}{}/{expected_tarball}",
        payload.tag_name
    );
    let checksums_url = format!(
        "{GITHUB_DOWNLOAD_PREFIX}{}/{CHECKSUMS_ASSET_NAME}",
        payload.tag_name
    );
    validate_initial_download_url(&tarball_url)?;
    validate_initial_download_url(&checksums_url)?;

    let mut asset_name = expected_tarball.clone();
    for asset in &payload.assets {
        if asset.name == expected_tarball {
            validate_initial_download_url(&asset.browser_download_url)?;
            asset_name = asset.name.clone();
        } else if asset.name == CHECKSUMS_ASSET_NAME || asset.name == STANDALONE_CTL_ASSET_NAME {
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
        tarball_url,
        checksums_url,
    })
}

fn fetch_latest_release() -> Result<ReleaseInfo, AsusFanError> {
    let body = http_get_bytes(
        GITHUB_LATEST_API_URL,
        Some("application/vnd.github+json"),
        false,
        MAX_RESPONSE_BYTES,
    )?;
    parse_release_payload(&body)
}

fn normalize_release_tag(raw: &str) -> Result<String, AsusFanError> {
    let version = validate_tag_name(raw)?;
    Ok(format!("v{version}"))
}

fn fetch_and_extract_tarball(
    asset_name: &str,
    tarball_url: &str,
    checksums_url: &str,
    dest_dir: &Path,
) -> Result<PathBuf, AsusFanError> {
    let checksums_bytes = http_get_bytes(checksums_url, None, true, MAX_RESPONSE_BYTES)?;
    let checksums_text = String::from_utf8(checksums_bytes).map_err(|err| {
        AsusFanError::UpdateFailed(format!("SHA256SUMS.txt is not valid UTF-8: {err}"))
    })?;
    let tarball_bytes = http_get_bytes(tarball_url, None, true, MAX_TARBALL_BYTES)?;
    extract_verified_tarball(&tarball_bytes, asset_name, &checksums_text, dest_dir)
}

/// Downloads `SHA256SUMS.txt` and the release tarball for `tag` (or latest when `None`),
/// verifies SHA-256 before extraction, and returns the extracted payload directory.
pub fn download_and_extract_release_payload(
    tag: Option<&str>,
    dest_dir: &Path,
) -> Result<PathBuf, AsusFanError> {
    match tag {
        Some(raw_tag) => {
            let tag_name = normalize_release_tag(raw_tag)?;
            let asset_name = format!("asus-fan-setting-{tag_name}{RELEASE_ASSET_SUFFIX}");
            let tarball_url = format!("{GITHUB_DOWNLOAD_PREFIX}{tag_name}/{asset_name}");
            let checksums_url =
                format!("{GITHUB_DOWNLOAD_PREFIX}{tag_name}/{CHECKSUMS_ASSET_NAME}");
            validate_initial_download_url(&tarball_url)?;
            validate_initial_download_url(&checksums_url)?;
            fetch_and_extract_tarball(&asset_name, &tarball_url, &checksums_url, dest_dir)
        }
        None => {
            let release = fetch_latest_release()?;
            fetch_and_extract_tarball(
                &release.asset_name,
                &release.tarball_url,
                &release.checksums_url,
                dest_dir,
            )
        }
    }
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

fn is_regular_extracted_file(path: &Path) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if !metadata.file_type().is_file() {
        return false;
    }
    let mode = metadata.permissions().mode() & 0o7777;
    mode & (0o6000 | 0o1000) == 0 && mode & 0o111 != 0
}

fn mount_options_allow_exec(options: &str) -> bool {
    !options.split(',').any(|option| option == "noexec")
}

fn ensure_exec_mount(path: &Path) -> Result<(), AsusFanError> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").map_err(|err| {
        AsusFanError::UpdateFailed(format!("Unable to inspect executable mount: {err}"))
    })?;
    let mut longest: Option<(usize, &str)> = None;
    for line in mountinfo.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(_mount_id) = fields.next() else {
            continue;
        };
        let Some(_parent_id) = fields.next() else {
            continue;
        };
        let Some(_major_minor) = fields.next() else {
            continue;
        };
        let Some(_root) = fields.next() else { continue };
        let Some(mount_point) = fields.next() else {
            continue;
        };
        let mount_path = mount_point.replace("\\040", " ").replace("\\011", "\t");
        let mount_path = Path::new(&mount_path);
        if path.starts_with(mount_path) {
            let len = mount_path.as_os_str().len();
            if longest.is_none_or(|(old, _)| len > old) {
                let options = line
                    .split_once(" - ")
                    .map(|(_, rest)| rest)
                    .unwrap_or_default();
                longest = Some((len, options));
            }
        }
    }
    if let Some((_, options)) = longest {
        if !mount_options_allow_exec(options) {
            return Err(AsusFanError::UpdateFailed(
                "Update payload is on a noexec mount; refusing to execute extracted installer"
                    .to_string(),
            ));
        }
    }
    Ok(())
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

/// Downloads and SHA-256-verifies the latest release tarball, extracts it into a private
/// temp directory, and runs `<extracted>/asusfanctl install --from-updater --payload-dir <extracted>`.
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

    let temp_dir = tempfile::Builder::new()
        .prefix("asus-fan-update-")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;

    let extracted_dir = fetch_and_extract_tarball(
        &release.asset_name,
        &release.tarball_url,
        &release.checksums_url,
        temp_dir.path(),
    )?;

    let installer_bin = extracted_dir.join("asusfanctl");
    ensure_exec_mount(&installer_bin)?;
    if !is_regular_extracted_file(&installer_bin) {
        return Err(AsusFanError::UpdateFailed(format!(
            "Release tarball is missing asusfanctl binary in {}",
            extracted_dir.display()
        )));
    }

    let output = Command::new(&installer_bin)
        .arg("install")
        .arg("--from-updater")
        .arg("--payload-dir")
        .arg(&extracted_dir)
        .env("TARGET_USER", sudo_user)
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
            "asusfanctl install --from-updater failed ({}): {detail}",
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

#[cfg(test)]
mod tests {
    use super::{is_regular_extracted_file, mount_options_allow_exec};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn mount_options_allow_exec_rejects_noexec() {
        assert!(mount_options_allow_exec("rw,nosuid,nodev"));
        assert!(!mount_options_allow_exec("rw,nosuid,nodev,noexec"));
    }

    #[test]
    fn is_regular_extracted_file_rejects_directory_and_symlink() {
        let temp = tempfile::tempdir().expect("tempdir");
        let regular = temp.path().join("asusfanctl");
        std::fs::write(&regular, b"binary").expect("write regular file");
        std::fs::set_permissions(&regular, std::fs::Permissions::from_mode(0o755))
            .expect("set executable");

        let directory = temp.path().join("directory");
        std::fs::create_dir(&directory).expect("create directory");

        let symlink = temp.path().join("asusfanctl-link");
        std::os::unix::fs::symlink(&regular, &symlink).expect("create symlink");

        assert!(is_regular_extracted_file(&regular));

        std::fs::set_permissions(&regular, std::fs::Permissions::from_mode(0o644))
            .expect("set non-executable");
        assert!(!is_regular_extracted_file(&regular));
        std::fs::set_permissions(&regular, std::fs::Permissions::from_mode(0o755))
            .expect("restore executable");

        assert!(!is_regular_extracted_file(&directory));
        assert!(!is_regular_extracted_file(&symlink));
        assert!(!is_regular_extracted_file(&temp.path().join("missing")));
    }
}
