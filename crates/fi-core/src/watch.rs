//! Watching a folder for items being added, removed or renamed, or the drive list for drives coming and going.

use std::{
	io,
	os::windows::ffi::OsStrExt,
	path::Path,
	time::{Duration, Instant},
};

use windows::{
	Win32::{
		Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
		Storage::FileSystem::{
			FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FindCloseChangeNotification,
			FindFirstChangeNotificationW, FindNextChangeNotification, GetLogicalDrives,
		},
		System::Threading::{CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject},
	},
	core::PCWSTR,
};

use crate::location::Location;

/// How long a folder must stay quiet before a change is reported, so a copy of many files gives one refresh.
pub const SETTLE: Duration = Duration::from_millis(200);
/// The longest a change waits for the folder to settle, so a folder that never stops changing still refreshes.
pub const MAX_SETTLE: Duration = Duration::from_secs(1);
/// How often the drive list checks for drives coming and going. Windows has no wait for that outside a window's messages.
pub const DRIVE_POLL: Duration = Duration::from_secs(1);

/// Watches one location. Share it with the thread that calls [`Watcher::wait`]; [`Watcher::stop`] releases that thread.
pub struct Watcher {
	/// The folder's change notification, or `None` for the drive list, which is polled.
	change: Option<HANDLE>,
	stop: HANDLE,
}

// SAFETY: both are kernel handles, usable from any thread; they're closed only on drop, when no thread can be using them.
unsafe impl Send for Watcher {}
// SAFETY: as above; waiting and signalling are thread-safe kernel calls.
unsafe impl Sync for Watcher {}

/// What [`Watcher::wait`] saw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wait {
	Changed,
	/// [`Watcher::stop`] was called, or the watch failed (as when the folder is deleted): don't wait again.
	Stopped,
}

impl Watcher {
	pub fn new(location: &Location) -> io::Result<Self> {
		match location {
			Location::Drives => Ok(Self { change: None, stop: stop_event()? }),
			Location::Folder(folder) => Self::folder(folder),
		}
	}

	fn folder(folder: &Path) -> io::Result<Self> {
		let path: Vec<u16> = folder.as_os_str().encode_wide().chain([0]).collect();
		// SAFETY: `path` is NUL-terminated and outlives the call.
		let change = unsafe {
			FindFirstChangeNotificationW(
				PCWSTR(path.as_ptr()),
				false,
				FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME,
			)
		}
		.map_err(io::Error::from)?;
		let stop = match stop_event() {
			Ok(stop) => stop,
			Err(e) => {
				// SAFETY: `change` was just opened and is closed once.
				let _ = unsafe { FindCloseChangeNotification(change) };
				return Err(e);
			}
		};
		Ok(Self { change: Some(change), stop })
	}

	/// Blocks until the folder changes and then stays quiet for [`SETTLE`], or a drive comes or goes; or until stopped.
	pub fn wait(&self) -> Wait {
		let Some(change) = self.change else { return self.wait_for_drives() };
		if self.wait_for(change, None) != Signal::Changed {
			return Wait::Stopped;
		}
		let deadline = Instant::now() + MAX_SETTLE;
		loop {
			// SAFETY: `change` is open while `self` lives; this re-arms it for the next change.
			if unsafe { FindNextChangeNotification(change) }.is_err() {
				return Wait::Stopped;
			}
			let left = deadline.saturating_duration_since(Instant::now());
			if left.is_zero() {
				return Wait::Changed;
			}
			match self.wait_for(change, Some(SETTLE.min(left))) {
				Signal::Changed => {}
				Signal::Quiet => return Wait::Changed,
				Signal::Stopped => return Wait::Stopped,
			}
		}
	}

	/// Releases a thread in [`Watcher::wait`], now and for any later call.
	pub fn stop(&self) {
		// SAFETY: `stop` is open while `self` lives.
		let _ = unsafe { SetEvent(self.stop) };
	}

	fn wait_for_drives(&self) -> Wait {
		// SAFETY: no arguments; returns a bit mask of drive letters.
		let drives = unsafe { GetLogicalDrives() };
		loop {
			// SAFETY: `stop` is open while `self` lives.
			if unsafe { WaitForSingleObject(self.stop, millis(Some(DRIVE_POLL))) } != WAIT_TIMEOUT {
				return Wait::Stopped;
			}
			// SAFETY: as above.
			if unsafe { GetLogicalDrives() } != drives {
				return Wait::Changed;
			}
		}
	}

	fn wait_for(&self, change: HANDLE, timeout: Option<Duration>) -> Signal {
		// SAFETY: both handles are open while `self` lives. `stop` comes first, so it wins when both are signalled.
		let result = unsafe { WaitForMultipleObjects(&[self.stop, change], false, millis(timeout)) };
		if result == WAIT_OBJECT_0 {
			Signal::Stopped
		} else if result.0 == WAIT_OBJECT_0.0 + 1 {
			Signal::Changed
		} else if result == WAIT_TIMEOUT {
			Signal::Quiet
		} else {
			Signal::Stopped
		}
	}
}

/// A manual-reset event, so every later wait sees it once set.
fn stop_event() -> io::Result<HANDLE> {
	// SAFETY: no attributes or name.
	unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map_err(io::Error::from)
}

fn millis(timeout: Option<Duration>) -> u32 {
	timeout.map_or(INFINITE, |t| u32::try_from(t.as_millis()).unwrap_or(INFINITE - 1))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signal {
	Changed,
	Quiet,
	Stopped,
}

impl Drop for Watcher {
	fn drop(&mut self) {
		// SAFETY: each handle was opened in `new` and is closed once, here.
		unsafe {
			if let Some(change) = self.change {
				let _ = FindCloseChangeNotification(change);
			}
			let _ = CloseHandle(self.stop);
		}
	}
}

#[cfg(test)]
mod tests {
	use std::{fs, sync::Arc, thread};

	use super::*;

	#[test]
	fn reports_a_change_then_stops() {
		let dir = tempfile::tempdir().unwrap();
		let watcher = Arc::new(Watcher::new(&Location::Folder(dir.path().into())).unwrap());
		let waiting = Arc::clone(&watcher);
		let waiter = thread::spawn(move || waiting.wait());
		thread::sleep(Duration::from_millis(50));
		fs::write(dir.path().join("new.txt"), "").unwrap();
		assert_eq!(waiter.join().unwrap(), Wait::Changed);

		let waiting = Arc::clone(&watcher);
		let waiter = thread::spawn(move || waiting.wait());
		watcher.stop();
		assert_eq!(waiter.join().unwrap(), Wait::Stopped);
	}

	#[test]
	fn the_drive_watcher_stops() {
		let watcher = Arc::new(Watcher::new(&Location::Drives).unwrap());
		let waiting = Arc::clone(&watcher);
		let waiter = thread::spawn(move || waiting.wait());
		watcher.stop();
		assert_eq!(waiter.join().unwrap(), Wait::Stopped);
	}

	#[test]
	fn a_missing_folder_is_an_error() {
		let dir = tempfile::tempdir().unwrap();
		assert!(Watcher::new(&Location::Folder(dir.path().join("missing"))).is_err());
	}
}
