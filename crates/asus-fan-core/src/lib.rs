pub mod battery;
mod command;
pub mod controller;
pub mod curves;
pub mod error;
pub mod event_log;
mod fs_util;
pub mod hwmon;
pub mod installer;
pub mod power_mode;
pub mod sensors;
pub mod state;
pub mod updater;
pub mod watcher;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
