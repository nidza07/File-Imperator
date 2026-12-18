//! Startup: config, translations, the main window, and the single-instance door.

use std::{
	cell::{Cell, RefCell},
	path::PathBuf,
	rc::Rc,
};

use fi_core::{config::Config, paths, undo::History};
use wxdragon::{app, prelude::*};

use crate::{main_window::MainWindow, translations};

/// The app's state, owned by the UI thread for the life of the event loop.
pub struct AppState {
	pub config: Config,
	pub config_path: Option<PathBuf>,
	/// Undo and Redo, for every view.
	pub history: History,
}

impl AppState {
	/// Writes the config, logging rather than failing: losing settings is better than losing the app.
	pub fn save_config(&self) {
		let Some(path) = &self.config_path else {
			tracing::warn!("APPDATA isn't set, so settings aren't saved");
			return;
		};
		match self.config.save(path) {
			Ok(()) => tracing::debug!(path = %path.display(), "settings saved"),
			Err(e) => tracing::error!(path = %path.display(), error = %e, "couldn't save settings"),
		}
	}
}

thread_local! {
	/// The main frame, for callbacks posted to the UI thread from elsewhere.
	static MAIN_FRAME: Cell<Option<Frame>> = const { Cell::new(None) };
}

pub fn start(door: Option<doorbell::Door>) {
	let config_path = paths::config_file();
	let config = config_path.as_deref().map(Config::load_or_default).unwrap_or_default();
	translations::init(&config.language);
	let state = Rc::new(RefCell::new(AppState { config, config_path, history: History::default() }));
	let window = MainWindow::new(&state);
	app::set_top_window(&window.frame());
	MAIN_FRAME.set(Some(window.frame()));
	window.show();
	if let Some(door) = door {
		// Another copy was started: it has nothing to open yet, so bring this one to the front.
		door.listen(|_message| wx_utils::post_to_ui(bring_to_front));
	}
	// The window's callbacks hold what they need; the rest lives until the event loop ends.
	let _ = Box::leak(Box::new(window));
}

fn bring_to_front() {
	let Some(frame) = MAIN_FRAME.get() else { return };
	tracing::info!("another copy was started; coming to the front");
	if frame.is_iconized() {
		frame.iconize(false);
	}
	frame.raise();
	frame.request_user_attention(UserAttentionFlag::Info);
}
