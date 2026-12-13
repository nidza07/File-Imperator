//! Where File Imperator keeps its files.

use std::{env, path::PathBuf};

/// The folder name under `%APPDATA%`.
pub const APP_DIR_NAME: &str = "File Imperator";

/// `%APPDATA%\File Imperator`, or `None` when `APPDATA` isn't set.
pub fn config_dir() -> Option<PathBuf> {
	env::var_os("APPDATA").filter(|v| !v.is_empty()).map(|appdata| PathBuf::from(appdata).join(APP_DIR_NAME))
}

/// `%APPDATA%\File Imperator\config.toml`.
pub fn config_file() -> Option<PathBuf> {
	config_dir().map(|dir| dir.join("config.toml"))
}

/// The root of the system drive, such as `C:\`.
pub fn system_drive_root() -> PathBuf {
	let drive = env::var("SystemDrive").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| "C:".to_string());
	PathBuf::from(format!("{drive}\\"))
}

/// The user's profile folder, such as `C:\Users\name`, falling back to the system drive root.
pub fn user_profile() -> PathBuf {
	env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map_or_else(system_drive_root, PathBuf::from)
}
