//! A view: one location's listing (a folder, or the drive list), the view's name and starting location, and its history.

use std::{
	cmp::Ordering,
	mem,
	path::{Path, PathBuf},
};

use crate::{
	config::ViewConfig,
	listing::{self, Edit, Entry},
	location::Location,
};

/// How many folders Back can return through.
pub const HISTORY_LIMIT: usize = 100;

/// A location the view left, and the item that had focus there, to refocus on return.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Visit {
	pub location: Location,
	pub focused: Option<String>,
}

/// How the view reached a folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
	/// Opened a folder, or went to an address: the folder left goes into the history.
	Open,
	/// Went back to the last folder in the history.
	Back,
	/// Returned to the starting folder: the folder left goes into the history.
	Home,
	/// The first listing, when the view is made: nothing goes into the history.
	Restore,
}

#[derive(Clone, Debug)]
pub struct View {
	pub name: String,
	/// Where Alt+Up returns.
	pub start: Location,
	current: Location,
	entries: Vec<Entry>,
	history: Vec<Visit>,
}

impl View {
	/// A view that hasn't listed anything yet; it shows `current` once [`View::arrive`] is called.
	pub fn new(name: impl Into<String>, start: Location, current: Location) -> Self {
		Self { name: name.into(), start, current, entries: Vec::new(), history: Vec::new() }
	}

	pub fn from_config(config: &ViewConfig) -> Self {
		Self::new(
			config.name.clone(),
			config.start.clone(),
			config.current.clone().unwrap_or_else(|| config.start.clone()),
		)
	}

	pub fn to_config(&self) -> ViewConfig {
		ViewConfig { name: self.name.clone(), start: self.start.clone(), current: Some(self.current.clone()) }
	}

	pub fn current(&self) -> &Location {
		&self.current
	}

	pub fn entries(&self) -> &[Entry] {
		&self.entries
	}

	pub fn entry(&self, index: usize) -> Option<&Entry> {
		self.entries.get(index)
	}

	pub fn index_of(&self, name: &str) -> Option<usize> {
		self.entries.iter().position(|e| e.name == name)
	}

	/// Where the item at `index` leads: a subfolder, or a drive's root in the drive list. `None` for a file.
	pub fn target(&self, index: usize) -> Option<Location> {
		let entry = self.entries.get(index).filter(|e| e.is_dir)?;
		match &self.current {
			Location::Drives => listing::drive_root(&entry.name).map(Location::Folder),
			Location::Folder(folder) => Some(Location::Folder(folder.join(&entry.name))),
		}
	}

	/// The full path of the item at `index`: a file or folder in the current folder, or a drive's root.
	pub fn path(&self, index: usize) -> Option<PathBuf> {
		let entry = self.entries.get(index)?;
		match &self.current {
			Location::Drives => listing::drive_root(&entry.name),
			Location::Folder(folder) => Some(folder.join(&entry.name)),
		}
	}

	/// Where Back goes, if anywhere.
	pub fn back_target(&self) -> Option<&Visit> {
		self.history.last()
	}

	/// Drops the folder Back would go to, when it can't be opened, so the next Back goes further.
	pub fn forget_back_target(&mut self) {
		self.history.pop();
	}

	/// Moves to `location`, now listed as `entries`, leaving the item named `focused`.
	///
	/// The GUI lists a location before arriving, so one that can't be opened leaves the view and its history as they were.
	pub fn arrive(&mut self, how: Move, location: Location, entries: Vec<Entry>, focused: Option<String>) {
		match how {
			Move::Open | Move::Home => {
				if self.history.len() == HISTORY_LIMIT {
					self.history.remove(0);
				}
				let left = mem::replace(&mut self.current, location);
				self.history.push(Visit { location: left, focused });
			}
			Move::Back => {
				self.history.pop();
				self.current = location;
			}
			Move::Restore => self.current = location,
		}
		self.entries = entries;
	}

	/// Replaces the listing of the current folder, returning the steps that turn the old one into it.
	pub fn refresh(&mut self, entries: Vec<Entry>) -> Vec<Edit> {
		let edits = listing::diff(&self.entries, &entries);
		self.entries = entries;
		edits
	}

	/// Renames the entry `old` to `new`, moving it to where the new name sorts, so the next listing of the folder
	/// matches. Returns where it was and where it is now; `None` when there's no entry `old`.
	pub fn rename_entry(&mut self, old: &str, new: &str) -> Option<(usize, usize)> {
		let from = self.index_of(old)?;
		let mut entry = self.entries.remove(from);
		entry.name = new.to_string();
		let to = self.entries.partition_point(|e| listing::compare(e, &entry) == Ordering::Less);
		self.entries.insert(to, entry);
		Some((from, to))
	}
}

/// The smallest number from 1 up whose name, made by `name_for`, isn't in `taken`: a new view after "view 1" and
/// "view 3" is "view 2".
pub fn free_number(taken: &[String], name_for: impl Fn(usize) -> String) -> usize {
	(1..usize::MAX).find(|&n| !taken.contains(&name_for(n))).expect("some number is free")
}

/// The last component of `path`, or the whole path for a drive or share root.
pub fn folder_name(path: &Path) -> String {
	path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn folder(path: &str) -> Location {
		Location::Folder(path.into())
	}

	fn listing(names: &[&str]) -> Vec<Entry> {
		names.iter().map(|n| Entry::new(*n, true)).collect()
	}

	#[test]
	fn free_numbers() {
		let name = |n| format!("view {n}");
		assert_eq!(free_number(&[], name), 1);
		assert_eq!(free_number(&["view 1".into(), "view 3".into()], name), 2);
		assert_eq!(free_number(&["view 1".into(), "Projects".into()], name), 2);
	}

	#[test]
	fn folder_names() {
		assert_eq!(folder_name(Path::new("C:\\Users\\me\\Downloads")), "Downloads");
		assert_eq!(folder_name(Path::new("C:\\")), "C:\\");
		assert_eq!(folder_name(Path::new("\\\\server\\share\\")), "\\\\server\\share\\");
	}

	#[test]
	fn renamed_entries_move_to_their_place() {
		let mut view = View::new("view 1", folder("C:\\"), folder("C:\\"));
		let mut entries = listing(&["Apps"]);
		entries.extend(["a.txt", "b.txt", "c.txt"].map(|n| Entry::new(n, false)));
		view.arrive(Move::Restore, folder("C:\\"), entries, None);
		assert_eq!(view.rename_entry("a.txt", "d.txt"), Some((1, 3)));
		assert_eq!(view.rename_entry("c.txt", "C.txt"), Some((2, 2)));
		assert_eq!(view.rename_entry("Apps", "Zip"), Some((0, 0)));
		assert_eq!(view.rename_entry("missing", "x"), None);
		let names: Vec<&str> = view.entries().iter().map(|e| e.name.as_str()).collect();
		assert_eq!(names, ["Zip", "b.txt", "C.txt", "d.txt"]);
	}

	#[test]
	fn back_returns_to_the_item_left() {
		let mut view = View::new("view 1", folder("C:\\"), folder("C:\\"));
		view.arrive(Move::Restore, folder("C:\\"), listing(&["Users", "Windows"]), None);
		assert!(view.back_target().is_none());
		view.arrive(Move::Open, folder("C:\\Users"), listing(&["me"]), Some("Users".into()));
		view.arrive(Move::Open, folder("C:\\Users\\me"), listing(&[]), Some("me".into()));
		assert_eq!(view.back_target(), Some(&Visit { location: folder("C:\\Users"), focused: Some("me".into()) }));
		view.arrive(Move::Back, folder("C:\\Users"), listing(&["me"]), None);
		assert_eq!(view.current(), &folder("C:\\Users"));
		assert_eq!(view.back_target(), Some(&Visit { location: folder("C:\\"), focused: Some("Users".into()) }));
		view.arrive(Move::Back, folder("C:\\"), listing(&["Users", "Windows"]), None);
		assert!(view.back_target().is_none());
	}

	#[test]
	fn home_goes_into_the_history() {
		let mut view = View::new("view 1", Location::Drives, folder("C:\\Windows"));
		view.arrive(Move::Restore, folder("C:\\Windows"), listing(&["System32"]), None);
		view.arrive(Move::Home, Location::Drives, listing(&["C: Windows"]), Some("System32".into()));
		assert_eq!(view.current(), &Location::Drives);
		assert_eq!(view.back_target().unwrap().location, folder("C:\\Windows"));
	}

	#[test]
	fn targets_of_folders_drives_and_files() {
		let mut view = View::new("v", Location::Drives, Location::Drives);
		view.arrive(Move::Restore, Location::Drives, listing(&["C: Windows", "D: Data"]), None);
		assert_eq!(view.target(1), Some(folder("D:\\")));
		view.arrive(Move::Open, folder("D:\\"), vec![Entry::new("docs", true), Entry::new("a.txt", false)], None);
		assert_eq!(view.target(0), Some(folder("D:\\docs")));
		assert_eq!(view.target(1), None);
		assert_eq!(view.target(2), None);
		assert_eq!(view.path(1), Some(PathBuf::from("D:\\a.txt")));
		assert_eq!(view.path(2), None);
	}

	#[test]
	fn history_is_limited() {
		let mut view = View::new("v", folder("C:\\"), folder("C:\\"));
		for i in 0..HISTORY_LIMIT + 5 {
			view.arrive(Move::Open, folder(&format!("C:\\{i}")), Vec::new(), None);
		}
		let mut backs = 0;
		while let Some(visit) = view.back_target().cloned() {
			view.arrive(Move::Back, visit.location, Vec::new(), None);
			backs += 1;
		}
		assert_eq!(backs, HISTORY_LIMIT);
		assert_eq!(view.current(), &folder("C:\\4"));
	}

	#[test]
	fn config_round_trip() {
		let mut view = View::new("Projects", Location::Drives, Location::Drives);
		view.arrive(Move::Open, folder("D:\\code"), Vec::new(), None);
		let config = view.to_config();
		assert_eq!(config.current, Some(folder("D:\\code")));
		let restored = View::from_config(&config);
		assert_eq!(restored.name, "Projects");
		assert_eq!(restored.start, Location::Drives);
		assert_eq!(restored.current(), &folder("D:\\code"));
	}

	#[test]
	fn refresh_returns_the_edits() {
		let mut view = View::new("v", folder("C:\\"), folder("C:\\"));
		view.arrive(Move::Restore, folder("C:\\"), listing(&["a", "b"]), None);
		let edits = view.refresh(listing(&["a", "c"]));
		assert_eq!(edits.len(), 2);
		assert_eq!(view.index_of("c"), Some(1));
	}
}
