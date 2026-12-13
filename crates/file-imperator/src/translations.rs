//! The app's language: patois for our strings, plus the wxWidgets stock strings.

use std::sync::{Mutex, OnceLock};

use patois::wx::WxTranslationManager;

use crate::WxStdCatalogLoader;

/// The gettext domain, which names `po/file-imperator.pot`.
pub const DOMAIN: &str = "file-imperator";

fn manager() -> &'static Mutex<WxTranslationManager> {
	static MANAGER: OnceLock<Mutex<WxTranslationManager>> = OnceLock::new();
	MANAGER.get_or_init(|| Mutex::new(WxTranslationManager::new(DOMAIN)))
}

/// Picks the system language, then `preferred` when it's set and available. Call before any window is made.
pub fn init(preferred: &str) {
	let mut manager = manager().lock().unwrap();
	manager.initialize(WxStdCatalogLoader);
	if !preferred.is_empty() {
		if manager.is_language_available(preferred) {
			manager.set_language(preferred, WxStdCatalogLoader);
		} else {
			tracing::warn!(language = preferred, "configured language not available");
		}
	}
	tracing::info!(language = %manager.current_language(), "translations initialized");
}
