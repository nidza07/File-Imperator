# File Imperator: requirements

The full feature spec. The plan's checkboxes track progress against this.

## Accessibility rules (apply to everything)
- Native wxDragon controls only; every control has an accessible name.
- Messages that a native control can't convey go through a **polite** live region (live-region crate), so speech is never interrupted.
- Lists whose items change in place (refresh, rename) update only the rows that changed, so unchanged items aren't re-announced.
- Every string is translatable (patois, gettext `.po` files with plural forms).

## Main window

### Views
- At start there are two views:
  - View 1: the list of drives (configurable starting location).
  - View 2: the user profile folder (configurable starting location).
- Each view is a list of the contents of its current folder, or of the drives. Views work independently.
- The drive list shows every drive that can be accessed, one item each as "<drive letter>: <drive label>" (e.g. "C: Local Disk"). Enter opens the drive's root folder. Its accessible label is "Drives, <view name>".
- The user can add views (Ctrl+T) and close them (Ctrl+W).
- Tab moves to the next view, Shift+Tab to the previous one, cycling through all views. No other control is in the tab order.
- Accessible label of each list: current folder name (not full path), comma, view name. Example: "Downloads, view 1". View names default to "view N" and can be renamed (Ctrl+R).
- Each list item contains only the file or folder name, extension included.
- Views persist across restarts: count, names, starting folders and current folders.

### Navigation
- Enter on a folder: open it in the same view.
- Alt+Left or Backspace: go back to the previous folder in this view's history, refocusing the item that was left.
- Alt+Up: return to this view's starting folder.

### Item details
- When focus rests on an item for 1.5 seconds (default, configurable) without any key press, announce politely: date modified, date created, size (files), and cloud status if relevant (e.g. online-only, available on this device, always kept on this device).
- Any focus change or key press cancels a pending announcement.

### Actions on items
- Enter on a file: primary action, opening it with its file association.
- Shift+Enter: secondary action, configured per extension in Settings, chosen from that file's context-menu commands (including shell extensions, e.g. "Edit with Notepad++").
- Selection: Shift+arrows extend the selection; Ctrl+arrows move focus without selecting, Space toggles selection of the focused item.
- Shift+F10 or the Applications key: the standard Explorer context menu for the selection.

## Menu bar

### File
| Item | Shortcut | Behaviour |
|---|---|---|
| Go | Ctrl+L | Edit box for an address; if valid, open it in the last focused view, otherwise say why. |
| New view | Ctrl+T | Adds a view. |
| Rename view | Ctrl+R | Input dialog to rename the focused view. |
| Close view | Ctrl+W | Closes the currently focused view. |
| Open command prompt here | | `cmd` in the last focused view's folder. As administrator when activated with Ctrl+Shift+Enter, Shift+Enter, Ctrl+Enter, or Shift+left click. |
| Settings | Ctrl+, | Opens settings. |
| New file | Ctrl+N | Shell "New" submenu (text document, shortcut, ...) for the last focused view's folder. |
| New folder | Ctrl+Shift+N | Runs the New menu's Folder command in the last focused view, then opens the new folder's name for editing in the list, as New file does. |
| Quit | Alt+F4 | Closes the app. |

### Edit
| Item | Shortcut | Behaviour |
|---|---|---|
| Copy | Ctrl+C | Copies the selection to the clipboard. |
| Cut | Ctrl+X | Cuts the selection. |
| Copy path | Ctrl+Shift+C | Full path of the focused item; with several selected, each path on its own line. |
| Undo | Ctrl+Z | Undoes the last operation. |
| Redo | Ctrl+Y | Redoes the last undone operation. |
| Paste | Ctrl+V | Pastes files/folders from the clipboard into the current view. |
| Rename | F2 | Renames the focused item in place (below). |
| Delete | Delete | Sends the selection to the Recycle Bin. |
| Delete permanently | Shift+Delete | Permanently deletes the selection. |

### Rename
- No dialog: the focused item's name is edited in place, in the list item itself.
- The whole name starts selected, except a file's extension, so typing replaces the name and keeps the extension. A folder's name, and a file name whose only dot comes first (".gitignore"), are selected whole.
- Enter renames the item and keeps focus on it, in its new sorted place. Escape leaves the name as it was.
- A name Windows doesn't allow, or a rename that fails (the name is taken, access denied), gets an error message, then editing starts again with the name as typed.
- After New file (Ctrl+N) makes an item, its name opens for editing right away, as in Explorer.
- Drives in the drive list can't be renamed.

### Copy, cut and paste
- The clipboard is shared with Explorer: items copied or cut in either are pasted in the other.
- Paste goes into the view's current folder. Copying into the folder the items are in keeps both (new names, as Explorer gives); moving there does nothing.
- Items whose names are taken: when confirmations are on, one question for all of them, naming them: Replace (folders are merged; the default), Keep both, Skip, or Cancel (at any point, pasting nothing). When several names are taken, a "Decide separately for each item" checkbox (unchecked) goes, once checked, straight to the same question about each item in turn, "(2 of 5)", each but the last with an "Apply to all" checkbox that uses the answer for that item and all after it. When confirmations are off, they're replaced.
- Long operations show a progress window with Cancel; short ones don't, so focus stays put. When done, the pasted items are selected and what was done is announced; items that failed are listed in an error message.

### Undo and redo
- Undo reverses the last rename, copy, move, delete to the Recycle Bin, or new file or folder; Redo does it again. One history for all views.
- Copies undone go to the Recycle Bin; items deleted to the Recycle Bin are restored from it. Permanent deletes can't be undone.
- Undo and Redo announce what they did.

## Settings dialog
Tabbed. OK (default button) writes the config file; Cancel discards changes.

### General
- Language: combo box, "System default" selected by default. Languages come from files in `po/`; ISO codes are shown as language names.
- Enable confirmations: checkbox. When on, confirm dangerous actions: permanent delete, replacing a group of items when pasting.
- Views: list of the currently open views, by name. "Customize starting folder" on the selected view opens the standard Windows folder selection dialog; the chosen folder becomes that view's starting folder (saved on OK).

### Secondary action
- Extension: edit box; input must start with a dot, anything else is allowed.
- Configure secondary action: button that shows the context menu for that extension; choosing an item (Enter) sets it as the extension's secondary action.
- Current actions: list of configured extensions and their actions. Delete removes the focused entry.
- Remove: removes the selected extension's action.
