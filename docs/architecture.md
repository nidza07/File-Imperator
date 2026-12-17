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
| wx-utils (`tasks`) | translated dialogs, progress windows, shortcuts; UI-thread async tasks with `background_blocking` for listing and watching |
| windows | Win32 / COM shell APIs |
| serde + toml | config file |
| tracing | logging |

See `D:\github\paperback\crates\paperback\Cargo.toml` for versions and feature sets known to work together.

## Feature to API map
| Feature | API |
|---|---|
| Listing, file times, size | `std::fs::read_dir` (on Windows its metadata comes from the listing itself); sorted with `StrCmpLogicalW` |
| Drive list | `GetLogicalDrives`, `GetVolumeInformationW` (readable?), `SHGetFileInfoW(SHGFI_DISPLAYNAME)` for the label; changes polled via `GetLogicalDrives` |
| Hidden items | Explorer's settings via `SHGetSetSettings` (`SSF_SHOWALLOBJECTS`, `SSF_SHOWSUPERHIDDEN`) |
| Cloud status | file attributes `RECALL_ON_DATA_ACCESS`, `PINNED`, `UNPINNED`, `OFFLINE`; or `System.StorageProviderState` property |
| Watching folders | `FindFirstChangeNotificationW` (names only) on a blocking task, settled for 200 ms (at most 1 s), then a re-list and `listing::diff` applied in place |
| Primary action | `ShellExecuteExW` with the default verb |
| Context menu | `SHParseDisplayName` + `IShellFolder::GetUIObjectOf` → `IContextMenu`(2/3), `QueryContextMenu`, `TrackPopupMenuEx`, `InvokeCommand`; forward `WM_INITMENUPOPUP`/`WM_DRAWITEM`/`WM_MENUCHAR` for submenus such as Send to |
| Secondary action | same `IContextMenu`; store the canonical verb from `GetCommandString(GCS_VERBW)`, falling back to the menu item text when an item has no verb |
| New file menu | `CLSID_NewMenu` (`IShellExtInit` with the folder's ID list), showing only its one submenu; its commands have verbs (`NewFolder`, `NewLink`, `.docx`...) |
| Go | `fi_core::address`: `ExpandEnvironmentStringsW`, `SHCreateItemFromParsingName` + `SIGDN_FILESYSPATH` for `shell:` names, `FindFirstFileExW` per component for the on-disk spelling |
| Starting folder picker | `IFileOpenDialog` with `FOS_PICKFOLDERS` (or wxDragon's `DirDialog`, which wraps it) |
| Command prompt | `ShellExecuteExW` with `cmd.exe /k pushd "<folder>"`; verb `runas` for administrator; Shift/Ctrl read with `GetKeyState` when the menu command arrives |
| Clipboard | `CF_HDROP` + `CFSTR_PREFERREDDROPEFFECT` (copy vs. move), so Explorer interop works both ways |
| Copy, move, delete, rename | `IFileOperation` (`FOFX_RECYCLEONDELETE` for Recycle Bin, plain delete for permanent), on a worker thread |
| Undo | own stack of reversible records (rename, move, copy → delete copy, new item → delete, recycle → restore from Recycle Bin) |

## UI notes
- Each view (`view_pane.rs`): one-column `ListCtrl` (report mode, no header) so Win32 ListView multi-select keys work natively. Its accessible name is set on every navigation. Its model is `fi_core::view::View` (location, listing, history); a `Location` is a folder or the drive list.
- Navigation lists the target folder first and only then commits it to the view, so a failure changes nothing. A generation counter drops listings that arrive after the view has moved on.
- Keys: the frame's char hook handles Tab / Shift+Tab (next/previous view) and passes other keys to the focused view (Backspace, Alt+Left, Alt+Up, Space). `ListCtrl` has no window events of its own in wxDragon, so column sizing hangs off the panel's size event.
- Detail announcement: one UI-thread task per view (sleep, then read the details on a background thread), replaced on every focus change or key press and dropped when the list loses focus; it announces through the polite live region. Reading is `fi_core::details`, shell calls `fi_core::shell`.
- "Last focused view": tracked in the frame (`main_window::Shared`) on each list's focus event; all File and Edit commands target it. Views are added and closed at runtime; closing one destroys its list, which cancels its tasks (`spawn_for`).
- Long operations never run on the UI thread; results come back through wx events/tasks and are announced.

## Config (`%APPDATA%\File Imperator\config.toml`)
```toml
language = ""                 # empty = system default
confirmations = true
detail_delay_ms = 1500
[[views]]                     # restored in order at startup
name = "view 1"
start = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"  # starting location (Alt+Up): this string is the drive list
current = "C:\\Windows"       # folder open at exit
[secondary_actions]
".html" = { verb = "...", label = "Edit with Notepad++" }
```
