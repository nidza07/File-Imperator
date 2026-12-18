//! The main frame: the views side by side, the menu bar and its File commands, and the hidden live region.

use std::{
	cell::RefCell,
	rc::{Rc, Weak},
};

use fi_core::{
	address::{self, AddressError},
	clipboard::Effect,
	listing::ListOptions,
	location::Location,
	names::{self, NameError},
	paths,
	undo::{self, Direction},
	view::{self, View},
};
use patois::t;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
use wx_utils::tasks::{background_blocking, spawn_for};
use wxdragon::{event::window_events::KeyboardEvent, prelude::*};

use crate::{
	app::AppState,
	dialogs, menu,
	operations::Commands,
	view_pane::{ViewPane, error_text},
};

pub struct MainWindow {
	shared: Rc<Shared>,
}

/// What the frame's handlers share.
struct Shared {
	frame: Frame,
	panel: Panel,
	sizer: BoxSizer,
	live_region: StaticText,
	options: ListOptions,
	state: Rc<RefCell<AppState>>,
	/// In tab order.
	views: RefCell<Vec<Rc<ViewPane>>>,
	/// The view that last had focus, which the menu commands act on.
	last_focused: RefCell<Weak<ViewPane>>,
	commands: Commands,
}

impl MainWindow {
	pub fn new(state: &Rc<RefCell<AppState>>) -> Self {
		// TRANSLATORS: Main window title
		let frame = Frame::builder().with_title(&t("File Imperator")).with_size(Size::new(900, 650)).build();
		frame.set_menu_bar(menu::create_menu_bar());
		let panel = Panel::builder(&frame).build();
		let sizer = BoxSizer::builder(Orientation::Horizontal).build();
		// Hidden; polite announcements go through it.
		let live_region = StaticText::builder(&panel).with_label("").with_size(Size::new(0, 0)).build();
		live_region.show(false);
		if !live_region::set_live_region(&live_region) {
			tracing::warn!("couldn't make the live region; announcements won't be spoken");
		}
		let options = ListOptions::from_explorer();
		tracing::debug!(?options, "Explorer's hidden-item settings");
		let shared = Rc::new(Shared {
			frame,
			panel,
			sizer,
			live_region,
			options,
			state: Rc::clone(state),
			views: RefCell::new(Vec::new()),
			last_focused: RefCell::new(Weak::new()),
			commands: Commands { frame, state: Rc::clone(state) },
		});
		for view in initial_views(&state.borrow()) {
			shared.add_view(view);
		}
		panel.set_sizer(sizer, true);
		frame.centre();
		{
			let weak = Rc::downgrade(&shared);
			panel.on_size(move |event| {
				if let Some(shared) = weak.upgrade() {
					shared.relayout();
				}
				event.skip(true);
			});
		}
		{
			let weak = Rc::downgrade(&shared);
			frame.on_menu(move |event| {
				if let Some(shared) = weak.upgrade() {
					shared.on_menu(event.get_id());
				}
			});
		}
		{
			let weak = Rc::downgrade(&shared);
			frame.on_char_hook(move |event| {
				if let (Some(shared), WindowEventData::Keyboard(key)) = (weak.upgrade(), &event)
					&& shared.on_key(key)
				{
					event.skip(false);
					return;
				}
				event.skip(true);
			});
		}
		{
			let weak = Rc::downgrade(&shared);
			frame.on_close(move |event| {
				if let Some(shared) = weak.upgrade() {
					let views = shared.views.borrow();
					let mut state = shared.state.borrow_mut();
					state.config.views = views.iter().map(|v| v.to_config()).collect();
					state.save_config();
					for view in views.iter() {
						view.close();
					}
				}
				event.skip(true);
			});
		}
		Self { shared }
	}

	pub fn frame(&self) -> Frame {
		self.shared.frame
	}

	pub fn show(&self) {
		self.shared.frame.show(true);
		let first = self.shared.views.borrow().first().cloned();
		if let Some(first) = first {
			first.focus();
		}
	}
}

impl Shared {
	/// Adds a view after the others, listing its location.
	fn add_view(self: &Rc<Self>, view: View) -> Rc<ViewPane> {
		let pane = ViewPane::new(self.panel, view, self.options, self.live_region, Rc::clone(&self.state));
		self.sizer.add(&pane.list(), 1, SizerFlag::Expand | SizerFlag::All, 4);
		let (shared, focused) = (Rc::downgrade(self), Rc::downgrade(&pane));
		pane.list().bind_internal(EventType::SET_FOCUS, move |event| {
			if let Some(shared) = shared.upgrade() {
				*shared.last_focused.borrow_mut() = focused.clone();
			}
			event.skip(true);
		});
		let frame = self.frame;
		pane.on_renaming(move |renaming| {
			if let Some(menu_bar) = frame.get_menu_bar() {
				menu::set_editing(&menu_bar, renaming);
			}
		});
		self.views.borrow_mut().push(Rc::clone(&pane));
		pane
	}

	/// Lays the lists out, then fits each one's column to its new width.
	fn relayout(&self) {
		self.panel.layout();
		for view in self.views.borrow().iter() {
			view.fit_column();
		}
	}

	/// The view menu commands act on: the one that last had focus.
	fn target(&self) -> Option<Rc<ViewPane>> {
		self.last_focused.borrow().upgrade().or_else(|| self.views.borrow().first().cloned())
	}

	fn announce(&self, message: &str) {
		live_region::announce_with_priority(self.live_region, message, live_region::Priority::Low);
	}

	fn on_menu(self: &Rc<Self>, id: i32) {
		match id {
			menu::ID_QUIT => {
				self.frame.close(false);
				return;
			}
			menu::ID_NEW_VIEW => {
				self.new_view();
				return;
			}
			menu::ID_SETTINGS => {
				// TRANSLATORS: Announced when Settings is chosen before the settings dialog exists
				self.announce(&t("Settings aren't available yet; edit config.toml in the app's settings folder"));
				return;
			}
			_ => {}
		}
		let Some(pane) = self.target() else { return };
		// Chosen from the menu while a name is edited in place: the edit comes first.
		if pane.is_renaming() {
			return;
		}
		match id {
			menu::ID_GO => self.go(&pane),
			menu::ID_RENAME_VIEW => self.rename_view(&pane),
			menu::ID_CLOSE_VIEW => self.close_view(&pane),
			menu::ID_NEW_FILE => pane.show_new_menu(),
			menu::ID_NEW_FOLDER => self.new_folder(&pane),
			menu::ID_COMMAND_PROMPT => pane.open_command_prompt(modifier_down()),
			menu::ID_RENAME => pane.rename_focused(),
			menu::ID_UNDO => self.commands.undo(&pane, Direction::Undo),
			menu::ID_REDO => self.commands.undo(&pane, Direction::Redo),
			menu::ID_CUT => self.commands.to_clipboard(&pane, Effect::Cut),
			menu::ID_COPY => self.commands.to_clipboard(&pane, Effect::Copy),
			menu::ID_PASTE => self.commands.paste(&pane),
			menu::ID_COPY_PATH => self.commands.copy_path(&pane),
			menu::ID_DELETE => self.commands.delete(&pane, false),
			menu::ID_DELETE_PERMANENTLY => self.commands.delete(&pane, true),
			_ => {}
		}
	}

	/// Keys for the views: Tab and Shift+Tab move between them, and the focused one gets the rest.
	fn on_key(&self, key: &KeyboardEvent) -> bool {
		let views = self.views.borrow().clone();
		// Tab would end an edit in place by moving focus away, renaming the item unasked.
		if key.get_key_code() == Some(WXK_TAB) && views.iter().any(|v| v.is_renaming()) {
			return true;
		}
		let Some(focused) = views.iter().position(|v| v.has_focus()) else { return false };
		if key.get_key_code() == Some(WXK_TAB) && !key.control_down() && !key.alt_down() {
			let count = views.len();
			let next = if key.shift_down() { (focused + count - 1) % count } else { (focused + 1) % count };
			views[next].focus();
			return true;
		}
		views[focused].on_key(key)
	}

	/// Go (Ctrl+L): asks for an address and opens it in the view, or says why it can't.
	fn go(&self, pane: &Rc<ViewPane>) {
		let current = pane.folder();
		let initial = current.as_ref().map(|f| f.display().to_string()).unwrap_or_default();
		// TRANSLATORS: Title of the dialog that asks for a folder or file to go to
		let title = t("Go");
		// TRANSLATORS: Label of the edit box for a folder or file to go to
		let Some(text) = dialogs::prompt(&self.frame, &title, &t("&Address:"), &initial) else { return };
		if text.trim().is_empty() {
			return;
		}
		pane.focus();
		let pane = Rc::clone(pane);
		spawn_for(&pane.list(), async move {
			let resolving = text.clone();
			let resolved = background_blocking(move || address::resolve(&resolving, current.as_deref())).await;
			match resolved {
				Ok(target) => pane.go_to(target.location, target.focus),
				Err(e) => {
					tracing::info!(address = %text, error = %e, "couldn't go to an address");
					let reason = match e {
						// TRANSLATORS: Why an address can't be opened: it's relative, typed in the drive list
						AddressError::Relative => t("type a full path, such as C:\\Users"),
						// TRANSLATORS: Why an address can't be opened: it's a shell location like Control Panel
						AddressError::NotOnDisk => t("it isn't a folder on disk"),
						AddressError::Io(e) => error_text(&e),
					};
					// TRANSLATORS: Announced when Go can't open an address; {address} is what was typed, {error} why
					let message = t("Couldn't go to {address}: {error}")
						.replace("{address}", text.trim())
						.replace("{error}", &reason);
					pane.announce(&message);
				}
			}
		});
	}

	/// New view (Ctrl+T): a view after the others, showing the current view's folder, with the drive list as its
	/// starting location.
	fn new_view(self: &Rc<Self>) {
		let names: Vec<String> = self.views.borrow().iter().map(|v| v.name()).collect();
		let name = default_view_name(view::free_number(&names, default_view_name));
		let current = self.target().map_or(Location::Drives, |pane| pane.current());
		let pane = self.add_view(View::new(name, Location::Drives, current));
		self.relayout();
		pane.focus();
	}

	/// Rename view (Ctrl+R).
	fn rename_view(&self, pane: &Rc<ViewPane>) {
		// TRANSLATORS: Title of the dialog that renames a view
		let title = t("Rename view");
		// TRANSLATORS: Label of the edit box for a view's new name
		let Some(name) = dialogs::prompt(&self.frame, &title, &t("&View name:"), &pane.name()) else { return };
		let name = name.trim();
		if !name.is_empty() {
			pane.rename(name.to_string());
		}
	}

	/// Close view (Ctrl+W): closes the view, focusing the one that takes its place. The last view stays.
	fn close_view(&self, pane: &Rc<ViewPane>) {
		let next = {
			let mut views = self.views.borrow_mut();
			if views.len() <= 1 {
				drop(views);
				// TRANSLATORS: Announced when Close view is used on the only view
				self.announce(&t("The last view can't be closed"));
				return;
			}
			let Some(index) = views.iter().position(|v| Rc::ptr_eq(v, pane)) else { return };
			views.remove(index);
			Rc::clone(&views[index.min(views.len() - 1)])
		};
		pane.destroy();
		self.relayout();
		next.focus();
	}

	/// New folder (Ctrl+Shift+N): asks for a name, makes the folder, and focuses it.
	#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
	fn new_folder(&self, pane: &Rc<ViewPane>) {
		let Some(folder) = pane.folder() else {
			pane.announce(&not_in_drive_list());
			return;
		};
		// TRANSLATORS: Suggested name for a new folder, numbered "New folder (2)" when taken, as Explorer does
		let mut name = names::free_name(&t("New folder"), |n| pane.has_item(n));
		let name = loop {
			// TRANSLATORS: Title of the dialog that makes a folder
			let title = t("New folder");
			// TRANSLATORS: Label of the edit box for a new folder's name
			let Some(typed) = dialogs::prompt(&self.frame, &title, &t("&Folder name:"), &name) else { return };
			match names::clean(&typed) {
				Ok(clean) => break clean,
				Err(e) => {
					wx_utils::show_error(&self.frame, name_error_text(&e), &title);
					name = typed;
				}
			}
		};
		let (pane, state) = (Rc::clone(pane), Rc::clone(&self.state));
		spawn_for(&pane.list(), async move {
			let making = name.clone();
			match background_blocking(move || names::create_folder(&folder, &making)).await {
				Ok(path) => {
					state.borrow_mut().history.record(Direction::Do, undo::undo_new(path));
					pane.reload_then_focus(name);
				}
				Err(e) => {
					tracing::info!(name, error = %e, "couldn't make a folder");
					// TRANSLATORS: Announced when a folder can't be made; {folder} is its name, {error} the reason
					let message = t("Couldn't make {folder}: {error}")
						.replace("{folder}", &name)
						.replace("{error}", &error_text(&e));
					pane.announce(&message);
				}
			}
		});
	}
}

/// Whether Shift or Ctrl is held, which runs a command as administrator: Shift+click, Shift+Enter, Ctrl+Enter or
/// Ctrl+Shift+Enter on the menu item.
fn modifier_down() -> bool {
	// SAFETY: plain key-state reads; the high bit means the key is down.
	unsafe { GetKeyState(i32::from(VK_SHIFT.0)) < 0 || GetKeyState(i32::from(VK_CONTROL.0)) < 0 }
}

/// Why a command that needs a folder does nothing in the drive list.
pub fn not_in_drive_list() -> String {
	// TRANSLATORS: Announced when a command that needs a folder (New folder, command prompt...) is used in the drive list
	t("Not available in the drive list; open a folder first")
}

#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
pub fn name_error_text(error: &NameError) -> String {
	match error {
		// TRANSLATORS: Error when a new name is empty or only dots and spaces
		NameError::Empty => t("Type a name."),
		// TRANSLATORS: Error when a new name has a character Windows doesn't allow; {character} is that character
		NameError::Character(c) => t("A name can't contain {character}. These aren't allowed: \\ / : * ? \" < > |")
			.replace("{character}", &c.to_string()),
		// TRANSLATORS: Error when a new name is reserved by Windows; {name} is the reserved part, such as CON
		NameError::Reserved(name) => t("{name} is a name Windows reserves for devices.").replace("{name}", name),
	}
}

/// The views saved at the last exit, or the default two: the drive list and the user's folder.
fn initial_views(state: &AppState) -> Vec<View> {
	if !state.config.views.is_empty() {
		return state.config.views.iter().map(View::from_config).collect();
	}
	[Location::Drives, Location::Folder(paths::user_profile())]
		.into_iter()
		.enumerate()
		.map(|(i, start)| View::new(default_view_name(i + 1), start.clone(), start))
		.collect()
}

#[expect(clippy::literal_string_with_formatting_args, reason = "named placeholders, which translators can move")]
fn default_view_name(number: usize) -> String {
	// TRANSLATORS: Default name of a view; {number} counts from 1. Lower case, as it follows the folder name: "Downloads, view 1"
	t("view {number}").replace("{number}", &number.to_string())
}
