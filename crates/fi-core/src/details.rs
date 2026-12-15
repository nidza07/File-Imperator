//! What the delayed announcement says about an item: its times, size and cloud status, read without opening it.

use std::{io, path::Path};

use windows::{
	Win32::{
		Foundation::{FILETIME, SYSTEMTIME},
		Globalization::{DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS},
		Storage::FileSystem::{
			FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_PINNED,
			FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_REPARSE_POINT,
			FILE_ATTRIBUTE_UNPINNED, FIND_FIRST_EX_FLAGS, FindClose, FindExInfoBasic, FindExSearchNameMatch,
			FindFirstFileExW, GetDiskFreeSpaceExW, WIN32_FIND_DATAW,
		},
		System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
		UI::Shell::{SFBS_FLAGS_ROUND_TO_NEAREST_DISPLAYED_DIGIT, StrFormatByteSizeEx},
	},
	core::PCWSTR,
};

/// Whether a file in a cloud-synced folder (`OneDrive` and the like) is on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloudStatus {
	/// Only a placeholder is here; opening it downloads it.
	OnlineOnly,
	/// Downloaded, but may be freed up again.
	Available,
	/// Downloaded, and kept on this device ("Always keep on this device").
	AlwaysAvailable,
}

/// A file or folder's details, as read from its folder's listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemDetails {
	/// Formatted in the user's short date and time format, such as "15/12/2026 10:30".
	pub modified: Option<String>,
	pub created: Option<String>,
	/// Formatted as Explorer does, such as "1.5 MB". `None` for a folder.
	pub size: Option<String>,
	pub cloud: Option<CloudStatus>,
}

/// A drive's space, formatted as Explorer does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriveSpace {
	pub free: String,
	pub total: String,
}

/// Reads the details of the file or folder at `path`. Doesn't open it, so it never downloads a cloud file.
pub fn item(path: &Path) -> io::Result<ItemDetails> {
	let name = wide(&path.as_os_str().to_string_lossy());
	let mut data = WIN32_FIND_DATAW::default();
	// SAFETY: `name` is NUL-terminated and `data` is a WIN32_FIND_DATAW, as FindExInfoBasic fills in.
	let find = unsafe {
		FindFirstFileExW(
			PCWSTR(name.as_ptr()),
			FindExInfoBasic,
			(&raw mut data).cast(),
			FindExSearchNameMatch,
			None,
			FIND_FIRST_EX_FLAGS(0),
		)
	}?;
	// SAFETY: `find` is the search handle just opened.
	let _ = unsafe { FindClose(find) };
	let is_dir = data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
	// For a reparse point, dwReserved0 holds its tag.
	let tag = if data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 { data.dwReserved0 } else { 0 };
	Ok(ItemDetails {
		modified: format_file_time(data.ftLastWriteTime),
		created: format_file_time(data.ftCreationTime),
		size: (!is_dir).then(|| format_size((u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow))),
		cloud: cloud_status(data.dwFileAttributes, tag),
	})
}

/// The free and total space of the drive whose root is `root`, such as `C:\`.
pub fn drive(root: &Path) -> io::Result<DriveSpace> {
	let root = wide(&root.as_os_str().to_string_lossy());
	let (mut free, mut total) = (0, 0);
	// SAFETY: `root` is NUL-terminated; the outputs are valid u64s.
	unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&raw mut free), Some(&raw mut total), None) }?;
	Ok(DriveSpace { free: format_size(free), total: format_size(total) })
}

/// Any cloud reparse tag: `IO_REPARSE_TAG_CLOUD` and its variants `IO_REPARSE_TAG_CLOUD_1` to `_F`, which differ in bits 12-15.
const CLOUD_TAG: u32 = 0x9000_001A;
const CLOUD_TAG_MASK: u32 = 0xFFFF_0FFF;

/// The cloud status of an item with these attributes and reparse tag, or `None` when it isn't in a synced folder.
pub fn cloud_status(attributes: u32, reparse_tag: u32) -> Option<CloudStatus> {
	let has = |flag: u32| attributes & flag != 0;
	let online_only =
		FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0 | FILE_ATTRIBUTE_RECALL_ON_OPEN.0 | FILE_ATTRIBUTE_OFFLINE.0;
	if has(FILE_ATTRIBUTE_PINNED.0) {
		Some(CloudStatus::AlwaysAvailable)
	} else if has(online_only) {
		Some(CloudStatus::OnlineOnly)
	} else if has(FILE_ATTRIBUTE_UNPINNED.0) || reparse_tag & CLOUD_TAG_MASK == CLOUD_TAG {
		Some(CloudStatus::Available)
	} else {
		None
	}
}

/// A size as Explorer shows it, in the user's language: "1.5 MB", "12 bytes".
pub fn format_size(bytes: u64) -> String {
	let mut buffer = [0u16; 64];
	// SAFETY: the buffer is writable for its whole length.
	match unsafe { StrFormatByteSizeEx(bytes, SFBS_FLAGS_ROUND_TO_NEAREST_DISPLAYED_DIGIT, &mut buffer) } {
		Ok(()) => from_wide(&buffer),
		Err(_) => bytes.to_string(),
	}
}

/// A time in the user's time zone and short date and time format. `None` for a zero (unset) time.
pub fn format_file_time(time: FILETIME) -> Option<String> {
	if time.dwHighDateTime == 0 && time.dwLowDateTime == 0 {
		return None;
	}
	let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
	// SAFETY: all three point to valid structures.
	unsafe {
		FileTimeToSystemTime(&raw const time, &raw mut utc).ok()?;
		// The time zone rules of that date, so summer times are right in winter.
		SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local).ok()?;
	}
	let (mut date, mut clock) = ([0u16; 128], [0u16; 128]);
	// SAFETY: a null locale name means the user's; the buffers are writable for their whole length.
	let written = unsafe {
		GetDateFormatEx(
			PCWSTR::null(),
			DATE_SHORTDATE,
			Some(&raw const local),
			PCWSTR::null(),
			Some(&mut date),
			PCWSTR::null(),
		)
		.min(GetTimeFormatEx(
			PCWSTR::null(),
			TIME_NOSECONDS,
			Some(&raw const local),
			PCWSTR::null(),
			Some(&mut clock),
		))
	};
	(written > 0).then(|| format!("{} {}", from_wide(&date), from_wide(&clock)))
}

fn wide(s: &str) -> Vec<u16> {
	s.encode_utf16().chain([0]).collect()
}

fn from_wide(buffer: &[u16]) -> String {
	let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
	String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
	use std::fs;

	use super::*;
	use crate::paths;

	#[test]
	fn reads_a_file() {
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("a.txt");
		fs::write(&path, "hello").unwrap();
		let details = item(&path).unwrap();
		assert!(details.modified.is_some());
		assert!(details.created.is_some());
		assert_eq!(details.size, Some(format_size(5)));
		assert_eq!(details.cloud, None);
	}

	#[test]
	fn folders_have_no_size() {
		let dir = tempfile::tempdir().unwrap();
		assert_eq!(item(dir.path()).unwrap().size, None);
	}

	#[test]
	fn a_missing_item_is_an_error() {
		let dir = tempfile::tempdir().unwrap();
		assert!(item(&dir.path().join("missing")).is_err());
	}

	#[test]
	fn sizes_are_formatted() {
		assert!(format_size(5).contains('5'));
		assert_ne!(format_size(2 * 1024 * 1024), format_size(2));
	}

	#[test]
	fn cloud_states() {
		let (pinned, unpinned, recall) =
			(FILE_ATTRIBUTE_PINNED.0, FILE_ATTRIBUTE_UNPINNED.0, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS.0);
		assert_eq!(cloud_status(0, 0), None);
		assert_eq!(cloud_status(FILE_ATTRIBUTE_REPARSE_POINT.0, 0xA000_000C), None);
		assert_eq!(cloud_status(FILE_ATTRIBUTE_REPARSE_POINT.0, 0x9000_001A), Some(CloudStatus::Available));
		assert_eq!(cloud_status(FILE_ATTRIBUTE_REPARSE_POINT.0, 0x9000_301A), Some(CloudStatus::Available));
		assert_eq!(cloud_status(unpinned | recall, 0x9000_001A), Some(CloudStatus::OnlineOnly));
		assert_eq!(cloud_status(pinned, 0x9000_001A), Some(CloudStatus::AlwaysAvailable));
	}

	#[test]
	fn the_system_drive_has_space() {
		let space = drive(&paths::system_drive_root()).unwrap();
		assert!(!space.total.is_empty());
	}
}
