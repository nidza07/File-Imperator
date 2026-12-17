//! The menu bar. Each label carries its shortcut after a tab, which also makes it a keyboard accelerator.

use patois::t;
use wx_utils::menu_label;
use wxdragon::prelude::*;

pub const ID_QUIT: i32 = ID_EXIT;
wx_utils::seq_ids!(1000 => ID_GO, ID_NEW_VIEW, ID_RENAME_VIEW, ID_CLOSE_VIEW, ID_NEW_FILE, ID_NEW_FOLDER, ID_COMMAND_PROMPT, ID_SETTINGS);

pub fn create_menu_bar() -> MenuBar {
	let file = Menu::builder().build();
	let add = |id: i32, label: String, shortcut: &str| {
		let _ = file.append(id, &menu_label(&label, shortcut), "", ItemKind::Normal);
	};
	// TRANSLATORS: File menu item that asks for a folder or file to open in the current view
	add(ID_GO, t("&Go..."), "Ctrl+L");
	file.append_separator();
	// TRANSLATORS: File menu item that adds a view
	add(ID_NEW_VIEW, t("New &view"), "Ctrl+T");
	// TRANSLATORS: File menu item that renames the current view
	add(ID_RENAME_VIEW, t("&Rename view..."), "Ctrl+R");
	// TRANSLATORS: File menu item that closes the current view
	add(ID_CLOSE_VIEW, t("&Close view"), "Ctrl+W");
	file.append_separator();
	// TRANSLATORS: File menu item that shows Windows' New menu (text document, shortcut...) for the current folder
	add(ID_NEW_FILE, t("New &file..."), "Ctrl+N");
	// TRANSLATORS: File menu item that makes a folder in the current folder
	add(ID_NEW_FOLDER, t("New f&older..."), "Ctrl+Shift+N");
	file.append_separator();
	// TRANSLATORS: File menu item that opens a command prompt in the current folder. Held Shift or Ctrl opens it as administrator.
	add(ID_COMMAND_PROMPT, t("Open command &prompt here"), "");
	file.append_separator();
	// TRANSLATORS: File menu item that opens the settings
	add(ID_SETTINGS, t("&Settings..."), "Ctrl+,");
	file.append_separator();
	// TRANSLATORS: File menu item that closes the app
	add(ID_QUIT, t("&Quit"), "Alt+F4");
	let edit = Menu::builder().build();
	// TRANSLATORS: Top-level "File" menu in the menu bar
	let file_title = t("&File");
	// TRANSLATORS: Top-level "Edit" menu in the menu bar
	let edit_title = t("&Edit");
	MenuBar::builder().append(file, &file_title).append(edit, &edit_title).build()
}
