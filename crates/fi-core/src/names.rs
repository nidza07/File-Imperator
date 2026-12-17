//! Names for new files and folders: what Windows allows, and a free name to suggest.

use std::{
	fs, io,
	path::{Path, PathBuf},
};

/// Why a name can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NameError {
	/// Nothing but spaces and dots.
	Empty,
	/// One of `\ / : * ? " < > |`, or a control character.
	Character(char),
	/// A device name Windows reserves, such as `CON` or `com1.txt`.
	Reserved(String),
}

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

/// `text` as Windows would store it, if it can be a file or folder name: without leading spaces, or trailing spaces
/// and dots, which Windows drops anyway.
pub fn clean(text: &str) -> Result<String, NameError> {
	let name = text.trim_start_matches(' ').trim_end_matches([' ', '.']);
	if name.is_empty() {
		return Err(NameError::Empty);
	}
	if let Some(c) = name.chars().find(|&c| c < ' ' || "\\/:*?\"<>|".contains(c)) {
		return Err(NameError::Character(c));
	}
	let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ');
	let upper = stem.to_ascii_uppercase();
	// COM0 to COM9, and COM¹, COM² and COM³; the same for LPT.
	let numbered = |prefix: &str| {
		upper
			.strip_prefix(prefix)
			.is_some_and(|n| (n.len() == 1 && n.as_bytes()[0].is_ascii_digit()) || ["¹", "²", "³"].contains(&n))
	};
	if RESERVED.contains(&upper.as_str()) || numbered("COM") || numbered("LPT") {
		return Err(NameError::Reserved(stem.to_string()));
	}
	Ok(name.to_string())
}

/// `base`, or "base (2)", "base (3)" and so on: the first that `taken` says is free, as Explorer numbers new items.
pub fn free_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
	if !taken(base) {
		return base.to_string();
	}
	(2..usize::MAX).map(|n| format!("{base} ({n})")).find(|name| !taken(name)).expect("some number is free")
}

/// Makes a folder named `name` (already [`clean`]ed) in `parent`, returning its path.
pub fn create_folder(parent: &Path, name: &str) -> io::Result<PathBuf> {
	let path = parent.join(name);
	fs::create_dir(&path)?;
	Ok(path)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn names_are_cleaned() {
		assert_eq!(clean("  report. . "), Ok("report".into()));
		assert_eq!(clean("a.b.c"), Ok("a.b.c".into()));
		assert_eq!(clean(" .. "), Err(NameError::Empty));
		assert_eq!(clean("a/b"), Err(NameError::Character('/')));
		assert_eq!(clean("why?"), Err(NameError::Character('?')));
		assert_eq!(clean("tab\there"), Err(NameError::Character('\t')));
	}

	#[test]
	fn device_names_are_reserved() {
		assert_eq!(clean("con"), Err(NameError::Reserved("con".into())));
		assert_eq!(clean("Com1.txt"), Err(NameError::Reserved("Com1".into())));
		assert_eq!(clean("LPT9"), Err(NameError::Reserved("LPT9".into())));
		assert_eq!(clean("nul .txt"), Err(NameError::Reserved("nul".into())));
		assert_eq!(clean("COM10"), Ok("COM10".into()));
		assert_eq!(clean("console"), Ok("console".into()));
		assert_eq!(clean("lpt"), Ok("lpt".into()));
	}

	#[test]
	fn free_names_are_numbered() {
		let taken = ["New folder", "New folder (2)"];
		assert_eq!(free_name("New folder", |n| taken.contains(&n)), "New folder (3)");
		assert_eq!(free_name("Other", |n| taken.contains(&n)), "Other");
	}

	#[test]
	fn folders_are_created() {
		let dir = tempfile::tempdir().unwrap();
		let made = create_folder(dir.path(), "Docs").unwrap();
		assert!(made.is_dir());
		assert_eq!(create_folder(dir.path(), "Docs").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
	}
}
