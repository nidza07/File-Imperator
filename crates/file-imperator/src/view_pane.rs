//! One view on screen: a one-column list of a folder's items or of the drives, kept in step with a [`View`].

use std::{
	cell::{Cell, RefCell},
	io,
	rc::Rc,
	sync::Arc,
	time::{Duration, Instant},
};

use fi_core::{
	config::ViewConfig,
	listing::{self, Edit, Entry, ListOptions},
	location::Location,
	view::{self, Move, View},
	watch::{Wait, Watcher},
};
use patois::t;
use wx_utils::tasks::{background_blocking, spawn_for};
use wxdragon::{event::window_events::KeyboardEvent, prelude::*};

/// While the user is typing a name to find an item, Space belongs to the name rather than toggling selection.
/// The list view drops what was typed after about this long.
const TYPE_TO_FIND: Duration = Duration::from_secs(1);

pub struct ViewPane {
	list: ListCtrl,
	model: RefCell<View>,
	options: ListOptions,
	live_region: StaticText,
	/// Bumped by every navigation, so a listing that arrives after the view has moved on is dropped.
	generation: Cell<u64>,
	/// Watches the current location; replaced on every navigation.
	watcher: RefCell<Option<Arc<Watcher>>>,
	/// When a key that types a character was last pressed in the list.
	last_typed: Cell<Option<Instant>>,
	/// Set while a Space typed to find an item is being handled, when it mustn't open the item.
	space_for_find: Cell<bool>,
}

impl ViewPane {
	/// Makes the list and starts listing the view's location.
	pub fn new(parent: Panel, view: View, options: ListOptions, live_region: StaticText) -> Rc<Self> {
		let list = ListCtrl::builder(&parent).with_style(ListCtrlStyle::Report | ListCtrlStyle::NoHeader).build();
		list.insert_column(0, "", ListColumnFormat::Left, -1);
		let pane = Rc::new(Self {
			list,
			model: RefCell::new(view),
			options,
			live_region,
			generation: Cell::new(0),
			watcher: RefCell::new(None),
			last_typed: Cell::new(None),
			space_for_find: Cell::new(false),
		});
		pane.update_name();
		let weak = Rc::downgrade(&pane);
		list.on_item_activated(move |event| {
			if let (Some(pane), Ok(index)) = (weak.upgrade(), usize::try_from(event.get_item_index()))
				&& !pane.space_for_find.get()
			{
				pane.activate(index);
			}
		});
		pane.restore();
		pane
	}

	pub fn list(&self) -> ListCtrl {
		self.list
	}

	/// Stretches the one column across the list; call after the list is resized.
	pub fn fit_column(&self) {
		self.list.set_column_width(0, self.list.get_client_size().width);
	}

	pub fn has_focus(&self) -> bool {
		self.list.has_focus()
	}

	pub fn focus(&self) {
		self.list.set_focus();
	}

	pub fn to_config(&self) -> ViewConfig {
		self.model.borrow().to_config()
	}

	/// Stops watching, so the watcher's thread ends.
	pub fn close(&self) {
		if let Some(watcher) = self.watcher.borrow_mut().take() {
			watcher.stop();
		}
	}

	/// Handles a key pressed while the list has focus, returning whether it was used.
	pub fn on_key(self: &Rc<Self>, key: &KeyboardEvent) -> bool {
		let Some(code) = key.get_key_code() else { return false };
		let (control, alt, shift) = (key.control_down(), key.alt_down(), key.shift_down());
		let plain = !control && !alt && !shift;
		match code {
			WXK_BACK if plain => self.go_back(),
			WXK_LEFT | WXK_NUMPAD_LEFT if alt && !control && !shift => self.go_back(),
			WXK_UP | WXK_NUMPAD_UP if alt && !control && !shift => self.go_home(),
			WXK_SPACE if plain && self.finding() => {
				// The list gets this Space for the name being typed, but wxWidgets also reports a plain Space as
				// activating the item, which would open it. Ignore that until this key has been handled.
				self.space_for_find.set(true);
				let pane = Rc::clone(self);
				spawn_for(&self.list, async move { pane.space_for_find.set(false) });
				return false;
			}
			WXK_SPACE if plain => self.toggle_selection(),
			_ => {
				let typed = key.get_unicode_key().is_some_and(|c| c >= i32::from(b' '));
				if typed && !control && !alt {
					self.last_typed.set(Some(Instant::now()));
				}
				return false;
			}
		}
		true
	}

	fn finding(&self) -> bool {
		let finding = self.last_typed.get().is_some_and(|at| at.elapsed() < TYPE_TO_FIND);
		if finding {
			self.last_typed.set(Some(Instant::now()));
		}
		finding
	}

	/// The list's accessible name: "Downloads, view 1", or "Drives, view 1".
	fn update_name(&self) {
		let model = self.model.borrow();
		// TRANSLATORS: Accessible name of a folder list; {folder} is the folder's name, {view} the view's, such as "Downloads, view 1"
		let name =
			t("{folder}, {view}").replace("{folder}", &location_name(model.current())).replace("{view}", &model.name);
		self.list.set_accessibility_label(&name);
	}

	fn announce(&self, message: &str) {
		live_region::announce_with_priority(self.live_region, message, live_region::Priority::Low);
	}

	fn activate(self: &Rc<Self>, index: usize) {
		let target = self.model.borrow().target(index);
		// Opening files is the primary action, which comes in phase 2.
		if let Some(location) = target {
			self.navigate(Move::Open, location, None);
		}
	}

	fn go_back(self: &Rc<Self>) {
		let visit = self.model.borrow().back_target().cloned();
		match visit {
			Some(visit) => self.navigate(Move::Back, visit.location, visit.focused),
			// TRANSLATORS: Announced when Back is pressed in a view that has no earlier folder to return to
			None => self.announce(&t("No previous folder")),
		}
	}

	fn go_home(self: &Rc<Self>) {
		let start = self.model.borrow().start.clone();
		self.navigate(Move::Home, start, None);
	}

	/// Lists `location` in the background, then shows it, focusing the item named `focus` or else the first.
	/// A folder that can't be listed leaves the view where it was, and says why.
	fn navigate(self: &Rc<Self>, how: Move, location: Location, focus: Option<String>) {
		let generation = self.generation.get() + 1;
		self.generation.set(generation);
		let pane = Rc::clone(self);
		let options = self.options;
		spawn_for(&self.list, async move {
			let listed = {
				let location = location.clone();
				background_blocking(move || listing::list(&location, options)).await
			};
			if pane.generation.get() != generation {
				return;
			}
			match listed {
				Ok(entries) => pane.arrive(how, location, entries, focus.as_deref()),
				Err(e) => {
					tracing::info!(%location, error = %e, "couldn't open a folder");
					if how == Move::Back {
						pane.model.borrow_mut().forget_back_target();
					}
					// TRANSLATORS: Announced when a folder can't be opened; {folder} is its name, {error} the reason, such as "Access is denied."
					let message = t("Couldn't open {folder}: {error}")
						.replace("{folder}", &location_name(&location))
						.replace("{error}", &error_text(&e));
					pane.announce(&message);
				}
			}
		});
	}

	/// The first listing: where the view was at the last exit, else its starting location, else the drive list.
	fn restore(self: &Rc<Self>) {
		let candidates = {
			let model = self.model.borrow();
			let mut candidates = vec![model.current().clone(), model.start.clone(), Location::Drives];
			candidates.dedup();
			candidates
		};
		let generation = self.generation.get() + 1;
		self.generation.set(generation);
		let pane = Rc::clone(self);
		let options = self.options;
		spawn_for(&self.list, async move {
			let listed = background_blocking(move || {
				candidates.into_iter().find_map(|location| match listing::list(&location, options) {
					Ok(entries) => Some((location, entries)),
					Err(e) => {
						tracing::warn!(%location, error = %e, "can't restore a view's location");
						None
					}
				})
			})
			.await;
			if pane.generation.get() != generation {
				return;
			}
			if let Some((location, entries)) = listed {
				pane.arrive(Move::Restore, location, entries, None);
			}
		});
	}

	fn arrive(self: &Rc<Self>, how: Move, location: Location, entries: Vec<Entry>, focus: Option<&str>) {
		let left = self.focused_name();
		self.model.borrow_mut().arrive(how, location, entries, left);
		self.update_name();
		self.fill(focus);
		self.watch();
	}

	/// Replaces the list's items with the model's, focusing and selecting the item named `focus`, or else the first.
	fn fill(&self, focus: Option<&str>) {
		let model = self.model.borrow();
		self.list.freeze();
		self.list.delete_all_items();
		for (index, entry) in model.entries().iter().enumerate() {
			self.list.insert_item(item(index), &entry.name, None);
		}
		self.list.thaw();
		let target = focus.and_then(|name| model.index_of(name)).unwrap_or(0);
		if model.entries().is_empty() {
			if self.has_focus() {
				// TRANSLATORS: Announced on opening a folder with nothing in it
				self.announce(&t("Empty folder"));
			}
		} else {
			self.focus_item(target, true);
		}
	}

	fn focus_item(&self, index: usize, select: bool) {
		let index = item(index);
		let state = if select { ListItemState::Focused | ListItemState::Selected } else { ListItemState::Focused };
		self.list.set_item_state(index, state, state);
		self.list.ensure_visible(index);
	}

	fn focused_index(&self) -> Option<usize> {
		usize::try_from(self.list.get_next_item(-1, ListNextItemFlag::All, ListItemState::Focused)).ok()
	}

	fn focused_name(&self) -> Option<String> {
		self.focused_index().and_then(|i| self.model.borrow().entry(i).map(|e| e.name.clone()))
	}

	fn toggle_selection(&self) {
		let Some(index) = self.focused_index() else { return };
		let index = item(index);
		let selected = self.list.get_item_state(index, ListItemState::Selected);
		let state = if selected { ListItemState::None } else { ListItemState::Selected };
		self.list.set_item_state(index, state, ListItemState::Selected);
	}

	/// Watches the current location, refreshing the list when items are added, removed or renamed, or drives come
	/// and go.
	fn watch(self: &Rc<Self>) {
		self.close();
		let location = self.model.borrow().current().clone();
		let watcher = match Watcher::new(&location) {
			Ok(watcher) => Arc::new(watcher),
			Err(e) => {
				tracing::info!(%location, error = %e, "can't watch a location; it won't refresh");
				return;
			}
		};
		*self.watcher.borrow_mut() = Some(Arc::clone(&watcher));
		let pane = Rc::clone(self);
		let options = self.options;
		spawn_for(&self.list, async move {
			loop {
				let waiting = Arc::clone(&watcher);
				if background_blocking(move || waiting.wait()).await == Wait::Stopped {
					break;
				}
				let generation = pane.generation.get();
				let listed = {
					let location = location.clone();
					background_blocking(move || listing::list(&location, options)).await
				};
				let current = pane.watcher.borrow().as_ref().is_some_and(|w| Arc::ptr_eq(w, &watcher));
				if !current || pane.generation.get() != generation {
					break;
				}
				match listed {
					Ok(entries) => pane.refresh(entries),
					Err(e) => {
						tracing::info!(%location, error = %e, "a watched folder can't be listed");
						pane.folder_gone();
						break;
					}
				}
			}
		});
	}

	/// Shows a new listing of the same folder, changing only the items that changed, so focus and selection stay put.
	fn refresh(&self, entries: Vec<Entry>) {
		let focused = self.focused_index();
		let focused_name = self.focused_name();
		let edits = self.model.borrow_mut().refresh(entries);
		if edits.is_empty() {
			return;
		}
		tracing::debug!(edits = edits.len(), "refreshing a view");
		for edit in &edits {
			match edit {
				Edit::Remove(at) => {
					self.list.delete_item(item(*at));
				}
				Edit::Insert(at, entry) => {
					self.list.insert_item(item(*at), &entry.name, None);
				}
			}
		}
		let model = self.model.borrow();
		let still_there = focused_name.is_some_and(|name| model.index_of(&name).is_some());
		if still_there || model.entries().is_empty() {
			return;
		}
		// The focused item went away: focus the one that took its place.
		if let Some(index) = focused.map(|i| i.min(model.entries().len() - 1)) {
			let select = self.list.get_selected_item_count() == 0;
			self.focus_item(index, select);
		}
	}

	/// The watched folder was deleted or can't be read any more: show the nearest folder above it that can, or
	/// the drive list when its whole drive is gone.
	fn folder_gone(self: &Rc<Self>) {
		let current = self.model.borrow().current().clone();
		// TRANSLATORS: Announced when the folder a view shows is deleted or becomes unreadable; {folder} is its name
		self.announce(&t("{folder} is no longer available").replace("{folder}", &location_name(&current)));
		let fallback = current
			.folder()
			.and_then(|folder| folder.ancestors().skip(1).find(|p| p.is_dir()))
			.map_or(Location::Drives, |p| Location::Folder(p.to_path_buf()));
		self.navigate(Move::Restore, fallback, None);
	}
}

/// How the list's accessible name and announcements call a location: "Downloads", "C:\\", or "Drives".
fn location_name(location: &Location) -> String {
	match location {
		// TRANSLATORS: Name of the list of drives, as a view's accessible name begins: "Drives, view 1"
		Location::Drives => t("Drives"),
		Location::Folder(path) => view::folder_name(path),
	}
}

/// A list index as the list control takes it.
fn item(index: usize) -> i64 {
	i64::try_from(index).expect("a list has fewer than 2^63 items")
}

/// An I/O error's message without Rust's " (os error 5)" suffix, which means nothing to the user.
fn error_text(error: &io::Error) -> String {
	let text = error.to_string();
	match text.rfind(" (os error ") {
		Some(at) => text[..at].to_string(),
		None => text,
	}
}
