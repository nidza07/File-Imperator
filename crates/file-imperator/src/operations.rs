//! The Edit menu's file commands: the clipboard, delete, and running file operations. Operations run one at a time,
//! in order, on a worker thread; one that takes a while gets a progress window. Each is recorded for Undo, then
//! announced, or reported in an error message when items failed.

use std::{
	cell::RefCell,
	path::{Path, PathBuf},
	ptr,
	rc::Rc,
	sync::Arc,
	thread,
	time::Duration,
};

use fi_core::{
	clipboard::{self, Effect},
	fileop::{self, ConflictChoice, Operation, Outcome, Progress},
	undo::{self, Direction},
	view,
};
use patois::{nt, t};
use windows::Win32::Foundation::HWND;
use wx_utils::{
	progress::run_with_progress,
	tasks::{Queue, sleep, spawn_local},
};
use wxdragon::prelude::*;

use crate::{
	app::AppState,
	dialogs,
	main_window::not_in_drive_list,
	view_pane::{ViewPane, error_text},
};

/// How long an operation runs before its progress window opens. Shorter ones never show it, so focus stays put.
const PROGRESS_AFTER: Duration = Duration::from_secs(1);
/// How many failed items an error message lists.
const FAILURES_SHOWN: usize = 20;

thread_local! {
	/// File operations run one at a time, in order, so Undo always finds the last one finished.
	static QUEUE: Queue = Queue::new();
}

/// What the Edit menu's commands need.
#[derive(Clone)]
pub struct Commands {
	pub frame: Frame,
	pub state: Rc<RefCell<AppState>>,
}

impl Commands {
	fn owner(&self) -> HWND {
		HWND(self.frame.get_handle())
	}

	/// Copy (Ctrl+C) and Cut (Ctrl+X): the selected items onto the clipboard, as Explorer puts them.
	#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
	pub fn to_clipboard(&self, pane: &ViewPane, effect: Effect) {
		let Some(paths) = selected_in_folder(pane) else { return };
		if let Err(e) = clipboard::set_files(&paths, effect, self.owner()) {
			tracing::info!(error = %e, "couldn't put files on the clipboard");
			// TRANSLATORS: Announced when items can't be put on the clipboard; {error} is the reason
			pane.announce(&t("Couldn't use the clipboard: {error}").replace("{error}", &error_text(&e)));
			return;
		}
		let count = paths.len();
		let message = match effect {
			// TRANSLATORS: Announced after Copy; {count} is how many items
			Effect::Copy => nt("{count} item copied", "{count} items copied", count_u64(count)),
			// TRANSLATORS: Announced after Cut; {count} is how many items. They move when pasted.
			Effect::Cut => nt("{count} item cut", "{count} items cut", count_u64(count)),
		};
		pane.announce(&message.replace("{count}", &count.to_string()));
	}

	/// Copy path (Ctrl+Shift+C): the selected items' full paths, one per line, or the focused item's.
	pub fn copy_path(&self, pane: &ViewPane) {
		let paths = pane.selected_or_focused_paths();
		if paths.is_empty() {
			pane.announce(&nothing_selected());
			return;
		}
		let text = clipboard::paths_text(&paths.iter().map(PathBuf::as_path).collect::<Vec<_>>());
		if let Err(e) = clipboard::set_text(&text, self.owner()) {
			tracing::info!(error = %e, "couldn't put paths on the clipboard");
			pane.announce(&t("Couldn't use the clipboard: {error}").replace("{error}", &error_text(&e)));
			return;
		}
		let message = match paths.as_slice() {
			[path] => path.display().to_string(),
			// TRANSLATORS: Announced after Copy path with several items selected; {count} is how many paths
			_ => nt("{count} path copied", "{count} paths copied", count_u64(paths.len()))
				.replace("{count}", &paths.len().to_string()),
		};
		pane.announce(&message);
	}

	/// Paste (Ctrl+V): the clipboard's files into the view's folder, copied or moved as they were put there. Items
	/// whose names are taken are replaced, kept under new names, or skipped, as the user says (for all of them or
	/// for each) when confirmations are on, and replaced when they're off.
	pub fn paste(&self, pane: &Rc<ViewPane>) {
		let Some(folder) = pane.folder() else {
			pane.announce(&not_in_drive_list());
			return;
		};
		let files = match clipboard::files(self.owner()) {
			Ok(Some(files)) if !files.paths.is_empty() => files,
			Ok(_) => {
				// TRANSLATORS: Announced when Paste is used and the clipboard holds no files or folders
				pane.announce(&t("There are no files on the clipboard"));
				return;
			}
			Err(e) => {
				tracing::info!(error = %e, "couldn't read the clipboard");
				pane.announce(&t("Couldn't use the clipboard: {error}").replace("{error}", &error_text(&e)));
				return;
			}
		};
		let plan = fileop::plan_paste(&files.paths, &folder, files.effect);
		let conflicts: Vec<&Path> = plan.conflicts.iter().map(|t| t.from.as_path()).collect();
		let choices = if conflicts.is_empty() || !self.state.borrow().config.confirmations {
			vec![ConflictChoice::Replace; conflicts.len()]
		} else {
			let choices = self.ask_conflicts(&conflicts, &folder);
			pane.focus();
			let Some(choices) = choices else { return };
			choices
		};
		let operations = plan.operations(files.effect, &choices);
		if operations.is_empty() {
			let message = if plan.in_place > 0 {
				// TRANSLATORS: Announced when cut items are pasted into the folder they're already in
				t("The items are already in this folder")
			} else {
				// TRANSLATORS: Announced when every item to paste was skipped
				t("Nothing was pasted")
			};
			pane.announce(&message);
			return;
		}
		let (commands, sequence, cut) = (self.clone(), files.sequence, files.effect == Effect::Cut);
		self.run(pane, Direction::Do, operations, move |results| {
			// Explorer empties the clipboard once cut items are moved, so they aren't pasted twice.
			if cut && results.iter().any(|(_, outcome)| !outcome.done.is_empty()) {
				let _ = clipboard::clear_if_unchanged(sequence, commands.owner());
			}
		});
	}

	/// Asks what to do with the pasted `items` whose names are taken in `folder`: one question for all of them, which
	/// can also lead to one question for each, where "Apply to all" answers for the rest too. One choice per item, in
	/// order; `None` when cancelled.
	#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
	fn ask_conflicts(&self, items: &[&Path], folder: &Path) -> Option<Vec<ConflictChoice>> {
		let message = conflict_message(items, folder);
		let checkbox =
			if items.len() > 1 { dialogs::ConflictCheckbox::Separately } else { dialogs::ConflictCheckbox::None };
		match dialogs::ask_conflict(&self.frame, &message, checkbox)? {
			dialogs::ConflictAnswer::Choice(choice) | dialogs::ConflictAnswer::ToAll(choice) => {
				Some(vec![choice; items.len()])
			}
			dialogs::ConflictAnswer::Separately => {
				let mut choices = Vec::with_capacity(items.len());
				for (number, item) in items.iter().enumerate() {
					// TRANSLATORS: Asked about each pasted item whose name is taken, one at a time; {question} is "a.txt is already in Documents.", {number} which item this is, {count} how many there are
					let message = t("{question} ({number} of {count})")
						.replace("{question}", &conflict_message(&[item], folder))
						.replace("{number}", &(number + 1).to_string())
						.replace("{count}", &items.len().to_string());
					let checkbox = if number + 1 < items.len() {
						dialogs::ConflictCheckbox::ApplyToAll
					} else {
						dialogs::ConflictCheckbox::None
					};
					match dialogs::ask_conflict(&self.frame, &message, checkbox)? {
						dialogs::ConflictAnswer::Choice(choice) => choices.push(choice),
						dialogs::ConflictAnswer::ToAll(choice) => {
							choices.resize(items.len(), choice);
							break;
						}
						dialogs::ConflictAnswer::Separately => unreachable!("not offered for one item"),
					}
				}
				Some(choices)
			}
		}
	}

	/// Delete (to the Recycle Bin), or Delete permanently (Shift+Delete), which asks first when confirmations are on.
	pub fn delete(&self, pane: &Rc<ViewPane>, permanently: bool) {
		let Some(paths) = selected_in_folder(pane) else { return };
		if permanently && self.state.borrow().config.confirmations {
			let question = match paths.as_slice() {
				// TRANSLATORS: Asked before deleting one item for good; {name} is its name
				[path] => {
					t("Permanently delete {name}? It can't be undone.").replace("{name}", &view::folder_name(path))
				}
				// TRANSLATORS: Asked before deleting several items for good; {count} is how many
				_ => nt(
					"Permanently delete {count} item? It can't be undone.",
					"Permanently delete {count} items? They can't be undone.",
					count_u64(paths.len()),
				)
				.replace("{count}", &paths.len().to_string()),
			};
			// TRANSLATORS: Title of the question asked before deleting items for good
			let confirmed = wx_utils::confirm(&self.frame, question, &t("Delete permanently"));
			pane.focus();
			if !confirmed {
				return;
			}
		}
		let operation = if permanently { Operation::Delete(paths) } else { Operation::Recycle(paths) };
		self.run(pane, Direction::Do, vec![operation], |_| {});
	}

	/// Undo (Ctrl+Z) or Redo (Ctrl+Y).
	pub fn undo(&self, pane: &Rc<ViewPane>, direction: Direction) {
		let step = self.state.borrow_mut().history.take(direction);
		let Some(step) = step else {
			pane.announce(&if direction == Direction::Undo {
				// TRANSLATORS: Announced when Undo is used with nothing to undo
				t("Nothing to undo")
			} else {
				// TRANSLATORS: Announced when Redo is used with nothing to redo
				t("Nothing to redo")
			});
			return;
		};
		self.run(pane, direction, step, |_| {});
	}

	/// Runs `operations` on the worker thread, behind a progress window if they take a while; then records what
	/// undoes them, calls `then`, focuses the items they made in `pane`, and says what happened.
	fn run(
		&self,
		pane: &Rc<ViewPane>,
		direction: Direction,
		operations: Vec<Operation>,
		then: impl FnOnce(&[(Operation, Outcome)]) + 'static,
	) {
		pane.cancel_details();
		let (title, message) = describe(&operations);
		let progress = Arc::new(Progress::default());
		let owner = self.owner().0.expose_provenance();
		let work = {
			let progress = Arc::clone(&progress);
			QUEUE.with(|queue| {
				queue.run(move || {
					let _finish = FinishOnDrop(Arc::clone(&progress));
					let owner = HWND(ptr::with_exposed_provenance_mut(owner));
					operations
						.into_iter()
						.map(|operation| {
							let outcome = if progress.is_cancelled() {
								Outcome { cancelled: true, ..Outcome::default() }
							} else {
								fileop::perform(&operation, owner, &progress)
							};
							(operation, outcome)
						})
						.collect::<Vec<_>>()
				})
			})
		};
		let ending = Rc::new(RefCell::new(Ending { results: None, window_open: false, then: None }));
		let (commands, pane) = (self.clone(), Rc::clone(pane));
		ending.borrow_mut().then = Some(Box::new(move |results: Vec<(Operation, Outcome)>| {
			let reverse = undo::inverse_all(&results);
			commands.state.borrow_mut().history.record(direction, reverse);
			then(&results);
			commands.report(&pane, direction, &results);
		}));
		// The progress window, once the work has gone on for a while.
		let window = {
			let (ending, progress, frame) = (Rc::clone(&ending), Arc::clone(&progress), self.frame);
			spawn_local(async move {
				sleep(PROGRESS_AFTER).await;
				if progress.is_finished() {
					return;
				}
				ending.borrow_mut().window_open = true;
				run_with_progress(
					&frame,
					&title,
					&message,
					move |window| {
						while !progress.is_finished() {
							if window.is_cancelled() {
								progress.cancel();
							}
							let (done, total) = progress.get();
							window.set(done, (total > 0).then_some(total));
							thread::sleep(Duration::from_millis(100));
						}
					},
					move |(), _| {
						ending.borrow_mut().window_open = false;
						Ending::try_end(&ending);
					},
				);
			})
		};
		spawn_local(async move {
			let results = work.await;
			// Stops the wait before the window opens; a window already open closes once it sees the work finished.
			drop(window);
			ending.borrow_mut().results = Some(results);
			Ending::try_end(&ending);
		})
		.detach();
	}

	/// After operations: focuses the items they made in `pane`'s folder, and says what happened, or shows an error
	/// message when items failed.
	fn report(&self, pane: &Rc<ViewPane>, direction: Direction, results: &[(Operation, Outcome)]) {
		let folder = pane.folder();
		let made: Vec<String> = results
			.iter()
			.filter(|(operation, _)| !matches!(operation, Operation::Recycle(_) | Operation::Delete(_)))
			.flat_map(|(_, outcome)| outcome.done.iter().filter_map(|d| d.to.as_deref()))
			.filter(|path| path.parent().zip(folder.as_deref()).is_some_and(|(a, b)| same_path(a, b)))
			.filter_map(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
			.collect();
		pane.reload_then_select(made);
		let mut summary = summary(results);
		if summary.is_empty() {
			// TRANSLATORS: Announced when an operation ended with nothing done, such as an Undo of items since removed
			summary = t("Nothing was done");
		}
		let summary = match direction {
			Direction::Do => summary,
			// TRANSLATORS: Announced after Undo; {result} says what was done to undo, such as "Moved 2 items to Documents"
			Direction::Undo => t("Undo: {result}").replace("{result}", &summary),
			// TRANSLATORS: Announced after Redo; {result} says what was done again
			Direction::Redo => t("Redo: {result}").replace("{result}", &summary),
		};
		let failures: Vec<_> = results.iter().flat_map(|(_, outcome)| &outcome.failed).collect();
		if failures.is_empty() {
			pane.announce(&summary);
			return;
		}
		let mut lines = vec![
			summary,
			// TRANSLATORS: Heading of the list of items an operation failed on; {count} is how many
			nt("{count} item failed:", "{count} items failed:", count_u64(failures.len()))
				.replace("{count}", &failures.len().to_string()),
		];
		lines.extend(
			failures.iter().take(FAILURES_SHOWN).map(|f| format!("{}: {}", f.path.display(), error_text(&f.error))),
		);
		if failures.len() > FAILURES_SHOWN {
			let more = failures.len() - FAILURES_SHOWN;
			// TRANSLATORS: Ends a list of failed items cut short; {count} is how many more there are
			lines.push(
				nt("and {count} more", "and {count} more", count_u64(more)).replace("{count}", &more.to_string()),
			);
		}
		// TRANSLATORS: Title of the message listing items an operation failed on
		wx_utils::show_error(&self.frame, lines.join("\n"), &t("Some items failed"));
		pane.focus();
	}
}

type Then = Box<dyn FnOnce(Vec<(Operation, Outcome)>)>;

/// Hands the results on once both the work and its progress window, if one opened, are done, in whichever order
/// they end.
struct Ending {
	results: Option<Vec<(Operation, Outcome)>>,
	window_open: bool,
	then: Option<Then>,
}

impl Ending {
	fn try_end(ending: &Rc<RefCell<Self>>) {
		let ready = {
			let mut ending = ending.borrow_mut();
			if ending.window_open { None } else { ending.results.take().zip(ending.then.take()) }
		};
		if let Some((results, then)) = ready {
			then(results);
		}
	}
}

/// Marks the work finished however it ends, so the progress window closes even after a panic.
struct FinishOnDrop(Arc<Progress>);

impl Drop for FinishOnDrop {
	fn drop(&mut self) {
		self.0.finish();
	}
}

/// The selected items, for commands that act on items in a folder; `None`, after saying why, in the drive list
/// or with nothing selected.
fn selected_in_folder(pane: &ViewPane) -> Option<Vec<PathBuf>> {
	if pane.folder().is_none() {
		pane.announce(&not_in_drive_list());
		return None;
	}
	let paths = pane.selected_paths();
	if paths.is_empty() {
		pane.announce(&nothing_selected());
		return None;
	}
	Some(paths)
}

fn nothing_selected() -> String {
	// TRANSLATORS: Announced when a command that acts on the selected items is used with none selected
	t("Nothing selected")
}

/// "a.txt is already in Documents." or "3 items are already in Documents: a.txt, b.txt, c.txt."
#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
fn conflict_message(items: &[&Path], folder: &Path) -> String {
	const NAMED: usize = 5;
	let folder = view::folder_name(folder);
	let mut names: Vec<String> = items.iter().take(NAMED).map(|p| view::folder_name(p)).collect();
	if items.len() > NAMED {
		names.push("â€¦".to_string());
	}
	match items {
		// TRANSLATORS: Asked when a pasted item's name is taken; {name} is the item, {folder} where it's pasted
		[item] => {
			t("{name} is already in {folder}.").replace("{name}", &view::folder_name(item)).replace("{folder}", &folder)
		}
		// TRANSLATORS: Asked when pasted items' names are taken; {count} is how many, {folder} where they're pasted, {names} the first few
		_ => nt(
			"{count} item is already in {folder}: {names}.",
			"{count} items are already in {folder}: {names}.",
			count_u64(items.len()),
		)
		.replace("{count}", &items.len().to_string())
		.replace("{folder}", &folder)
		.replace("{names}", &names.join(", ")),
	}
}

/// The progress window's title and message for `operations`.
#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
fn describe(operations: &[Operation]) -> (String, String) {
	let count = operations.iter().map(Operation::len).sum::<usize>();
	let n = count_u64(count);
	let fill = |text: String, folder: Option<&Path>| {
		text.replace("{count}", &count.to_string())
			.replace("{folder}", &folder.map(view::folder_name).unwrap_or_default())
	};
	match operations.first() {
		Some(Operation::Copy(items, _)) => (
			// TRANSLATORS: Title of the progress window while copying
			t("Copying"),
			// TRANSLATORS: Progress message; {count} is how many items, {folder} where they go
			fill(
				nt("Copying {count} item to {folder}", "Copying {count} items to {folder}", n),
				items.first().map(|i| i.folder.as_path()),
			),
		),
		Some(Operation::Move(items, _)) => (
			// TRANSLATORS: Title of the progress window while moving
			t("Moving"),
			// TRANSLATORS: Progress message; {count} is how many items, {folder} where they go
			fill(
				nt("Moving {count} item to {folder}", "Moving {count} items to {folder}", n),
				items.first().map(|i| i.folder.as_path()),
			),
		),
		Some(Operation::Recycle(_)) => (
			// TRANSLATORS: Title of the progress window while deleting
			t("Deleting"),
			// TRANSLATORS: Progress message; {count} is how many items
			fill(nt("Sending {count} item to the Recycle Bin", "Sending {count} items to the Recycle Bin", n), None),
		),
		Some(Operation::Delete(_)) => (
			t("Deleting"),
			// TRANSLATORS: Progress message; {count} is how many items
			fill(nt("Permanently deleting {count} item", "Permanently deleting {count} items", n), None),
		),
		Some(Operation::Restore(_)) => (
			// TRANSLATORS: Title of the progress window while restoring items from the Recycle Bin
			t("Restoring"),
			// TRANSLATORS: Progress message; {count} is how many items
			fill(
				nt("Restoring {count} item from the Recycle Bin", "Restoring {count} items from the Recycle Bin", n),
				None,
			),
		),
		Some(Operation::Rename { from, .. }) => (
			// TRANSLATORS: Title of the progress window while renaming
			t("Renaming"),
			// TRANSLATORS: Progress message; {name} is the item's name
			t("Renaming {name}").replace("{name}", &view::folder_name(from)),
		),
		None => (String::new(), String::new()),
	}
}

/// What was done, such as "Copied 3 items to Documents.", counting items, with operations of one kind into one
/// folder taken together.
#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
fn summary(results: &[(Operation, Outcome)]) -> String {
	// Kind, folder, count.
	let mut parts: Vec<(u8, Option<PathBuf>, usize)> = Vec::new();
	let mut renamed = Vec::new();
	for (operation, outcome) in results {
		let count = outcome.done.len();
		let (kind, folder) = match operation {
			Operation::Copy(items, _) => (0, items.first().map(|i| i.folder.clone())),
			Operation::Move(items, _) => (1, items.first().map(|i| i.folder.clone())),
			Operation::Recycle(_) => (2, None),
			Operation::Delete(_) => (3, None),
			Operation::Restore(_) => (4, None),
			Operation::Rename { .. } => {
				renamed.extend(outcome.done.iter().filter_map(|d| Some((d.from.clone(), d.to.clone()?))));
				continue;
			}
		};
		if count == 0 {
			continue;
		}
		match parts.iter_mut().find(|(k, f, _)| *k == kind && *f == folder) {
			Some(part) => part.2 += count,
			None => parts.push((kind, folder, count)),
		}
	}
	let mut sentences: Vec<String> = parts
		.into_iter()
		.map(|(kind, folder, count)| {
			let n = count_u64(count);
			let text = match kind {
				// TRANSLATORS: Announced after copying; {count} is how many items, {folder} where to
				0 => nt("Copied {count} item to {folder}.", "Copied {count} items to {folder}.", n),
				// TRANSLATORS: Announced after moving; {count} is how many items, {folder} where to
				1 => nt("Moved {count} item to {folder}.", "Moved {count} items to {folder}.", n),
				// TRANSLATORS: Announced after deleting to the Recycle Bin; {count} is how many items
				2 => nt("Sent {count} item to the Recycle Bin.", "Sent {count} items to the Recycle Bin.", n),
				// TRANSLATORS: Announced after deleting for good; {count} is how many items
				3 => nt("Permanently deleted {count} item.", "Permanently deleted {count} items.", n),
				// TRANSLATORS: Announced after restoring from the Recycle Bin; {count} is how many items
				_ => {
					nt("Restored {count} item from the Recycle Bin.", "Restored {count} items from the Recycle Bin.", n)
				}
			};
			text.replace("{count}", &count.to_string())
				.replace("{folder}", &folder.as_deref().map(view::folder_name).unwrap_or_default())
		})
		.collect();
	for (from, to) in renamed {
		// TRANSLATORS: Announced after a rename is undone or redone; {old} and {new} are the names
		sentences.push(
			t("Renamed {old} to {new}.")
				.replace("{old}", &view::folder_name(&from))
				.replace("{new}", &view::folder_name(&to)),
		);
	}
	if results.iter().any(|(_, outcome)| outcome.cancelled) {
		// TRANSLATORS: Added to what was done when the user cancelled an operation part way
		sentences.push(t("Cancelled."));
	}
	sentences.join(" ")
}

fn same_path(a: &Path, b: &Path) -> bool {
	a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn count_u64(count: usize) -> u64 {
	u64::try_from(count).unwrap_or(u64::MAX)
}
