//! The Windows clipboard, as Explorer uses it for files: a `CF_HDROP` list of paths, with `Preferred DropEffect`
//! saying whether they were copied or cut. Text for Copy path.

use std::{
	ffi::OsString,
	io,
	os::windows::ffi::{OsStrExt, OsStringExt},
	path::{Path, PathBuf},
	ptr, slice, thread,
	time::Duration,
};

use windows::{
	Win32::{
		Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT},
		System::{
			DataExchange::{
				CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
				IsClipboardFormatAvailable, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
			},
			Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock},
			Ole::{CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_MOVE},
		},
		UI::Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES, DragQueryFileW, HDROP},
	},
	core::BOOL,
};

/// Whether files on the clipboard were copied or cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
	Copy,
	Cut,
}

/// Files on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Files {
	pub paths: Vec<PathBuf>,
	pub effect: Effect,
	/// The clipboard's sequence number when read, to tell whether it has changed since.
	pub sequence: u32,
}

/// Puts `paths` on the clipboard as Explorer's Copy or Cut does.
pub fn set_files(paths: &[PathBuf], effect: Effect, owner: HWND) -> io::Result<()> {
	let drop_files = global(&drop_files_bytes(paths))?;
	let value = if effect == Effect::Cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 };
	let drop_effect = global(&value.to_le_bytes())?;
	let _open = Open::new(owner)?;
	// SAFETY: the clipboard is open; each handle is a moveable global block, which the clipboard owns once set.
	unsafe {
		EmptyClipboard()?;
		SetClipboardData(u32::from(CF_HDROP.0), Some(HANDLE(drop_files.0)))?;
		SetClipboardData(preferred_drop_effect(), Some(HANDLE(drop_effect.0)))?;
	}
	Ok(())
}

/// Puts `text` on the clipboard.
pub fn set_text(text: &str, owner: HWND) -> io::Result<()> {
	let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
	let block = global(&wide.iter().flat_map(|c| c.to_le_bytes()).collect::<Vec<u8>>())?;
	let _open = Open::new(owner)?;
	// SAFETY: as in `set_files`.
	unsafe {
		EmptyClipboard()?;
		SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(block.0)))?;
	}
	Ok(())
}

/// The files on the clipboard, if it holds any.
pub fn files(owner: HWND) -> io::Result<Option<Files>> {
	// SAFETY: plain queries.
	if unsafe { IsClipboardFormatAvailable(u32::from(CF_HDROP.0)) }.is_err() {
		return Ok(None);
	}
	let _open = Open::new(owner)?;
	// SAFETY: plain query.
	let sequence = unsafe { GetClipboardSequenceNumber() };
	// SAFETY: the clipboard is open; the handle stays the clipboard's.
	let drop = unsafe { GetClipboardData(u32::from(CF_HDROP.0)) }?;
	let paths = drop_paths(HDROP(drop.0));
	let mut effect = Effect::Copy;
	// SAFETY: as above; the block holds a DWORD, read while locked.
	if let Ok(handle) = unsafe { GetClipboardData(preferred_drop_effect()) } {
		let block = HGLOBAL(handle.0);
		unsafe {
			let data = GlobalLock(block).cast::<u32>();
			if !data.is_null() && GlobalSize(block) >= 4 {
				if data.read_unaligned() & DROPEFFECT_MOVE.0 != 0 {
					effect = Effect::Cut;
				}
				let _ = GlobalUnlock(block);
			}
		}
	}
	Ok(Some(Files { paths, effect, sequence }))
}

/// Empties the clipboard if nothing has been put on it since it was read with `sequence`: after cut items are
/// pasted, as Explorer does, so pasting again doesn't try to move them a second time.
pub fn clear_if_unchanged(sequence: u32, owner: HWND) -> io::Result<()> {
	let _open = Open::new(owner)?;
	// SAFETY: the clipboard is open.
	unsafe {
		if GetClipboardSequenceNumber() == sequence {
			EmptyClipboard()?;
		}
	}
	Ok(())
}

fn preferred_drop_effect() -> u32 {
	// SAFETY: a constant, NUL-terminated name.
	unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) }
}

/// A `DROPFILES` header, then each path as wide characters with a NUL, then a final NUL.
fn drop_files_bytes(paths: &[PathBuf]) -> Vec<u8> {
	let header = DROPFILES {
		pFiles: u32::try_from(size_of::<DROPFILES>()).expect("a small structure"),
		pt: POINT::default(),
		fNC: BOOL(0),
		fWide: BOOL(1),
	};
	// SAFETY: DROPFILES is plain data; its bytes are read through a pointer to it, packed so without padding.
	let mut bytes = unsafe { slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<DROPFILES>()).to_vec() };
	for path in paths {
		for unit in path.as_os_str().encode_wide().chain([0]) {
			bytes.extend(unit.to_le_bytes());
		}
	}
	bytes.extend([0, 0]);
	bytes
}

fn drop_paths(drop: HDROP) -> Vec<PathBuf> {
	// SAFETY: `drop` is a valid HDROP; 0xFFFFFFFF asks for the count, then each length, then each path into a
	// buffer one longer for the NUL.
	unsafe {
		let count = DragQueryFileW(drop, u32::MAX, None);
		(0..count)
			.filter_map(|i| {
				let len = usize::try_from(DragQueryFileW(drop, i, None)).ok()?;
				let mut buffer = vec![0u16; len + 1];
				let copied = usize::try_from(DragQueryFileW(drop, i, Some(&mut buffer))).ok()?;
				(copied > 0).then(|| PathBuf::from(OsString::from_wide(&buffer[..copied])))
			})
			.collect()
	}
}

/// A moveable global block holding `bytes`, as the clipboard takes.
fn global(bytes: &[u8]) -> io::Result<HGLOBAL> {
	// SAFETY: a fresh block of the size asked for, written while locked.
	unsafe {
		let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
		let data = GlobalLock(block).cast::<u8>();
		if data.is_null() {
			let _ = GlobalFree(Some(block));
			return Err(io::Error::last_os_error());
		}
		ptr::copy_nonoverlapping(bytes.as_ptr(), data, bytes.len());
		let _ = GlobalUnlock(block);
		Ok(block)
	}
}

/// The clipboard, open while this lives. Another program may have it open for a moment, so opening is retried.
struct Open;

impl Open {
	fn new(owner: HWND) -> io::Result<Self> {
		let mut tries = 0;
		loop {
			// SAFETY: `owner` is a window or null.
			match unsafe { OpenClipboard(Some(owner)) } {
				Ok(()) => return Ok(Self),
				Err(_) if tries < 10 => {
					tries += 1;
					thread::sleep(Duration::from_millis(20));
				}
				Err(e) => return Err(e.into()),
			}
		}
	}
}

impl Drop for Open {
	fn drop(&mut self) {
		// SAFETY: balances the OpenClipboard that made this.
		let _ = unsafe { CloseClipboard() };
	}
}

/// Paths of `items` as Copy path puts them: one per line.
pub fn paths_text(items: &[&Path]) -> String {
	items.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\r\n")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn drop_files_round_trip() {
		let paths = vec![PathBuf::from("C:\\a b\\file.txt"), PathBuf::from("D:\\\u{e9}t\u{e9}")];
		let block = global(&drop_files_bytes(&paths)).unwrap();
		assert_eq!(drop_paths(HDROP(block.0)), paths);
		// SAFETY: the block made above, no longer used.
		let _ = unsafe { GlobalFree(Some(block)) };
	}

	#[test]
	fn paths_are_one_per_line() {
		assert_eq!(paths_text(&[Path::new("C:\\a"), Path::new("C:\\b")]), "C:\\a\r\nC:\\b");
	}
}
