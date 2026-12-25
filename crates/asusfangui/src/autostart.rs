//! XDG autostart desktop entry helpers for `--minimized` tray startup.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::settings_store::{atomic_write_0644, resolve_xdg_config_subpath};

/// Resolve `$XDG_CONFIG_HOME/autostart/asusfangui.desktop` (if non-empty and absolute),
/// falling back to `$HOME/.config/autostart/asusfangui.desktop`.
pub fn resolve_autostart_path() -> Option<PathBuf> {
    resolve_xdg_config_subpath(&["autostart", "asusfangui.desktop"])
}

/// Render the XDG `.desktop` autostart entry launching `exec_path --minimized`.
pub fn render_autostart_desktop(exec_path: &Path, icon_path: &Path) -> String {
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=ASUS Fan Curve Switcher\n\
         Comment=Start ASUS Fan Curve Switcher minimized in the system tray\n\
         Exec={} --minimized\n\
         Icon={}\n\
         Terminal=false\n\
         Categories=System;Utility;\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n",
        exec_path.display(),
        icon_path.display(),
    )
}

/// Atomically create/update (`enabled == true`) or remove (`enabled == false`) the autostart file.
pub fn sync_autostart_file(
    path: &Path,
    enabled: bool,
    exec_path: &Path,
    icon_path: &Path,
) -> io::Result<()> {
    if !enabled {
        return match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        };
    }

    let content = render_autostart_desktop(exec_path, icon_path);
    atomic_write_0644(path, content.as_bytes())
}
