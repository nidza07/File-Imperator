//! Reading a folder or the drive list, sorting as Explorer does, and the edits that turn one listing into another.

use std::{
	cmp::Ordering,
	fs, io,
	mem::size_of,
	os::windows::fs::MetadataExt,
	path::{Path, PathBuf},
};

use windows::{
	Win32::{
		Storage::FileSystem::{
			FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES,
			GetLogicalDrives, GetVolumeInformationW,
		},
		System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
		UI::Shell::{
			SHELLSTATEA, SHFILEINFOW, SHGFI_DISPLAYNAME, SHGetFileInfoW, SHGetSetSettings, SSF_SHOWALLOBJECTS,
			SSF_SHOWSUPERHIDDEN, StrCmpLogicalW,
		},
	},
	core::PCWSTR,
};

use crate::location::Location;

/// One file or folder in a listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
	/// The name, extension included. In the drive list, the drive letter and label: "C: Windows".
	pub name: String,
	/// A folder, or a link (junction, symbolic link) to one.
	pub is_dir: bool,
}

impl Entry {
	pub fn new(name: impl Into<String>, is_dir: bool) -> Self {
		Self { name: name.into(), is_dir }
	}
}

/// Which items a listing leaves out, as Explorer's "Hidden items" and "Hide protected operating system files" settings do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ListOptions {
	pub show_hidden: bool,
	/// Items both hidden and system, such as `$Recycle.Bin`; only shown when hidden items are too.
	pub show_protected: bool,
}

impl ListOptions {
	/// The user's current Explorer settings.
	pub fn from_explorer() -> Self {
		let mut state = SHELLSTATEA::default();
		// SAFETY: `state` is a valid SHELLSTATE for the call to fill in.
		unsafe { SHGetSetSettings(Some(&raw mut state), SSF_SHOWALLOBJECTS | SSF_SHOWSUPERHIDDEN, false) };
		// The C bit fields: fShowAllObjects is bit 0, fShowSuperHidden bit 15.
		let bits = state._bitfield1;
		Self { show_hidden: bits & 1 != 0, show_protected: bits & (1 << 15) != 0 }
	}

	fn shows(self, attributes: u32) -> bool {
		let hidden = attributes & FILE_ATTRIBUTE_HIDDEN.0 != 0;
		let system = attributes & FILE_ATTRIBUTE_SYSTEM.0 != 0;
		!hidden || (self.show_hidden && (!system || self.show_protected))
	}
}

/// The items at `location`: a folder's, or the drive list.
pub fn list(location: &Location, options: ListOptions) -> io::Result<Vec<Entry>> {
	match location {
		Location::Drives => Ok(list_drives()),
		Location::Folder(path) => list_dir(path, options),
	}
}

/// Every drive that can be read now, in letter order, named "C: Windows" (letter, colon, label).
/// Drives that can't be read, such as an empty DVD drive or a disconnected network drive, are left out.
pub fn list_drives() -> Vec<Entry> {
	// SAFETY: no arguments; returns a bit mask of drive letters.
	let mask = unsafe { GetLogicalDrives() };
	// SHGetFileInfo needs COM on this thread. Balanced below, whatever the result, unless COM was already set up another way.
	// SAFETY: no reserved pointer.
	let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
	let drives = (b'A'..=b'Z')
		.filter(|letter| mask & (1 << (letter - b'A')) != 0)
		.filter_map(|letter| {
			let letter = char::from(letter);
			let root = wide(&format!("{letter}:\\"));
			// SAFETY: `root` is NUL-terminated and outlives the call; nothing is asked for but success.
			if let Err(e) = unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, None) } {
				tracing::debug!(drive = %letter, error = %e, "leaving out a drive that can't be read");
				return None;
			}
			let label = drive_label(&root, letter);
			Some(Entry::new(if label.is_empty() { format!("{letter}:") } else { format!("{letter}: {label}") }, true))
		})
		.collect();
	if com {
		// SAFETY: balances the successful CoInitializeEx above, on the same thread.
		unsafe { CoUninitialize() };
	}
	drives
}

/// The drive's name as Explorer shows it, without the "(C:)": the volume label, or for a drive with none a
/// description in the user's language, such as "Local Disk".
fn drive_label(root: &[u16], letter: char) -> String {
	let mut info = SHFILEINFOW::default();
	// SAFETY: `root` is NUL-terminated; `info` is a valid SHFILEINFOW of the size given.
	let found = unsafe {
		SHGetFileInfoW(
			PCWSTR(root.as_ptr()),
			FILE_FLAGS_AND_ATTRIBUTES(0),
			Some(&raw mut info),
			u32::try_from(size_of::<SHFILEINFOW>()).expect("SHFILEINFOW is small"),
			SHGFI_DISPLAYNAME,
		)
	};
	if found == 0 {
		return String::new();
	}
	let end = info.szDisplayName.iter().position(|&c| c == 0).unwrap_or(info.szDisplayName.len());
	strip_drive_letter(&String::from_utf16_lossy(&info.szDisplayName[..end]), letter)
}

/// "Windows (C:)" becomes "Windows". Some languages put the letter first, so it's removed wherever it is.
fn strip_drive_letter(display_name: &str, letter: char) -> String {
	display_name.replace(&format!("({letter}:)"), "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The root folder of a drive-list item: "C: Windows" opens `C:\`.
pub fn drive_root(name: &str) -> Option<PathBuf> {
	let mut chars = name.chars();
	let letter = chars.next().filter(char::is_ascii_alphabetic)?;
	(chars.next() == Some(':')).then(|| PathBuf::from(format!("{}:\\", letter.to_ascii_uppercase())))
}

/// The folder's items, sorted by [`compare`].
pub fn list_dir(path: &Path, options: ListOptions) -> io::Result<Vec<Entry>> {
	let mut entries = Vec::new();
	for item in fs::read_dir(path)? {
		let item = item?;
		// On Windows this comes from the directory listing itself, without opening the file.
		let attributes = match item.metadata() {
			Ok(metadata) => metadata.file_attributes(),
			Err(e) => {
				tracing::debug!(path = %item.path().display(), error = %e, "skipping an item whose attributes can't be read");
				continue;
			}
		};
		if !options.shows(attributes) {
			continue;
		}
		let name = item.file_name().to_string_lossy().into_owned();
		entries.push(Entry { name, is_dir: attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 });
	}
	sort(&mut entries);
	Ok(entries)
}

/// Folders first, then files, each in Explorer's order: numbers by value, case ignored.
pub fn sort(entries: &mut Vec<Entry>) {
	let mut keyed: Vec<(Vec<u16>, Entry)> = entries.drain(..).map(|e| (wide(&e.name), e)).collect();
	keyed.sort_by(|(ka, a), (kb, b)| compare_keyed(ka, a, kb, b));
	entries.extend(keyed.into_iter().map(|(_, e)| e));
}

/// The order of [`sort`].
pub fn compare(a: &Entry, b: &Entry) -> Ordering {
	compare_keyed(&wide(&a.name), a, &wide(&b.name), b)
}

fn compare_keyed(ka: &[u16], a: &Entry, kb: &[u16], b: &Entry) -> Ordering {
	b.is_dir.cmp(&a.is_dir).then_with(|| {
		// SAFETY: both keys are NUL-terminated UTF-16 strings that outlive the call.
		let logical = unsafe { StrCmpLogicalW(PCWSTR(ka.as_ptr()), PCWSTR(kb.as_ptr())) };
		// Names that differ only in case (possible in case-sensitive folders) still get a fixed order.
		logical.cmp(&0).then_with(|| a.name.cmp(&b.name))
	})
}

fn wide(s: &str) -> Vec<u16> {
	s.encode_utf16().chain([0]).collect()
}

/// One step of turning a listing into another. Indexes are into the list as it is when the step is applied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
	Remove(usize),
	Insert(usize, Entry),
}

/// The steps that turn `old` into `new`, removing and inserting only what changed, so the rest of a list stays put.
///
/// Both should be sorted by [`compare`] for the fewest steps, but the result is right either way.
pub fn diff(old: &[Entry], new: &[Entry]) -> Vec<Edit> {
	let mut edits = Vec::new();
	let (mut i, mut j, mut at) = (0, 0, 0);
	while i < old.len() && j < new.len() {
		if old[i] == new[j] {
			i += 1;
			j += 1;
			at += 1;
		} else if old[i].name != new[j].name && compare(&old[i], &new[j]) == Ordering::Less {
			edits.push(Edit::Remove(at));
			i += 1;
		} else if old[i].name == new[j].name {
			// The same name, now a file instead of a folder or the other way round.
			edits.push(Edit::Remove(at));
			edits.push(Edit::Insert(at, new[j].clone()));
			i += 1;
			j += 1;
			at += 1;
		} else {
			edits.push(Edit::Insert(at, new[j].clone()));
			j += 1;
			at += 1;
		}
	}
	edits.extend((i..old.len()).map(|_| Edit::Remove(at)));
	edits.extend(new[j..].iter().enumerate().map(|(k, e)| Edit::Insert(at + k, e.clone())));
	edits
}

/// Applies [`diff`]'s steps to a list, as the GUI applies them to its control.
pub fn apply(list: &mut Vec<Entry>, edits: &[Edit]) {
	for edit in edits {
		match edit {
			Edit::Remove(at) => {
				list.remove(*at);
			}
			Edit::Insert(at, entry) => list.insert(*at, entry.clone()),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::paths;

	fn file(name: &str) -> Entry {
		Entry::new(name, false)
	}

	fn dir(name: &str) -> Entry {
		Entry::new(name, true)
	}

	fn names(entries: &[Entry]) -> Vec<&str> {
		entries.iter().map(|e| e.name.as_str()).collect()
	}

	#[test]
	fn folders_first_then_natural_order() {
		let mut entries = vec![
			file("b.txt"),
			dir("zeta"),
			file("file10.txt"),
			file("File2.txt"),
			dir("Alpha"),
			file("a.txt"),
			dir("10"),
			dir("9"),
		];
		sort(&mut entries);
		assert_eq!(names(&entries), ["9", "10", "Alpha", "zeta", "a.txt", "b.txt", "File2.txt", "file10.txt"]);
	}

	#[test]
	fn names_differing_in_case_have_a_fixed_order() {
		let mut one = vec![file("a"), file("A")];
		let mut two = vec![file("A"), file("a")];
		sort(&mut one);
		sort(&mut two);
		assert_eq!(one, two);
	}

	fn check_diff(old: &[Entry], new: &[Entry]) -> Vec<Edit> {
		let edits = diff(old, new);
		let mut list = old.to_vec();
		apply(&mut list, &edits);
		assert_eq!(list, new, "edits {edits:?}");
		edits
	}

	#[test]
	fn diff_of_equal_lists_is_empty() {
		let list = [dir("a"), file("b"), file("c")];
		assert!(check_diff(&list, &list).is_empty());
	}

	#[test]
	fn diff_touches_only_what_changed() {
		let old = [dir("a"), file("b"), file("c"), file("e")];
		let new = [dir("a"), file("c"), file("d"), file("e"), file("f")];
		assert_eq!(check_diff(&old, &new), [Edit::Remove(1), Edit::Insert(2, file("d")), Edit::Insert(4, file("f"))]);
	}

	#[test]
	fn diff_handles_empty_lists_and_kind_changes() {
		check_diff(&[], &[file("a"), file("b")]);
		check_diff(&[file("a"), file("b")], &[]);
		assert_eq!(check_diff(&[file("x")], &[dir("x")]), [Edit::Remove(0), Edit::Insert(0, dir("x"))]);
	}

	#[test]
	fn diff_is_right_for_unsorted_lists() {
		check_diff(&[file("z"), file("a"), file("m")], &[file("m"), file("b"), file("z"), file("a")]);
	}

	#[test]
	fn lists_a_folder() {
		let dir = tempfile::tempdir().unwrap();
		fs::create_dir(dir.path().join("sub")).unwrap();
		fs::write(dir.path().join("b.txt"), "").unwrap();
		fs::write(dir.path().join("a.txt"), "").unwrap();
		let entries = list_dir(dir.path(), ListOptions::default()).unwrap();
		assert_eq!(entries, [Entry::new("sub", true), Entry::new("a.txt", false), Entry::new("b.txt", false)]);
	}

	#[test]
	fn drive_names() {
		assert_eq!(strip_drive_letter("Windows (C:)", 'C'), "Windows");
		assert_eq!(strip_drive_letter("(D:) Data", 'D'), "Data");
		assert_eq!(strip_drive_letter("share (\\\\server) (Z:)", 'Z'), "share (\\\\server)");
		assert_eq!(drive_root("C: Windows"), Some(PathBuf::from("C:\\")));
		assert_eq!(drive_root("d:"), Some(PathBuf::from("D:\\")));
		assert_eq!(drive_root("Windows"), None);
	}

	#[test]
	fn the_system_drive_is_listed() {
		let system = paths::system_drive_root();
		let drives = list_drives();
		assert!(drives.iter().all(|d| d.is_dir));
		assert!(drives.iter().any(|d| drive_root(&d.name).as_ref() == Some(&system)), "{drives:?}");
	}

	#[test]
	fn hidden_and_protected_items() {
		let shown = |options: ListOptions, attributes| options.shows(attributes);
		let (h, s) = (FILE_ATTRIBUTE_HIDDEN.0, FILE_ATTRIBUTE_SYSTEM.0);
		let explorer_default = ListOptions::default();
		let show_hidden = ListOptions { show_hidden: true, show_protected: false };
		let show_all = ListOptions { show_hidden: true, show_protected: true };
		assert!(shown(explorer_default, 0));
		assert!(shown(explorer_default, s));
		assert!(!shown(explorer_default, h));
		assert!(shown(show_hidden, h));
		assert!(!shown(show_hidden, h | s));
		assert!(shown(show_all, h | s));
	}
}
