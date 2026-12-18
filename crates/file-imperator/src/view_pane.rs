//! One view on screen: a one-column list of a folder's items or of the drives, kept in step with a [`View`].

use std::{
	cell::{Cell, RefCell},
	collections::HashSet,
	io,
	path::{Path, PathBuf},
	ptr,
	rc::Rc,
	sync::Arc,
	time::{Duration, Instant},
};

use fi_core::{
	config::ViewConfig,
	details::{self, CloudStatus, DriveSpace, ItemDetails},
	fileop::Operation,
	listing::{self, Edit, Entry, ListOptions},
	location::Location,
	names,
	shell::{self, ContextMenu},
	undo::{self, Direction},
	view::{self, Move, View},
	watch::{Wait, Watcher},
};
use patois::t;
use windows::Win32::{
	Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
	Graphics::Gdi::ClientToScreen,
	UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, SendMessageW},
};
use wx_utils::tasks::{Task, background_blocking, sleep, spawn_for, spawn_local};
use wxdragon::{event::window_events::KeyboardEvent, prelude::*, widgets::list_ctrl::ListCtrlEventData};

use crate::{
	app::AppState,
	main_window::{name_error_text, not_in_drive_list},
};

/// While the user is typing a name to find an item, Space belongs to the name rather than toggling selection.
/// The list view drops what was typed after about this long.
const TYPE_TO_FIND: Duration = Duration::from_secs(1);

/// A context menu event this soon after Shift+F10 or the Applications key came from that key.
const MENU_KEY_WINDOW: Duration = Duration::from_millis(500);

/// `LVM_GETITEMRECT`, and the part of the item it asks for: the label.
const LVM_GETITEMRECT: u32 = 0x100E;
const LVIR_LABEL: i32 = 2;
/// `LVM_GETEDITCONTROL`, the edit box of a name being edited in place, and `EM_SETSEL`, which selects its text.
const LVM_GETEDITCONTROL: u32 = 0x1018;
const EM_SETSEL: u32 = 0x00B1;

type Notify = Box<dyn Fn(bool)>;

pub struct ViewPane {
	list: ListCtrl,
	model: RefCell<View>,
	options: ListOptions,
	live_region: StaticText,
	state: Rc<RefCell<AppState>>,
	/// The focused item's details, announced once focus has rested on it; replacing or dropping it cancels it.
	details: RefCell<Option<Task<()>>>,
	/// Bumped by every navigation, so a listing that arrives after the view has moved on is dropped.
	generation: Cell<u64>,
	/// Watches the current location; replaced on every navigation.
	watcher: RefCell<Option<Arc<Watcher>>>,
	/// When a key that types a character was last pressed in the list.
	last_typed: Cell<Option<Instant>>,
	/// Set while a Space typed to find an item is being handled, when it mustn't open the item.
	space_for_find: Cell<bool>,
	/// When Shift+F10 or the Applications key was last pressed, to tell a context menu asked for from the keyboard
	/// (shown at the focused item) from a right click (shown at the mouse).
	menu_key_at: Cell<Option<Instant>>,
	/// The name of the item being renamed in place, while its edit box is open.
	renaming: RefCell<Option<String>>,
	/// Set while we open the edit box ourselves, which then selects the name; one opened by a click selects it later.
	starting_rename: Cell<bool>,
	/// Told when editing a name in place starts (`true`) and ends.
	on_renaming: RefCell<Option<Notify>>,
}

impl ViewPane {
	/// Makes the list and starts listing the view's location.
	pub fn new(
		parent: Panel,
		view: View,
		options: ListOptions,
		live_region: StaticText,
		state: Rc<RefCell<AppState>>,
	) -> Rc<Self> {
		let list = ListCtrl::builder(&parent)
			.with_style(ListCtrlStyle::Report | ListCtrlStyle::NoHeader | ListCtrlStyle::EditLabels)
			.build();
		list.insert_column(0, "", ListColumnFormat::Left, -1);
		let pane = Rc::new(Self {
			list,
			model: RefCell::new(view),
			options,
			live_region,
			state,
			details: RefCell::new(None),
			generation: Cell::new(0),
			watcher: RefCell::new(None),
			last_typed: Cell::new(None),
			space_for_find: Cell::new(false),
			menu_key_at: Cell::new(None),
			renaming: RefCell::new(None),
			starting_rename: Cell::new(false),
			on_renaming: RefCell::new(None),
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
		let weak = Rc::downgrade(&pane);
		list.on_item_focused(move |_event| {
			if let Some(pane) = weak.upgrade() {
				pane.schedule_details();
			}
		});
		let weak = Rc::downgrade(&pane);
		list.bind_internal(EventType::SET_FOCUS, move |event| {
			if let Some(pane) = weak.upgrade() {
				pane.schedule_details();
			}
			event.skip(true);
		});
		let weak = Rc::downgrade(&pane);
		list.bind_internal(EventType::KILL_FOCUS, move |event| {
			if let Some(pane) = weak.upgrade() {
				pane.cancel_details();
			}
			event.skip(true);
		});
		// Shift+F10, the Applications key and right clicks.
		let weak = Rc::downgrade(&pane);
		list.bind_internal(EventType::CONTEXT_MENU, move |_event| {
			if let Some(pane) = weak.upgrade() {
				pane.show_context_menu();
			}
		});
		// Renaming in place: F2, a new item from the New menu, or a click on the selected item.
		let weak = Rc::downgrade(&pane);
		list.bind_internal(EventType::LIST_BEGIN_LABEL_EDIT, move |event| {
			let index = ListCtrlEventData::new(event).get_item_index();
			match (weak.upgrade(), usize::try_from(index)) {
				(Some(pane), Ok(index)) => pane.rename_began(&event, index),
				_ => event.veto(),
			}
		});
		let weak = Rc::downgrade(&pane);
		list.bind_internal(EventType::LIST_END_LABEL_EDIT, move |event| {
			// The list's text only ever changes through the model.
			event.veto();
			let data = ListCtrlEventData::new(event);
			let Some(pane) = weak.upgrade() else { return };
			let Some(old) = pane.renaming.take() else { return };
			pane.renaming_changed(false);
			if data.is_edit_cancelled() != Some(true) {
				pane.finish_rename(&old, &data.get_label().unwrap_or_default());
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

	/// Whether an item's name is being edited in place.
	pub fn is_renaming(&self) -> bool {
		self.renaming.borrow().is_some()
	}

	/// Calls `notify` when editing a name in place starts (`true`) and ends.
	pub fn on_renaming(&self, notify: impl Fn(bool) + 'static) {
		*self.on_renaming.borrow_mut() = Some(Box::new(notify));
	}

	fn renaming_changed(&self, renaming: bool) {
		if let Some(notify) = self.on_renaming.borrow().as_ref() {
			notify(renaming);
		}
	}

	/// The selected items' paths, in list order; empty in the drive list too.
	pub fn selected_paths(&self) -> Vec<PathBuf> {
		let model = self.model.borrow();
		if model.current().folder().is_none() {
			return Vec::new();
		}
		self.selected_indexes().into_iter().filter_map(|i| model.path(i)).collect()
	}

	/// The selected items' paths, or the focused item's when none is selected; drive roots in the drive list.
	pub fn selected_or_focused_paths(&self) -> Vec<PathBuf> {
		let mut indexes = self.selected_indexes();
		if indexes.is_empty() {
			indexes.extend(self.focused_index());
		}
		let model = self.model.borrow();
		indexes.into_iter().filter_map(|i| model.path(i)).collect()
	}

	pub fn focus(&self) {
		self.list.set_focus();
	}

	pub fn to_config(&self) -> ViewConfig {
		self.model.borrow().to_config()
	}

	pub fn name(&self) -> String {
		self.model.borrow().name.clone()
	}

	pub fn rename(&self, name: String) {
		self.model.borrow_mut().name = name;
		self.update_name();
	}

	/// Where the view is.
	pub fn current(&self) -> Location {
		self.model.borrow().current().clone()
	}

	/// The folder the view shows; `None` in the drive list.
	pub fn folder(&self) -> Option<PathBuf> {
		self.model.borrow().current().folder().map(Path::to_path_buf)
	}

	/// Opens `location`, focusing the item named `focus`; when the view is already there, just focuses the item.
	pub fn go_to(self: &Rc<Self>, location: Location, focus: Option<String>) {
		if *self.model.borrow().current() != location {
			self.navigate(Move::Open, location, focus);
			return;
		}
		let index = focus.and_then(|name| self.model.borrow().index_of(&name));
		if let Some(index) = index {
			self.select_only(index);
		}
	}

	/// Closes the view and removes its list from the window.
	pub fn destroy(&self) {
		self.close();
		self.list.destroy();
	}

	/// Stops watching, so the watcher's thread ends, and drops any pending announcement.
	pub fn close(&self) {
		self.cancel_details();
		self.stop_watching();
	}

	fn stop_watching(&self) {
		if let Some(watcher) = self.watcher.borrow_mut().take() {
			watcher.stop();
		}
	}

	/// Handles a key pressed while the list has focus, returning whether it was used.
	pub fn on_key(self: &Rc<Self>, key: &KeyboardEvent) -> bool {
		let Some(code) = key.get_key_code() else { return false };
		let (control, alt, shift) = (key.control_down(), key.alt_down(), key.shift_down());
		let plain = !control && !alt && !shift;
		// Details are only for resting on an item: any key stops the wait. A key that moves focus to another item
		// starts it again through the focus event, which comes after this.
		self.cancel_details();
		if code == WXK_WINDOWS_MENU || (code == WXK_F10 && shift && !control && !alt) {
			// The list turns this key into a context menu event, handled there.
			self.menu_key_at.set(Some(Instant::now()));
			return false;
		}
		match code {
			WXK_BACK if plain => self.go_back(),
			WXK_LEFT | WXK_NUMPAD_LEFT if alt && !control && !shift => self.go_back(),
			WXK_UP | WXK_NUMPAD_UP if alt && !control && !shift => self.go_home(),
			WXK_RETURN | WXK_NUMPAD_ENTER if shift && !control && !alt => self.run_secondary_action(),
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

	pub fn announce(&self, message: &str) {
		live_region::announce_with_priority(self.live_region, message, live_region::Priority::Low);
	}

	fn activate(self: &Rc<Self>, index: usize) {
		let target = self.model.borrow().target(index);
		if let Some(location) = target {
			self.navigate(Move::Open, location, None);
		} else {
			self.open_file(index);
		}
	}

	/// The primary action: opens the file with its association, as a double click in Explorer does.
	fn open_file(self: &Rc<Self>, index: usize) {
		let Some(path) = self.model.borrow().path(index) else { return };
		let owner = self.owner().0.addr();
		let pane = Rc::clone(self);
		spawn_for(&self.list, async move {
			let opening = path.clone();
			let opened =
				background_blocking(move || shell::open(&opening, HWND(ptr::with_exposed_provenance_mut(owner)))).await;
			if let Err(e) = opened {
				tracing::info!(path = %path.display(), error = %e, "couldn't open a file");
				// TRANSLATORS: Announced when a file can't be opened; {file} is its name, {error} the reason
				let message = t("Couldn't open {file}: {error}")
					.replace("{file}", &file_name(&path))
					.replace("{error}", &error_text(&e));
				pane.announce(&message);
			}
		});
	}

	/// The secondary action (Shift+Enter): the context-menu command chosen in settings for the focused file's extension.
	#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
	fn run_secondary_action(&self) {
		let Some(index) = self.focused_index() else { return };
		let (path, is_dir) = {
			let model = self.model.borrow();
			(model.path(index), model.entry(index).is_some_and(|e| e.is_dir))
		};
		let Some(path) = path else { return };
		if is_dir {
			// TRANSLATORS: Announced when Shift+Enter is pressed on a folder or drive
			self.announce(&t("Folders have no secondary action"));
			return;
		}
		let Some(extension) = path.extension().map(|e| format!(".{}", e.to_string_lossy().to_lowercase())) else {
			// TRANSLATORS: Announced when Shift+Enter is pressed on a file whose name has no extension
			self.announce(&t("Files without an extension have no secondary action"));
			return;
		};
		let action = self.state.borrow().config.secondary_actions.get(&extension).cloned();
		let Some(action) = action else {
			// TRANSLATORS: Announced when Shift+Enter is pressed on a file type with no secondary action set; {extension} is like ".txt"
			self.announce(&t("No secondary action is set for {extension} files").replace("{extension}", &extension));
			return;
		};
		let owner = self.owner();
		let point = self.menu_point();
		let ran = ContextMenu::for_items(&[path.as_path()]).and_then(|menu| match menu.find(&action) {
			Some(id) => menu.invoke(id, owner, point).map(|()| true),
			None => Ok(false),
		});
		match ran {
			Ok(true) => {}
			Ok(false) => {
				// TRANSLATORS: Announced when a file's context menu lacks its secondary action; {action} is the menu command, such as "Edit with Notepad++", {file} the file's name
				let message = t("{action} isn't available for {file}")
					.replace("{action}", &action.label)
					.replace("{file}", &file_name(&path));
				self.announce(&message);
			}
			Err(e) => {
				tracing::info!(path = %path.display(), error = %e, "couldn't run a secondary action");
				// TRANSLATORS: Announced when a context-menu command fails; {action} is the command, such as "Edit with Notepad++", {error} the reason
				let message = t("Couldn't run {action}: {error}")
					.replace("{action}", &action.label)
					.replace("{error}", &error_text(&e));
				self.announce(&message);
			}
		}
	}

	/// Shows Explorer's context menu for the selected items, or for the folder itself when nothing is selected:
	/// at the focused item when asked for from the keyboard, else at the mouse.
	fn show_context_menu(&self) {
		self.cancel_details();
		let owner = self.owner();
		let from_keyboard = self.menu_key_at.take().is_some_and(|at| at.elapsed() < MENU_KEY_WINDOW);
		let point = if from_keyboard { self.menu_point() } else { cursor_point() };
		let (selected, folder) = {
			let model = self.model.borrow();
			let selected: Vec<PathBuf> = self.selected_indexes().into_iter().filter_map(|i| model.path(i)).collect();
			(selected, model.current().folder().map(Path::to_path_buf))
		};
		let menu = if selected.is_empty() {
			let Some(folder) = folder else {
				// TRANSLATORS: Announced when the context menu is asked for in the drive list with no drive selected
				self.announce(&t("No drive selected"));
				return;
			};
			ContextMenu::for_background(&folder, owner)
		} else {
			ContextMenu::for_items(&selected.iter().map(PathBuf::as_path).collect::<Vec<_>>())
		};
		if let Err(e) = menu.and_then(|menu| menu.show(owner, point)) {
			tracing::info!(error = %e, "a context menu failed");
			// TRANSLATORS: Announced when the context menu can't be shown, or its command fails; {error} is the reason
			self.announce(&t("Context menu failed: {error}").replace("{error}", &error_text(&e)));
		}
	}

	/// New file (Ctrl+N): Explorer's New menu for the folder, at the focused item. The item made gets focus, and its
	/// name is opened for editing, as Explorer does.
	pub fn show_new_menu(self: &Rc<Self>) {
		self.run_new_menu(ContextMenu::show);
	}

	/// New folder (Ctrl+Shift+N): the New menu's Folder command, run without showing the menu, so the folder is made
	/// and named as with New file.
	pub fn new_folder(self: &Rc<Self>) {
		self.run_new_menu(|menu, owner, point| menu.run_verb(shell::NEW_FOLDER_VERB, owner, point).map(|()| true));
	}

	/// Runs a command of the New menu for the folder (`run` says whether one ran), then focuses the item made and
	/// opens its name for editing.
	fn run_new_menu(self: &Rc<Self>, run: impl FnOnce(&ContextMenu, HWND, POINT) -> io::Result<bool>) {
		self.cancel_details();
		let Some(folder) = self.folder() else {
			self.announce(&not_in_drive_list());
			return;
		};
		let before: HashSet<String> = self.model.borrow().entries().iter().map(|e| e.name.clone()).collect();
		match ContextMenu::for_new(&folder).and_then(|menu| run(&menu, self.owner(), self.menu_point())) {
			Ok(true) => {
				// Most items are made by the time the command returns; others (a shortcut, from its wizard) arrive
				// later and are only listed.
				self.reload_then_rename_new(before);
			}
			Ok(false) => {}
			Err(e) => {
				tracing::info!(folder = %folder.display(), error = %e, "the New menu failed");
				// TRANSLATORS: Announced when the New menu can't be shown, or its command fails; {error} is the reason
				self.announce(&t("New menu failed: {error}").replace("{error}", &error_text(&e)));
			}
		}
	}

	/// Opens a command prompt in the view's folder, as administrator when `elevated`.
	pub fn open_command_prompt(self: &Rc<Self>, elevated: bool) {
		let Some(folder) = self.folder() else {
			self.announce(&not_in_drive_list());
			return;
		};
		let owner = self.owner().0.addr();
		let pane = Rc::clone(self);
		spawn_for(&self.list, async move {
			let opened = background_blocking(move || {
				shell::open_command_prompt(&folder, elevated, HWND(ptr::with_exposed_provenance_mut(owner)))
			})
			.await;
			if let Err(e) = opened {
				tracing::info!(elevated, error = %e, "couldn't open a command prompt");
				// TRANSLATORS: Announced when the command prompt can't be opened; {error} is the reason
				pane.announce(&t("Couldn't open the command prompt: {error}").replace("{error}", &error_text(&e)));
			}
		});
	}

	/// Lists the folder again now, rather than waiting for the watcher, then focuses and selects the first item not
	/// named in `before`, one just made, and opens its name for editing, unless another window (a wizard the New
	/// command opened) is in front.
	fn reload_then_rename_new(self: &Rc<Self>, before: HashSet<String>) {
		let generation = self.generation.get();
		let location = self.model.borrow().current().clone();
		let pane = Rc::clone(self);
		let options = self.options;
		spawn_for(&self.list, async move {
			let listed = background_blocking(move || listing::list(&location, options)).await;
			if pane.generation.get() != generation {
				return;
			}
			// A folder that can't be listed is the watcher's to deal with.
			if let Ok(entries) = listed {
				pane.refresh(entries);
			}
			let index = pane.model.borrow().entries().iter().position(|e| !before.contains(&e.name));
			if let Some(index) = index {
				pane.select_only(index);
				// A new item: Undo sends it to the Recycle Bin.
				let path = pane.model.borrow().path(index);
				if let Some(path) = path {
					pane.state.borrow_mut().history.record(Direction::Do, undo::undo_new(path));
				}
				// SAFETY: a plain query.
				if unsafe { GetForegroundWindow() } == pane.owner() {
					pane.edit_name(index, None);
				}
			}
		});
	}

	/// Lists the folder again now, then selects the items named `names` (those just made), focusing the first; with
	/// none, focus stays as the refresh leaves it.
	pub fn reload_then_select(self: &Rc<Self>, names: Vec<String>) {
		let generation = self.generation.get();
		let location = self.model.borrow().current().clone();
		let pane = Rc::clone(self);
		let options = self.options;
		spawn_for(&self.list, async move {
			let listed = background_blocking(move || listing::list(&location, options)).await;
			if pane.generation.get() != generation {
				return;
			}
			if let Ok(entries) = listed {
				pane.refresh(entries);
			}
			let mut indexes: Vec<usize> = {
				let model = pane.model.borrow();
				names.iter().filter_map(|name| model.index_of(name)).collect()
			};
			indexes.sort_unstable();
			let Some(&first) = indexes.first() else { return };
			pane.select_only(first);
			for &index in &indexes[1..] {
				pane.list.set_item_state(item(index), ListItemState::Selected, ListItemState::Selected);
			}
		});
	}

	/// Rename (F2): opens the focused item's name for editing in place. Enter renames it, Escape leaves it.
	pub fn rename_focused(&self) {
		if self.is_renaming() {
			return;
		}
		if *self.model.borrow().current() == Location::Drives {
			// TRANSLATORS: Announced when Rename is used in the drive list
			self.announce(&t("Drives can't be renamed here"));
			return;
		}
		if let Some(index) = self.focused_index() {
			self.edit_name(index, None);
		}
	}

	/// Opens the name of the item at `index` for editing, showing `typed` in place of it when given (after a name
	/// that couldn't be used). The name starts selected, all but a file's extension.
	fn edit_name(&self, index: usize, typed: Option<&str>) {
		let entry = {
			let model = self.model.borrow();
			model.entry(index).filter(|_| *model.current() != Location::Drives).cloned()
		};
		let Some(entry) = entry else { return };
		// The list must have focus to start editing.
		self.list.set_focus();
		self.focus_item(index, false);
		self.starting_rename.set(true);
		let edit = self.list.edit_label(item(index));
		self.starting_rename.set(false);
		let text = typed.unwrap_or(&entry.name);
		if typed.is_some() {
			edit.set_value(text);
		}
		let stem = names::stem_len(text, entry.is_dir);
		edit.set_selection(0, i64::try_from(stem).unwrap_or(i64::MAX));
	}

	/// The list is opening an item's edit box: allowed for files and folders, not drives.
	fn rename_began(&self, event: &Event, index: usize) {
		let entry = {
			let model = self.model.borrow();
			model.entry(index).filter(|_| *model.current() != Location::Drives).cloned()
		};
		let Some(entry) = entry else {
			event.veto();
			return;
		};
		self.cancel_details();
		self.renaming_changed(true);
		if !self.starting_rename.get() {
			// Opened by a click: select the name once the box exists.
			let list = self.list.get_handle().addr();
			let stem = names::stem_len(&entry.name, entry.is_dir);
			spawn_for(&self.list, async move {
				let list = HWND(ptr::with_exposed_provenance_mut(list));
				// SAFETY: plain messages to the list and its edit box; to a box already gone they do nothing.
				unsafe {
					let edit = SendMessageW(list, LVM_GETEDITCONTROL, None, None);
					if edit.0 != 0 {
						let edit = HWND(ptr::with_exposed_provenance_mut(edit.0.cast_unsigned()));
						SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(stem.cast_signed())));
					}
				}
			});
		}
		*self.renaming.borrow_mut() = Some(entry.name);
	}

	/// Enter in the edit box: renames the item `old` to what was typed, keeping focus on it in its new place. A name
	/// that can't be used is explained, then the edit box opens again with it.
	///
	/// Runs while the list ends the edit, so when focus returns to the list the item is already renamed and is read
	/// by its new name.
	#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
	fn finish_rename(self: &Rc<Self>, old: &str, typed: &str) {
		let name = match names::clean(typed) {
			Ok(name) => name,
			Err(e) => {
				self.rename_again(old, typed, name_error_text(&e));
				return;
			}
		};
		if name == old {
			return;
		}
		let Some(folder) = self.folder() else { return };
		match names::rename(&folder.join(old), &name) {
			Ok(path) => {
				let undo = Operation::Rename { from: path, name: old.to_string() };
				self.state.borrow_mut().history.record(Direction::Do, vec![undo]);
				self.show_renamed(old, &name);
			}
			Err(e) => {
				tracing::info!(old, name, error = %e, "couldn't rename an item");
				// TRANSLATORS: Error when an item can't be renamed; {name} is its current name, {error} the reason
				let message =
					t("Couldn't rename {name}: {error}").replace("{name}", old).replace("{error}", &error_text(&e));
				self.rename_again(old, typed, message);
			}
		}
	}

	/// Shows `message` once the edit has ended, then opens the name of `old` for editing again, with `typed` in it.
	fn rename_again(self: &Rc<Self>, old: &str, typed: &str, message: String) {
		let (pane, old, typed) = (Rc::clone(self), old.to_string(), typed.to_string());
		spawn_for(&self.list, async move {
			// TRANSLATORS: Title of the error shown when an item can't be renamed
			wx_utils::show_error(&pane.list, message, &t("Rename"));
			let index = pane.model.borrow().index_of(&old);
			if let Some(index) = index {
				pane.edit_name(index, Some(&typed));
			}
		});
	}

	/// The item `old` was renamed to `new`: moves it to its place in the list, rewriting only the rows in between,
	/// and focuses it there. Selection moves with the items.
	fn show_renamed(&self, old: &str, new: &str) {
		let selected: HashSet<usize> = self.selected_indexes().into_iter().collect();
		let moved = self.model.borrow_mut().rename_entry(old, new);
		let Some((from, to)) = moved else { return };
		let model = self.model.borrow();
		for row in from.min(to)..=from.max(to) {
			// Where this row's item was before.
			let was = if row == to {
				from
			} else if from < to {
				row + 1
			} else {
				row - 1
			};
			self.list.set_item_text(item(row), &model.entries()[row].name);
			let state = if selected.contains(&was) { ListItemState::Selected } else { ListItemState::None };
			self.list.set_item_state(item(row), state, ListItemState::Selected);
		}
		self.focus_item(to, false);
	}

	/// Announces the focused item's details once focus has rested on it for the configured time.
	fn schedule_details(self: &Rc<Self>) {
		let delay = Duration::from_millis(self.state.borrow().config.detail_delay_ms);
		let weak = Rc::downgrade(self);
		let task = spawn_local(async move {
			sleep(delay).await;
			if let Some(pane) = weak.upgrade() {
				pane.announce_details().await;
			}
		});
		// Dropping the earlier task cancels it; done after the borrow ends.
		drop(self.details.replace(Some(task)));
	}

	pub fn cancel_details(&self) {
		drop(self.details.take());
	}

	#[expect(clippy::future_not_send, reason = "runs on the UI thread, as the list it reads does")]
	async fn announce_details(self: Rc<Self>) {
		if !self.has_focus() {
			return;
		}
		let Some(index) = self.focused_index() else { return };
		let (path, name, drives) = {
			let model = self.model.borrow();
			let Some(path) = model.path(index) else { return };
			(path, model.entry(index).map(|e| e.name.clone()), *model.current() == Location::Drives)
		};
		let read = {
			let path = path.clone();
			background_blocking(move || {
				if drives { details::drive(&path).map(Details::Drive) } else { details::item(&path).map(Details::Item) }
			})
			.await
		};
		// Focus may have moved while reading, though the task is normally cancelled then.
		if !self.has_focus() || self.focused_name() != name {
			return;
		}
		match read {
			Ok(details) => self.announce(&details.text()),
			Err(e) => tracing::debug!(path = %path.display(), error = %e, "couldn't read an item's details"),
		}
	}

	/// The top-level window, which owns menus and the dialogs shell commands open.
	fn owner(&self) -> HWND {
		// SAFETY: the list's handle is a valid window.
		unsafe { GetAncestor(HWND(self.list.get_handle()), GA_ROOT) }
	}

	/// Where a menu opened from the keyboard goes: below the focused item's label, in screen coordinates.
	fn menu_point(&self) -> POINT {
		let list = HWND(self.list.get_handle());
		let mut rect = RECT { left: LVIR_LABEL, ..Default::default() };
		let mut point = POINT::default();
		if let Some(index) = self.focused_index() {
			// SAFETY: LVM_GETITEMRECT fills in `rect`, which lives through the call.
			let found = unsafe {
				SendMessageW(
					list,
					LVM_GETITEMRECT,
					Some(WPARAM(index)),
					Some(LPARAM((&raw mut rect).addr().cast_signed())),
				)
			};
			if found.0 != 0 {
				point = POINT { x: rect.left, y: rect.bottom };
			}
		}
		// SAFETY: `list` is a valid window and `point` a valid POINT.
		let _ = unsafe { ClientToScreen(list, &raw mut point) };
		point
	}

	fn selected_indexes(&self) -> Vec<usize> {
		let mut indexes = Vec::new();
		let mut at: i64 = -1;
		loop {
			at = i64::from(self.list.get_next_item(at, ListNextItemFlag::All, ListItemState::Selected));
			let Ok(index) = usize::try_from(at) else { break };
			indexes.push(index);
		}
		indexes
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
	fn fill(self: &Rc<Self>, focus: Option<&str>) {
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
			// Focusing an item from code doesn't always send the list's focus event, so start the wait here: the
			// details of the item a folder opens on are read too, once the user rests on it.
			drop(model);
			self.schedule_details();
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

	/// Focuses and selects the item at `index`, and nothing else.
	fn select_only(&self, index: usize) {
		for selected in self.selected_indexes() {
			self.list.set_item_state(item(selected), ListItemState::None, ListItemState::Selected);
		}
		self.focus_item(index, true);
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
		// Only the old watcher: the wait for the details of the item just focused must go on.
		self.stop_watching();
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

/// The mouse pointer's position, in screen coordinates.
fn cursor_point() -> POINT {
	let mut point = POINT::default();
	// SAFETY: `point` is a valid POINT.
	let _ = unsafe { GetCursorPos(&raw mut point) };
	point
}

/// What the delayed announcement reads.
enum Details {
	Item(ItemDetails),
	Drive(DriveSpace),
}

impl Details {
	/// "Modified 15/12/2026 10:30, created 1/3/2025 09:12, 1.5 MB, online-only", or for a drive "120 GB free of 476 GB".
	#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
	fn text(&self) -> String {
		match self {
			Self::Drive(space) => {
				// TRANSLATORS: A drive's details; {free} and {total} are sizes, such as "120 GB free of 476 GB"
				t("{free} free of {total}").replace("{free}", &space.free).replace("{total}", &space.total)
			}
			Self::Item(item) => {
				let mut parts = Vec::new();
				if let Some(time) = &item.modified {
					// TRANSLATORS: Part of an item's details; {time} is its date and time
					parts.push(t("Modified {time}").replace("{time}", time));
				}
				if let Some(time) = &item.created {
					// TRANSLATORS: Part of an item's details, after the modified time; {time} is its date and time
					parts.push(t("created {time}").replace("{time}", time));
				}
				if let Some(size) = &item.size {
					parts.push(size.clone());
				}
				if let Some(cloud) = item.cloud {
					parts.push(match cloud {
						// TRANSLATORS: Cloud status of a file only in the cloud, downloaded when opened
						CloudStatus::OnlineOnly => t("online-only"),
						// TRANSLATORS: Cloud status of a downloaded cloud file, which may be freed up again
						CloudStatus::Available => t("available on this device"),
						// TRANSLATORS: Cloud status of a cloud file set to "Always keep on this device"
						CloudStatus::AlwaysAvailable => t("always kept on this device"),
					});
				}
				// TRANSLATORS: Separates the parts of an item's details: "Modified 15/12/2026 10:30, created ..."
				parts.join(&t(", "))
			}
		}
	}
}

/// The name an announcement calls a file or folder by.
fn file_name(path: &Path) -> String {
	view::folder_name(path)
}

/// A list index as the list control takes it.
fn item(index: usize) -> i64 {
	i64::try_from(index).expect("a list has fewer than 2^63 items")
}

/// An I/O error's message without Rust's " (os error 5)" suffix, which means nothing to the user.
pub fn error_text(error: &io::Error) -> String {
	let text = error.to_string();
	match text.rfind(" (os error ") {
		Some(at) => text[..at].to_string(),
		None => text,
	}
}
