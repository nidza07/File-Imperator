# File Imperator: requirements

The full feature spec, derived from [prompt.md](../prompt.md). The plan's checkboxes track progress against this.

## Accessibility rules (apply to everything)
- Native wxDragon controls only; every control has an accessible name.
- Messages that a native control can't convey go through a **polite** live region (live-region crate), so speech is never interrupted.
- Lists whose items change in place (refresh, rename) use quiet-list so unchanged items aren't re-announced.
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
| New folder | Ctrl+Shift+N | Input box for a name; creates the folder in the last focused view. |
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
| Rename | F2 | Rename dialog (below). |
| Delete | Delete | Sends the selection to the Recycle Bin. |
| Delete permanently | Shift+Delete | Permanently deletes the selection. |

### Rename dialog
- Opens on the focused file; with a multi-selection, cycles through the selected files.
- Ctrl+Tab: next file; Ctrl+Shift+Tab: previous file.
- Each name starts fully selected so typing replaces it.
- OK applies all changes made in the dialog. Cancel discards all of them, however many files were visited.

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
