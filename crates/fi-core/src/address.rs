//! What Go (Ctrl+L) opens: an address typed by the user, turned into a location.
//!
//! Accepts full paths, paths relative to the view's folder, `%VARIABLES%`, shell names such as
//! `shell:Downloads`, and This PC's parsing name for the drive list. A file opens its folder with the file focused.

use std::{
	fmt::{self, Display, Formatter},
	fs, io,
	path::{Component, Path, PathBuf},
	ptr,
};

use windows::{
	Win32::{
		Storage::FileSystem::{
			FIND_FIRST_EX_FLAGS, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, WIN32_FIND_DATAW,
		},
		System::{Com::CoTaskMemFree, Environment::ExpandEnvironmentStringsW},
		UI::Shell::{IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH},
	},
	core::PCWSTR,
};

use crate::{location::Location, shell::ComApartment};

/// Where an address leads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
	pub location: Location,
	/// The item to focus there: the file the address named.
	pub focus: Option<String>,
}

#[derive(Debug)]
pub enum AddressError {
	/// A relative path, typed where there's no folder to go from (the drive list).
	Relative,
	/// A shell location that isn't a folder on disk, such as the Control Panel.
	NotOnDisk,
	Io(io::Error),
}

impl Display for AddressError {
	fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
		match self {
			Self::Relative => f.write_str("a relative path with no folder to start from"),
			Self::NotOnDisk => f.write_str("not a folder on disk"),
			Self::Io(e) => e.fmt(f),
		}
	}
}

impl From<io::Error> for AddressError {
	fn from(e: io::Error) -> Self {
		Self::Io(e)
	}
}

/// Resolves `text` typed as an address, relative to `current` (the view's folder, if it shows one).
/// Reads the disk, so call it off the UI thread.
pub fn resolve(text: &str, current: Option<&Path>) -> Result<Target, AddressError> {
	let text = text.trim().trim_matches('"').trim();
	if text.is_empty() {
		return Err(io::Error::new(io::ErrorKind::InvalidInput, "no address").into());
	}
	if Location::parse(text) == Location::Drives {
		return Ok(Target { location: Location::Drives, focus: None });
	}
	let expanded = expand_variables(text);
	let path =
		if is_shell_name(&expanded) { shell_path(&expanded)? } else { PathBuf::from(expanded.replace('/', "\\")) };
	let path = absolute(&path, current).ok_or(AddressError::Relative)?;
	let metadata = fs::metadata(&path)?;
	let path = true_case(&path);
	if metadata.is_dir() {
		return Ok(Target { location: Location::Folder(path), focus: None });
	}
	let focus = path.file_name().map(|name| name.to_string_lossy().into_owned());
	let folder = path.parent().map_or_else(|| path.clone(), Path::to_path_buf);
	Ok(Target { location: Location::Folder(folder), focus })
}

/// `shell:Downloads`, or a parsing name such as `::{CLSID}`.
fn is_shell_name(text: &str) -> bool {
	text.get(..6).is_some_and(|start| start.eq_ignore_ascii_case("shell:")) || text.starts_with("::")
}

/// The folder on disk a shell name stands for.
fn shell_path(name: &str) -> Result<PathBuf, AddressError> {
	let _com = ComApartment::enter();
	let wide_name = wide(name);
	// SAFETY: `wide_name` is NUL-terminated; no bind context is needed.
	let item: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(wide_name.as_ptr()), None) }
		.map_err(|e| AddressError::Io(e.into()))?;
	// SAFETY: the returned string is freed below.
	let path = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.map_err(|_| AddressError::NotOnDisk)?;
	// SAFETY: `path` is a NUL-terminated string from the shell.
	let text = unsafe { path.to_string() };
	// SAFETY: allocated by the shell with the COM allocator.
	unsafe { CoTaskMemFree(Some(path.0.cast_const().cast())) };
	text.map(PathBuf::from).map_err(|_| AddressError::NotOnDisk)
}

/// `%USERPROFILE%\Downloads` with its variables filled in. Unknown ones are left as they are.
fn expand_variables(text: &str) -> String {
	if !text.contains('%') {
		return text.to_string();
	}
	let source = wide(text);
	let mut buffer = vec![0u16; 1024];
	loop {
		// SAFETY: `source` is NUL-terminated; the call writes at most `buffer.len()` characters.
		let needed = unsafe { ExpandEnvironmentStringsW(PCWSTR(source.as_ptr()), Some(&mut buffer)) } as usize;
		if needed == 0 {
			return text.to_string();
		}
		if needed <= buffer.len() {
			return String::from_utf16_lossy(&buffer[..needed - 1]);
		}
		buffer.resize(needed, 0);
	}
}

/// `path` made absolute against `current`, with `.` and `..` worked out and a drive alone (`C:`) taken as its root.
/// `None` when it's relative and there's no `current`.
pub fn absolute(path: &Path, current: Option<&Path>) -> Option<PathBuf> {
	let joined;
	let path = match path.components().next() {
		// "C:" or "C:folder": from the drive's root. (Windows would use the drive's own current folder.)
		Some(Component::Prefix(prefix)) if !path.has_root() => {
			let rest: PathBuf = path.components().skip(1).collect();
			joined = PathBuf::from(format!("{}\\", prefix.as_os_str().to_string_lossy())).join(rest);
			joined.as_path()
		}
		// "\folder": from the root of the current folder's drive.
		Some(Component::RootDir) => {
			let prefix = current?.components().next().filter(|c| matches!(c, Component::Prefix(_)))?;
			joined = PathBuf::from(prefix.as_os_str()).join(path);
			joined.as_path()
		}
		_ if path.is_absolute() => path,
		_ => {
			joined = current?.join(path);
			joined.as_path()
		}
	};
	let mut out = PathBuf::new();
	for component in path.components() {
		match component {
			Component::CurDir => {}
			Component::ParentDir => {
				// Never above the root.
				if out.file_name().is_some() {
					out.pop();
				}
			}
			other => out.push(other.as_os_str()),
		}
	}
	Some(out)
}

/// `path` with each name spelled as it is on disk, so "c:\users" shows as "C:\Users". Parts that can't be read stay
/// as they are.
fn true_case(path: &Path) -> PathBuf {
	let mut out = PathBuf::new();
	for component in path.components() {
		match component {
			Component::Prefix(prefix) => {
				let text = prefix.as_os_str().to_string_lossy();
				// A drive letter in capitals, as Explorer shows it; a share's name as typed.
				let text = if text.len() == 2 && text.ends_with(':') { text.to_uppercase() } else { text.into_owned() };
				out.push(text);
			}
			Component::Normal(name) => {
				let on_disk = disk_name(&out.join(name));
				out.push(on_disk.as_deref().unwrap_or_else(|| Path::new(name)));
			}
			other => out.push(other.as_os_str()),
		}
	}
	out
}

/// The name of the item at `path` as it's spelled on disk.
fn disk_name(path: &Path) -> Option<PathBuf> {
	let name = wide(&path.as_os_str().to_string_lossy());
	let mut data = WIN32_FIND_DATAW::default();
	// SAFETY: `name` is NUL-terminated and `data` is a WIN32_FIND_DATAW, as FindExInfoBasic fills in.
	let find = unsafe {
		FindFirstFileExW(
			PCWSTR(name.as_ptr()),
			FindExInfoBasic,
			(&raw mut data).cast(),
			FindExSearchNameMatch,
			Some(ptr::null()),
			FIND_FIRST_EX_FLAGS(0),
		)
	}
	.ok()?;
	// SAFETY: `find` is the search handle just opened.
	let _ = unsafe { FindClose(find) };
	let end = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
	Some(PathBuf::from(String::from_utf16_lossy(&data.cFileName[..end])))
}

fn wide(s: &str) -> Vec<u16> {
	s.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::location::DRIVES_PARSING_NAME;

	fn abs(path: &str, current: Option<&str>) -> Option<PathBuf> {
		absolute(Path::new(path), current.map(Path::new))
	}

	#[test]
	fn absolute_paths() {
		assert_eq!(abs("C:\\Users\\.\\me\\..\\Public", None), Some("C:\\Users\\Public".into()));
		assert_eq!(abs("C:", None), Some("C:\\".into()));
		assert_eq!(abs("d:docs", None), Some("d:\\docs".into()));
		assert_eq!(abs("C:\\..\\..", None), Some("C:\\".into()));
		assert_eq!(abs("..\\b", Some("C:\\x\\a")), Some("C:\\x\\b".into()));
		assert_eq!(abs("sub", Some("C:\\x")), Some("C:\\x\\sub".into()));
		assert_eq!(abs("\\Windows", Some("C:\\Users\\me")), Some("C:\\Windows".into()));
		assert_eq!(abs("\\\\server\\share\\a\\..", None), Some("\\\\server\\share\\".into()));
		assert_eq!(abs("sub", None), None);
		assert_eq!(abs("\\Windows", None), None);
	}

	#[test]
	fn folders_files_and_case() {
		let dir = tempfile::tempdir().unwrap();
		let sub = dir.path().join("Sub Folder");
		fs::create_dir(&sub).unwrap();
		fs::write(sub.join("Notes.txt"), "").unwrap();
		let typed = dir.path().join("sub folder");
		let target = resolve(&format!("\"{}\"", typed.display()), None).unwrap();
		assert_eq!(target.location, Location::Folder(sub.clone()));
		assert_eq!(target.focus, None);
		let target = resolve("notes.TXT", Some(&sub)).unwrap();
		assert_eq!(target, Target { location: Location::Folder(sub.clone()), focus: Some("Notes.txt".into()) });
		assert!(matches!(resolve("missing", Some(&sub)), Err(AddressError::Io(_))));
		assert!(matches!(resolve("Sub Folder", None), Err(AddressError::Relative)));
	}

	#[test]
	fn drives_variables_and_shell_names() {
		assert_eq!(resolve(DRIVES_PARSING_NAME, None).unwrap().location, Location::Drives);
		let windows = resolve("%SystemRoot%", None).unwrap().location;
		assert!(windows.folder().is_some_and(Path::is_dir), "{windows}");
		let profile = resolve("shell:Profile", None).unwrap().location;
		assert!(profile.folder().is_some_and(Path::is_dir), "{profile}");
		assert!(matches!(resolve("shell:ControlPanelFolder", None), Err(AddressError::NotOnDisk)));
	}
}
