# File Imperator: plan

An accessible Windows file manager in Rust. Every feature must work fully with a screen reader: native controls (wxDragon), and polite live-region announcements where native controls aren't enough.

Read this file first in every session. Keep it short: update the status checkboxes, put long material in `docs/`.

- Full feature spec: [docs/requirements.md](docs/requirements.md)
- Architecture, crates and Windows APIs: [docs/architecture.md](docs/architecture.md)
- Original brief: [prompt.md](prompt.md)
- Reference app: Paperback at `D:\github\paperback` (wxDragon, patois, live-region, wx-utils usage, workspace lints, build.rs)

## Status

Phase 0 done (not yet checked with a screen reader). Phase 1 is next.

## Building
- Needs LLVM (libclang, for wxdragon-sys bindgen): `winget install LLVM.LLVM`; `.cargo/config.toml` sets `LIBCLANG_PATH`. The first build compiles wxWidgets (slow).
- Needs gettext tools (`xgettext`, `msgfmt`) on `PATH` for translations.
- `cargo test -p fi-core`, `cargo clippy --workspace --all-targets`, `cargo fmt --all`.
- `cargo gen-pot` regenerates `po/file-imperator.pot` (includes strings from wx-utils).

## Phases

Each phase ends with a build that runs, and is checked by hand with NVDA (and ideally JAWS/Narrator).

### Phase 0: Skeleton
- [x] Cargo workspace (`crates/file-imperator` GUI, `crates/fi-core` non-GUI logic), lints and release profile copied from Paperback
- [x] Dependencies: wxdragon, patois (+ patois-build), live-region, quiet-list, wx-utils, windows, toml, serde, tracing
- [x] Main frame with a menu bar (File: Quit; Edit empty), hidden live region, app manifest (Common Controls v6, via shipfitter), single instance (doorbell), logging (logkeeper, to the config folder)
- [x] Config file (TOML in `%APPDATA%\File Imperator\config.toml`), load and save
- [x] Translation setup: `po/` folder, `cargo gen-pot`, `patois::t()` for every string

### Phase 1: Views
- [ ] `View` model in core: path, name, listing (sorted: folders first, then files, natural order)
- [ ] Directory listing on a background thread; list control shows names only (with extensions)
- [ ] Two views at start: view 1 at the system drive root, view 2 at the user folder (both configurable)
- [ ] Accessible name of each list: "<folder name>, <view name>" (e.g. "Downloads, view 1"), updated on navigation and rename
- [ ] Tab / Shift+Tab cycle only between views; nothing else in the tab order
- [ ] Navigation: Enter on a folder opens it; Alt+Left / Backspace goes back in the view's history (refocusing the item we left); Alt+Up returns to the view's starting folder
- [ ] Views persist across restarts (names, starting folders, current folders, count)
- [ ] Directory change watching (refresh without losing focus or re-announcing; quiet-list)
- [ ] Multi-selection: Shift+arrows, Ctrl+arrows + Space

### Phase 2: Item details and actions
- [ ] Delayed polite announcement (1.5 s, configurable) of modified, created, size, cloud status for the focused item; cancelled when focus moves
- [ ] Primary action (Enter on file): open with association (`ShellExecuteExW`)
- [ ] Shell context menu on Shift+F10 / Applications key (`IContextMenu`, multi-selection aware)
- [ ] Secondary action (Shift+Enter): run the configured context-menu verb for the extension

### Phase 3: File menu
- [ ] Go (Ctrl+L), New view (Ctrl+T), Rename view (Ctrl+R), Close view (Ctrl+W, closes the focused view)
- [ ] Track "last focused view" for all menu commands
- [ ] Open command prompt here; elevated with Ctrl+Shift+Enter, Shift+Enter, Ctrl+Enter, Shift+click
- [ ] New file (Ctrl+N): shell "New" submenu for the folder
- [ ] New folder (Ctrl+Shift+N), Settings (Ctrl+,), Quit (Alt+F4)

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

- Each view is a one-column `ListCtrl` in report mode (native Shift/Ctrl+Space multi-select).
- Views persist across restarts.
- Permanent delete cannot be undone; undoing a Recycle Bin delete restores from the bin.

## Open questions
- None right now.
