//! Pure-Rust installer and uninstaller with privilege drop and legacy cleanup.

use std::collections::HashMap;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use tempfile::{NamedTempFile, TempDir};

use crate::controller::FanController;
use crate::error::AsusFanError;
use crate::state::StateStore;

/// Exact 18 base subcommands permitted without wildcards in all sudoers policies.
pub const BASE_SUDOERS_COMMANDS: &[&str] = &[
    "status",
    "status --with-curves",
    "battery-limit-status",
    "set-battery-limit",
    "setup",
    "set-mode factory",
    "set-mode auto",
    "set-mode quiet",
    "set-mode balanced",
    "set-mode performance",
    "set-mode user1",
    "set-mode user2",
    "save-profile user1",
    "save-profile user2",
    "clear-logs",
    "sync",
    "reset",
    "check-update",
];

/// Admin-only 19th subcommand permitted exclusively on manual tarball installs.
pub const SELF_UPDATE_SUDOERS_COMMAND: &str = "self-update";

const MANUAL_CTL_PATH: &str = "/usr/local/bin/asusfanctl";
const MANUAL_GUI_PATH: &str = "/usr/local/bin/asusfangui";
const MANUAL_ICON_NAME: &str = "asusfangui";
const ADMIN_GROUPS: &[&str] = &["sudo", "wheel"];
const HARDWARE_CONTROL_GROUPS: &[&str] = &["sudo", "wheel", "asusfan"];

/// Indicates whether the running binary belongs to a system package or manual install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallOrigin {
    SystemPackage,
    ManualTarball,
}

/// Required files inside a release payload directory.
pub const REQUIRED_PAYLOAD_FILES: &[&str] = &[
    "asusfanctl",
    "asusfangui",
    "systemd/asus-fan-boot.service",
    "systemd/asus-fan-wake.service",
    "systemd/asus-fan-watch.service",
    "desktop/asusfangui.desktop.in",
    "assets/asus-icon.png",
];

const ACTIVE_SYSTEMD_UNITS: &[&str] = &[
    "asus-fan-boot.service",
    "asus-fan-wake.service",
    "asus-fan-watch.service",
];

const LEGACY_SYSTEMD_UNITS: &[&str] = &[
    "asus-fan-service.service",
    "asus-fan-watcher.service",
    "asus-fan-ctl.service",
];

const ALL_UNINSTALL_UNITS: &[&str] = &[
    "asus-fan-boot.service",
    "asus-fan-wake.service",
    "asus-fan-watch.service",
    "asus-fan-service.service",
    "asus-fan-watcher.service",
    "asus-fan-ctl.service",
    "rog-fan-control.service",
];

const LEGACY_V1_STATE_FILES: &[&str] = &[
    "factory_backup.env",
    "default.env",
    "aggressive.env",
    "mode",
];

const LEGACY_USER_GUI_FILES: &[&str] = &[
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

const USER_AUTOSTART_FILE: &str = ".config/autostart/asusfangui.desktop";
const USER_ARTIFACT_DIRS: &[&str] = &[".config/asusfangui"];

const MAX_USERNAME_LEN: usize = 64;
const MAX_PASSWD_BUF_BYTES: usize = 1024 * 1024;
const MAX_USER_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_AUTOSTART_BYTES: u64 = 64 * 1024;

static SYMLINK_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Options controlling `asusfanctl install`.
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    pub version: Option<String>,
    pub payload_dir: Option<PathBuf>,
    pub from_updater: bool,
}

/// Resolved non-root desktop user account metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TargetUser {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

enum StdinSource<'a> {
    Null,
    Bytes(&'a [u8]),
}

/// RAII guard that restarts `asus-fan-watch.service` if installation fails mid-replace.
struct WatchRestartGuard {
    armed: bool,
    root_is_empty: bool,
}

impl WatchRestartGuard {
    fn new(root_is_empty: bool) -> Self {
        Self {
            armed: false,
            root_is_empty,
        }
    }

    fn arm(&mut self) {
        self.armed = true;
    }

    fn disarm(&mut self) {
        self.armed = false;
    }

    #[cfg(test)]
    fn is_armed(&self) -> bool {
        self.armed
    }
}

impl Drop for WatchRestartGuard {
    fn drop(&mut self) {
        if self.armed && self.root_is_empty {
            eprintln!(
                "Installation failed mid-replace; attempting to restart asus-fan-watch.service..."
            );
            let _ = run_systemctl(&["daemon-reload"]);
            let _ = run_systemctl(&["start", "asus-fan-watch.service"]);
        }
    }
}

fn current_euid() -> u32 {
    unsafe { libc::geteuid() }
}

fn resolve_root_prefix(env: &HashMap<String, String>) -> PathBuf {
    // Never honor ASUS_FAN_TEST_ROOT when running privileged to prevent path hijacking.
    if current_euid() == 0 {
        return PathBuf::new();
    }
    let Some(raw) = env.get("ASUS_FAN_TEST_ROOT").filter(|s| !s.is_empty()) else {
        return PathBuf::new();
    };
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() {
        PathBuf::new()
    } else {
        PathBuf::from(trimmed)
    }
}

fn root_join(root_prefix: &Path, abs_rel: &str) -> PathBuf {
    let rel = abs_rel.trim_start_matches('/');
    if root_prefix.as_os_str().is_empty() {
        PathBuf::from(format!("/{rel}"))
    } else {
        root_prefix.join(rel)
    }
}

/// Validates a target non-root Unix username before interpolating into sudoers.
pub fn validate_target_username(raw: &str) -> Result<(), AsusFanError> {
    if raw.is_empty() {
        return Err(AsusFanError::PrivilegeError(
            "Unable to detect a non-root desktop user. Run as a regular user (without su -)."
                .into(),
        ));
    }
    if raw == "root" || raw.eq_ignore_ascii_case("all") {
        return Err(AsusFanError::PrivilegeError(format!(
            "Refusing to target reserved sudoers alias/user {raw:?}."
        )));
    }
    if raw.len() > MAX_USERNAME_LEN {
        return Err(AsusFanError::PrivilegeError(format!(
            "Target username exceeds {MAX_USERNAME_LEN} bytes."
        )));
    }
    let bytes = raw.as_bytes();
    if bytes[0] == b'-' || bytes[0] == b'.' {
        return Err(AsusFanError::PrivilegeError(format!(
            "Invalid target username {raw:?}: cannot start with '-' or '.'."
        )));
    }
    if !bytes
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return Err(AsusFanError::PrivilegeError(format!(
            "Invalid target username {raw:?}: contains disallowed characters."
        )));
    }
    Ok(())
}

/// Classifies an executable path as package-managed (`/usr/bin/*`) or manual.
pub fn classify_install_origin(exe_path: &Path) -> InstallOrigin {
    let resolved = fs::canonicalize(exe_path).unwrap_or_else(|_| exe_path.to_path_buf());
    if resolved == Path::new("/usr/bin/asusfanctl") || resolved == Path::new("/usr/bin/asusfangui")
    {
        InstallOrigin::SystemPackage
    } else {
        InstallOrigin::ManualTarball
    }
}

/// Classifies the currently running executable, defaulting to `ManualTarball` on error.
pub fn current_install_origin() -> InstallOrigin {
    std::env::current_exe()
        .map(|exe| classify_install_origin(&exe))
        .unwrap_or(InstallOrigin::ManualTarball)
}

/// Returns true if `uid` is root or `member_groups` grants hardware fan/battery control.
pub fn is_authorized_for_hardware(uid: u32, member_groups: &[&str]) -> bool {
    uid == 0
        || member_groups
            .iter()
            .any(|group| HARDWARE_CONTROL_GROUPS.contains(group))
}

fn lookup_group_gid(group_name: &str) -> Option<libc::gid_t> {
    let c_name = CString::new(group_name).ok()?;
    let mut buf_size = 4096usize;
    loop {
        let mut buf = vec![0u8; buf_size];
        let mut grp = std::mem::MaybeUninit::<libc::group>::zeroed();
        let mut result: *mut libc::group = std::ptr::null_mut();
        let rc = unsafe {
            libc::getgrnam_r(
                c_name.as_ptr(),
                grp.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            buf_size = buf_size.saturating_mul(2);
            if buf_size > MAX_PASSWD_BUF_BYTES {
                return None;
            }
            continue;
        }
        if rc != 0 || result.is_null() {
            return None;
        }
        let grp = unsafe { grp.assume_init() };
        return Some(grp.gr_gid);
    }
}

/// Checks whether the current process is authorized to control hardware via sudoers.
pub fn can_control_hardware() -> bool {
    let euid = current_euid();
    if euid == 0 {
        return true;
    }

    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    let mut gids = if count > 0 {
        let mut buf = vec![0 as libc::gid_t; count as usize];
        let actual = unsafe { libc::getgroups(count, buf.as_mut_ptr()) };
        if actual >= 0 {
            buf.truncate(actual as usize);
            buf
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    let egid = unsafe { libc::getegid() };
    if !gids.contains(&egid) {
        gids.push(egid);
    }

    let mut matched = Vec::with_capacity(HARDWARE_CONTROL_GROUPS.len());
    for &group in HARDWARE_CONTROL_GROUPS {
        if lookup_group_gid(group).is_some_and(|gid| gids.contains(&gid)) {
            matched.push(group);
        }
    }
    is_authorized_for_hardware(euid, &matched)
}

/// Renders one wildcard-free sudoers rule line ending with `\n`.
pub fn render_sudoers_line(
    subject: &str,
    ctl_path: &str,
    include_self_update: bool,
) -> Result<String, AsusFanError> {
    let name = subject.strip_prefix('%').unwrap_or(subject);
    validate_target_username(name)?;

    if !ctl_path.starts_with('/')
        || ctl_path
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        || ctl_path.contains([',', '*', ':', ';'])
    {
        return Err(AsusFanError::PrivilegeError(format!(
            "Invalid CLI path for sudoers rule: {ctl_path:?}."
        )));
    }

    let extra_len = if include_self_update {
        2 + ctl_path.len() + 1 + SELF_UPDATE_SUDOERS_COMMAND.len()
    } else {
        0
    };
    let mut line = String::with_capacity(
        subject.len() + 26 + BASE_SUDOERS_COMMANDS.len() * (ctl_path.len() + 24) + extra_len,
    );
    line.push_str(subject);
    line.push_str(" ALL=(root) NOPASSWD: ");
    for (idx, cmd) in BASE_SUDOERS_COMMANDS.iter().enumerate() {
        if idx > 0 {
            line.push_str(", ");
        }
        line.push_str(ctl_path);
        line.push(' ');
        line.push_str(cmd);
    }
    if include_self_update {
        line.push_str(", ");
        line.push_str(ctl_path);
        line.push(' ');
        line.push_str(SELF_UPDATE_SUDOERS_COMMAND);
    }
    line.push('\n');
    Ok(line)
}

/// Renders the two-line package-managed sudoers policy (18 commands, no `self-update`).
pub fn render_package_sudoers(admin_group: &str, ctl_path: &str) -> Result<String, AsusFanError> {
    let mut out = render_sudoers_line(&format!("%{admin_group}"), ctl_path, false)?;
    out.push_str(&render_sudoers_line("%asusfan", ctl_path, false)?);
    Ok(out)
}

/// Renders the manual-install sudoers policy with 19 commands for admins and 18 for `%asusfan`.
pub fn render_manual_sudoers(
    admin_groups: &[&str],
    fallback_user: Option<&str>,
) -> Result<String, AsusFanError> {
    let mut out = String::new();
    if !admin_groups.is_empty() {
        for group in admin_groups {
            out.push_str(&render_sudoers_line(
                &format!("%{group}"),
                MANUAL_CTL_PATH,
                true,
            )?);
        }
    } else if let Some(user) = fallback_user {
        validate_target_username(user)?;
        out.push_str(&render_sudoers_line(user, MANUAL_CTL_PATH, true)?);
    }
    out.push_str(&render_sudoers_line("%asusfan", MANUAL_CTL_PATH, false)?);
    Ok(out)
}

fn detect_existing_admin_groups() -> Vec<&'static str> {
    ADMIN_GROUPS
        .iter()
        .copied()
        .filter(|group| lookup_group_gid(group).is_some())
        .collect()
}

fn ensure_asusfan_system_group(root_is_empty: bool) {
    if !root_is_empty || lookup_group_gid("asusfan").is_some() {
        return;
    }
    let Some(groupadd) = find_system_program("groupadd") else {
        eprintln!(
            "Warning: groupadd not found; create the 'asusfan' system group manually to grant non-admin fan control."
        );
        return;
    };
    let status = Command::new(groupadd)
        .args(["-r", "asusfan"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !matches!(status, Ok(st) if st.success()) && lookup_group_gid("asusfan").is_none() {
        eprintln!(
            "Warning: Failed to create 'asusfan' system group via groupadd; non-admin users may need manual group setup."
        );
    }
}

fn check_no_system_package_conflict(root_prefix: &Path, action: &str) -> Result<(), AsusFanError> {
    let pkg_ctl = root_join(root_prefix, "usr/bin/asusfanctl");
    if fs::symlink_metadata(&pkg_ctl).is_ok() {
        let hint = if action == "uninstall" {
            "Remove it with your package manager (for example: sudo apt remove asus-fan-setting or sudo dnf remove asus-fan-setting)."
        } else {
            "Upgrade or remove it with your package manager (apt, dnf, or zypper) before running manual install."
        };
        return Err(AsusFanError::StateError(format!(
            "A system package installation was detected at {}. {hint}",
            pkg_ctl.display()
        )));
    }
    Ok(())
}

/// Renders `asusfangui.desktop.in` by substituting `__EXEC__` and `__ICON__`.
pub fn render_desktop_entry(template: &str, gui_bin: &Path, gui_icon: &Path) -> String {
    let mut rendered = template
        .replace("__EXEC__", &gui_bin.to_string_lossy())
        .replace("__ICON__", &gui_icon.to_string_lossy());
    if !rendered.ends_with('\n') {
        rendered.push('\n');
    }
    rendered
}

/// Returns the root-owned helper path invoked during `install` / `self-update`.
pub fn resolve_install_helper_path(root_prefix: &Path) -> PathBuf {
    root_join(root_prefix, "opt/asus-fan-ctl/bin/asusfanctl")
}

/// Returns the helper path invoked during `uninstall` (before deleting `/opt/asus-fan-ctl`).
pub fn resolve_uninstall_helper_path(root_prefix: &Path) -> PathBuf {
    let opt_bin = root_join(root_prefix, "opt/asus-fan-ctl/bin/asusfanctl");
    if opt_bin.is_file() {
        return opt_bin;
    }
    let usr_local_bin = root_join(root_prefix, "usr/local/bin/asusfanctl");
    if usr_local_bin.is_file() {
        return usr_local_bin;
    }
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/local/bin/asusfanctl"))
}

fn has_symlink_ancestor_under(base: &Path, rel: &Path) -> Result<bool, AsusFanError> {
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        cur.push(comp);
        match fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Ok(true);
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err.into()),
        }
    }
    Ok(false)
}

fn ensure_real_parent_dir(parent: &Path) -> Result<(), AsusFanError> {
    match fs::symlink_metadata(parent) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(AsusFanError::PrivilegeError(format!(
                    "Refusing to write into symlink or non-directory parent: {}",
                    parent.display()
                )));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(parent)?;
            let meta = fs::symlink_metadata(parent)?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(AsusFanError::PrivilegeError(format!(
                    "Parent path is not a real directory: {}",
                    parent.display()
                )));
            }
        }
        Err(err) => return Err(err.into()),
    }
    Ok(())
}

/// Atomically writes `reader` contents to `dest` with `mode` without following symlinks.
pub fn write_user_file_from_reader(
    dest: &Path,
    mode: u32,
    reader: &mut dyn Read,
) -> Result<(), AsusFanError> {
    if mode & 0o7000 != 0 {
        return Err(AsusFanError::PrivilegeError(format!(
            "Refusing special permission bits in mode {mode:#o}."
        )));
    }
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            AsusFanError::PrivilegeError(format!("Invalid destination path: {}", dest.display()))
        })?;
    ensure_real_parent_dir(parent)?;

    let mut tmp = NamedTempFile::new_in(parent)?;
    let copied = io::copy(&mut reader.take(MAX_USER_FILE_BYTES + 1), &mut tmp)?;
    if copied > MAX_USER_FILE_BYTES {
        return Err(AsusFanError::PrivilegeError(format!(
            "User file payload exceeds {MAX_USER_FILE_BYTES} bytes."
        )));
    }
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    // rename(2) atomically replaces a symlink at `dest` without touching its target.
    tmp.persist(dest).map_err(|err| err.error)?;
    Ok(())
}

/// Removes legacy per-user GUI binaries, desktop entries, and icons while preserving config and autostart.
pub fn remove_legacy_user_gui_files_in_home(home: &Path) -> Result<(), AsusFanError> {
    for rel in LEGACY_USER_GUI_FILES {
        let rel_path = Path::new(rel);
        let Some(rel_parent) = rel_path.parent() else {
            continue;
        };
        if has_symlink_ancestor_under(home, rel_parent)? {
            continue;
        }
        remove_file_or_symlink(&home.join(rel_path))?;
    }
    Ok(())
}

/// Removes all current and legacy user-space artifacts inside `home` without following symlinks.
pub fn remove_user_artifacts_in_home(home: &Path) -> Result<(), AsusFanError> {
    remove_legacy_user_gui_files_in_home(home)?;

    let autostart_rel = Path::new(USER_AUTOSTART_FILE);
    if let Some(rel_parent) = autostart_rel.parent() {
        if !has_symlink_ancestor_under(home, rel_parent)? {
            remove_file_or_symlink(&home.join(autostart_rel))?;
        }
    }

    for rel in USER_ARTIFACT_DIRS {
        let rel_path = Path::new(rel);
        if let Some(rel_parent) = rel_path.parent() {
            if !rel_parent.as_os_str().is_empty() && has_symlink_ancestor_under(home, rel_parent)? {
                continue;
            }
        }
        remove_dir_or_symlink(&home.join(rel_path))?;
    }
    Ok(())
}

fn rewrite_legacy_autostart_content(content: &str) -> Option<String> {
    if !content.contains(".local/bin/asusfangui") {
        return None;
    }
    let mut out = String::with_capacity(content.len() + 32);
    let mut saw_exec = false;
    let mut saw_icon = false;
    for line in content.lines() {
        if line.starts_with("Exec=") {
            out.push_str("Exec=/usr/local/bin/asusfangui --minimized\n");
            saw_exec = true;
        } else if line.starts_with("Icon=") {
            out.push_str("Icon=asusfangui\n");
            saw_icon = true;
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !saw_exec {
        out.push_str("Exec=/usr/local/bin/asusfangui --minimized\n");
    }
    if !saw_icon {
        out.push_str("Icon=asusfangui\n");
    }
    Some(out)
}

fn read_regular_file_under_home_nofollow(
    home: &Path,
    rel: &Path,
    max_bytes: u64,
) -> Result<Option<String>, AsusFanError> {
    let parent = match rel.parent() {
        Some(p) => p,
        None => return Ok(None),
    };
    let leaf = match rel.file_name() {
        Some(name) => name,
        None => return Ok(None),
    };

    let c_home = CString::new(home.as_os_str().as_bytes())
        .map_err(|_| AsusFanError::PrivilegeError("Home path contains a NUL byte.".into()))?;
    let home_fd = unsafe {
        libc::open(
            c_home.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if home_fd < 0 {
        let err = io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) {
            return Ok(None);
        }
        return Err(err.into());
    }
    let mut dir = unsafe { File::from_raw_fd(home_fd) };

    for comp in parent.components() {
        let std::path::Component::Normal(name) = comp else {
            return Err(AsusFanError::PrivilegeError(format!(
                "Refusing non-normal path component in {}",
                rel.display()
            )));
        };
        let c_comp = CString::new(name.as_bytes()).map_err(|_| {
            AsusFanError::PrivilegeError("Path component contains a NUL byte.".into())
        })?;
        let next_fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                c_comp.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_fd < 0 {
            let err = io::Error::last_os_error();
            if matches!(
                err.raw_os_error(),
                Some(libc::ENOENT | libc::ELOOP | libc::ENOTDIR)
            ) {
                return Ok(None);
            }
            return Err(err.into());
        }
        dir = unsafe { File::from_raw_fd(next_fd) };
    }

    let c_leaf = CString::new(leaf.as_bytes())
        .map_err(|_| AsusFanError::PrivilegeError("Filename contains a NUL byte.".into()))?;
    let leaf_fd = unsafe {
        libc::openat(
            dir.as_raw_fd(),
            c_leaf.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK,
        )
    };
    if leaf_fd < 0 {
        let err = io::Error::last_os_error();
        if matches!(
            err.raw_os_error(),
            Some(libc::ENOENT | libc::ELOOP | libc::EISDIR)
        ) {
            return Ok(None);
        }
        return Err(err.into());
    }
    let file = unsafe { File::from_raw_fd(leaf_fd) };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() || meta.len() > max_bytes {
        return Ok(None);
    }

    let mut buf = Vec::with_capacity(meta.len().min(max_bytes) as usize);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Ok(None);
    }
    let content = String::from_utf8(buf).map_err(|err| {
        AsusFanError::StateError(format!("Invalid UTF-8 in {}: {err}", rel.display()))
    })?;
    Ok(Some(content))
}

fn migrate_legacy_autostart(user: &TargetUser, helper: &Path) -> Result<(), AsusFanError> {
    let autostart_rel = Path::new(USER_AUTOSTART_FILE);
    let Some(content) =
        read_regular_file_under_home_nofollow(&user.home, autostart_rel, MAX_AUTOSTART_BYTES)?
    else {
        return Ok(());
    };
    let Some(rewritten) = rewrite_legacy_autostart_content(&content) else {
        return Ok(());
    };
    let autostart_path = user.home.join(autostart_rel);
    run_as_target_user(
        user,
        helper,
        &[
            OsStr::new("internal-write-user-file"),
            OsStr::new("--dest"),
            autostart_path.as_os_str(),
            OsStr::new("--mode"),
            OsStr::new("0644"),
        ],
        StdinSource::Bytes(rewritten.as_bytes()),
    )
}

fn remove_file_or_symlink(path: &Path) -> Result<(), AsusFanError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn remove_dir_or_symlink(path: &Path) -> Result<(), AsusFanError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                remove_file_or_symlink(path)
            } else if meta.is_dir() {
                match fs::remove_dir_all(path) {
                    Ok(()) => Ok(()),
                    Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
                    Err(err) => Err(err.into()),
                }
            } else {
                remove_file_or_symlink(path)
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err.into()),
    }
}

fn passwd_entry_from_c(
    pwd: &libc::passwd,
    expected_name: Option<&str>,
) -> Result<TargetUser, AsusFanError> {
    if pwd.pw_uid == 0 {
        return Err(AsusFanError::PrivilegeError(
            "Refusing to resolve UID 0 as the desktop user.".into(),
        ));
    }
    let name = match expected_name {
        Some(n) => n.to_string(),
        None => {
            if pwd.pw_name.is_null() {
                return Err(AsusFanError::PrivilegeError(
                    "Passwd entry missing username.".into(),
                ));
            }
            let c_name = unsafe { CStr::from_ptr(pwd.pw_name) };
            let s = c_name
                .to_str()
                .map_err(|_| AsusFanError::PrivilegeError("Username is not valid UTF-8.".into()))?;
            validate_target_username(s)?;
            s.to_string()
        }
    };
    if pwd.pw_dir.is_null() {
        return Err(AsusFanError::PrivilegeError(format!(
            "Missing home directory for user {name}."
        )));
    }
    let dir_bytes = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_bytes();
    if dir_bytes.is_empty() || dir_bytes[0] != b'/' {
        return Err(AsusFanError::PrivilegeError(format!(
            "Invalid home directory for user {name}."
        )));
    }
    Ok(TargetUser {
        name,
        uid: pwd.pw_uid,
        gid: pwd.pw_gid,
        home: PathBuf::from(OsStr::from_bytes(dir_bytes)),
    })
}

fn lookup_user_by_name(username: &str) -> Result<TargetUser, AsusFanError> {
    validate_target_username(username)?;
    let c_name = CString::new(username)
        .map_err(|_| AsusFanError::PrivilegeError("Target username contains a NUL byte.".into()))?;
    let mut buf_size = 4096usize;
    loop {
        let mut buf = vec![0u8; buf_size];
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwnam_r(
                c_name.as_ptr(),
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            buf_size = buf_size.saturating_mul(2);
            if buf_size > MAX_PASSWD_BUF_BYTES {
                return Err(AsusFanError::PrivilegeError(format!(
                    "Passwd entry for {username} exceeds buffer limit."
                )));
            }
            continue;
        }
        if rc != 0 {
            return Err(AsusFanError::PrivilegeError(format!(
                "Failed to look up user {username}: {}",
                io::Error::from_raw_os_error(rc)
            )));
        }
        if result.is_null() {
            return Err(AsusFanError::PrivilegeError(format!(
                "User {username} not found in passwd database."
            )));
        }
        let pwd = unsafe { pwd.assume_init() };
        return passwd_entry_from_c(&pwd, Some(username));
    }
}

fn lookup_user_by_uid(uid: u32) -> Result<TargetUser, AsusFanError> {
    let mut buf_size = 4096usize;
    loop {
        let mut buf = vec![0u8; buf_size];
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::zeroed();
        let mut result: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr().cast::<libc::c_char>(),
                buf.len(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            buf_size = buf_size.saturating_mul(2);
            if buf_size > MAX_PASSWD_BUF_BYTES {
                return Err(AsusFanError::PrivilegeError(format!(
                    "Passwd entry for uid {uid} exceeds buffer limit."
                )));
            }
            continue;
        }
        if rc != 0 {
            return Err(AsusFanError::PrivilegeError(format!(
                "Failed to look up uid {uid}: {}",
                io::Error::from_raw_os_error(rc)
            )));
        }
        if result.is_null() {
            return Err(AsusFanError::PrivilegeError(format!(
                "UID {uid} not found in passwd database."
            )));
        }
        let pwd = unsafe { pwd.assume_init() };
        return passwd_entry_from_c(&pwd, None);
    }
}

fn resolve_target_user(
    env: &HashMap<String, String>,
    root_prefix: &Path,
    require_user: bool,
) -> Result<Option<TargetUser>, AsusFanError> {
    let euid = current_euid();
    let candidate = env
        .get("TARGET_USER")
        .filter(|s| !s.is_empty())
        .or_else(|| env.get("SUDO_USER").filter(|s| !s.is_empty()))
        .map(String::as_str);

    let mut user = match candidate {
        Some(raw) if euid == 0 && raw == "root" => {
            if require_user {
                return Err(AsusFanError::PrivilegeError(
                    "Unable to detect a non-root desktop user. Set TARGET_USER or run via sudo."
                        .into(),
                ));
            }
            eprintln!(
                "Warning: Running as root without a non-root SUDO_USER/TARGET_USER; skipping user-space cleanup."
            );
            return Ok(None);
        }
        Some(raw) => match lookup_user_by_name(raw) {
            Ok(u) => u,
            Err(err) if !require_user => {
                eprintln!(
                    "Warning: Failed to resolve target user {raw:?} ({err}); skipping user-space cleanup."
                );
                return Ok(None);
            }
            Err(err) => return Err(err),
        },
        None if euid == 0 => {
            if require_user {
                return Err(AsusFanError::PrivilegeError(
                    "Unable to detect a non-root desktop user. Set TARGET_USER or run via sudo."
                        .into(),
                ));
            }
            eprintln!(
                "Warning: Running as root without SUDO_USER/TARGET_USER; skipping user-space cleanup."
            );
            return Ok(None);
        }
        None => match env
            .get("USER")
            .filter(|s| !s.is_empty() && s.as_str() != "root")
        {
            Some(u) => lookup_user_by_name(u)?,
            None => lookup_user_by_uid(euid)?,
        },
    };

    if !root_prefix.as_os_str().is_empty() {
        let stripped = user
            .home
            .strip_prefix("/")
            .unwrap_or(user.home.as_path())
            .to_path_buf();
        user.home = root_prefix.join(stripped);
    }

    if require_user && !user.home.is_dir() {
        return Err(AsusFanError::PrivilegeError(format!(
            "Resolved home directory does not exist: {}",
            user.home.display()
        )));
    }
    Ok(Some(user))
}

fn find_system_program(name: &str) -> Option<PathBuf> {
    for dir in STANDARD_SYSTEM_BIN_DIRS {
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn find_program(candidates: &[&str], name: &str) -> Option<PathBuf> {
    for abs in candidates {
        let p = Path::new(abs);
        if p.is_file() {
            return Some(p.to_path_buf());
        }
    }
    if current_euid() == 0 {
        return None;
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

const STANDARD_SYSTEM_BIN_DIRS: &[&str] = &["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

fn run_systemctl(args: &[&str]) -> bool {
    let Some(program) = find_system_program("systemctl") else {
        return false;
    };
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn run_as_target_user(
    target_user: &TargetUser,
    program: &Path,
    args: &[&OsStr],
    stdin_source: StdinSource<'_>,
) -> Result<(), AsusFanError> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());

    match stdin_source {
        StdinSource::Null => {
            cmd.stdin(Stdio::null());
        }
        StdinSource::Bytes(_) => {
            cmd.stdin(Stdio::piped());
        }
    }

    if current_euid() == 0 {
        let uid = target_user.uid;
        let gid = target_user.gid;
        cmd.env("HOME", &target_user.home);
        cmd.env("USER", &target_user.name);
        cmd.env("LOGNAME", &target_user.name);
        unsafe {
            cmd.pre_exec(move || {
                if libc::setgroups(0, std::ptr::null()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setgid(gid) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setuid(uid) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn().map_err(|err| {
        AsusFanError::PrivilegeError(format!(
            "Failed to spawn {} as {}: {err}",
            program.display(),
            target_user.name
        ))
    })?;

    if let StdinSource::Bytes(bytes) = stdin_source {
        if let Some(mut stdin) = child.stdin.take() {
            let write_res = stdin.write_all(bytes);
            drop(stdin);
            if let Err(err) = write_res {
                let _ = child.wait();
                return Err(err.into());
            }
        }
    }

    let status = child.wait()?;
    if !status.success() {
        return Err(AsusFanError::PrivilegeError(format!(
            "Command {} exited with status {status}",
            program.display()
        )));
    }
    Ok(())
}

fn run_user_tool_best_effort(target_user: &TargetUser, name: &str, args: &[&OsStr]) {
    let Some(tool) = find_system_program(name) else {
        return;
    };
    let mut cmd = Command::new(tool);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if current_euid() == 0 {
        let uid = target_user.uid;
        let gid = target_user.gid;
        cmd.env("HOME", &target_user.home);
        cmd.env("USER", &target_user.name);
        cmd.env("LOGNAME", &target_user.name);
        unsafe {
            cmd.pre_exec(move || {
                if libc::setgroups(0, std::ptr::null()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setgid(gid) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::setuid(uid) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    let _ = cmd.status();
}

fn refresh_system_desktop_caches(root_is_empty: bool, apps_dirs: &[&str], icon_dirs: &[&str]) {
    if !root_is_empty {
        return;
    }
    if let Some(tool) = find_system_program("update-desktop-database") {
        for dir in apps_dirs {
            if Path::new(dir).is_dir() {
                let _ = Command::new(&tool)
                    .arg(dir)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
    let touch = find_system_program("touch");
    let gtk_cache = find_system_program("gtk-update-icon-cache");
    for dir in icon_dirs {
        if Path::new(dir).is_dir() {
            if let Some(ref touch_bin) = touch {
                let _ = Command::new(touch_bin)
                    .args(["-c", dir])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            if let Some(ref cache_bin) = gtk_cache {
                let _ = Command::new(cache_bin)
                    .args(["-f", "-t", dir])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

fn validate_desktop_file_best_effort(desktop_path: &Path) {
    if let Some(tool) = find_system_program("desktop-file-validate") {
        let _ = Command::new(tool)
            .arg(desktop_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn refresh_user_desktop_caches(target_user: &TargetUser, root_is_empty: bool) {
    let apps_dir = target_user.home.join(".local/share/applications");
    let hicolor_dir = target_user.home.join(".local/share/icons/hicolor");
    if apps_dir.is_dir() {
        run_user_tool_best_effort(
            target_user,
            "update-desktop-database",
            &[apps_dir.as_os_str()],
        );
    }
    if hicolor_dir.is_dir() {
        run_user_tool_best_effort(
            target_user,
            "touch",
            &[OsStr::new("-c"), hicolor_dir.as_os_str()],
        );
        run_user_tool_best_effort(
            target_user,
            "gtk-update-icon-cache",
            &[OsStr::new("-f"), OsStr::new("-t"), hicolor_dir.as_os_str()],
        );
    }
    if root_is_empty {
        if find_system_program("kbuildsycoca6").is_some() {
            run_user_tool_best_effort(
                target_user,
                "kbuildsycoca6",
                &[OsStr::new("--noincremental")],
            );
        } else if find_system_program("kbuildsycoca5").is_some() {
            run_user_tool_best_effort(
                target_user,
                "kbuildsycoca5",
                &[OsStr::new("--noincremental")],
            );
        }
    }
}

fn atomic_install_file(mode: u32, src: &Path, dst: &Path) -> Result<(), AsusFanError> {
    let parent = dst
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            AsusFanError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid destination path: {}", dst.display()),
            ))
        })?;
    fs::create_dir_all(parent)?;
    let mut input = File::open(src)?;
    let mut tmp = NamedTempFile::new_in(parent)?;
    io::copy(&mut input, &mut tmp)?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.persist(dst).map_err(|err| err.error)?;
    Ok(())
}

fn atomic_symlink(target: &Path, link_path: &Path) -> Result<(), AsusFanError> {
    let parent = link_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            AsusFanError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid symlink path: {}", link_path.display()),
            ))
        })?;
    fs::create_dir_all(parent)?;
    let pid = std::process::id();
    let tmp = loop {
        let seq = SYMLINK_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".tmp.link.{pid}.{seq}"));
        match symlink(target, &candidate) {
            Ok(()) => break candidate,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        }
    };
    if let Err(err) = fs::rename(&tmp, link_path) {
        let _ = fs::remove_file(&tmp);
        return Err(err.into());
    }
    Ok(())
}

fn asusfan_only_sudoers_warning(
    admin_groups: &[&str],
    fallback_user: Option<&str>,
) -> Option<&'static str> {
    if admin_groups.is_empty() && fallback_user.is_none() {
        Some(
            "Warning: No admin group (sudo/wheel) or non-root target user detected; \
             /etc/sudoers.d/asusfanctl grants access only to %asusfan. \
             Add desktop users with `sudo usermod -aG asusfan <user>` or re-run with `TARGET_USER=<user>`.",
        )
    } else {
        None
    }
}

fn install_sudoers_rule_with(
    sudoers_dir: &Path,
    admin_groups: &[&str],
    fallback_user: Option<&str>,
) -> Result<(), AsusFanError> {
    let rule = render_manual_sudoers(admin_groups, fallback_user)?;
    fs::create_dir_all(sudoers_dir)?;
    let mut tmp = NamedTempFile::new_in(sudoers_dir)?;
    tmp.write_all(rule.as_bytes())?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o440))?;

    let visudo = find_program(&["/usr/sbin/visudo", "/sbin/visudo"], "visudo");
    match visudo {
        Some(bin) => {
            let output = Command::new(bin)
                .arg("-cf")
                .arg(tmp.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(AsusFanError::PrivilegeError(format!(
                    "visudo validation failed for sudoers rule: {}",
                    stderr.trim()
                )));
            }
        }
        None if current_euid() == 0 => {
            return Err(AsusFanError::PrivilegeError(
                "visudo is required to validate /etc/sudoers.d/asusfanctl when running as root."
                    .into(),
            ));
        }
        None => {}
    }

    tmp.persist(sudoers_dir.join("asusfanctl"))
        .map_err(|err| err.error)?;
    if let Some(warning) = asusfan_only_sudoers_warning(admin_groups, fallback_user) {
        eprintln!("{warning}");
    }
    Ok(())
}

fn verify_payload_dir(dir: &Path) -> bool {
    REQUIRED_PAYLOAD_FILES.iter().all(|rel| {
        let path = dir.join(rel);
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            return false;
        };
        if !metadata.file_type().is_file() {
            return false;
        }

        let mode = metadata.permissions().mode() & 0o7777;
        if mode & (0o6000 | 0o1000) != 0 {
            return false;
        }

        if *rel == "asusfanctl" || *rel == "asusfangui" {
            mode & 0o111 != 0
        } else {
            mode == 0o644
        }
    })
}

fn try_stage_repo_payload(repo_dir: &Path) -> Result<Option<(PathBuf, TempDir)>, AsusFanError> {
    let ctl = repo_dir.join("target/release/asusfanctl");
    let gui = repo_dir.join("target/release/asusfangui");
    let boot = repo_dir.join("systemd/asus-fan-boot.service");
    let wake = repo_dir.join("systemd/asus-fan-wake.service");
    let watch = repo_dir.join("systemd/asus-fan-watch.service");
    let desktop = repo_dir.join("desktop/asusfangui.desktop.in");
    let icon = repo_dir.join("assets/asus-icon.png");

    if ![&ctl, &gui, &boot, &wake, &watch, &desktop, &icon]
        .iter()
        .all(|p| p.is_file())
    {
        return Ok(None);
    }

    let stage_tmp = TempDir::new()?;
    let stage = stage_tmp.path();
    fs::create_dir_all(stage.join("systemd"))?;
    fs::create_dir_all(stage.join("desktop"))?;
    fs::create_dir_all(stage.join("assets"))?;
    fs::copy(&ctl, stage.join("asusfanctl"))?;
    fs::copy(&gui, stage.join("asusfangui"))?;
    fs::copy(&boot, stage.join("systemd/asus-fan-boot.service"))?;
    fs::copy(&wake, stage.join("systemd/asus-fan-wake.service"))?;
    fs::copy(&watch, stage.join("systemd/asus-fan-watch.service"))?;
    fs::copy(&desktop, stage.join("desktop/asusfangui.desktop.in"))?;
    fs::copy(&icon, stage.join("assets/asus-icon.png"))?;
    Ok(Some((stage.to_path_buf(), stage_tmp)))
}

fn should_allow_cwd_payload_fallback(euid: u32) -> bool {
    euid != 0
}

fn download_release_payload_to_temp(
    version: Option<&str>,
) -> Result<(PathBuf, Option<TempDir>), AsusFanError> {
    let temp_dir = tempfile::Builder::new()
        .prefix("asus-fan-payload-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let extracted = crate::updater::download_and_extract_release_payload(version, temp_dir.path())?;
    if !verify_payload_dir(&extracted) {
        return Err(AsusFanError::UpdateFailed(format!(
            "Downloaded release payload is missing required files: {}",
            extracted.display()
        )));
    }
    Ok((extracted, Some(temp_dir)))
}

fn resolve_payload_dir(opts: &InstallOptions) -> Result<(PathBuf, Option<TempDir>), AsusFanError> {
    if let Some(ref explicit) = opts.payload_dir {
        if !verify_payload_dir(explicit) {
            return Err(AsusFanError::UpdateFailed(format!(
                "Missing required files in payload directory: {}",
                explicit.display()
            )));
        }
        return Ok((explicit.clone(), None));
    }

    if let Some(ref version) = opts.version {
        return download_release_payload_to_temp(Some(version.as_str()));
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            if verify_payload_dir(exe_dir) {
                return Ok((exe_dir.to_path_buf(), None));
            }
            for ancestor in exe_dir.ancestors().take(4) {
                if let Some((staged, guard)) = try_stage_repo_payload(ancestor)? {
                    return Ok((staged, Some(guard)));
                }
            }
        }
    }

    // Never load payloads from cwd when privileged (e.g. `sudo asusfanctl install` run in /tmp).
    if should_allow_cwd_payload_fallback(current_euid()) {
        if let Ok(cwd) = std::env::current_dir() {
            if let Some((staged, guard)) = try_stage_repo_payload(&cwd)? {
                return Ok((staged, Some(guard)));
            }
        }
    }

    download_release_payload_to_temp(None)
}

fn should_self_escalate(euid: u32, root_prefix: &Path) -> bool {
    euid != 0 && root_prefix.as_os_str().is_empty()
}

fn build_sudo_install_args(
    target_user: &str,
    current_exe: &Path,
    payload_dir: &Path,
    from_updater: bool,
) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("env"),
        OsString::from(format!("TARGET_USER={target_user}")),
        current_exe.as_os_str().to_os_string(),
        OsString::from("install"),
        OsString::from("--payload-dir"),
        payload_dir.as_os_str().to_os_string(),
    ];
    if from_updater {
        args.push(OsString::from("--from-updater"));
    }
    args
}

fn build_sudo_uninstall_args(target_user: &str, current_exe: &Path) -> Vec<OsString> {
    vec![
        OsString::from("env"),
        OsString::from(format!("TARGET_USER={target_user}")),
        current_exe.as_os_str().to_os_string(),
        OsString::from("uninstall"),
    ]
}

fn run_sudo_command(args: &[OsString], action: &str) -> Result<(), AsusFanError> {
    let sudo = ["/usr/bin/sudo", "/bin/sudo"]
        .iter()
        .map(std::path::Path::new)
        .find(|path| path.is_file())
        .ok_or_else(|| {
            AsusFanError::PrivilegeError(format!("Unable to locate sudo for {action}"))
        })?;
    let status = Command::new(sudo).args(args).status().map_err(|err| {
        AsusFanError::PrivilegeError(format!("Failed to run sudo for {action}: {err}"))
    })?;
    if !status.success() {
        return Err(AsusFanError::PrivilegeError(format!(
            "Elevated {action} failed with exit status: {status}"
        )));
    }
    Ok(())
}

/// Runs the pure-Rust system-wide installation flow with optional legacy per-user migration.
pub fn run_install(
    opts: &InstallOptions,
    env: &HashMap<String, String>,
) -> Result<(), AsusFanError> {
    let admin_groups = detect_existing_admin_groups();
    run_install_inner(opts, env, &admin_groups, None)
}

fn run_install_inner(
    opts: &InstallOptions,
    env: &HashMap<String, String>,
    admin_groups: &[&str],
    forced_target_user: Option<Option<TargetUser>>,
) -> Result<(), AsusFanError> {
    if std::env::consts::ARCH != "x86_64" {
        return Err(AsusFanError::UpdateFailed(format!(
            "Unsupported architecture '{}'. Only x86_64 is supported.",
            std::env::consts::ARCH
        )));
    }

    let root_prefix = resolve_root_prefix(env);
    let root_is_empty = root_prefix.as_os_str().is_empty();
    check_no_system_package_conflict(&root_prefix, "install")?;

    if let Some(raw_target) = env.get("TARGET_USER").filter(|s| !s.is_empty()) {
        validate_target_username(raw_target)?;
    }

    let (payload_dir, _stage_guard) = resolve_payload_dir(opts)?;

    // Download/verify payload unprivileged first; elevate only for the system install step.
    if should_self_escalate(current_euid(), &root_prefix) {
        let target_user = resolve_target_user(env, &root_prefix, true)?
            .ok_or_else(|| AsusFanError::PrivilegeError("Unable to resolve target user.".into()))?;
        let exe = std::env::current_exe().map_err(|err| {
            AsusFanError::PrivilegeError(format!("Failed to resolve current executable: {err}"))
        })?;
        let payload_for_sudo = fs::canonicalize(&payload_dir).unwrap_or(payload_dir);
        let args = build_sudo_install_args(
            &target_user.name,
            &exe,
            &payload_for_sudo,
            opts.from_updater,
        );
        return run_sudo_command(&args, "install");
    }

    let target_user = match forced_target_user {
        Some(user_opt) => user_opt,
        None => resolve_target_user(env, &root_prefix, false)?,
    };

    let opt_dir = root_join(&root_prefix, "opt/asus-fan-ctl");
    let opt_bin_dir = opt_dir.join("bin");
    let opt_systemd_dir = opt_dir.join("systemd");
    let state_dir = root_join(&root_prefix, "var/lib/asus-fan-ctl");
    let systemd_etc_dir = root_join(&root_prefix, "etc/systemd/system");
    let sudoers_dir = root_join(&root_prefix, "etc/sudoers.d");
    let usr_local_bin = root_join(&root_prefix, "usr/local/bin");
    let sys_icon = root_join(
        &root_prefix,
        "usr/local/share/icons/hicolor/128x128/apps/asusfangui.png",
    );
    let sys_desktop = root_join(
        &root_prefix,
        "usr/local/share/applications/asusfangui.desktop",
    );

    let desktop_tpl = fs::read_to_string(payload_dir.join("desktop/asusfangui.desktop.in"))?;
    let desktop_rendered = render_desktop_entry(
        &desktop_tpl,
        Path::new(MANUAL_GUI_PATH),
        Path::new(MANUAL_ICON_NAME),
    );

    let is_update = opt_dir.is_dir()
        || usr_local_bin.join("asusfanctl").exists()
        || usr_local_bin.join("asusfangui").exists()
        || usr_local_bin.join("asus-fan-ctl").exists()
        || systemd_etc_dir.join("asus-fan-boot.service").exists()
        || systemd_etc_dir.join("asus-fan-service.service").exists();

    let is_v1_upgrade = LEGACY_V1_STATE_FILES
        .iter()
        .any(|f| state_dir.join(f).is_file())
        || opt_dir.join("rog-fan-switcher.py").is_file()
        || systemd_etc_dir.join("asus-fan-service.service").exists();

    // 1. Ensure the `asusfan` system group exists (idempotent, warns if groupadd is absent).
    ensure_asusfan_system_group(root_is_empty);

    // 2. Stop watcher services before mutating binaries.
    let mut watch_guard = WatchRestartGuard::new(root_is_empty);
    if root_is_empty
        && (is_update
            || opts.from_updater
            || run_systemctl(&["is-active", "--quiet", "asus-fan-watch.service"]))
    {
        let _ = run_systemctl(&["stop", "asus-fan-watch.service"]);
        watch_guard.arm();
        let _ = run_systemctl(&["stop", "asus-fan-watcher.service"]);
    }

    // 3. Validate and atomically install fixed sudoers allowlist BEFORE replacing binaries.
    let fallback_user = target_user.as_ref().map(|u| u.name.as_str());
    install_sudoers_rule_with(&sudoers_dir, admin_groups, fallback_user)?;

    // 4. Atomically install root-owned CLI/daemon, GUI, systemd units, icon, and desktop entry.
    fs::create_dir_all(&opt_bin_dir)?;
    fs::set_permissions(&opt_dir, fs::Permissions::from_mode(0o755))?;
    fs::set_permissions(&opt_bin_dir, fs::Permissions::from_mode(0o755))?;

    let opt_asusfanctl = resolve_install_helper_path(&root_prefix);
    let opt_asusfangui = opt_bin_dir.join("asusfangui");
    atomic_install_file(0o755, &payload_dir.join("asusfanctl"), &opt_asusfanctl)?;
    fs::set_permissions(&opt_asusfanctl, fs::Permissions::from_mode(0o755))?;
    atomic_install_file(0o755, &payload_dir.join("asusfangui"), &opt_asusfangui)?;
    fs::set_permissions(&opt_asusfangui, fs::Permissions::from_mode(0o755))?;

    for unit in ACTIVE_SYSTEMD_UNITS {
        atomic_install_file(
            0o644,
            &payload_dir.join("systemd").join(unit),
            &opt_systemd_dir.join(unit),
        )?;
    }
    remove_file_or_symlink(&opt_dir.join("uninstall.sh"))?;

    let ctl_target = if root_is_empty {
        PathBuf::from("/opt/asus-fan-ctl/bin/asusfanctl")
    } else {
        opt_asusfanctl.clone()
    };
    let gui_target = if root_is_empty {
        PathBuf::from("/opt/asus-fan-ctl/bin/asusfangui")
    } else {
        opt_asusfangui.clone()
    };
    let unit_prefix = if root_is_empty {
        PathBuf::from("/opt/asus-fan-ctl/systemd")
    } else {
        opt_systemd_dir.clone()
    };
    atomic_symlink(&ctl_target, &usr_local_bin.join("asusfanctl"))?;
    atomic_symlink(&gui_target, &usr_local_bin.join("asusfangui"))?;

    atomic_install_file(0o644, &payload_dir.join("assets/asus-icon.png"), &sys_icon)?;
    let desktop_parent = sys_desktop.parent().ok_or_else(|| {
        AsusFanError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid desktop path: {}", sys_desktop.display()),
        ))
    })?;
    fs::create_dir_all(desktop_parent)?;
    {
        let mut tmp = NamedTempFile::new_in(desktop_parent)?;
        tmp.write_all(desktop_rendered.as_bytes())?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))?;
        tmp.persist(&sys_desktop).map_err(|err| err.error)?;
    }
    validate_desktop_file_best_effort(&sys_desktop);
    refresh_system_desktop_caches(
        root_is_empty,
        &["/usr/local/share/applications"],
        &["/usr/local/share/icons/hicolor"],
    );

    // 5. Preserve JSON state, archive v1 state files, and remove legacy Python v1/v2 artifacts.
    if is_v1_upgrade {
        let backup_dir = state_dir.join("legacy-v1-backup");
        fs::create_dir_all(&backup_dir)?;
        for legacy_state in LEGACY_V1_STATE_FILES {
            let src = state_dir.join(legacy_state);
            if src.exists() {
                fs::rename(&src, backup_dir.join(legacy_state))?;
            }
        }
    }

    for rel_dir in ["asus_fan", "assets", "desktop"] {
        remove_dir_or_symlink(&opt_dir.join(rel_dir))?;
    }
    for path in [
        opt_bin_dir.join("asus-fan-ctl"),
        opt_bin_dir.join("asus-fan-switcher"),
        opt_bin_dir.join("rog-fan-switcher"),
        opt_dir.join("asus-fan-ctl"),
        opt_dir.join("asus-fan-service"),
        opt_dir.join("rog-fan-switcher.py"),
        opt_dir.join("asus-fan-service.service"),
        opt_dir.join("asus-fan-wake.service"),
        usr_local_bin.join("asus-fan-ctl"),
        usr_local_bin.join("asus-fan-switcher"),
        usr_local_bin.join("rog-fan-switcher"),
        usr_local_bin.join("asus-fan-service"),
        usr_local_bin.join("asus-fan-watcher"),
        sudoers_dir.join("asus-fan-ctl"),
        root_join(
            &root_prefix,
            "usr/share/applications/asus-fan-switcher.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/share/applications/rog-fan-switcher.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/local/share/applications/asus-fan-switcher.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/local/share/applications/rog-fan-switcher.desktop",
        ),
    ] {
        remove_file_or_symlink(&path)?;
    }

    // 6. Best-effort legacy per-user migration (removes ~/.local/ files, preserves ~/.config/asusfangui/).
    if let Some(ref user) = target_user {
        if user.home.is_dir() {
            if let Err(err) = run_as_target_user(
                user,
                &opt_asusfanctl,
                &[
                    OsStr::new("internal-remove-user-artifacts"),
                    OsStr::new("--home"),
                    user.home.as_os_str(),
                    OsStr::new("--preserve-config"),
                ],
                StdinSource::Null,
            ) {
                eprintln!("Warning: Failed to remove legacy per-user GUI files: {err}");
            }
            if let Err(err) = migrate_legacy_autostart(user, &opt_asusfanctl) {
                eprintln!("Warning: Failed to migrate legacy autostart desktop entry: {err}");
            }
            refresh_user_desktop_caches(user, root_is_empty);
        }
    }

    // 7. Disable legacy systemd units and activate current units.
    for old_unit in LEGACY_SYSTEMD_UNITS {
        if root_is_empty {
            let _ = run_systemctl(&["disable", "--now", old_unit]);
        }
        remove_file_or_symlink(&systemd_etc_dir.join(old_unit))?;
    }

    for unit in ACTIVE_SYSTEMD_UNITS {
        atomic_symlink(&unit_prefix.join(unit), &systemd_etc_dir.join(unit))?;
    }

    if root_is_empty {
        if !run_systemctl(&["daemon-reload"]) {
            return Err(AsusFanError::Io(io::Error::other(
                "systemctl daemon-reload failed",
            )));
        }
        if !run_systemctl(&["enable", "asus-fan-boot.service"]) {
            return Err(AsusFanError::Io(io::Error::other(
                "systemctl enable asus-fan-boot.service failed",
            )));
        }
        let _ = run_systemctl(&["enable", "asus-fan-wake.service"]);
        if !run_systemctl(&["enable", "asus-fan-watch.service"]) {
            return Err(AsusFanError::Io(io::Error::other(
                "systemctl enable asus-fan-watch.service failed",
            )));
        }
        let _ = run_systemctl(&["restart", "asus-fan-boot.service"]);
        if !run_systemctl(&["start", "asus-fan-watch.service"]) {
            return Err(AsusFanError::Io(io::Error::other(
                "systemctl start asus-fan-watch.service failed",
            )));
        }
    }

    watch_guard.disarm();

    if !opts.from_updater {
        if is_update {
            println!("Update complete!");
        } else {
            println!("Installation complete!");
        }
        println!(
            "- CLI/daemon installed at: {}/bin/asusfanctl (/usr/local/bin/asusfanctl)",
            opt_dir.display()
        );
        println!(
            "- Desktop GUI installed at: {}/bin/asusfangui (/usr/local/bin/asusfangui)",
            opt_dir.display()
        );
        println!("- Desktop entry: {}", sys_desktop.display());
        if is_v1_upgrade {
            println!(
                "- Upgrade note (v1 -> v2+): Run Setup once via the GUI or sudo asusfanctl setup."
            );
        }
    }

    Ok(())
}

/// Runs the pure-Rust system and user-space uninstallation flow.
pub fn run_uninstall(env: &HashMap<String, String>) -> Result<(), AsusFanError> {
    let root_prefix = resolve_root_prefix(env);
    let root_is_empty = root_prefix.as_os_str().is_empty();
    check_no_system_package_conflict(&root_prefix, "uninstall")?;
    if should_self_escalate(current_euid(), &root_prefix) {
        let target_user = resolve_target_user(env, &root_prefix, true)?
            .ok_or_else(|| AsusFanError::PrivilegeError("Unable to resolve target user.".into()))?;
        let exe = std::env::current_exe().map_err(|err| {
            AsusFanError::PrivilegeError(format!("Failed to resolve current executable: {err}"))
        })?;
        let args = build_sudo_uninstall_args(&target_user.name, &exe);
        return run_sudo_command(&args, "uninstall");
    }

    let target_user = resolve_target_user(env, &root_prefix, false)?;

    let opt_dir = root_join(&root_prefix, "opt/asus-fan-ctl");
    let state_dir = root_join(&root_prefix, "var/lib/asus-fan-ctl");
    let systemd_etc_dir = root_join(&root_prefix, "etc/systemd/system");
    let sudoers_dir = root_join(&root_prefix, "etc/sudoers.d");
    let usr_local_bin = root_join(&root_prefix, "usr/local/bin");

    if root_is_empty {
        for watcher_unit in ["asus-fan-watch.service", "asus-fan-watcher.service"] {
            let _ = run_systemctl(&["stop", watcher_unit]);
        }
    }

    if root_is_empty {
        let state_store = StateStore::new(&state_dir);
        if state_store.has_factory_default() {
            let controller = FanController::new(state_store, false).with_log_source("uninstall");
            if let Err(err) = controller.reset() {
                eprintln!(
                    "Warning: Failed to restore Factory Default curves before uninstall: {err}"
                );
            }
        }
    }

    for unit in ALL_UNINSTALL_UNITS {
        if root_is_empty {
            let _ = run_systemctl(&["disable", "--now", unit]);
        }
        remove_file_or_symlink(&systemd_etc_dir.join(unit))?;
        if systemd_etc_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&systemd_etc_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir()
                        && path
                            .file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.ends_with(".wants"))
                    {
                        remove_file_or_symlink(&path.join(unit))?;
                    }
                }
            }
        }
    }
    if root_is_empty {
        let _ = run_systemctl(&["daemon-reload"]);
    }

    // Remove user-space artifacts BEFORE deleting /opt/asus-fan-ctl or /usr/local/bin/asusfanctl.
    if let Some(ref user) = target_user {
        if user.home.is_dir() {
            let helper = resolve_uninstall_helper_path(&root_prefix);
            if let Err(err) = run_as_target_user(
                user,
                &helper,
                &[
                    OsStr::new("internal-remove-user-artifacts"),
                    OsStr::new("--home"),
                    user.home.as_os_str(),
                ],
                StdinSource::Null,
            ) {
                eprintln!(
                    "Warning: Failed to run user-space cleanup helper ({}): {err}",
                    helper.display()
                );
            }
            refresh_user_desktop_caches(user, root_is_empty);
        }
    }

    for path in [
        usr_local_bin.join("asusfanctl"),
        usr_local_bin.join("asusfangui"),
        usr_local_bin.join("asus-fan-ctl"),
        usr_local_bin.join("asus-fan-service"),
        usr_local_bin.join("asus-fan-watcher"),
        usr_local_bin.join("asus-fan-switcher"),
        usr_local_bin.join("rog-fan-switcher"),
        sudoers_dir.join("asusfanctl"),
        sudoers_dir.join("asus-fan-ctl"),
        sudoers_dir.join("rog-fan-ctl"),
        sudoers_dir.join("rog-fan-switcher"),
        root_join(
            &root_prefix,
            "usr/local/share/applications/asusfangui.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/local/share/icons/hicolor/128x128/apps/asusfangui.png",
        ),
        root_join(
            &root_prefix,
            "usr/share/applications/asus-fan-switcher.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/share/applications/rog-fan-switcher.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/local/share/applications/asus-fan-switcher.desktop",
        ),
        root_join(
            &root_prefix,
            "usr/local/share/applications/rog-fan-switcher.desktop",
        ),
    ] {
        remove_file_or_symlink(&path)?;
    }

    remove_dir_or_symlink(&opt_dir)?;
    remove_dir_or_symlink(&state_dir)?;

    refresh_system_desktop_caches(
        root_is_empty,
        &["/usr/share/applications", "/usr/local/share/applications"],
        &["/usr/share/icons/hicolor", "/usr/local/share/icons/hicolor"],
    );

    println!(
        "Uninstall complete. Fan curves have been restored to factory defaults and legacy artifacts removed."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn verify_payload_dir_rejects_symlinks_and_unexecutable_binaries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let payload = dir.path();
        for rel in REQUIRED_PAYLOAD_FILES {
            let path = payload.join(rel);
            fs::create_dir_all(path.parent().expect("payload parent")).expect("mkdir payload");
            fs::write(&path, b"payload").expect("write payload");
            let mode = if *rel == "asusfanctl" || *rel == "asusfangui" {
                0o755
            } else {
                0o644
            };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).expect("set mode");
        }

        assert!(verify_payload_dir(payload));

        fs::remove_file(payload.join("asusfanctl")).expect("remove binary");
        let target = payload.join("asusfangui");
        symlink(&target, payload.join("asusfanctl")).expect("create symlink");
        assert!(
            !verify_payload_dir(payload),
            "symlink payload must be rejected"
        );

        fs::remove_file(payload.join("asusfanctl")).expect("remove symlink");
        fs::write(payload.join("asusfanctl"), b"payload").expect("write binary");
        fs::set_permissions(
            payload.join("asusfanctl").as_path(),
            fs::Permissions::from_mode(0o644),
        )
        .expect("set bad mode");
        assert!(
            !verify_payload_dir(payload),
            "non-executable binary must be rejected"
        );
    }

    #[test]
    fn find_system_program_never_falls_back_to_path() {
        let resolver = |name: &str| {
            let candidates: &[&str] = &["/usr/bin", "/bin", "/usr/sbin", "/sbin"];
            candidates
                .iter()
                .map(|dir| Path::new(dir).join(name))
                .find(|path| path.is_file())
        };

        assert_eq!(resolver("definitely-not-a-real-system-tool-xyz"), None);
        std::env::set_var("PATH", "/tmp");
        assert_eq!(
            find_system_program("definitely-not-a-real-system-tool-xyz"),
            None
        );
        std::env::remove_var("PATH");
    }

    #[test]
    fn run_as_target_user_drops_to_desktop_user() {
        if current_euid() != 0 {
            return;
        }
        let username = std::env::var("SUDO_USER").unwrap_or_else(|_| "mriza".to_string());
        let target = lookup_user_by_name(&username).expect("desktop user lookup should succeed");
        let id = find_system_program("id").unwrap_or_else(|| PathBuf::from("/usr/bin/id"));
        run_as_target_user(&target, &id, &[OsStr::new("-u")], StdinSource::Null)
            .expect("root should drop privileges and execute as target user");
    }

    #[test]
    fn validate_target_username_rejects_empty_root_slashes_and_whitespace() {
        for bad in [
            "",
            "root",
            "ALL",
            "all",
            "All",
            "alice/bob",
            "../alice",
            "alice bob",
            "alice\tbob",
            "alice\nbob",
            "alice:bob",
            "alice,bob",
            "alice*",
            "-alice",
            ".alice",
        ] {
            assert!(
                validate_target_username(bad).is_err(),
                "expected username {bad:?} to be rejected"
            );
        }
        for good in ["alice", "bob_1", "user-2", "dev.user"] {
            assert!(
                validate_target_username(good).is_ok(),
                "expected username {good:?} to be accepted"
            );
        }
    }

    #[test]
    fn remove_legacy_user_gui_files_preserves_config_and_autostart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path();

        for rel in LEGACY_USER_GUI_FILES {
            let p = home.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(&p, b"legacy").expect("write");
        }
        let settings = home.join(".config/asusfangui/settings.json");
        fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir settings");
        fs::write(&settings, b"{\"poll_interval_secs\":5}").expect("write settings");
        let autostart = home.join(USER_AUTOSTART_FILE);
        fs::create_dir_all(autostart.parent().expect("parent")).expect("mkdir autostart");
        fs::write(&autostart, b"[Desktop Entry]\n").expect("write autostart");

        remove_legacy_user_gui_files_in_home(home).expect("remove legacy gui files");

        for rel in LEGACY_USER_GUI_FILES {
            assert!(!home.join(rel).exists(), "{rel} should be removed");
        }
        assert_eq!(
            fs::read_to_string(&settings).expect("read settings"),
            "{\"poll_interval_secs\":5}"
        );
        assert!(autostart.is_file(), "autostart file must be preserved");
    }

    #[test]
    fn rewrite_legacy_autostart_content_updates_only_legacy_exec() {
        let legacy = "[Desktop Entry]\nType=Application\nName=ASUS Fan\nExec=/home/alice/.local/bin/asusfangui --minimized\nIcon=/home/alice/.local/share/icons/hicolor/128x128/apps/asusfangui.png\n";
        let rewritten = rewrite_legacy_autostart_content(legacy).expect("should rewrite");
        assert!(rewritten.contains("Type=Application\n"));
        assert!(rewritten.contains("Name=ASUS Fan\n"));
        assert!(rewritten.contains("Exec=/usr/local/bin/asusfangui --minimized\n"));
        assert!(rewritten.contains("Icon=asusfangui\n"));
        assert!(!rewritten.contains(".local/bin/asusfangui"));

        let already_sys =
            "[Desktop Entry]\nExec=/usr/local/bin/asusfangui --minimized\nIcon=asusfangui\n";
        assert!(rewrite_legacy_autostart_content(already_sys).is_none());
    }

    #[test]
    fn install_sudoers_rule_with_empty_admin_and_no_user_emits_asusfan_only() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sudoers_dir = dir.path().join("etc/sudoers.d");
        install_sudoers_rule_with(&sudoers_dir, &[], None)
            .expect("empty admin groups + no fallback user should succeed");

        let sudoers_path = sudoers_dir.join("asusfanctl");
        assert_eq!(
            fs::metadata(&sudoers_path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777,
            0o440
        );
        let content = fs::read_to_string(&sudoers_path).expect("read sudoers");
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("%asusfan ALL=(root) NOPASSWD: "));
        assert!(!content.contains("self-update"));
        let cmd_count = lines[0]
            .split_once("NOPASSWD: ")
            .expect("NOPASSWD")
            .1
            .split(", ")
            .count();
        assert_eq!(cmd_count, BASE_SUDOERS_COMMANDS.len());
    }

    #[test]
    fn read_regular_file_under_home_nofollow_blocks_symlink_ancestors_leaf_and_oversize() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let outside = dir.path().join("outside");
        let canary = outside.join("autostart/asusfangui.desktop");
        fs::create_dir_all(canary.parent().expect("parent")).expect("mkdir outside");
        fs::write(&canary, b"Exec=/home/u/.local/bin/asusfangui\n").expect("write canary");

        let rel = Path::new(USER_AUTOSTART_FILE);

        // Symlinked .config directory is rejected without reading target.
        fs::create_dir_all(&home).expect("mkdir home");
        symlink(&outside, home.join(".config")).expect("symlink .config");
        assert_eq!(
            read_regular_file_under_home_nofollow(&home, rel, MAX_AUTOSTART_BYTES)
                .expect("symlink ancestor must return Ok(None)"),
            None
        );

        // Real .config with symlinked autostart directory is rejected.
        fs::remove_file(home.join(".config")).expect("unlink .config");
        fs::create_dir_all(home.join(".config")).expect("mkdir .config");
        symlink(outside.join("autostart"), home.join(".config/autostart"))
            .expect("symlink autostart");
        assert_eq!(
            read_regular_file_under_home_nofollow(&home, rel, MAX_AUTOSTART_BYTES)
                .expect("symlink subdir must return Ok(None)"),
            None
        );

        // Real .config/autostart with symlinked leaf file is rejected.
        fs::remove_file(home.join(".config/autostart")).expect("unlink autostart");
        fs::create_dir_all(home.join(".config/autostart")).expect("mkdir autostart");
        symlink(&canary, home.join(rel)).expect("symlink leaf");
        assert_eq!(
            read_regular_file_under_home_nofollow(&home, rel, MAX_AUTOSTART_BYTES)
                .expect("symlink leaf must return Ok(None)"),
            None
        );

        // Regular file exceeding max_bytes is skipped.
        fs::remove_file(home.join(rel)).expect("unlink leaf");
        fs::write(home.join(rel), b"0123456789").expect("write oversize");
        assert_eq!(
            read_regular_file_under_home_nofollow(&home, rel, 5)
                .expect("oversize file must return Ok(None)"),
            None
        );

        // Regular file within max_bytes is read cleanly.
        assert_eq!(
            read_regular_file_under_home_nofollow(&home, rel, MAX_AUTOSTART_BYTES)
                .expect("regular file read should succeed"),
            Some("0123456789".to_string())
        );
    }

    #[test]
    fn run_install_succeeds_without_target_user_or_admin_groups() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let payload = root.join("payload");
        for rel in REQUIRED_PAYLOAD_FILES {
            let p = payload.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir payload");
            fs::write(&p, b"dummy").expect("write payload");
            let mode = if *rel == "asusfanctl" || *rel == "asusfangui" {
                0o755
            } else {
                0o644
            };
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).expect("set mode");
        }

        let env = HashMap::from([(
            "ASUS_FAN_TEST_ROOT".to_string(),
            root.to_string_lossy().into_owned(),
        )]);
        let opts = InstallOptions {
            payload_dir: Some(payload),
            ..Default::default()
        };
        run_install_inner(&opts, &env, &[], Some(None))
            .expect("install must succeed with no admin groups and no target user");

        let sudoers = fs::read_to_string(root.join("etc/sudoers.d/asusfanctl")).expect("sudoers");
        let lines: Vec<&str> = sudoers.lines().collect();
        assert_eq!(
            lines.len(),
            1,
            "expected %asusfan-only single line, got:\n{sudoers}"
        );
        assert!(lines[0].starts_with("%asusfan ALL=(root) NOPASSWD: "));
        assert!(!sudoers.contains("self-update"));
        assert!(!sudoers.contains('*'));
        let cmd_count = lines[0]
            .split_once("NOPASSWD: ")
            .expect("NOPASSWD")
            .1
            .split(", ")
            .count();
        assert_eq!(cmd_count, BASE_SUDOERS_COMMANDS.len());
        assert!(root.join("opt/asus-fan-ctl/bin/asusfangui").is_file());
        assert!(root.join("usr/local/bin/asusfangui").exists());
        assert!(root
            .join("usr/local/share/applications/asusfangui.desktop")
            .is_file());
        assert!(root
            .join("usr/local/share/icons/hicolor/128x128/apps/asusfangui.png")
            .is_file());
    }

    #[test]
    fn write_user_file_from_reader_replaces_symlink_without_touching_canary() {
        let dir = tempfile::tempdir().expect("tempdir");
        let canary = dir.path().join("canary.txt");
        fs::write(&canary, b"DO-NOT-TOUCH").expect("write canary");
        let dest = dir.path().join("sub").join("target.bin");
        fs::create_dir_all(dest.parent().expect("parent")).expect("mkdir");
        symlink(&canary, &dest).expect("create symlink");

        let mut reader = Cursor::new(b"new-binary-payload".as_slice());
        write_user_file_from_reader(&dest, 0o755, &mut reader).expect("write should succeed");

        assert_eq!(
            fs::read_to_string(&canary).expect("read canary"),
            "DO-NOT-TOUCH"
        );
        let meta = fs::symlink_metadata(&dest).expect("symlink_metadata");
        assert!(
            !meta.file_type().is_symlink(),
            "dest must no longer be a symlink"
        );
        assert_eq!(meta.permissions().mode() & 0o777, 0o755);
        assert_eq!(fs::read(&dest).expect("read dest"), b"new-binary-payload");
    }

    #[test]
    fn write_user_file_from_reader_rejects_symlink_parent_and_setuid_mode() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real_dir = dir.path().join("real");
        fs::create_dir(&real_dir).expect("mkdir real");
        let link_dir = dir.path().join("link_parent");
        symlink(&real_dir, &link_dir).expect("symlink dir");

        let mut reader = Cursor::new(b"payload".as_slice());
        assert!(write_user_file_from_reader(&link_dir.join("file"), 0o644, &mut reader).is_err());

        let mut reader2 = Cursor::new(b"payload".as_slice());
        assert!(write_user_file_from_reader(&real_dir.join("file"), 0o4755, &mut reader2).is_err());
    }

    #[test]
    fn remove_user_artifacts_in_home_deletes_all_current_and_legacy_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path();

        let files = [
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
        for rel in files {
            let p = home.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(&p, b"artifact").expect("write");
        }
        let unrelated = home.join(".config/other.txt");
        fs::write(&unrelated, b"keep").expect("write unrelated");

        remove_user_artifacts_in_home(home).expect("remove should succeed");

        for rel in files {
            assert!(!home.join(rel).exists(), "{rel} should be removed");
        }
        assert!(
            !home.join(".config/asusfangui").exists(),
            ".config/asusfangui dir should be removed"
        );
        assert_eq!(
            fs::read_to_string(&unrelated).expect("read unrelated"),
            "keep"
        );
    }

    #[test]
    fn remove_user_artifacts_in_home_unlinks_symlinks_without_touching_targets() {
        let dir = tempfile::tempdir().expect("tempdir");
        let home = dir.path().join("home");
        let canary_dir = dir.path().join("canary_dir");
        fs::create_dir_all(&canary_dir).expect("mkdir canary_dir");
        let canary_file = canary_dir.join("keep.txt");
        fs::write(&canary_file, b"SAFE").expect("write canary");

        let bin_dir = home.join(".local/bin");
        let cfg_dir = home.join(".config");
        fs::create_dir_all(&bin_dir).expect("mkdir bin");
        fs::create_dir_all(&cfg_dir).expect("mkdir cfg");
        symlink(&canary_file, bin_dir.join("asusfangui")).expect("symlink file");
        symlink(&canary_dir, cfg_dir.join("asusfangui")).expect("symlink dir");

        remove_user_artifacts_in_home(&home).expect("remove should succeed");

        assert!(fs::symlink_metadata(bin_dir.join("asusfangui")).is_err());
        assert!(fs::symlink_metadata(cfg_dir.join("asusfangui")).is_err());
        assert_eq!(
            fs::read_to_string(&canary_file).expect("read canary"),
            "SAFE"
        );
    }

    #[test]
    fn resolve_uninstall_helper_path_prefers_opt_then_usr_local() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let opt_bin = root.join("opt/asus-fan-ctl/bin/asusfanctl");
        let usr_local_bin = root.join("usr/local/bin/asusfanctl");

        assert_eq!(resolve_install_helper_path(root), opt_bin);

        fs::create_dir_all(usr_local_bin.parent().expect("parent")).expect("mkdir usr/local/bin");
        fs::write(&usr_local_bin, b"usr").expect("write usr");
        assert_eq!(resolve_uninstall_helper_path(root), usr_local_bin);

        fs::create_dir_all(opt_bin.parent().expect("parent")).expect("mkdir opt bin");
        fs::write(&opt_bin, b"opt").expect("write opt");
        assert_eq!(resolve_uninstall_helper_path(root), opt_bin);
    }

    #[test]
    fn watch_restart_guard_disarms_cleanly_on_success() {
        let mut guard = WatchRestartGuard::new(false);
        assert!(!guard.is_armed());
        guard.arm();
        assert!(guard.is_armed());
        guard.disarm();
        assert!(!guard.is_armed());
    }

    #[test]
    fn render_desktop_entry_replaces_exec_and_icon_placeholders() {
        let tpl = "[Desktop Entry]\nExec=__EXEC__\nIcon=__ICON__\n";
        let rendered = render_desktop_entry(
            tpl,
            Path::new("/home/alice/.local/bin/asusfangui"),
            Path::new("/home/alice/.local/share/icons/hicolor/128x128/apps/asusfangui.png"),
        );
        assert!(rendered.contains("Exec=/home/alice/.local/bin/asusfangui\n"));
        assert!(rendered
            .contains("Icon=/home/alice/.local/share/icons/hicolor/128x128/apps/asusfangui.png\n"));
        assert!(!rendered.contains("__EXEC__"));
        assert!(!rendered.contains("__ICON__"));
    }

    #[test]
    fn run_install_and_uninstall_honor_test_root_and_reject_invalid_inputs() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut env = HashMap::new();
        env.insert(
            "ASUS_FAN_TEST_ROOT".into(),
            dir.path().to_string_lossy().into_owned(),
        );
        env.insert("TARGET_USER".into(), "root".into());

        let opts = InstallOptions {
            payload_dir: Some(dir.path().join("missing-payload")),
            ..Default::default()
        };
        let err = run_install(&opts, &env).expect_err("root target must be rejected");
        assert!(
            matches!(err, AsusFanError::PrivilegeError(ref msg) if msg.contains("root")),
            "expected PrivilegeError mentioning reserved root target, got: {err:?}"
        );

        // Uninstall removes all system/legacy artifacts under test root even without target user.
        let legacy_files = [
            "usr/local/bin/asusfanctl",
            "usr/local/bin/asus-fan-ctl",
            "usr/local/bin/asus-fan-service",
            "usr/local/bin/asus-fan-watcher",
            "usr/local/bin/asus-fan-switcher",
            "usr/local/bin/rog-fan-switcher",
            "etc/sudoers.d/asusfanctl",
            "etc/sudoers.d/asus-fan-ctl",
            "etc/sudoers.d/rog-fan-ctl",
            "etc/sudoers.d/rog-fan-switcher",
            "etc/systemd/system/asus-fan-boot.service",
            "etc/systemd/system/asus-fan-wake.service",
            "etc/systemd/system/asus-fan-watch.service",
            "etc/systemd/system/asus-fan-service.service",
            "etc/systemd/system/asus-fan-watcher.service",
            "etc/systemd/system/asus-fan-ctl.service",
            "etc/systemd/system/rog-fan-control.service",
            "etc/systemd/system/multi-user.target.wants/asus-fan-watch.service",
            "usr/share/applications/asus-fan-switcher.desktop",
            "usr/share/applications/rog-fan-switcher.desktop",
            "usr/local/share/applications/asus-fan-switcher.desktop",
            "usr/local/share/applications/rog-fan-switcher.desktop",
            "opt/asus-fan-ctl/uninstall.sh",
            "var/lib/asus-fan-ctl/config.json",
        ];
        for rel in legacy_files {
            let p = dir.path().join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            fs::write(&p, b"old").expect("write");
        }
        env.remove("TARGET_USER");
        env.insert("SUDO_USER".into(), "nonexistent_user_for_test".into());
        run_uninstall(&env).expect("uninstall should clean system artifacts despite missing user");
        for rel in legacy_files {
            assert!(!dir.path().join(rel).exists(), "{rel} should be removed");
        }
        assert!(!dir.path().join("opt/asus-fan-ctl").exists());
        assert!(!dir.path().join("var/lib/asus-fan-ctl").exists());
    }

    #[test]
    fn cwd_payload_fallback_is_disabled_for_root() {
        assert!(!should_allow_cwd_payload_fallback(0));
        assert!(should_allow_cwd_payload_fallback(1000));
    }

    #[test]
    fn sudo_escalation_helpers_match_expected_argv_and_guard() {
        assert!(!should_self_escalate(0, Path::new("")));
        assert!(!should_self_escalate(1000, Path::new("/tmp/test-root")));
        assert!(should_self_escalate(1000, Path::new("")));

        let install_args = build_sudo_install_args(
            "alice",
            Path::new("/usr/local/bin/asusfanctl"),
            Path::new("/tmp/asus-fan-payload-1"),
            false,
        );
        assert_eq!(
            install_args,
            vec![
                OsString::from("env"),
                OsString::from("TARGET_USER=alice"),
                OsString::from("/usr/local/bin/asusfanctl"),
                OsString::from("install"),
                OsString::from("--payload-dir"),
                OsString::from("/tmp/asus-fan-payload-1"),
            ]
        );

        let updater_args = build_sudo_install_args(
            "alice",
            Path::new("/tmp/payload/asusfanctl"),
            Path::new("/tmp/payload"),
            true,
        );
        assert_eq!(updater_args.last(), Some(&OsString::from("--from-updater")));

        let uninstall_args =
            build_sudo_uninstall_args("alice", Path::new("/usr/local/bin/asusfanctl"));
        assert_eq!(
            uninstall_args,
            vec![
                OsString::from("env"),
                OsString::from("TARGET_USER=alice"),
                OsString::from("/usr/local/bin/asusfanctl"),
                OsString::from("uninstall"),
            ]
        );
    }

    #[test]
    fn run_install_skips_symlinked_home_ancestors_without_touching_outside() {
        if current_euid() == 0 {
            return;
        }
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let me = lookup_user_by_uid(current_euid()).expect("lookup current user");
        let fake_home = root.join(me.home.strip_prefix("/").unwrap_or(me.home.as_path()));
        let outside = dir.path().join("outside");
        let outside_file = outside.join("bin/asusfangui");
        fs::create_dir_all(&fake_home).expect("mkdir fake_home");
        fs::create_dir_all(outside_file.parent().expect("parent")).expect("mkdir outside");
        fs::write(&outside_file, b"CANARY").expect("write canary");
        symlink(&outside, fake_home.join(".local")).expect("symlink .local");
        symlink(&outside, fake_home.join(".config")).expect("symlink .config");

        let payload = dir.path().join("payload");
        for rel in REQUIRED_PAYLOAD_FILES {
            let p = payload.join(rel);
            fs::create_dir_all(p.parent().expect("parent")).expect("mkdir payload parent");
            fs::write(&p, b"dummy").expect("write payload file");
            let mode = if *rel == "asusfanctl" || *rel == "asusfangui" {
                0o755
            } else {
                0o644
            };
            fs::set_permissions(&p, fs::Permissions::from_mode(mode)).expect("set payload mode");
        }

        let mut env = HashMap::new();
        env.insert(
            "ASUS_FAN_TEST_ROOT".into(),
            root.to_string_lossy().into_owned(),
        );
        env.insert("TARGET_USER".into(), me.name);

        let opts = InstallOptions {
            payload_dir: Some(payload),
            ..Default::default()
        };
        run_install(&opts, &env).expect("system-wide install should skip symlinked user dirs");
        assert_eq!(
            fs::read_to_string(&outside_file).expect("read canary"),
            "CANARY",
            "symlinked .local/.config must never be traversed"
        );
        assert!(root.join("opt/asus-fan-ctl/bin/asusfangui").is_file());
        assert!(root.join("usr/local/bin/asusfangui").exists());
    }

    #[test]
    fn classify_install_origin_distinguishes_system_package_and_manual() {
        assert_eq!(
            classify_install_origin(Path::new("/usr/bin/asusfanctl")),
            InstallOrigin::SystemPackage
        );
        assert_eq!(
            classify_install_origin(Path::new("/usr/bin/asusfangui")),
            InstallOrigin::SystemPackage
        );
        for manual in [
            "/usr/local/bin/asusfanctl",
            "/usr/local/bin/asusfangui",
            "/opt/asus-fan-ctl/bin/asusfanctl",
            "/home/u/target/release/asusfangui",
        ] {
            assert_eq!(
                classify_install_origin(Path::new(manual)),
                InstallOrigin::ManualTarball,
                "expected ManualTarball for {manual}"
            );
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("real-asusfanctl");
        fs::write(&target, b"bin").expect("write target");
        let link = dir.path().join("link-asusfanctl");
        symlink(&target, &link).expect("create symlink");
        assert_eq!(classify_install_origin(&link), InstallOrigin::ManualTarball);
    }

    #[test]
    fn render_package_sudoers_emits_18_commands_without_self_update() {
        assert_eq!(BASE_SUDOERS_COMMANDS.len(), 18);
        assert_eq!(SELF_UPDATE_SUDOERS_COMMAND, "self-update");
        assert_eq!(
            BASE_SUDOERS_COMMANDS,
            &[
                "status",
                "status --with-curves",
                "battery-limit-status",
                "set-battery-limit",
                "setup",
                "set-mode factory",
                "set-mode auto",
                "set-mode quiet",
                "set-mode balanced",
                "set-mode performance",
                "set-mode user1",
                "set-mode user2",
                "save-profile user1",
                "save-profile user2",
                "clear-logs",
                "sync",
                "reset",
                "check-update",
            ]
        );

        for admin_group in ["sudo", "wheel"] {
            let rendered = render_package_sudoers(admin_group, "/usr/bin/asusfanctl")
                .expect("package sudoers should render");
            assert!(rendered.ends_with('\n'));
            assert!(!rendered.contains("self-update"));
            assert!(!rendered.contains('*'));

            let lines: Vec<&str> = rendered.lines().collect();
            assert_eq!(lines.len(), 2);

            let expected_subjects = [format!("%{admin_group}"), "%asusfan".to_string()];
            for (line, subject) in lines.iter().zip(expected_subjects.iter()) {
                let prefix = format!("{subject} ALL=(root) NOPASSWD: ");
                let cmd_list = line.strip_prefix(&prefix).expect("line prefix mismatch");
                let entries: Vec<&str> = cmd_list.split(", ").collect();
                assert_eq!(entries.len(), 18);
                for (entry, cmd) in entries.iter().zip(BASE_SUDOERS_COMMANDS.iter()) {
                    assert_eq!(*entry, format!("/usr/bin/asusfanctl {cmd}"));
                }
            }
        }
    }

    #[test]
    fn render_manual_sudoers_handles_admin_groups_fallback_and_asusfan_only() {
        let with_admins = render_manual_sudoers(&["sudo", "wheel"], Some("alice"))
            .expect("admin groups sudoers should render");
        assert!(with_admins.ends_with('\n'));
        assert!(!with_admins.contains('*'));
        assert!(!with_admins.contains("alice"));
        let lines: Vec<&str> = with_admins.lines().collect();
        assert_eq!(lines.len(), 3);
        for (line, subject, expected_len, has_self_update) in [
            (lines[0], "%sudo", 19, true),
            (lines[1], "%wheel", 19, true),
            (lines[2], "%asusfan", 18, false),
        ] {
            let prefix = format!("{subject} ALL=(root) NOPASSWD: ");
            let cmd_list = line.strip_prefix(&prefix).expect("line prefix mismatch");
            let entries: Vec<&str> = cmd_list.split(", ").collect();
            assert_eq!(entries.len(), expected_len);
            assert_eq!(
                cmd_list.contains("/usr/local/bin/asusfanctl self-update"),
                has_self_update
            );
        }

        let with_fallback =
            render_manual_sudoers(&[], Some("alice")).expect("fallback user sudoers should render");
        let fb_lines: Vec<&str> = with_fallback.lines().collect();
        assert_eq!(fb_lines.len(), 2);
        assert!(fb_lines[0].starts_with("alice ALL=(root) NOPASSWD: "));
        assert!(fb_lines[0].contains("/usr/local/bin/asusfanctl self-update"));
        assert_eq!(
            fb_lines[0]
                .strip_prefix("alice ALL=(root) NOPASSWD: ")
                .expect("alice prefix")
                .split(", ")
                .count(),
            19
        );
        assert!(fb_lines[1].starts_with("%asusfan ALL=(root) NOPASSWD: "));
        assert!(!fb_lines[1].contains("self-update"));

        let asusfan_only =
            render_manual_sudoers(&[], None).expect("asusfan-only sudoers should render");
        let only_lines: Vec<&str> = asusfan_only.lines().collect();
        assert_eq!(only_lines.len(), 1);
        assert!(only_lines[0].starts_with("%asusfan ALL=(root) NOPASSWD: "));
        assert!(!only_lines[0].contains("self-update"));
        assert_eq!(
            only_lines[0]
                .strip_prefix("%asusfan ALL=(root) NOPASSWD: ")
                .expect("asusfan prefix")
                .split(", ")
                .count(),
            18
        );

        for bad in ["root", "ALL", "bad;user", "", "%sudo"] {
            assert!(matches!(
                render_package_sudoers(bad, "/usr/bin/asusfanctl"),
                Err(AsusFanError::PrivilegeError(_))
            ));
            assert!(matches!(
                render_manual_sudoers(&[bad], None),
                Err(AsusFanError::PrivilegeError(_))
            ));
            assert!(matches!(
                render_manual_sudoers(&[], Some(bad)),
                Err(AsusFanError::PrivilegeError(_))
            ));
        }

        for bad_ctl in [
            "",
            "relative/asusfanctl",
            "/usr/bin/asus fanctl",
            "/usr/bin/asusfanctl\n",
            "/usr/bin/asusfanctl,foo",
            "/usr/bin/asusfan*",
        ] {
            assert!(matches!(
                render_sudoers_line("%sudo", bad_ctl, false),
                Err(AsusFanError::PrivilegeError(_))
            ));
        }
    }

    #[test]
    fn is_authorized_for_hardware_allows_root_or_expected_groups_only() {
        assert!(is_authorized_for_hardware(0, &[]));
        assert!(is_authorized_for_hardware(1000, &["sudo"]));
        assert!(is_authorized_for_hardware(1000, &["wheel"]));
        assert!(is_authorized_for_hardware(1000, &["asusfan"]));
        assert!(is_authorized_for_hardware(1000, &["users", "asusfan"]));
        assert!(!is_authorized_for_hardware(1000, &["users", "video"]));
        assert!(!is_authorized_for_hardware(1000, &[]));
    }

    #[test]
    fn asusfan_only_sudoers_warning_fires_only_without_admin_or_target_user() {
        let warn = asusfan_only_sudoers_warning(&[], None)
            .expect("warning expected when no admin groups and no fallback user");
        assert!(warn.contains("sudo usermod -aG asusfan <user>"));
        assert!(warn.contains("TARGET_USER=<user>"));
        assert!(asusfan_only_sudoers_warning(&["sudo"], None).is_none());
        assert!(asusfan_only_sudoers_warning(&[], Some("alice")).is_none());
        assert!(asusfan_only_sudoers_warning(&["wheel"], Some("alice")).is_none());
    }
}
