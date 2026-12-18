//! Explorer's own behaviour for items: opening with the file association, the shell context menu and its New
//! submenu, and the command prompt.
//!
//! Everything here runs on a thread with COM in a single-threaded apartment, as the UI thread is. [`open`] sets
//! that up itself, so it can run on a background thread.

use std::{cell::RefCell, io, path::Path, ptr};

use windows::{
	Win32::{
		Foundation::{ERROR_CANCELLED, HWND, LPARAM, LRESULT, POINT, WPARAM},
		System::Com::{
			CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
			CoUninitialize, IDataObject,
		},
		UI::{
			Shell::{
				BHID_SFObject, BHID_SFUIObject, CLSID_NewMenu, CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO,
				CMINVOKECOMMANDINFOEX, Common::ITEMIDLIST, DefSubclassProc, GCS_VERBW, IContextMenu, IContextMenu2,
				IContextMenu3, ILFree, IShellExtInit, IShellFolder, IShellItem, RemoveWindowSubclass, SEE_MASK_NOASYNC,
				SHCreateItemFromParsingName, SHCreateShellItemArrayFromIDLists, SHELLEXECUTEINFOW, SHParseDisplayName,
				SetWindowSubclass, ShellExecuteExW,
			},
			WindowsAndMessaging::{
				CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemInfoW, HMENU, MENUITEMINFOW, MFT_SEPARATOR,
				MIIM_FTYPE, MIIM_ID, MIIM_STRING, MIIM_SUBMENU, SW_SHOWNORMAL, TPM_RETURNCMD, TPM_RIGHTBUTTON,
				TrackPopupMenuEx, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR,
			},
		},
	},
	core::{Error, Interface, PCSTR, PCWSTR, PSTR, PWSTR},
};

use crate::config::SecondaryAction;

/// `CMIC_MASK_UNICODE`, which the windows crate leaves out: the W fields of `CMINVOKECOMMANDINFOEX` are filled in.
const CMIC_MASK_UNICODE: u32 = 0x4000;
/// The verb of the New menu's Folder command (`CMDSTR_NEWFOLDER`).
pub const NEW_FOLDER_VERB: &str = "NewFolder";
/// The first menu id handed to a context menu; 0 means nothing was chosen.
const FIRST_ID: u32 = 1;
const LAST_ID: u32 = 0x7FFF;

/// Opens `path` as Explorer does on a double click: with its file association, or asking which app to use.
/// Blocks until the app is started or the user has answered, so call it off the UI thread.
pub fn open(path: &Path, owner: HWND) -> io::Result<()> {
	let _com = ComApartment::enter();
	let file = wide(&path.as_os_str().to_string_lossy());
	let directory = path.parent().map(|p| wide(&p.as_os_str().to_string_lossy()));
	let mut info = SHELLEXECUTEINFOW {
		cbSize: size_of_u32::<SHELLEXECUTEINFOW>(),
		// Wait for the shell to finish with the call: this thread may end soon after.
		fMask: SEE_MASK_NOASYNC,
		hwnd: owner,
		lpFile: PCWSTR(file.as_ptr()),
		lpDirectory: directory.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
		nShow: SW_SHOWNORMAL.0,
		..Default::default()
	};
	// SAFETY: `info` is filled in as the call expects; the strings it points to outlive the call.
	match unsafe { ShellExecuteExW(&raw mut info) } {
		// The user closed the "How do you want to open this file?" dialog.
		Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
		result => Ok(result?),
	}
}

/// Opens a command prompt in `folder`, as administrator when `elevated` (Windows asks first).
/// Blocks until it has started or the user has said no, so call it off the UI thread.
pub fn open_command_prompt(folder: &Path, elevated: bool, owner: HWND) -> io::Result<()> {
	let _com = ComApartment::enter();
	let folder_text = folder.as_os_str().to_string_lossy();
	// An elevated prompt starts in System32 whatever folder it's given, and cmd can't start in a network folder,
	// so it moves there itself: pushd gives a network folder a temporary drive letter.
	let parameters = wide(&format!("/k pushd \"{folder_text}\""));
	let directory = wide(&folder_text);
	let verb = wide("runas");
	let file = wide("cmd.exe");
	let mut info = SHELLEXECUTEINFOW {
		cbSize: size_of_u32::<SHELLEXECUTEINFOW>(),
		fMask: SEE_MASK_NOASYNC,
		hwnd: owner,
		lpVerb: if elevated { PCWSTR(verb.as_ptr()) } else { PCWSTR::null() },
		lpFile: PCWSTR(file.as_ptr()),
		lpParameters: PCWSTR(parameters.as_ptr()),
		lpDirectory: PCWSTR(directory.as_ptr()),
		nShow: SW_SHOWNORMAL.0,
		..Default::default()
	};
	// SAFETY: `info` is filled in as the call expects; the strings it points to outlive the call.
	match unsafe { ShellExecuteExW(&raw mut info) } {
		// The user said no to running it as administrator.
		Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
		result => Ok(result?),
	}
}

/// A context-menu command, as settings store a secondary action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuCommand {
	/// The canonical verb, such as "open" or "edit"; empty when the command has none.
	pub verb: String,
	/// The menu text, without its access key: "Edit with Notepad++".
	pub label: String,
}

/// A shell context menu, filled in and ready to show or search.
pub struct ContextMenu {
	menu: IContextMenu,
	popup: HMENU,
	/// The menu shown: `popup`, or for the New menu, its one submenu.
	shown: HMENU,
	/// Where commands run: the folder the items are in, or the folder whose background this is.
	directory: Option<Vec<u16>>,
}

impl ContextMenu {
	/// The menu for `items`, which are all in one folder (or are all drive roots).
	pub fn for_items(items: &[&Path]) -> io::Result<Self> {
		if items.is_empty() {
			return Err(io::Error::new(io::ErrorKind::InvalidInput, "no items for a context menu"));
		}
		let mut ids = Vec::with_capacity(items.len());
		let result = (|| {
			for item in items {
				let name = wide(&item.as_os_str().to_string_lossy());
				let mut id: *mut ITEMIDLIST = ptr::null_mut();
				// SAFETY: `name` is NUL-terminated; `id` receives an ID list, freed below.
				unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &raw mut id, 0, None) }?;
				ids.push(id.cast_const());
			}
			// SAFETY: every ID list in `ids` is valid.
			let array = unsafe { SHCreateShellItemArrayFromIDLists(&ids) }?;
			// SAFETY: no bind context is needed.
			let menu: IContextMenu = unsafe { array.BindToHandler(None, &BHID_SFUIObject) }?;
			Ok::<_, Error>(menu)
		})();
		for id in ids {
			// SAFETY: each was allocated by SHParseDisplayName and is no longer used.
			unsafe { ILFree(Some(id)) };
		}
		let directory = items[0].parent().map(|p| wide(&p.as_os_str().to_string_lossy()));
		Self::fill(result?, directory)
	}

	/// The menu for the empty space of `folder`: New, Paste, Properties and so on.
	pub fn for_background(folder: &Path, owner: HWND) -> io::Result<Self> {
		let name = wide(&folder.as_os_str().to_string_lossy());
		// SAFETY: `name` is NUL-terminated; no bind context is needed.
		let item: IShellItem = unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }?;
		// SAFETY: as above.
		let shell_folder: IShellFolder = unsafe { item.BindToHandler(None, &BHID_SFObject) }?;
		// SAFETY: `owner` is a window of this thread.
		let menu: IContextMenu = unsafe { shell_folder.CreateViewObject(owner) }?;
		Self::fill(menu, Some(name))
	}

	fn fill(menu: IContextMenu, directory: Option<Vec<u16>>) -> io::Result<Self> {
		// SAFETY: no arguments.
		let popup = unsafe { CreatePopupMenu() }?;
		// SAFETY: `popup` is an empty menu for the handler to fill, with ids in the range given.
		let filled = unsafe { menu.QueryContextMenu(popup, 0, FIRST_ID, LAST_ID, CMF_NORMAL) };
		let this = Self { menu, popup, shown: popup, directory };
		filled.ok()?;
		Ok(this)
	}

	/// Explorer's New menu for `folder`: Folder, Shortcut, Text Document and the rest.
	pub fn for_new(folder: &Path) -> io::Result<Self> {
		let name = wide(&folder.as_os_str().to_string_lossy());
		let mut id: *mut ITEMIDLIST = ptr::null_mut();
		// SAFETY: `name` is NUL-terminated; `id` receives an ID list, freed below.
		unsafe { SHParseDisplayName(PCWSTR(name.as_ptr()), None, &raw mut id, 0, None) }?;
		let menu = (|| {
			// SAFETY: plain object creation.
			let init: IShellExtInit = unsafe { CoCreateInstance(&CLSID_NewMenu, None, CLSCTX_INPROC_SERVER) }?;
			// SAFETY: `id` is a valid ID list; the handler keeps its own copy.
			unsafe { init.Initialize(Some(id.cast_const()), None::<&IDataObject>, None) }?;
			init.cast::<IContextMenu>()
		})();
		// SAFETY: allocated by SHParseDisplayName and no longer used.
		unsafe { ILFree(Some(id.cast_const())) };
		let mut this = Self::fill(menu?, Some(name))?;
		// The handler adds one item, "New", whose submenu holds the commands.
		let submenu = (0..item_count(this.popup))
			.find_map(|position| item_info(this.popup, position).map(|(info, _)| (position, info.hSubMenu)))
			.filter(|(_, submenu)| !submenu.is_invalid());
		let Some((position, submenu)) = submenu else {
			return Err(io::Error::other("the New menu has no commands"));
		};
		this.init_submenu(submenu, position);
		this.shown = submenu;
		Ok(this)
	}

	/// Shows the menu at `point` (screen coordinates), owned by `owner`, and runs the command chosen.
	/// Returns whether one was.
	pub fn show(&self, owner: HWND, point: POINT) -> io::Result<bool> {
		match self.track(owner, point) {
			Some(id) => self.invoke(id, owner, point).map(|()| true),
			None => Ok(false),
		}
	}

	/// Shows the menu, returning the id of the command chosen, if any.
	pub fn track(&self, owner: HWND, point: POINT) -> Option<u32> {
		let _forwarding = Forwarding::start(owner, &self.menu);
		// SAFETY: `popup` is a valid menu and `owner` a window of this thread.
		let chosen =
			unsafe { TrackPopupMenuEx(self.shown, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, point.x, point.y, owner, None) }
				.0;
		u32::try_from(chosen).ok().filter(|&id| id >= FIRST_ID)
	}

	/// The verb and text of the command with menu id `id`.
	pub fn command(&self, id: u32) -> MenuCommand {
		MenuCommand { verb: self.verb(id), label: self.find_label(self.popup, id).unwrap_or_default() }
	}

	/// The id of the command `action` names: by its verb if it has one, else by its menu text.
	pub fn find(&self, action: &SecondaryAction) -> Option<u32> {
		let mut ids = Vec::new();
		self.collect(self.popup, &mut ids);
		ids.into_iter().find_map(|(id, text)| {
			let found = if action.verb.is_empty() {
				same_label(&text, &action.label)
			} else {
				self.verb(id).eq_ignore_ascii_case(&action.verb)
			};
			found.then_some(id)
		})
	}

	/// Runs the command whose canonical verb is `verb`, such as [`NEW_FOLDER_VERB`] in the New menu, without showing
	/// the menu.
	pub fn run_verb(&self, verb: &str, owner: HWND, point: POINT) -> io::Result<()> {
		let action = SecondaryAction { verb: verb.to_string(), label: String::new() };
		let id = self
			.find(&action)
			.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no \"{verb}\" command in the menu")))?;
		self.invoke(id, owner, point)
	}

	/// Runs the command with menu id `id`.
	pub fn invoke(&self, id: u32, owner: HWND, point: POINT) -> io::Result<()> {
		let offset = (id - FIRST_ID) as usize;
		let info = CMINVOKECOMMANDINFOEX {
			cbSize: size_of_u32::<CMINVOKECOMMANDINFOEX>(),
			fMask: CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE,
			hwnd: owner,
			// MAKEINTRESOURCE: a command given by its offset rather than its verb.
			lpVerb: PCSTR(offset as *const u8),
			lpVerbW: PCWSTR(offset as *const u16),
			lpDirectoryW: self.directory.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
			nShow: SW_SHOWNORMAL.0,
			ptInvoke: point,
			..Default::default()
		};
		// SAFETY: CMINVOKECOMMANDINFOEX begins with CMINVOKECOMMANDINFO, and cbSize says which it is.
		match unsafe { self.menu.InvokeCommand((&raw const info).cast::<CMINVOKECOMMANDINFO>()) } {
			// The command asked something and the user said no.
			Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
			result => Ok(result?),
		}
	}

	fn verb(&self, id: u32) -> String {
		let mut buffer = [0u16; 256];
		// SAFETY: with GCS_VERBW the buffer is UTF-16, its length given in characters.
		let result = unsafe {
			self.menu.GetCommandString(
				(id - FIRST_ID) as usize,
				GCS_VERBW,
				None,
				PSTR(buffer.as_mut_ptr().cast()),
				u32::try_from(buffer.len()).expect("a small buffer"),
			)
		};
		if result.is_err() {
			return String::new();
		}
		from_wide(&buffer)
	}

	/// Every command in `menu` and its submenus, with its text.
	fn collect(&self, menu: HMENU, out: &mut Vec<(u32, String)>) {
		for position in 0..item_count(menu) {
			let Some((info, text)) = item_info(menu, position) else { continue };
			if info.fType.0 & MFT_SEPARATOR.0 != 0 {
				continue;
			}
			if info.hSubMenu.is_invalid() {
				if (FIRST_ID..=LAST_ID).contains(&info.wID) {
					out.push((info.wID, text));
				}
			} else {
				// Submenus such as "Open with" are filled in only when they're about to open.
				self.init_submenu(info.hSubMenu, position);
				self.collect(info.hSubMenu, out);
			}
		}
	}

	fn find_label(&self, menu: HMENU, id: u32) -> Option<String> {
		let mut ids = Vec::new();
		self.collect(menu, &mut ids);
		ids.into_iter().find(|(found, _)| *found == id).map(|(_, text)| strip_access_key(&text))
	}

	fn init_submenu(&self, submenu: HMENU, position: u32) {
		let (wparam, lparam) = (WPARAM(submenu.0 as usize), LPARAM(isize::try_from(position).unwrap_or_default()));
		forward_menu_message(&self.menu, WM_INITMENUPOPUP, wparam, lparam);
	}
}

impl Drop for ContextMenu {
	fn drop(&mut self) {
		// SAFETY: the menu was made by CreatePopupMenu and is no longer shown.
		let _ = unsafe { DestroyMenu(self.popup) };
	}
}

fn item_count(menu: HMENU) -> u32 {
	// SAFETY: `menu` is a valid menu.
	u32::try_from(unsafe { GetMenuItemCount(Some(menu)) }).unwrap_or(0)
}

fn item_info(menu: HMENU, position: u32) -> Option<(MENUITEMINFOW, String)> {
	let mut text = [0u16; 512];
	let mut info = MENUITEMINFOW {
		cbSize: size_of_u32::<MENUITEMINFOW>(),
		fMask: MIIM_ID | MIIM_SUBMENU | MIIM_STRING | MIIM_FTYPE,
		dwTypeData: PWSTR(text.as_mut_ptr()),
		cch: u32::try_from(text.len() - 1).expect("a small buffer"),
		..Default::default()
	};
	// SAFETY: `info` asks for what its mask says, into `text`.
	unsafe { GetMenuItemInfoW(menu, position, true, &raw mut info) }.ok()?;
	Some((info, from_wide(&text)))
}

thread_local! {
	/// The context menu being shown on this thread, which gets the owner window's menu messages.
	static SHOWING: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

/// While a context menu is shown, passes the owner window's menu messages to it, so submenus such as
/// "Send to" fill in and draw their icons.
struct Forwarding {
	owner: HWND,
}

const SUBCLASS_ID: usize = 0x4649_4D45; // "FIME"

impl Forwarding {
	fn start(owner: HWND, menu: &IContextMenu) -> Self {
		SHOWING.set(Some(menu.clone()));
		// SAFETY: `owner` is a window of this thread; the subclass is removed when this is dropped.
		let _ = unsafe { SetWindowSubclass(owner, Some(forward), SUBCLASS_ID, 0) };
		Self { owner }
	}
}

impl Drop for Forwarding {
	fn drop(&mut self) {
		// SAFETY: removes the subclass added in `start`.
		let _ = unsafe { RemoveWindowSubclass(self.owner, Some(forward), SUBCLASS_ID) };
		SHOWING.set(None);
	}
}

unsafe extern "system" fn forward(
	window: HWND,
	message: u32,
	wparam: WPARAM,
	lparam: LPARAM,
	_id: usize,
	_data: usize,
) -> LRESULT {
	// WM_DRAWITEM and WM_MEASUREITEM are for menus only when wParam is 0; otherwise they're for a control.
	let for_menu = match message {
		WM_INITMENUPOPUP | WM_MENUCHAR => true,
		WM_DRAWITEM | WM_MEASUREITEM => wparam.0 == 0,
		_ => false,
	};
	if for_menu
		&& let Some(menu) = SHOWING.with_borrow(Clone::clone)
		&& let Some(result) = forward_menu_message(&menu, message, wparam, lparam)
	{
		return result;
	}
	// SAFETY: passes the message on to the window's own procedure.
	unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// Gives a menu message to the context menu, returning its result if it handled it.
fn forward_menu_message(menu: &IContextMenu, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
	if let Ok(menu) = menu.cast::<IContextMenu3>() {
		let mut result = LRESULT(0);
		// SAFETY: the message is one the menu's owner received.
		unsafe { menu.HandleMenuMsg2(message, wparam, lparam, Some(&raw mut result)) }.ok()?;
		Some(result)
	} else if let Ok(menu) = menu.cast::<IContextMenu2>() {
		// SAFETY: as above.
		unsafe { menu.HandleMenuMsg(message, wparam, lparam) }.ok()?;
		Some(LRESULT(0))
	} else {
		None
	}
}

/// Menu text without its access key or accelerator: "&Open with" and "Open with(&H)" become "Open with".
pub fn strip_access_key(text: &str) -> String {
	let text = text.split('\t').next().unwrap_or_default();
	// An access key in brackets after the text, as East Asian menus have it: "Open with(&H)".
	let text = match text.rfind("(&") {
		Some(at) if text.ends_with(')') && text.len() - at <= 5 => &text[..at],
		_ => text,
	};
	let mut out = String::with_capacity(text.len());
	let mut chars = text.chars().peekable();
	while let Some(c) = chars.next() {
		if c == '&' {
			// "&&" is a literal ampersand.
			if chars.peek() == Some(&'&') {
				out.push('&');
				chars.next();
			}
		} else {
			out.push(c);
		}
	}
	out.trim().to_string()
}

/// Whether menu text `text` is the command stored as `label`, ignoring access keys and case.
pub fn same_label(text: &str, label: &str) -> bool {
	strip_access_key(text).to_lowercase() == strip_access_key(label).to_lowercase()
}

/// COM in a single-threaded apartment for this thread, while this lives.
pub(crate) struct ComApartment {
	entered: bool,
}

impl ComApartment {
	pub(crate) fn enter() -> Self {
		// SAFETY: no reserved pointer; balanced in Drop when it succeeds.
		let entered = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.is_ok();
		Self { entered }
	}
}

impl Drop for ComApartment {
	fn drop(&mut self) {
		if self.entered {
			// SAFETY: balances the successful CoInitializeEx, on the same thread.
			unsafe { CoUninitialize() };
		}
	}
}

fn size_of_u32<T>() -> u32 {
	u32::try_from(size_of::<T>()).expect("a small structure")
}

fn wide(s: &str) -> Vec<u16> {
	s.encode_utf16().chain([0]).collect()
}

fn from_wide(buffer: &[u16]) -> String {
	let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
	String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
	use std::fs;

	use super::*;

	#[test]
	fn access_keys_are_stripped() {
		assert_eq!(strip_access_key("&Open"), "Open");
		assert_eq!(strip_access_key("Open &with"), "Open with");
		assert_eq!(strip_access_key("Tom && Jerry"), "Tom & Jerry");
		assert_eq!(strip_access_key("Open with(&H)"), "Open with");
		assert_eq!(strip_access_key("Cu&t\tCtrl+X"), "Cut");
		assert_eq!(strip_access_key("Edit with &Notepad++"), "Edit with Notepad++");
	}

	#[test]
	fn labels_match_without_access_keys_or_case() {
		assert!(same_label("Edit with &Notepad++", "Edit with Notepad++"));
		assert!(same_label("&Print", "print"));
		assert!(!same_label("&Print", "Preview"));
	}

	#[test]
	fn a_file_has_a_context_menu() {
		let _com = ComApartment::enter();
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("a.txt");
		fs::write(&path, "").unwrap();
		let menu = ContextMenu::for_items(&[path.as_path()]).unwrap();
		let mut ids = Vec::new();
		menu.collect(menu.popup, &mut ids);
		assert!(!ids.is_empty());
		// Every file can be opened; its verb is "open".
		let open = SecondaryAction { verb: "open".into(), label: String::new() };
		assert!(menu.find(&open).is_some(), "{ids:?}");
	}

	#[test]
	fn a_folder_has_a_new_menu() {
		let _com = ComApartment::enter();
		let dir = tempfile::tempdir().unwrap();
		let menu = ContextMenu::for_new(dir.path()).unwrap();
		menu.run_verb(NEW_FOLDER_VERB, HWND::default(), POINT::default()).unwrap();
		let made: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().path()).collect();
		assert!(made.len() == 1 && made[0].is_dir(), "{made:?}");
	}
}
