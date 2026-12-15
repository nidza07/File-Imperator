//! Where a view can be: the list of drives, or a folder.

use std::{
	fmt::{self, Display, Formatter},
	path::{Path, PathBuf},
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The shell's parsing name for This PC, which is how the drive list is written in the config file.
/// Explorer opens the same string, so it stays a valid address.
pub const DRIVES_PARSING_NAME: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Location {
	/// Every drive that can be read, one item each: "C: Windows".
	Drives,
	Folder(PathBuf),
}

impl Location {
	/// `text` as written in the config file or typed as an address.
	pub fn parse(text: &str) -> Self {
		if text.trim().eq_ignore_ascii_case(DRIVES_PARSING_NAME) { Self::Drives } else { Self::Folder(text.into()) }
	}

	pub fn folder(&self) -> Option<&Path> {
		match self {
			Self::Drives => None,
			Self::Folder(path) => Some(path),
		}
	}

	/// The text [`Location::parse`] reads back.
	pub fn to_text(&self) -> String {
		match self {
			Self::Drives => DRIVES_PARSING_NAME.to_string(),
			Self::Folder(path) => path.display().to_string(),
		}
	}
}

impl From<PathBuf> for Location {
	fn from(path: PathBuf) -> Self {
		Self::Folder(path)
	}
}

/// For logs: the path, or "drives".
impl Display for Location {
	fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
		match self {
			Self::Drives => f.write_str("drives"),
			Self::Folder(path) => path.display().fmt(f),
		}
	}
}

impl Serialize for Location {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.serialize_str(&self.to_text())
	}
}

impl<'de> Deserialize<'de> for Location {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		String::deserialize(deserializer).map(|text| Self::parse(&text))
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn parses_drives_and_folders() {
		assert_eq!(Location::parse(DRIVES_PARSING_NAME), Location::Drives);
		assert_eq!(Location::parse("::{20d04fe0-3aea-1069-a2d8-08002b30309d}"), Location::Drives);
		assert_eq!(Location::parse("C:\\Users"), Location::Folder("C:\\Users".into()));
		assert_eq!(Location::parse(&Location::Drives.to_text()), Location::Drives);
	}
}
