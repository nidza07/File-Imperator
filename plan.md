# File Imperator: plan

An accessible Windows file manager in Rust. Every feature must work fully with a screen reader: native controls (wxDragon), and polite live-region announcements where native controls aren't enough.

Read this file first in every session. Keep it short: update the status checkboxes, put long material in `docs/`.

- Full feature spec: [docs/requirements.md](docs/requirements.md)
- Architecture, crates and Windows APIs: [docs/architecture.md](docs/architecture.md)
- Credits: the Credits section of [README.md](README.md). Credit every crate author and everyone whose idea we use there.
- Reference app: Paperback at `D:\github\paperback` (wxDragon, patois, live-region, wx-utils usage, workspace lints, build.rs)

## Status

Phases 0, 1 and 2 done and checked with a screen reader. Phase 3 is built and waiting for its NVDA check (see below); phase 4 is next.

## Building
- Needs LLVM (libclang, for wxdragon-sys bindgen): `winget install LLVM.LLVM`; `.cargo/config.toml` sets `LIBCLANG_PATH`. The first build compiles wxWidgets (slow).
- Needs gettext tools (`xgettext`, `msgfmt`) on `PATH` for translations.
- `cargo test -p fi-core`, `cargo clippy --workspace --all-targets`, `cargo fmt --all`.
- `cargo gen-pot` regenerates `po/file-imperator.pot` (includes strings from wx-utils).

## Phases

Each phase ends with a build that runs, and is checked by hand with NVDA (and ideally JAWS/Narrator).

### Phase 0: Skeleton
- [x] Cargo workspace (`crates/file-imperator` GUI, `crates/fi-core` non-GUI logic), lints and release profile copied from Paperback
- [x] Dependencies: wxdragon, patois (+ patois-build), live-region, wx-utils, windows, toml, serde, tracing
- [x] Main frame with a menu bar (File: Quit; Edit empty), hidden live region, app manifest (Common Controls v6, via shipfitter), single instance (doorbell), logging (logkeeper, to the config folder)
- [x] Config file (TOML in `%APPDATA%\File Imperator\config.toml`), load and save
- [x] Translation setup: `po/` folder, `cargo gen-pot`, `patois::t()` for every string

### Phase 1: Views
- [x] `View` model in core: location (a folder or the drive list), name, listing (sorted: folders first, then files, natural order)
- [x] Directory listing on a background thread; list control shows names only (with extensions)
- [x] Two views at start: view 1 shows the drive list, view 2 the user folder (both configurable)
- [x] Drive list: every drive that can be read, one item each as "<letter>: <label>" (e.g. "C: Local Disk"); Enter opens the drive's root; refreshed when drives come or go
- [x] Accessible name of each list: "<folder name>, <view name>" (e.g. "Downloads, view 1"), updated on navigation and rename
- [x] Tab / Shift+Tab cycle only between views; nothing else in the tab order
- [x] Navigation: Enter on a folder opens it; Alt+Left / Backspace goes back in the view's history (refocusing the item we left); Alt+Up returns to the view's starting folder
- [x] Views persist across restarts (names, starting folders, current folders, count)
- [x] Directory change watching (refresh in place without losing focus or selection)
- [x] Multi-selection: Shift+arrows, Ctrl+arrows + Space

### Phase 2: Item details and actions
- [x] Delayed polite announcement (1.5 s, configurable) of modified, created, size, cloud status for the focused item; cancelled when focus moves
- [x] Primary action (Enter on file): open with association (`ShellExecuteExW`)
- [x] Shell context menu on Shift+F10 / Applications key (`IContextMenu`, multi-selection aware)
- [x] Secondary action (Shift+Enter): run the configured context-menu verb for the extension (set in `config.toml` until the Settings dialog in phase 5)

### Phase 3: File menu
- [x] Go (Ctrl+L), New view (Ctrl+T), Rename view (Ctrl+R), Close view (Ctrl+W, closes the focused view)
- [x] Track "last focused view" for all menu commands
- [x] Open command prompt here; elevated with Ctrl+Shift+Enter, Shift+Enter, Ctrl+Enter, Shift+click
- [x] New file (Ctrl+N): shell "New" submenu for the folder
- [x] New folder (Ctrl+Shift+N), Settings (Ctrl+,, a placeholder announcement until phase 5), Quit (Alt+F4)

### Phase 4: Edit menu and file operations
- [ ] Copy / Cut / Paste via the shell clipboard (CF_HDROP + Preferred DropEffect), interoperable with Explorer
- [ ] Copy path (Ctrl+Shift+C), one path per line
- [ ] Copy/move/delete through `IFileOperation` on a worker thread, with a progress window (wx-utils) and announcements
- [ ] Delete to Recycle Bin, Delete permanently (Shift+Delete, confirmed if confirmations are on)
- [ ] Paste conflict handling; confirm replacing a group of items if confirmations are on
- [ ] Rename dialog (F2): Ctrl+Tab / Ctrl+Shift+Tab between selected files, text fully selected, OK applies all, Cancel discards all
- [ ] Undo / Redo stack (Ctrl+Z / Ctrl+Y) for rename, move, copy, new file/folder, recycle

### Phase 5: Settings dialog
- [ ] General tab: language combo (system default + languages from `po/`, shown by name), enable confirmations
- [ ] General tab: list of open views by name; "Customize starting folder" on each opens the standard Windows folder picker to set that view's starting folder
- [ ] Secondary action tab: extension edit (must start with a dot), "Configure secondary action" button showing that extension's context menu, current actions list (Delete removes), Remove button
- [ ] OK (default button) saves to config; Cancel discards

### Phase 6: Polish and release
- [ ] Translations of all strings, plural forms checked
- [ ] Automated UI tests with `uiautomation` (names, tab order, announcements)
- [ ] Installer and README

## Decisions so far
- Windows only; no cross-platform abstractions beyond what wxDragon gives.
- All shell behaviour (open, context menu, New menu, clipboard, file operations) goes through the Windows shell COM APIs so it matches Explorer.
- Item details are never in the list item text: only in the delayed polite announcement.

- Each view is a one-column `ListCtrl` in report mode (native Shift/Ctrl+Space multi-select). Refreshes remove and insert only the rows that changed (`listing::diff`), never clearing the list.
- Hidden and protected system items follow Explorer's own settings (`SHGetSetSettings`), read at startup. Sorting uses `StrCmpLogicalW`, Explorer's order.
- Plain Space toggles the focused item's selection, except within 1 s of typing to find an item, when it belongs to the typed name. (wxWidgets reports a plain Space as activating the item; that activation is ignored then.)
- A folder that can't be opened leaves the view where it was and announces why. A watched folder that disappears sends the view to its nearest existing parent.
- Views are saved on exit. A saved folder that no longer exists falls back to the view's starting location, then the drive list. Defaults apply only when no views are saved.
- The drive list is a location of its own (`fi_core::location::Location::Drives`), named "Drives" in the list's accessible name ("Drives, view 1"). In the config file it is written as This PC's shell parsing name, `::{20D04FE0-3AEA-1069-A2D8-08002B30309D}`, which Explorer also opens. Drive labels are Explorer's display names without the "(C:)", so a drive with no label gets Windows' own localized description ("Local Disk"). Drives that can't be read (empty DVD drive, disconnected network drive) are left out. Drives coming and going are noticed by checking the drive letters once a second; a disc inserted into an existing drive isn't noticed until the list is reopened.
- A watched folder whose whole drive disappears sends the view to the drive list.
- Views persist across restarts.
- Permanent delete cannot be undone; undoing a Recycle Bin delete restores from the bin.
- Item details come from one `FindFirstFileExW` (times, size, attributes, reparse tag), so a cloud file is never downloaded to read them. Times use the user's short date and time formats, sizes `StrFormatByteSizeEx` (as Explorer). A drive in the drive list announces "<free> free of <total>". Any key, focus change, or the list losing focus restarts or cancels the wait.
- Enter and Shift+Enter act on the focused item only; the context menu acts on the selection, or on the folder's background (New, Paste...) when nothing is selected. Opening runs on a background thread (STA, `SEE_MASK_NOASYNC`) so a slow association never blocks the UI; a cancelled "Open with" dialog isn't reported.
- The context menu is owned by the main frame, subclassed while it shows so `IContextMenu2/3` get the submenu messages. A context-menu event within 0.5 s of Shift+F10 / Applications opens at the focused item, otherwise at the mouse (wxDragon doesn't expose the event's position).
- Secondary actions are found in the file's context menu by verb, or by menu text (access keys and case ignored) when the command has no verb. Folders and files without an extension have none.
- Menu commands act on the view that last had focus. New view (Ctrl+T) is added after the others, opens that view's folder and starts at the drive list; it's named with the smallest free number ("view 2" after "view 1" and "view 3"). The last view can't be closed. Closing one focuses the view that took its place.
- Go (Ctrl+L) is prefilled with the view's folder, selected. It takes full or relative paths, `%VARIABLES%`, `shell:` names and This PC's parsing name; a file opens its folder with the file focused; names are shown as spelled on disk. Failures are announced.
- Text prompts (Go, Rename view, New folder) are our own small dialog (label, edit box with its text selected, OK/Cancel), since wx's `TextEntryDialog` doesn't select its text.
- New folder suggests "New folder", numbered like Explorer when taken; names Windows rejects (characters, CON and the like) get an error dialog and the prompt again. New file shows Explorer's New submenu (`CLSID_NewMenu`) at the focused item. The item made is focused and selected. Neither is undoable until the undo stack (phase 4).
- The command prompt opens with `cmd /k pushd "<folder>"`, so network folders and elevated prompts start in the right place. Shift or Ctrl held when the menu item is chosen means administrator. Commands that need a folder announce they aren't available in the drive list.

## To check with NVDA
- Phase 3: each File command; that Shift+Enter, Ctrl+Enter and Ctrl+Shift+Enter on "Open command prompt here" really activate it (Windows menus should), and Shift+click; that the New menu's items are read; focus after New view and Close view; the list's name after Rename view.

## Open questions
- None right now.
