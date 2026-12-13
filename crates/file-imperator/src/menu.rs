//! The menu bar. Items are added by later phases; each label carries its shortcut after a tab.

use patois::t;
use wxdragon::prelude::*;

pub const ID_QUIT: i32 = ID_EXIT;

pub fn create_menu_bar() -> MenuBar {
	let file = Menu::builder().build();
	// TRANSLATORS: File menu item that closes the app
	let _ = file.append(ID_QUIT, &format!("{}\tAlt+F4", t("&Quit")), "", ItemKind::Normal);
	let edit = Menu::builder().build();
	// TRANSLATORS: Top-level "File" menu in the menu bar
	let file_title = t("&File");
	// TRANSLATORS: Top-level "Edit" menu in the menu bar
	let edit_title = t("&Edit");
	MenuBar::builder().append(file, &file_title).append(edit, &edit_title).build()
}
