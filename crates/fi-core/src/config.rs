//! The config file, `%APPDATA%\File Imperator\config.toml`.

use std::{
	collections::BTreeMap,
	error::Error,
	fmt::{self, Display, Formatter},
	fs, io,
	path::Path,
};

use serde::{Deserialize, Serialize};
use toml::de;

use crate::location::Location;

/// Default wait before an item's details are announced.
pub const DEFAULT_DETAIL_DELAY_MS: u64 = 1500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
	/// A language code from `po/`; empty means the system default.
	pub language: String,
	/// Ask before permanent deletes and before replacing a group of items.
	pub confirmations: bool,
	pub detail_delay_ms: u64,
	/// In tab order. Empty means none were saved, so the app opens its default two.
	pub views: Vec<ViewConfig>,
	/// Keyed by extension, dot included, lower case.
	pub secondary_actions: BTreeMap<String, SecondaryAction>,
}

impl Default for Config {
	fn default() -> Self {
		Self {
			language: String::new(),
			confirmations: true,
			detail_delay_ms: DEFAULT_DETAIL_DELAY_MS,
			views: Vec::new(),
			secondary_actions: BTreeMap::new(),
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewConfig {
	pub name: String,
	/// Where Alt+Up returns: a folder, or the drive list (written as [`crate::location::DRIVES_PARSING_NAME`]).
	pub start: Location,
	/// Where the view was when the app last closed.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub current: Option<Location>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondaryAction {
	/// The canonical context-menu verb, when the command has one.
	#[serde(default, skip_serializing_if = "String::is_empty")]
	pub verb: String,
	/// The menu item's text, shown in settings and used when there's no verb.
	pub label: String,
}

#[derive(Debug)]
pub enum LoadError {
	Io(io::Error),
	Parse(de::Error),
}

impl Display for LoadError {
	fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
		match self {
			Self::Io(e) => write!(f, "couldn't read the config file: {e}"),
			Self::Parse(e) => write!(f, "couldn't parse the config file: {e}"),
		}
	}
}

impl Error for LoadError {}

impl Config {
	/// A missing file gives the defaults; an unreadable or invalid one is an error, so the caller can keep it from being overwritten.
	pub fn load(path: &Path) -> Result<Self, LoadError> {
		match fs::read_to_string(path) {
			Ok(text) => Self::from_toml(&text),
			Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
			Err(e) => Err(LoadError::Io(e)),
		}
	}

	/// Like [`Config::load`], but never fails: a broken file is renamed to `config.toml.bad` and the defaults are used.
	pub fn load_or_default(path: &Path) -> Self {
		match Self::load(path) {
			Ok(config) => config,
			Err(e) => {
				tracing::warn!(path = %path.display(), error = %e, "using default settings");
				if matches!(e, LoadError::Parse(_)) {
					let bad = path.with_extension("toml.bad");
					if let Err(e) = fs::rename(path, &bad) {
						tracing::warn!(path = %bad.display(), error = %e, "couldn't set the broken config aside");
					}
				}
				Self::default()
			}
		}
	}

	pub fn from_toml(text: &str) -> Result<Self, LoadError> {
		toml::from_str(text).map_err(LoadError::Parse)
	}

	pub fn to_toml(&self) -> String {
		toml::to_string_pretty(self).expect("the config always serializes")
	}

	/// Writes to a temporary file first, so a crash mid-write never leaves a truncated config.
	pub fn save(&self, path: &Path) -> io::Result<()> {
		if let Some(dir) = path.parent() {
			fs::create_dir_all(dir)?;
		}
		let tmp = path.with_extension("toml.tmp");
		fs::write(&tmp, self.to_toml())?;
		fs::rename(&tmp, path)
	}
}

#[cfg(test)]
mod tests {
	use std::path::PathBuf;

	use super::*;
	use crate::location::DRIVES_PARSING_NAME;

	fn sample() -> Config {
		let mut config = Config {
			language: "de".into(),
			confirmations: false,
			detail_delay_ms: 900,
			views: vec![
				ViewConfig { name: "view 1".into(), start: Location::Drives, current: None },
				ViewConfig {
					name: "Projects".into(),
					start: PathBuf::from("C:\\Users\\me").into(),
					current: Some(PathBuf::from("C:\\Users\\me\\Downloads").into()),
				},
			],
			secondary_actions: BTreeMap::new(),
		};
		config
			.secondary_actions
			.insert(".html".into(), SecondaryAction { verb: String::new(), label: "Edit with Notepad++".into() });
		config
	}

	#[test]
	fn round_trips_through_toml() {
		let config = sample();
		assert_eq!(Config::from_toml(&config.to_toml()).unwrap(), config);
	}

	#[test]
	fn the_drive_list_is_written_as_this_pc() {
		let text = sample().to_toml();
		assert!(text.contains(DRIVES_PARSING_NAME), "{text}");
	}

	#[test]
	fn empty_file_gives_defaults() {
		assert_eq!(Config::from_toml("").unwrap(), Config::default());
	}

	#[test]
	fn missing_keys_take_defaults() {
		let config = Config::from_toml("language = \"fr\"").unwrap();
		assert_eq!(config.language, "fr");
		assert!(config.confirmations);
		assert_eq!(config.detail_delay_ms, DEFAULT_DETAIL_DELAY_MS);
	}

	#[test]
	fn missing_file_gives_defaults() {
		let dir = tempfile::tempdir().unwrap();
		assert_eq!(Config::load(&dir.path().join("config.toml")).unwrap(), Config::default());
	}

	#[test]
	fn save_then_load() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("sub").join("config.toml");
		sample().save(&path).unwrap();
		assert_eq!(Config::load(&path).unwrap(), sample());
		assert!(!path.with_extension("toml.tmp").exists());
	}

	#[test]
	fn broken_file_is_set_aside() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("config.toml");
		fs::write(&path, "views = 3 = 4").unwrap();
		assert!(matches!(Config::load(&path), Err(LoadError::Parse(_))));
		assert_eq!(Config::load_or_default(&path), Config::default());
		assert!(path.with_extension("toml.bad").exists());
		assert!(!path.exists());
	}
}
