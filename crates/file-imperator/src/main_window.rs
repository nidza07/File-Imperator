//! The main frame. Views come in phase 1; for now it holds the menu bar and the live region.

use std::{cell::RefCell, rc::Rc};

use patois::t;
use wxdragon::prelude::*;

use crate::{app::AppState, menu};

pub struct MainWindow {
	frame: Frame,
	/// Hidden; polite announcements go through it.
	live_region: StaticText,
}

impl MainWindow {
	pub fn new(state: &Rc<RefCell<AppState>>) -> Self {
		// TRANSLATORS: Main window title
		let frame = Frame::builder().with_title(&t("File Imperator")).with_size(Size::new(900, 650)).build();
		frame.set_menu_bar(menu::create_menu_bar());
		let panel = Panel::builder(&frame).build();
		let sizer = BoxSizer::builder(Orientation::Vertical).build();
		let live_region = StaticText::builder(&panel).with_label("").with_size(Size::new(0, 0)).build();
		live_region.show(false);
		if !live_region::set_live_region(&live_region) {
			tracing::warn!("couldn't make the live region; announcements won't be spoken");
		}
		panel.set_sizer(sizer, true);
		frame.centre();
		frame.on_menu(move |event| {
			if event.get_id() == menu::ID_QUIT {
				frame.close(false);
			}
		});
		let state = Rc::clone(state);
		frame.on_close(move |event| {
			state.borrow().save_config();
			event.skip(true);
		});
		Self { frame, live_region }
	}

	pub fn frame(&self) -> Frame {
		self.frame
	}

	pub fn show(&self) {
		self.frame.show(true);
	}

	/// Speaks `message` without interrupting speech in progress.
	#[expect(dead_code, reason = "used from phase 1 on")]
	pub fn announce(&self, message: &str) {
		live_region::announce_with_priority(self.live_region, message, live_region::Priority::Low);
	}
}
