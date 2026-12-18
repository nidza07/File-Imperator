//! Undo and Redo: each step is the operations that reverse something done, worked out from what actually became of
//! each item ([`inverse`]). Undoing a step runs them, and what that does in turn becomes the step Redo runs.

use std::path::{Path, PathBuf};

use crate::fileop::{Collision, Operation, Outcome, Recycled, Transfer};

/// How many steps Undo can go back.
pub const LIMIT: usize = 100;

/// Why operations are run: as a new command, or to undo or redo one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
	Do,
	Undo,
	Redo,
}

#[derive(Debug, Default)]
pub struct History {
	undo: Vec<Vec<Operation>>,
	redo: Vec<Vec<Operation>>,
}

impl History {
	/// The step Undo or Redo runs next, taken off its stack.
	pub fn take(&mut self, direction: Direction) -> Option<Vec<Operation>> {
		match direction {
			Direction::Undo => self.undo.pop(),
			Direction::Redo => self.redo.pop(),
			Direction::Do => None,
		}
	}

	/// Records `reverse`, which undoes what was just run in `direction`: a new command goes on the Undo stack and
	/// clears Redo; an undone one goes on the Redo stack, and a redone one back on the Undo stack.
	pub fn record(&mut self, direction: Direction, reverse: Vec<Operation>) {
		if direction == Direction::Do {
			self.redo.clear();
		}
		if reverse.is_empty() {
			return;
		}
		let stack = if direction == Direction::Undo { &mut self.redo } else { &mut self.undo };
		if stack.len() == LIMIT {
			stack.remove(0);
		}
		stack.push(reverse);
	}
}

/// What undoes a run of operations: each one's [`inverse`], last first.
pub fn inverse_all(results: &[(Operation, Outcome)]) -> Vec<Operation> {
	results.iter().rev().filter_map(|(operation, outcome)| inverse(operation, outcome)).collect()
}

/// What undoes `operation`, given what became of its items; `None` when nothing can be (a permanent delete, or
/// nothing was done).
pub fn inverse(operation: &Operation, outcome: &Outcome) -> Option<Operation> {
	let results = || outcome.done.iter().filter_map(|d| d.to.clone().map(|to| (d.from.clone(), to)));
	let reverse = match operation {
		// The copies go to the Recycle Bin, so Redo brings them back from there.
		Operation::Copy(..) | Operation::Restore(_) => Operation::Recycle(results().map(|(_, to)| to).collect()),
		Operation::Move(..) => Operation::Move(
			results()
				.filter_map(|(from, to)| {
					let folder = from.parent()?.to_path_buf();
					let name = from.file_name()?.to_string_lossy().into_owned();
					Some(Transfer { from: to, folder, name: Some(name) })
				})
				.collect(),
			// Something may have taken the old name since: never replace it.
			Collision::KeepBoth,
		),
		Operation::Recycle(_) => {
			Operation::Restore(results().map(|(original, bin)| Recycled { bin, original }).collect())
		}
		Operation::Delete(_) => return None,
		Operation::Rename { .. } => {
			let (from, to) = results().next()?;
			Operation::Rename { from: to, name: file_name(&from)? }
		}
	};
	(!reverse.is_empty()).then_some(reverse)
}

/// What undoes making the item at `path` (New file, New folder): sending it to the Recycle Bin.
pub fn undo_new(path: PathBuf) -> Vec<Operation> {
	vec![Operation::Recycle(vec![path])]
}

fn file_name(path: &Path) -> Option<String> {
	Some(path.file_name()?.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::fileop::Done;

	fn done(pairs: &[(&str, Option<&str>)]) -> Outcome {
		Outcome {
			done: pairs.iter().map(|(from, to)| Done { from: from.into(), to: to.map(PathBuf::from) }).collect(),
			..Outcome::default()
		}
	}

	#[test]
	fn operations_are_reversed() {
		let copy = Operation::Copy(
			vec![Transfer::into_folder(Path::new("C:\\a\\x.txt"), Path::new("C:\\b"))],
			Collision::Replace,
		);
		assert_eq!(
			inverse(&copy, &done(&[("C:\\a\\x.txt", Some("C:\\b\\x.txt"))])),
			Some(Operation::Recycle(vec!["C:\\b\\x.txt".into()]))
		);
		let moving = Operation::Move(Vec::new(), Collision::KeepBoth);
		assert_eq!(
			inverse(&moving, &done(&[("C:\\a\\x.txt", Some("C:\\b\\x (2).txt"))])),
			Some(Operation::Move(
				vec![Transfer { from: "C:\\b\\x (2).txt".into(), folder: "C:\\a".into(), name: Some("x.txt".into()) }],
				Collision::KeepBoth
			))
		);
		let recycle = Operation::Recycle(Vec::new());
		assert_eq!(
			inverse(&recycle, &done(&[("C:\\a\\x.txt", Some("C:\\$Recycle.Bin\\S\\$R1.txt")), ("C:\\a\\big", None)])),
			Some(Operation::Restore(vec![Recycled {
				bin: "C:\\$Recycle.Bin\\S\\$R1.txt".into(),
				original: "C:\\a\\x.txt".into()
			}]))
		);
		let rename = Operation::Rename { from: "C:\\a\\x.txt".into(), name: "y.txt".into() };
		assert_eq!(
			inverse(&rename, &done(&[("C:\\a\\x.txt", Some("C:\\a\\y.txt"))])),
			Some(Operation::Rename { from: "C:\\a\\y.txt".into(), name: "x.txt".into() })
		);
		assert_eq!(inverse(&Operation::Delete(Vec::new()), &done(&[("C:\\a", None)])), None);
		assert_eq!(inverse(&rename, &Outcome::default()), None);
	}

	#[test]
	fn undo_and_redo_stacks() {
		let step = |name: &str| vec![Operation::Recycle(vec![name.into()])];
		let mut history = History::default();
		history.record(Direction::Do, step("a"));
		history.record(Direction::Do, step("b"));
		assert_eq!(history.take(Direction::Undo), Some(step("b")));
		history.record(Direction::Undo, step("b again"));
		assert_eq!(history.take(Direction::Redo), Some(step("b again")));
		history.record(Direction::Redo, step("b"));
		history.record(Direction::Undo, step("redo me"));
		// A new command clears Redo.
		history.record(Direction::Do, Vec::new());
		assert_eq!(history.take(Direction::Redo), None);
		assert_eq!(history.take(Direction::Undo), Some(step("b")));
		assert_eq!(history.take(Direction::Undo), Some(step("a")));
		assert_eq!(history.take(Direction::Undo), None);
	}
}
