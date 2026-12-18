#![cfg_attr(not(test), windows_subsystem = "windows")]

patois::embed_domain!();
patois::embed_wx_translations!();

mod app;
mod dialogs;
mod main_window;
mod menu;
mod operations;
mod translations;
mod view_pane;

use std::path::PathBuf;

use doorbell::Ring;
use fi_core::paths;
use logkeeper::{Level, Logkeeper};
use wxdragon::prelude::{Appearance, set_appearance};

/// The name a second copy finds the running one by.
const INSTANCE_NAME: &str = "file-imperator";

fn main() {
	// Before logging or wxWidgets start, so a second copy brings the first to the front and exits without touching its log.
	let door = match doorbell::ring(INSTANCE_NAME, &[] as &[&str]) {
		Ok(Ring::Delivered) => return,
		Ok(Ring::First(door)) => Some(door),
		Err(e) => {
			eprintln!("couldn't check for a running copy: {e}");
			None
		}
	};
	let log_dir = paths::config_dir().unwrap_or_else(|| PathBuf::from("."));
	let _log_guard = Logkeeper::new(log_dir, "file-imperator")
		.with_crates(["file_imperator", "fi_core", "wx_utils"])
		.init(Level::Debug);
	tracing::info!(version = env!("CARGO_PKG_VERSION"), "starting");
	if door.is_none() {
		tracing::warn!("single-instance check failed, so a second copy may start");
	}
	let _ = wxdragon::main(move |_app| {
		let _ = set_appearance(Appearance::System);
		app::start(door);
	});
	tracing::info!("event loop ended");
}
