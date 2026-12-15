//! The main frame: the views side by side, the menu bar, and the hidden live region.

use std::{cell::RefCell, rc::Rc};

use fi_core::{listing::ListOptions, location::Location, paths, view::View};
use patois::t;
use wxdragon::{event::window_events::KeyboardEvent, prelude::*};

use crate::{app::AppState, menu, view_pane::ViewPane};

pub struct MainWindow {
	frame: Frame,
	views: Rc<RefCell<Vec<Rc<ViewPane>>>>,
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
		let views: Vec<Rc<ViewPane>> = initial_views(&state.borrow())
			.into_iter()
			.map(|view| {
				let pane = ViewPane::new(panel, view, options, live_region, Rc::clone(state));
				sizer.add(&pane.list(), 1, SizerFlag::Expand | SizerFlag::All, 4);
				pane
			})
			.collect();
		panel.set_sizer(sizer, true);
		frame.centre();
		let views = Rc::new(RefCell::new(views));
		{
			let views = Rc::clone(&views);
			panel.on_size(move |event| {
				// Lay the lists out first, so each column fits its list's new width.
				panel.layout();
				for view in views.borrow().iter() {
					view.fit_column();
				}
				event.skip(true);
			});
		}

		frame.on_menu(move |event| {
			if event.get_id() == menu::ID_QUIT {
				frame.close(false);
			}
		});
		{
			let views = Rc::clone(&views);
			frame.on_char_hook(move |event| {
				if let WindowEventData::Keyboard(key) = &event
					&& on_key(&views.borrow(), key)
				{
					event.skip(false);
					return;
				}
				event.skip(true);
			});
		}
		{
			let state = Rc::clone(state);
			let views = Rc::clone(&views);
			frame.on_close(move |event| {
				let mut state = state.borrow_mut();
				state.config.views = views.borrow().iter().map(|v| v.to_config()).collect();
				state.save_config();
				for view in views.borrow().iter() {
					view.close();
				}
				event.skip(true);
			});
		}
		Self { frame, views }
	}

	pub fn frame(&self) -> Frame {
		self.frame
	}

	pub fn show(&self) {
		self.frame.show(true);
		if let Some(first) = self.views.borrow().first() {
			first.focus();
		}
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

/// Keys for the views: Tab and Shift+Tab move between them, and the focused one gets the rest.
fn on_key(views: &[Rc<ViewPane>], key: &KeyboardEvent) -> bool {
	let Some(focused) = views.iter().position(|v| v.has_focus()) else { return false };
	if key.get_key_code() == Some(WXK_TAB) && !key.control_down() && !key.alt_down() {
		let count = views.len();
		let next = if key.shift_down() { (focused + count - 1) % count } else { (focused + 1) % count };
		views[next].focus();
		return true;
	}
	views[focused].on_key(key)
}
