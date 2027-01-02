//! Pure system tray view-model, tooltip/menu builders, and PNG-to-ARGB32 decoding.

use std::env;
use std::io::Cursor;
use std::path::PathBuf;

use asus_fan_core::controller::FanController;
use asus_fan_core::event_log::LogLevel;
use asus_fan_core::sensors::Temperatures;
use asus_fan_core::state::{StateStore, DEFAULT_STATE_DIR};

/// Format GPU temperatures cleanly, preserving battery-safe sleeping state copy.
pub fn format_gpu_temp(temps: &Temperatures) -> String {
    match (temps.dgpu_c, temps.igpu_c, temps.dgpu_state.as_str()) {
        (Some(dgpu), Some(igpu), _) => format!("{dgpu:.1}°C (dGPU) · iGPU {igpu:.1}°C"),
        (Some(dgpu), None, _) => format!("{dgpu:.1}°C (dGPU)"),
        (None, Some(igpu), "suspended") => format!("Sleeping (iGPU {igpu:.1}°C)"),
        (None, None, "suspended") => "Sleeping".to_string(),
        (None, Some(igpu), _) => format!("{igpu:.1}°C (iGPU)"),
        (None, None, _) => "N/A".to_string(),
    }
}

/// Build a read-only `FanController` using `ASUS_FAN_STATE_DIR` or `DEFAULT_STATE_DIR`.
pub fn create_controller() -> FanController {
    let state_dir = env::var("ASUS_FAN_STATE_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_STATE_DIR));
    FanController::new(StateStore::new(state_dir), false)
}

const MODE_MENU_ITEMS: [(&str, &str); 7] = [
    ("factory", "Factory Default"),
    ("auto", "Auto"),
    ("quiet", "Quiet"),
    ("balanced", "Balanced"),
    ("performance", "Performance"),
    ("user1", "User 1"),
    ("user2", "User 2"),
];

/// Pure snapshot of controller & UI state rendered into tray tooltip and DBusMenu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySnapshot {
    pub initialized: bool,
    pub user_mode: Option<String>,
    pub effective_profile: Option<String>,
    pub system_power_mode: String,
    pub cpu_temp_c: Option<i32>,
    pub cpu_rpm: Option<i32>,
    pub gpu_label: String,
    pub gpu_rpm: Option<i32>,
    pub alert_level: Option<LogLevel>,
    pub busy: bool,
    pub can_control_hardware: bool,
}

/// Commands emitted from D-Bus SNI/DBusMenu/single-instance callbacks to the GPUI loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleMainWindow,
    ShowMainWindow,
    OpenSettings,
    OpenLogs,
    OpenCheckUpdate,
    SelectMode(String),
    Quit,
    WatcherLost,
    WatcherAvailable,
}

/// Pure DBusMenu entry representation produced from `TraySnapshot`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayMenuEntry {
    Label {
        id: i32,
        text: String,
    },
    Separator {
        id: i32,
    },
    Action {
        id: i32,
        text: String,
        enabled: bool,
        checked: Option<bool>,
        command: TrayCommand,
    },
}

fn mode_display_name(mode: &str) -> &str {
    match mode {
        "factory" => "Factory Default",
        "auto" => "Auto",
        "quiet" => "Quiet",
        "balanced" => "Balanced",
        "performance" => "Performance",
        "user1" => "User 1",
        "user2" => "User 2",
        other => other,
    }
}

fn active_mode_summary(snapshot: &TraySnapshot) -> String {
    match (
        snapshot.user_mode.as_deref(),
        snapshot.effective_profile.as_deref(),
    ) {
        (Some("auto"), Some(eff)) => format!("Auto ({})", mode_display_name(eff)),
        (Some(user), _) => mode_display_name(user).to_string(),
        (None, Some(eff)) => mode_display_name(eff).to_string(),
        (None, None) => "Unknown".to_string(),
    }
}

fn alert_suffix(level: Option<LogLevel>) -> &'static str {
    match level {
        Some(LogLevel::Warn) => " [WARN]",
        Some(LogLevel::Error) => " [ERROR]",
        Some(LogLevel::Info) | None => "",
    }
}

/// Format a concise single-line tooltip summarizing active mode, temperatures, RPMs, and alerts.
pub fn format_tray_tooltip(snapshot: &TraySnapshot) -> String {
    let suffix = alert_suffix(snapshot.alert_level);
    if !snapshot.initialized {
        return format!("ASUS Fan Curve Switcher — Not initialized{suffix}");
    }

    let mode_summary = active_mode_summary(snapshot);
    let cpu_part = match (snapshot.cpu_temp_c, snapshot.cpu_rpm) {
        (Some(temp), Some(rpm)) => format!("CPU {temp}°C {rpm} RPM"),
        (Some(temp), None) => format!("CPU {temp}°C"),
        (None, Some(rpm)) => format!("CPU {rpm} RPM"),
        (None, None) => "CPU N/A".to_string(),
    };
    let gpu_part = match snapshot.gpu_rpm {
        Some(rpm) => format!("GPU {} {rpm} RPM", snapshot.gpu_label),
        None => format!("GPU {}", snapshot.gpu_label),
    };

    format!("ASUS Fan — {mode_summary} | {cpu_part} · {gpu_part}{suffix}")
}

/// Build the ordered DBusMenu items from `snapshot`.
pub fn build_tray_menu_items(snapshot: &TraySnapshot) -> Vec<TrayMenuEntry> {
    let header_text = if !snapshot.initialized {
        "Status: Not initialized".to_string()
    } else {
        let mode_summary = active_mode_summary(snapshot);
        let cpu_short = snapshot
            .cpu_temp_c
            .map_or_else(|| "N/A".to_string(), |t| format!("{t}°C"));
        format!(
            "{mode_summary} | CPU {cpu_short} · GPU {}",
            snapshot.gpu_label
        )
    };

    let mut items = Vec::with_capacity(16);
    items.push(TrayMenuEntry::Label {
        id: 1,
        text: header_text,
    });
    items.push(TrayMenuEntry::Separator { id: 2 });

    let mode_enabled = snapshot.initialized && snapshot.can_control_hardware && !snapshot.busy;
    for (idx, (mode_id, label)) in MODE_MENU_ITEMS.iter().enumerate() {
        items.push(TrayMenuEntry::Action {
            id: 3 + idx as i32,
            text: (*label).to_string(),
            enabled: mode_enabled,
            checked: Some(snapshot.user_mode.as_deref() == Some(*mode_id)),
            command: TrayCommand::SelectMode((*mode_id).to_string()),
        });
    }

    items.push(TrayMenuEntry::Separator { id: 10 });
    items.push(TrayMenuEntry::Action {
        id: 11,
        text: "Open Switcher".to_string(),
        enabled: true,
        checked: None,
        command: TrayCommand::ShowMainWindow,
    });
    items.push(TrayMenuEntry::Action {
        id: 12,
        text: "Settings…".to_string(),
        enabled: true,
        checked: None,
        command: TrayCommand::OpenSettings,
    });
    items.push(TrayMenuEntry::Action {
        id: 13,
        text: "Logs…".to_string(),
        enabled: true,
        checked: None,
        command: TrayCommand::OpenLogs,
    });
    items.push(TrayMenuEntry::Action {
        id: 14,
        text: "Check for Updates…".to_string(),
        enabled: true,
        checked: None,
        command: TrayCommand::OpenCheckUpdate,
    });
    items.push(TrayMenuEntry::Separator { id: 15 });
    items.push(TrayMenuEntry::Action {
        id: 16,
        text: "Quit".to_string(),
        enabled: true,
        checked: None,
        command: TrayCommand::Quit,
    });

    items
}

/// Decode PNG bytes into big-endian ARGB32 `(width, height, bytes)` for SNI `IconPixmap`.
pub fn decode_png_to_argb32(png_bytes: &[u8]) -> Result<(i32, i32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder
        .read_info()
        .map_err(|err| format!("failed to read PNG header: {err}"))?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| "PNG output buffer size exceeded limits".to_string())?;
    let mut buf = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|err| format!("failed to decode PNG frame: {err}"))?;
    let width = i32::try_from(info.width).map_err(|_| "PNG width overflows i32".to_string())?;
    let height = i32::try_from(info.height).map_err(|_| "PNG height overflows i32".to_string())?;
    let pixels = &buf[..info.buffer_size()];

    let mut argb = Vec::with_capacity(
        usize::try_from(width)
            .unwrap_or(0)
            .saturating_mul(usize::try_from(height).unwrap_or(0))
            .saturating_mul(4),
    );
    match info.color_type {
        png::ColorType::Rgba => {
            for &[r, g, b, a] in pixels.as_chunks::<4>().0 {
                argb.extend_from_slice(&[a, r, g, b]);
            }
        }
        png::ColorType::Rgb => {
            for &[r, g, b] in pixels.as_chunks::<3>().0 {
                argb.extend_from_slice(&[0xff, r, g, b]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in pixels {
                argb.extend_from_slice(&[0xff, g, g, g]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for &[g, a] in pixels.as_chunks::<2>().0 {
                argb.extend_from_slice(&[a, g, g, g]);
            }
        }
        other => {
            return Err(format!("unsupported PNG color type: {other:?}"));
        }
    }

    Ok((width, height, argb))
}

/// Return true only when both user preference and an active tray host permit minimizing on close.
pub fn should_minimize_on_close(minimize_to_tray: bool, tray_available: bool) -> bool {
    minimize_to_tray && tray_available
}
