//! The menu bar. Each label carries its shortcut after a tab, which also makes it a keyboard accelerator.

use patois::t;
use wx_utils::{menu_label, set_menu_item_label};
use wxdragon::prelude::*;

pub const ID_QUIT: i32 = ID_EXIT;
wx_utils::seq_ids!(1000 => ID_GO, ID_NEW_VIEW, ID_RENAME_VIEW, ID_CLOSE_VIEW, ID_NEW_FILE, ID_NEW_FOLDER, ID_COMMAND_PROMPT, ID_SETTINGS, ID_RENAME, ID_UNDO, ID_REDO, ID_CUT, ID_COPY, ID_PASTE, ID_COPY_PATH, ID_DELETE, ID_DELETE_PERMANENTLY);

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
	// TRANSLATORS: File menu item that makes a folder in the current folder, its name then opened for editing in the list
	add(ID_NEW_FOLDER, t("New f&older"), "Ctrl+Shift+N");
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
	for (id, label, shortcut) in edit_items() {
		if id == ID_CUT || id == ID_RENAME {
			edit.append_separator();
		}
		let _ = edit.append(id, &menu_label(&label, shortcut), "", ItemKind::Normal);
	}
	// TRANSLATORS: Top-level "File" menu in the menu bar
	let file_title = t("&File");
	// TRANSLATORS: Top-level "Edit" menu in the menu bar
	let edit_title = t("&Edit");
	MenuBar::builder().append(file, &file_title).append(edit, &edit_title).build()
}

/// The Edit menu's items, in order, with their shortcuts.
fn edit_items() -> [(i32, String, &'static str); 9] {
	[
		// TRANSLATORS: Edit menu item that undoes the last file operation (rename, copy, move, delete...)
		(ID_UNDO, t("&Undo"), "Ctrl+Z"),
		// TRANSLATORS: Edit menu item that redoes the last undone file operation
		(ID_REDO, t("&Redo"), "Ctrl+Y"),
		// TRANSLATORS: Edit menu item that cuts the selected items to the clipboard, to move them when pasted
		(ID_CUT, t("Cu&t"), "Ctrl+X"),
		// TRANSLATORS: Edit menu item that copies the selected items to the clipboard
		(ID_COPY, t("&Copy"), "Ctrl+C"),
		// TRANSLATORS: Edit menu item that pastes items from the clipboard into the current folder
		(ID_PASTE, t("&Paste"), "Ctrl+V"),
		// TRANSLATORS: Edit menu item that copies the full paths of the selected items as text
		(ID_COPY_PATH, t("Copy p&ath"), "Ctrl+Shift+C"),
		// TRANSLATORS: Edit menu item that edits the focused item's name in place
		(ID_RENAME, t("Rena&me"), "F2"),
		// TRANSLATORS: Edit menu item that sends the selected items to the Recycle Bin
		(ID_DELETE, t("&Delete"), "Delete"),
		// TRANSLATORS: Edit menu item that deletes the selected items for good, without the Recycle Bin
		(ID_DELETE_PERMANENTLY, t("Delete &permanently..."), "Shift+Delete"),
	]
}

/// While a name is edited in place, the Edit menu's shortcuts that are also editing keys (Ctrl+C, Delete...) are
/// taken off, so they reach the edit box; `editing` false puts them back.
pub fn set_editing(menu_bar: &MenuBar, editing: bool) {
	for (id, label, shortcut) in edit_items() {
		if id != ID_COPY_PATH && id != ID_RENAME {
			set_menu_item_label(menu_bar, id, &label, if editing { "" } else { shortcut });
		}
	}
}
