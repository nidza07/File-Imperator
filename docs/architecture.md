# File Imperator: architecture

Proposed structure and the Windows APIs each feature relies on. Update as decisions are made.

## Workspace
```
Cargo.toml                 workspace, shared deps, lints and release profile (as in Paperback)
crates/file-imperator/     GUI binary (wxDragon): frame, views, menus, dialogs
crates/fi-core/            no GUI: config, view model, listing, sorting, undo stack, shell wrappers
po/                        .pot and .po translations
docs/                      this folder
```
Keep `fi-core` free of wxDragon so it can be unit tested.

## Crates
| Crate | Use |
|---|---|
| wxdragon | GUI, native controls |
| patois (`wx` feature) + patois-build | gettext translations, plural forms |
| live-region | polite screen reader announcements |
| quiet-list | list updates without re-announcing items |
| wx-utils | translated dialogs, progress windows, shortcuts, tasks |
| windows | Win32 / COM shell APIs |
| serde + toml | config file |
| tracing | logging |

See `D:\github\paperback\crates\paperback\Cargo.toml` for versions and feature sets known to work together.

## Feature to API map
| Feature | API |
|---|---|
| Listing, file times, size | `std::fs` / `FindFirstFileExW` (fast, gives attributes and times in one call) |
| Cloud status | file attributes `RECALL_ON_DATA_ACCESS`, `PINNED`, `UNPINNED`, `OFFLINE`; or `System.StorageProviderState` property |
| Watching folders | `ReadDirectoryChangesW` (or the `notify` crate) on a worker thread, debounced |
| Primary action | `ShellExecuteExW` with the default verb |
| Context menu | `SHParseDisplayName` + `IShellFolder::GetUIObjectOf` → `IContextMenu`(2/3), `QueryContextMenu`, `TrackPopupMenuEx`, `InvokeCommand`; forward `WM_INITMENUPOPUP`/`WM_DRAWITEM`/`WM_MENUCHAR` for submenus such as Send to |
| Secondary action | same `IContextMenu`; store the canonical verb from `GetCommandString(GCS_VERBW)`, falling back to the menu item text when an item has no verb |
| New file menu | folder background `IContextMenu` (`CreateViewObject`) "New" submenu, or `CLSID_NewMenu` |
| Starting folder picker | `IFileOpenDialog` with `FOS_PICKFOLDERS` (or wxDragon's `DirDialog`, which wraps it) |
| Command prompt | `ShellExecuteExW` with `cmd.exe` and working dir; verb `runas` for administrator |
| Clipboard | `CF_HDROP` + `CFSTR_PREFERREDDROPEFFECT` (copy vs. move), so Explorer interop works both ways |
| Copy, move, delete, rename | `IFileOperation` (`FOFX_RECYCLEONDELETE` for Recycle Bin, plain delete for permanent), on a worker thread |
| Undo | own stack of reversible records (rename, move, copy → delete copy, new item → delete, recycle → restore from Recycle Bin) |

## UI notes
- Each view: one-column `ListCtrl` (report mode, no header) so Win32 ListView multi-select keys work natively. Its accessible name is set on every navigation.
- Tab handling: intercept Tab / Shift+Tab on the lists and move focus to the next/previous view; no other control accepts focus from the keyboard in the main window.
- Detail announcement: a single one-shot timer restarted on every focus change/key press; on fire, read details for the focused item and send them to the polite live region.
- "Last focused view": tracked in the frame on focus events; all File and Edit commands target it.
- Long operations never run on the UI thread; results come back through wx events/tasks and are announced.

## Config (`%APPDATA%\File Imperator\config.toml`)
```toml
language = ""                 # empty = system default
confirmations = true
detail_delay_ms = 1500
[[views]]                     # restored in order at startup
name = "view 1"
start = "C:\\"                # starting folder (Alt+Up)
current = "C:\\Windows"       # folder open at exit
[secondary_actions]
".html" = { verb = "...", label = "Edit with Notepad++" }
```
