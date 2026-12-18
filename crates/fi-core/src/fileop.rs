//! File operations: copy, move, send to the Recycle Bin and delete permanently through `IFileOperation`, as
//! Explorer does, plus rename and restore from the Recycle Bin. Each reports what became of every item, so it can be
//! undone ([`crate::undo`]).
//!
//! The shell's own windows (progress, conflicts, errors) are turned off: the GUI shows its own progress window,
//! asks about conflicts before starting ([`plan_paste`]), and reports failures itself.

use std::{
	fs, io, mem,
	path::{Path, PathBuf},
	sync::{
		Arc, Mutex, MutexGuard, PoisonError,
		atomic::{AtomicBool, AtomicU64, Ordering},
	},
};

use windows::{
	Win32::{
		Foundation::{E_ABORT, ERROR_CANCELLED, HWND},
		System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
		UI::Shell::{
			FILEOPERATION_FLAGS, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_NOERRORUI,
			FOF_RENAMEONCOLLISION, FOF_SILENT, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation,
			IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
			SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
		},
	},
	core::{ComObject, Error as WinError, HRESULT, PCWSTR, Ref, Result as WinResult, implement},
};

use crate::{clipboard::Effect, names, shell::ComApartment};
use sink::{Sink, lock};

/// `COPYENGINE_E_USER_CANCELLED`: what the copy engine reports for items left when the operation is cancelled.
const COPYENGINE_E_USER_CANCELLED: HRESULT = HRESULT(0x8027_0000_u32.cast_signed());

/// What to do when an item of the same name is already where an item goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Collision {
	/// Replace it; folders are merged.
	Replace,
	/// Give the item a new name, as Explorer does: "report - Copy.txt", "report (2).txt".
	KeepBoth,
}

/// One item to copy or move: into `folder`, named `name` or else as it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
	pub from: PathBuf,
	pub folder: PathBuf,
	pub name: Option<String>,
}

impl Transfer {
	pub fn into_folder(from: &Path, folder: &Path) -> Self {
		Self { from: from.to_path_buf(), folder: folder.to_path_buf(), name: None }
	}
}

/// An item in the Recycle Bin: its file there, and where it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recycled {
	pub bin: PathBuf,
	pub original: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
	Copy(Vec<Transfer>, Collision),
	Move(Vec<Transfer>, Collision),
	Recycle(Vec<PathBuf>),
	/// Permanently: it can't be undone.
	Delete(Vec<PathBuf>),
	/// Back out of the Recycle Bin.
	Restore(Vec<Recycled>),
	Rename {
		from: PathBuf,
		name: String,
	},
}

impl Operation {
	/// How many items it acts on.
	pub fn len(&self) -> usize {
		match self {
			Self::Copy(items, _) | Self::Move(items, _) => items.len(),
			Self::Recycle(items) | Self::Delete(items) => items.len(),
			Self::Restore(items) => items.len(),
			Self::Rename { .. } => 1,
		}
	}

	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}
}

/// What became of one item: `to` is its new path (copy, move, rename, restore), its file in the Recycle Bin
/// (recycle; `None` if it was too big and deleted after all), or `None` when deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
	pub from: PathBuf,
	pub to: Option<PathBuf>,
}

#[derive(Debug)]
pub struct Failure {
	pub path: PathBuf,
	pub error: io::Error,
}

#[derive(Debug, Default)]
pub struct Outcome {
	pub done: Vec<Done>,
	pub failed: Vec<Failure>,
	pub cancelled: bool,
}

/// Progress shared between an operation on its worker thread and the window showing it.
#[derive(Debug, Default)]
pub struct Progress {
	done: AtomicU64,
	total: AtomicU64,
	cancelled: AtomicBool,
	finished: AtomicBool,
}

impl Progress {
	/// Work done and in all, in the copy engine's units; a total of 0 means not known yet.
	pub fn get(&self) -> (u64, u64) {
		(self.done.load(Ordering::Relaxed), self.total.load(Ordering::Relaxed))
	}

	fn set(&self, done: u64, total: u64) {
		self.total.store(total, Ordering::Relaxed);
		self.done.store(done, Ordering::Relaxed);
	}

	/// Asks the operation to stop as soon as it can.
	pub fn cancel(&self) {
		self.cancelled.store(true, Ordering::Relaxed);
	}

	pub fn is_cancelled(&self) -> bool {
		self.cancelled.load(Ordering::Relaxed)
	}

	/// Marks the work as over; the progress window then closes.
	pub fn finish(&self) {
		self.finished.store(true, Ordering::Release);
	}

	pub fn is_finished(&self) -> bool {
		self.finished.load(Ordering::Acquire)
	}
}

/// Runs `operation`, blocking until it ends: call it on a worker thread. Shell windows it may still need (such as
/// the warning that an item is too big for the Recycle Bin) are owned by `owner`.
pub fn perform(operation: &Operation, owner: HWND, progress: &Arc<Progress>) -> Outcome {
	match operation {
		Operation::Rename { from, name } => match names::rename(from, name) {
			Ok(to) => Outcome { done: vec![Done { from: from.clone(), to: Some(to) }], ..Outcome::default() },
			Err(error) => Outcome { failed: vec![Failure { path: from.clone(), error }], ..Outcome::default() },
		},
		Operation::Restore(items) => {
			let mut outcome = Outcome::default();
			for item in items {
				if progress.is_cancelled() {
					outcome.cancelled = true;
					break;
				}
				match restore(item) {
					Ok(()) => outcome.done.push(Done { from: item.bin.clone(), to: Some(item.original.clone()) }),
					Err(error) => outcome.failed.push(Failure { path: item.original.clone(), error }),
				}
			}
			outcome
		}
		_ => shell_operation(operation, owner, progress),
	}
}

/// Moves an item out of the Recycle Bin to where it came from, remaking its folder if that's gone, and removes the
/// bin's record of it: the `$I` file beside its `$R` file.
fn restore(item: &Recycled) -> io::Result<()> {
	if let Some(parent) = item.original.parent() {
		fs::create_dir_all(parent)?;
	}
	names::move_item(&item.bin, &item.original)?;
	if let Some(info) = info_file(&item.bin) {
		let _ = fs::remove_file(info);
	}
	Ok(())
}

/// The Recycle Bin's record of an item: `$Iabc.txt` for `$Rabc.txt`.
fn info_file(bin: &Path) -> Option<PathBuf> {
	let name = bin.file_name()?.to_str()?;
	let rest = name.strip_prefix("$R")?;
	Some(bin.with_file_name(format!("$I{rest}")))
}

fn shell_operation(operation: &Operation, owner: HWND, progress: &Arc<Progress>) -> Outcome {
	let _com = ComApartment::enter();
	let tops: Vec<PathBuf> = match operation {
		Operation::Copy(items, _) | Operation::Move(items, _) => items.iter().map(|t| t.from.clone()).collect(),
		Operation::Recycle(items) | Operation::Delete(items) => items.clone(),
		Operation::Restore(_) | Operation::Rename { .. } => Vec::new(),
	};
	let sink = ComObject::new(Sink {
		tops: tops.iter().map(|p| key(p)).collect(),
		progress: Arc::clone(progress),
		done: Mutex::new(Vec::new()),
		failed: Mutex::new(Vec::new()),
	});
	let mut failed = Vec::new();
	if let Err(e) = run_shell_operation(operation, owner, &sink.to_interface(), &mut failed) {
		let cancelled = progress.is_cancelled() || is_cancel(e.code());
		if !cancelled && failed.is_empty() && lock(&sink.failed).is_empty() {
			let path = tops.first().cloned().unwrap_or_default();
			failed.push(Failure { path, error: e.into() });
		}
	}
	failed.append(&mut lock(&sink.failed));
	let mut done = mem::take(&mut *lock(&sink.done));
	if matches!(operation, Operation::Recycle(_) | Operation::Delete(_)) {
		// Deleted outright (also an item too big for the Recycle Bin): gone, with nothing made in its place.
		for top in &tops {
			if !done.iter().any(|d| &d.from == top) && top.symlink_metadata().is_err() {
				done.push(Done { from: top.clone(), to: None });
			}
		}
	}
	Outcome { done, failed, cancelled: progress.is_cancelled() }
}

fn run_shell_operation(
	operation: &Operation,
	owner: HWND,
	sink: &IFileOperationProgressSink,
	failed: &mut Vec<Failure>,
) -> WinResult<()> {
	// SAFETY: plain object creation.
	let file_operation: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) }?;
	let quiet = FOF_SILENT | FOF_NOERRORUI | FOF_NOCONFIRMMKDIR;
	let collision = |c: &Collision| match c {
		Collision::Replace => FOF_NOCONFIRMATION,
		Collision::KeepBoth => FOF_RENAMEONCOLLISION | FOF_NOCONFIRMATION,
	};
	let flags: FILEOPERATION_FLAGS = match operation {
		Operation::Copy(_, c) | Operation::Move(_, c) => quiet | collision(c),
		// Explorer warns before deleting an item too big for the Recycle Bin, even with confirmations off.
		Operation::Recycle(_) => {
			quiet | FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING
		}
		Operation::Delete(_) => quiet | FOF_NOCONFIRMATION,
		Operation::Restore(_) | Operation::Rename { .. } => return Ok(()),
	};
	// SAFETY: plain calls on the object made above, with valid arguments.
	unsafe {
		file_operation.SetOwnerWindow(owner)?;
		file_operation.SetOperationFlags(flags)?;
	}
	let mut queued = 0;
	match operation {
		Operation::Copy(items, _) | Operation::Move(items, _) => {
			let moving = matches!(operation, Operation::Move(..));
			for transfer in items {
				let queue = || -> WinResult<()> {
					let item = shell_item(&transfer.from)?;
					let folder = shell_item(&transfer.folder)?;
					let name = transfer.name.as_deref().map(wide);
					let name = name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()));
					// SAFETY: valid items; `name` is null or NUL-terminated and outlives the call.
					unsafe {
						if moving {
							file_operation.MoveItem(&item, &folder, name, None)
						} else {
							file_operation.CopyItem(&item, &folder, name, None)
						}
					}
				};
				match queue() {
					Ok(()) => queued += 1,
					Err(e) => failed.push(Failure { path: transfer.from.clone(), error: e.into() }),
				}
			}
		}
		Operation::Recycle(items) | Operation::Delete(items) => {
			for path in items {
				// SAFETY: a valid item.
				match shell_item(path).and_then(|item| unsafe { file_operation.DeleteItem(&item, None) }) {
					Ok(()) => queued += 1,
					Err(e) => failed.push(Failure { path: path.clone(), error: e.into() }),
				}
			}
		}
		Operation::Restore(_) | Operation::Rename { .. } => {}
	}
	if queued == 0 {
		return Ok(());
	}
	// SAFETY: `sink` lives through the operation; the cookie is given back below.
	let cookie = unsafe { file_operation.Advise(sink) }?;
	// SAFETY: plain call; it blocks until the work is done.
	let performed = unsafe { file_operation.PerformOperations() };
	// SAFETY: the cookie from Advise.
	let _ = unsafe { file_operation.Unadvise(cookie) };
	performed
}

/// Apart so the lints can be allowed for what the `implement` macro generates.
#[expect(clippy::inline_always, reason = "generated by the implement macro")]
mod sink {
	use super::{
		Arc, Done, ERROR_CANCELLED, Failure, HRESULT, IFileOperationProgressSink, IFileOperationProgressSink_Impl,
		IShellItem, Mutex, MutexGuard, PCWSTR, PoisonError, Progress, Ref, WinError, WinResult, implement, is_cancel,
		item_path, key,
	};

	#[implement(IFileOperationProgressSink)]
	pub(super) struct Sink {
		/// The items the operation was given, as [`key`]s: only what becomes of them is recorded, not of what's inside.
		pub(super) tops: Vec<String>,
		pub(super) progress: Arc<Progress>,
		pub(super) done: Mutex<Vec<Done>>,
		pub(super) failed: Mutex<Vec<Failure>>,
	}

	pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
		mutex.lock().unwrap_or_else(PoisonError::into_inner)
	}

	impl Sink {
		/// Stops the operation when the user has cancelled it.
		fn go_on(&self) -> WinResult<()> {
			if self.progress.is_cancelled() { Err(ERROR_CANCELLED.to_hresult().into()) } else { Ok(()) }
		}

		fn post(&self, item: Ref<IShellItem>, result: HRESULT, created: Ref<IShellItem>) {
			let Some(from) = item.as_ref().and_then(item_path) else { return };
			if result.is_err() {
				if !is_cancel(result) {
					lock(&self.failed).push(Failure { path: from, error: WinError::from(result).into() });
				}
			} else if self.tops.contains(&key(&from)) {
				// Success codes come in many kinds (handled whole, skipped...): what counts is the item made. Items
				// deleted outright have none, and are found missing afterwards instead.
				if let Some(to) = created.as_ref().and_then(item_path) {
					lock(&self.done).push(Done { from, to: Some(to) });
				}
			}
		}
	}

	impl IFileOperationProgressSink_Impl for Sink_Impl {
		fn StartOperations(&self) -> WinResult<()> {
			Ok(())
		}

		fn FinishOperations(&self, _result: HRESULT) -> WinResult<()> {
			Ok(())
		}

		fn PreRenameItem(&self, _flags: u32, _item: Ref<IShellItem>, _name: &PCWSTR) -> WinResult<()> {
			self.go_on()
		}

		fn PostRenameItem(
			&self,
			_flags: u32,
			_item: Ref<IShellItem>,
			_name: &PCWSTR,
			_result: HRESULT,
			_created: Ref<IShellItem>,
		) -> WinResult<()> {
			Ok(())
		}

		fn PreMoveItem(
			&self,
			_flags: u32,
			_item: Ref<IShellItem>,
			_folder: Ref<IShellItem>,
			_name: &PCWSTR,
		) -> WinResult<()> {
			self.go_on()
		}

		fn PostMoveItem(
			&self,
			_flags: u32,
			item: Ref<IShellItem>,
			_folder: Ref<IShellItem>,
			_name: &PCWSTR,
			result: HRESULT,
			created: Ref<IShellItem>,
		) -> WinResult<()> {
			self.post(item, result, created);
			Ok(())
		}

		fn PreCopyItem(
			&self,
			_flags: u32,
			_item: Ref<IShellItem>,
			_folder: Ref<IShellItem>,
			_name: &PCWSTR,
		) -> WinResult<()> {
			self.go_on()
		}

		fn PostCopyItem(
			&self,
			_flags: u32,
			item: Ref<IShellItem>,
			_folder: Ref<IShellItem>,
			_name: &PCWSTR,
			result: HRESULT,
			created: Ref<IShellItem>,
		) -> WinResult<()> {
			self.post(item, result, created);
			Ok(())
		}

		fn PreDeleteItem(&self, _flags: u32, _item: Ref<IShellItem>) -> WinResult<()> {
			self.go_on()
		}

		fn PostDeleteItem(
			&self,
			_flags: u32,
			item: Ref<IShellItem>,
			result: HRESULT,
			created: Ref<IShellItem>,
		) -> WinResult<()> {
			self.post(item, result, created);
			Ok(())
		}

		fn PreNewItem(&self, _flags: u32, _folder: Ref<IShellItem>, _name: &PCWSTR) -> WinResult<()> {
			self.go_on()
		}

		fn PostNewItem(
			&self,
			_flags: u32,
			_folder: Ref<IShellItem>,
			_name: &PCWSTR,
			_template: &PCWSTR,
			_attributes: u32,
			_result: HRESULT,
			_created: Ref<IShellItem>,
		) -> WinResult<()> {
			Ok(())
		}

		fn UpdateProgress(&self, total: u32, so_far: u32) -> WinResult<()> {
			self.progress.set(u64::from(so_far), u64::from(total));
			self.go_on()
		}

		fn ResetTimer(&self) -> WinResult<()> {
			Ok(())
		}

		fn PauseTimer(&self) -> WinResult<()> {
			Ok(())
		}

		fn ResumeTimer(&self) -> WinResult<()> {
			Ok(())
		}
	}
}

fn is_cancel(code: HRESULT) -> bool {
	code == ERROR_CANCELLED.to_hresult() || code == E_ABORT || code == COPYENGINE_E_USER_CANCELLED
}

/// A path to compare as Windows does, ignoring case.
fn key(path: &Path) -> String {
	path.to_string_lossy().to_lowercase()
}

fn shell_item(path: &Path) -> WinResult<IShellItem> {
	let name = wide(&path.to_string_lossy());
	// SAFETY: `name` is NUL-terminated; no bind context.
	unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }
}

fn item_path(item: &IShellItem) -> Option<PathBuf> {
	// SAFETY: the name is allocated by the call and freed here once copied.
	unsafe {
		let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
		let path = name.to_string().ok().map(PathBuf::from);
		CoTaskMemFree(Some(name.0.cast_const().cast()));
		path
	}
}

fn wide(s: &str) -> Vec<u16> {
	s.encode_utf16().chain([0]).collect()
}

/// Pasting items into a folder, sorted by what happens to each, before anything is asked or done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PastePlan {
	/// Nothing of the same name there: they just go.
	pub clear: Vec<Transfer>,
	/// Copied into the folder they're already in: they get new names, as Explorer's "- Copy".
	pub duplicates: Vec<Transfer>,
	/// An item of the same name is there already: replace it, keep both, or skip.
	pub conflicts: Vec<Transfer>,
	/// Moved into the folder they're already in, so nothing happens to them.
	pub in_place: usize,
}

/// What the user chose to do with [`PastePlan::conflicts`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
	Replace,
	KeepBoth,
	Skip,
}

/// Sorts `items` copied or cut to the clipboard by what pasting them into `folder` does to each.
pub fn plan_paste(items: &[PathBuf], folder: &Path, effect: Effect) -> PastePlan {
	let mut plan = PastePlan::default();
	for item in items {
		let transfer = Transfer::into_folder(item, folder);
		let here = item.parent().is_some_and(|parent| key(parent) == key(folder));
		if here {
			match effect {
				Effect::Copy => plan.duplicates.push(transfer),
				Effect::Cut => plan.in_place += 1,
			}
		} else if item.file_name().is_some_and(|name| folder.join(name).symlink_metadata().is_ok()) {
			plan.conflicts.push(transfer);
		} else {
			plan.clear.push(transfer);
		}
	}
	plan
}

impl PastePlan {
	/// The operations that carry out the paste, with each conflict dealt with as `choices` says: one choice per
	/// item of [`PastePlan::conflicts`], in order.
	pub fn operations(&self, effect: Effect, choices: &[ConflictChoice]) -> Vec<Operation> {
		debug_assert_eq!(choices.len(), self.conflicts.len());
		let mut replace = self.clear.clone();
		let mut keep_both = self.duplicates.clone();
		for (transfer, choice) in self.conflicts.iter().zip(choices) {
			match choice {
				ConflictChoice::Replace => replace.push(transfer.clone()),
				ConflictChoice::KeepBoth => keep_both.push(transfer.clone()),
				ConflictChoice::Skip => {}
			}
		}
		let make = |items: Vec<Transfer>, collision| match effect {
			Effect::Copy => Operation::Copy(items, collision),
			Effect::Cut => Operation::Move(items, collision),
		};
		[make(replace, Collision::Replace), make(keep_both, Collision::KeepBoth)]
			.into_iter()
			.filter(|op| !op.is_empty())
			.collect()
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn progress() -> Arc<Progress> {
		Arc::new(Progress::default())
	}

	#[test]
	fn the_bin_record_is_beside_the_item() {
		let bin = Path::new("C:\\$Recycle.Bin\\S-1\\$RAB12CD.txt");
		assert_eq!(info_file(bin), Some(PathBuf::from("C:\\$Recycle.Bin\\S-1\\$IAB12CD.txt")));
		assert_eq!(info_file(Path::new("C:\\other.txt")), None);
	}

	#[test]
	fn pastes_are_planned() {
		let dir = tempfile::tempdir().unwrap();
		let (here, there) = (dir.path().join("here"), dir.path().join("there"));
		fs::create_dir_all(&here).unwrap();
		fs::create_dir_all(&there).unwrap();
		for name in ["a.txt", "b.txt", "c.txt"] {
			fs::write(here.join(name), name).unwrap();
		}
		fs::write(there.join("b.txt"), "old").unwrap();
		fs::write(there.join("c.txt"), "old").unwrap();
		let items = [here.join("a.txt"), here.join("b.txt"), here.join("c.txt")];
		let plan = plan_paste(&items, &there, Effect::Copy);
		let [a, b, c] = items.each_ref().map(|item| Transfer::into_folder(item, &there));
		assert_eq!(plan.clear, vec![a.clone()]);
		assert_eq!(plan.conflicts, [b.clone(), c.clone()]);
		assert_eq!(
			plan.operations(Effect::Cut, &[ConflictChoice::Skip; 2]),
			[Operation::Move(plan.clear.clone(), Collision::Replace)]
		);
		assert_eq!(plan.operations(Effect::Copy, &[ConflictChoice::KeepBoth; 2]).len(), 2);
		assert_eq!(
			plan.operations(Effect::Copy, &[ConflictChoice::KeepBoth, ConflictChoice::Replace]),
			[Operation::Copy(vec![a, c], Collision::Replace), Operation::Copy(vec![b], Collision::KeepBoth)]
		);
		let same = plan_paste(&items, &here, Effect::Copy);
		assert_eq!(same.duplicates.len(), 3);
		assert_eq!(plan_paste(&items, &here, Effect::Cut).in_place, 3);
	}

	#[test]
	fn items_are_copied_moved_and_deleted() {
		let dir = tempfile::tempdir().unwrap();
		let (from, to) = (dir.path().join("from"), dir.path().join("to"));
		fs::create_dir_all(from.join("sub")).unwrap();
		fs::create_dir_all(&to).unwrap();
		fs::write(from.join("a.txt"), "a").unwrap();
		fs::write(from.join("sub").join("b.txt"), "b").unwrap();
		fs::write(to.join("a.txt"), "old").unwrap();
		let owner = HWND::default();

		let copy = Operation::Copy(vec![Transfer::into_folder(&from.join("a.txt"), &to)], Collision::KeepBoth);
		let outcome = perform(&copy, owner, &progress());
		assert!(outcome.failed.is_empty(), "{:?}", outcome.failed);
		let copied = outcome.done[0].to.clone().unwrap();
		assert_ne!(copied, to.join("a.txt"));
		assert_eq!(fs::read_to_string(&copied).unwrap(), "a");
		assert_eq!(fs::read_to_string(to.join("a.txt")).unwrap(), "old");

		// Only the folder moved is recorded, not what's inside it.
		let moving = Operation::Move(vec![Transfer::into_folder(&from.join("sub"), &to)], Collision::Replace);
		let outcome = perform(&moving, owner, &progress());
		assert_eq!(outcome.done, [Done { from: from.join("sub"), to: Some(to.join("sub")) }]);
		assert!(to.join("sub").join("b.txt").is_file());

		let delete = Operation::Delete(vec![to.join("sub"), copied.clone()]);
		let outcome = perform(&delete, owner, &progress());
		assert_eq!(outcome.done.len(), 2);
		assert!(!copied.exists() && !to.join("sub").exists());

		let missing = Operation::Delete(vec![to.join("missing")]);
		assert_eq!(perform(&missing, owner, &progress()).failed.len(), 1);
	}

	#[test]
	fn a_cancelled_operation_stops() {
		let dir = tempfile::tempdir().unwrap();
		fs::write(dir.path().join("a.txt"), "a").unwrap();
		let cancelled = progress();
		cancelled.cancel();
		let op = Operation::Delete(vec![dir.path().join("a.txt")]);
		let outcome = perform(&op, HWND::default(), &cancelled);
		assert!(outcome.cancelled && outcome.done.is_empty() && outcome.failed.is_empty(), "{outcome:?}");
		assert!(dir.path().join("a.txt").exists());
	}
}
