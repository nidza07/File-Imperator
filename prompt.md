You are working on File Imperator, a new Windows file manager written in Rust.
To start off, we will create a "plan.md" file, which will describe the project. It will also be the starting point for any future session, so this file needs to be lightweight and small to read and cover what is done so far as well as what remains to be done. Any other large documentation should be stored in separate files in the "docs" folder, the plan can reference them as needed.

## Basic requirements to start off:
The file manager is written in Rust. It needs to be 100% screen reader accessible, using WXDragon for the GUI, native controls, and screen reader announcements via live regions when required.
Useful resources:
Paperback, available at "d:\github\paperback" for an accessible app written in Rust.
Use its [Patois](https://github.com/accessware/patois) for translations, [live region helpers](https://github.com/accessware/live-region) for screen reader messages, and [quiet list](https://github.com/accessware/quiet-list) for list items which change without being re-announced each time they do. You can also find a [collection of WX utils](https://github.com/accessware/wx-utils) designed to manage translated dialogs, progress windows, global hotkeys, etc...
## Layout
For now, File Imperator will start basic and have two main lists once it opens:
- View 1: starts in the root of the system drive by default (the starting location will be configurable by the user). The view1 list lists the contents of the directory it is located in.
- View 2: starts in the user folder by default (the startup directory will be configurable). Just like view1, its list contains the directory contents. Both views can simultaneously be used.

Pressing Tab moves between these two lists. The user can add more views if they wish, and if they do so, Tab cycles between all of them. Shift+Tab goes backwards. No other controls are in the tab order. The label of each is its current directory title (not full path, only the current folder name), followed by the view name. Example: "Downloads, view 1".

Each item in the list contains only the folder or file name (with the extension included). Further information (date modified, date created, size, status (if relevant for files in the cloud)) is delivered as a live region announcement (ensure it is polite so speech is never interrupted). The announcement comes after 1.5 seconds by default, if the user does nothing but keeps the focus on the item.
Each view supports two actions, primary action and secondary action.
Pressing Enter on a file executes the primary action. The primary action is opening the file using its associations.
Pressing Shift+Enter executes the secondary action. In settings, the user can choose what is the secondary action for any extension. For instance, a secondary action for .html may be opening it in Notepad ++. The user can choose any action from the available options in the context menu of a given file (the typical shell extensions registered to appear in the context menu are presented in the list of available secondary actions).
Each view also supports Shift+arrow keys to keep selecting multiple files/folders as long as Shift is being held, as well as holding down the CTRL key, navigating with the arrows and pressing the Space bar to select or unselect a file.
Shift+F10/the applications key on any list item opens the context menu (using the standard context menu for File explorers).

The program also contains a menu bar, for now, with the following menus:
File menu:
- Go(CTRL+L): presents an edit box to enter an address to navigate to. If the address is valid, it is opened in the last view focused.
- New view (CTRL+T): adds another view.
- Rename view (CTRL+R): opens an input dialog allowing to rename the currently focused view.
- Close view (CTRL+W): closes the current view.
- Open command prompt here: Opens the command prompt starting in the folder of the last focused view. If CTRL+Shift+Enter is pressed when activating this option, the command prompt window is opened as an administrator. Shift+Enter and CTRL+Enter on this menu item do the same, as well as Shift with the left click.
- Settings (CTRL+Comma): Opens the settings screen.
- New file (CTRL+N): opens the new file context menu in the last focused view. The new file context menu contains a list of registered programs allowing to create a new file, i.e. new text document coming from Notepad, new shortcut, etc...
- New folder (CTRL+Shift+N): Opens an input box allowing to enter a folder name. The folder is created in the last focused view.
- Quit (Alt+F4): closes the app.
Edit menu:
- Copy (CTRL+C): copies the current selection.
- Cut (CTRL+X): cuts the selection.
- Copy path (CTRL+Shift+C): copies the path to the focused file or folder (including the focused file name). If multiple items are selected, copies the path to each, with a line break as the separator.
- Undo (CTRL+Z): Undoes the last operation.
- Redo (CTRL+Y): redoes the last operation.
- Paste (CTRL+V): pastes into the current view if the clipboard contains files or folders.
- Rename (F2): opens a dialog allowing to rename the focused file. In the rename file dialog, Ctrl+Tab moves to the next file, and CTRL+Shift+Tab moves to the previous file. Each file name starts with all text selected by default so the user can override the name straight away. All changes are applied when pressing OK. Cancel undoes all changes (no matter how many files the user cycled to).
- Delete (Delete key): sends the selection to the recycle bin.
- Delete permanently (Shift+Delete): permanently deletes the selection.

### The settings dialog
For now, the settings dialog supports multiple tabs. Only two will be initially present:
- General:
    - Language: A combo box allowing to choose the language (system default selected by default). Languages are read from files in the "po" folder, with ISO codes converted to user-friendly names. Further translations are Gettext files with pluralization support.
    - Enable confirmations: a checkbox which, when enabled, requires confirmation for potentially dangerous actions. Permanently deleting a file, replacing a group of items when pasting.
- Secondary action:
    - Extension: an edit box where the user types a file extension. Check the input to ensure it starts with a dot, anything else is allowed.
    - Configure secondary action: a button which opens the context menu for the chosen extension. Pressing enter on any menu item here marks it as a secondary action for that extension.
    - Current actions: a list showing currently configured extensions and their secondary actions. Pressing Delete from here on any removes its action.
    - Remove: a button to remove the currently selected extension from the list of extensions with configured secondary actions.
- OK and cancel: Once OK is pressed, settings are written to the configuration file. Cancel doesn't save any changes. OK is also the default button of the dialog.