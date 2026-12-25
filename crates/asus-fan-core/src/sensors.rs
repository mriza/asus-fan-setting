//! Read-only CPU, iGPU, and battery-safe NVIDIA dGPU temperature readers.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::hwmon::{read_text_safe, sorted_hwmon_dirs};

const CPU_DRIVER_PRIORITY: [&str; 3] = ["k10temp", "coretemp", "acpitz"];
const IGPU_DRIVERS: [&str; 3] = ["amdgpu", "i915", "xe"];
const DEFAULT_HWMON_ROOT: &str = "/sys/class/hwmon";
const DEFAULT_PCI_ROOT: &str = "/sys/bus/pci/devices";
const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_secs(2);

/// Snapshot of system CPU, iGPU, and NVIDIA dGPU temperatures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Temperatures {
    pub cpu_c: Option<f64>,
    pub igpu_c: Option<f64>,
    pub dgpu_c: Option<f64>,
    pub dgpu_state: String,
}

fn parse_temp_c(raw: Option<&str>) -> Option<f64> {
    let val = raw?.parse::<i32>().ok()?;
    let temp_c = if val >= 200 {
        val as f64 / 1000.0
    } else {
        val as f64
    };
    Some((temp_c * 10.0).round_ties_even() / 10.0)
}

fn read_labeled_temp(hwmon_dir: &Path, preferred_labels: &[&str]) -> Option<f64> {
    let entries = fs::read_dir(hwmon_dir).ok()?;
    let mut input_files: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            (name.starts_with("temp") && name.ends_with("_input")).then(|| (name, entry.path()))
        })
        .collect();
    input_files.sort_by(|a, b| a.0.cmp(&b.0));

    for (filename, input_path) in input_files {
        let prefix = filename.strip_suffix("_input")?;
        let label = read_text_safe(&hwmon_dir.join(format!("{prefix}_label")))
            .unwrap_or_default()
            .to_lowercase();
        if preferred_labels.iter().any(|tok| label.contains(tok)) {
            if let Some(parsed) = parse_temp_c(read_text_safe(&input_path).as_deref()) {
                return Some(parsed);
            }
        }
    }

    parse_temp_c(read_text_safe(&hwmon_dir.join("temp1_input")).as_deref())
}

/// Read CPU temperature in Celsius from `k10temp`, `coretemp`, or `acpitz`.
pub fn read_cpu_temp_c(hwmon_root: &Path) -> Option<f64> {
    let mut by_name: HashMap<&str, PathBuf> = HashMap::new();
    for entry in sorted_hwmon_dirs(hwmon_root) {
        let Some(name) = read_text_safe(&entry.join("name")) else {
            continue;
        };
        if let Some(&driver) = CPU_DRIVER_PRIORITY.iter().find(|&&d| d == name) {
            by_name.entry(driver).or_insert(entry);
        }
    }

    for driver in CPU_DRIVER_PRIORITY {
        if let Some(dir) = by_name.get(driver) {
            if let Some(temp) = read_labeled_temp(dir, &["tctl", "package"]) {
                return Some(temp);
            }
        }
    }
    None
}

/// Read integrated GPU temperature in Celsius from `amdgpu`, `i915`, or `xe`.
pub fn read_igpu_temp_c(hwmon_root: &Path) -> Option<f64> {
    for entry in sorted_hwmon_dirs(hwmon_root) {
        let Some(name) = read_text_safe(&entry.join("name")) else {
            continue;
        };
        if IGPU_DRIVERS.contains(&name.as_str()) {
            if let Some(temp) = read_labeled_temp(&entry, &["edge"]) {
                return Some(temp);
            }
        }
    }
    None
}

/// Return `runtime_status` of the NVIDIA display PCI device, or `None` if absent.
pub fn detect_nvidia_gpu_runtime_status(pci_root: &Path) -> Option<String> {
    if !pci_root.is_dir() {
        return None;
    }
    let entries = fs::read_dir(pci_root).ok()?;
    let mut devices: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    devices.sort();

    for dev in devices {
        let vendor = read_text_safe(&dev.join("vendor"))
            .unwrap_or_default()
            .to_lowercase();
        let pci_class = read_text_safe(&dev.join("class"))
            .unwrap_or_default()
            .to_lowercase();
        if vendor == "0x10de"
            && (pci_class.starts_with("0x0300") || pci_class.starts_with("0x0302"))
        {
            let status = read_text_safe(&dev.join("power").join("runtime_status"))
                .filter(|s| !s.is_empty())
                .map(|s| s.to_lowercase())
                .unwrap_or_else(|| "unknown".to_string());
            return Some(status);
        }
    }
    None
}

/// Read NVIDIA dGPU temperature without invoking `runner` on a runtime-suspended GPU.
pub fn read_dgpu_temp_c<F>(pci_root: &Path, runner: F) -> (Option<f64>, String)
where
    F: FnOnce() -> Option<String>,
{
    let Some(state) = detect_nvidia_gpu_runtime_status(pci_root) else {
        return (None, "unavailable".to_string());
    };
    if state == "suspended" {
        return (None, "suspended".to_string());
    }

    let Some(output) = runner() else {
        return (None, state);
    };
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return (None, state);
    }

    let first_line = trimmed.lines().next().unwrap_or("").trim();
    match first_line.parse::<f64>() {
        Ok(val) if val.is_finite() => (
            Some((val * 10.0).round_ties_even() / 10.0),
            "active".to_string(),
        ),
        _ => (None, state),
    }
}

fn default_nvidia_smi_runner() -> Option<String> {
    let mut child = Command::new("nvidia-smi")
        .args(["--query-gpu=temperature.gpu", "--format=csv,noheader"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = String::new();
        let _ = stdout.read_to_string(&mut buf);
        buf
    });

    let deadline = Instant::now() + NVIDIA_SMI_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                let trimmed = out.trim();
                return (status.success() && !trimmed.is_empty()).then(|| trimmed.to_string());
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return None;
            }
        }
    }
}

fn resolve_env_path(
    explicit: Option<&Path>,
    env: &HashMap<String, String>,
    env_key: &str,
    default: &str,
) -> PathBuf {
    if let Some(path) = explicit {
        return path.to_path_buf();
    }
    env.get(env_key)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

/// Read CPU, iGPU, and dGPU temperatures safely without waking a suspended dGPU.
pub fn read_temperatures(
    hwmon_root: Option<&Path>,
    pci_root: Option<&Path>,
    env: &HashMap<String, String>,
) -> Temperatures {
    let resolved_hwmon = resolve_env_path(
        hwmon_root,
        env,
        "ASUS_FAN_SENSOR_HWMON_ROOT",
        DEFAULT_HWMON_ROOT,
    );
    let resolved_pci = resolve_env_path(pci_root, env, "ASUS_FAN_PCI_ROOT", DEFAULT_PCI_ROOT);

    let cpu_c = read_cpu_temp_c(&resolved_hwmon);
    let igpu_c = read_igpu_temp_c(&resolved_hwmon);
    let (dgpu_c, dgpu_state) = read_dgpu_temp_c(&resolved_pci, default_nvidia_smi_runner);

    Temperatures {
        cpu_c,
        igpu_c,
        dgpu_c,
        dgpu_state,
    }
}
