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
| Clipboard | `fi_core::clipboard`: plain Win32 clipboard, `CF_HDROP` (`DROPFILES`) + `CFSTR_PREFERREDDROPEFFECT` (copy vs. move), so Explorer interop works both ways; text for Copy path |
| Copy, move, delete | `fi_core::fileop`: `IFileOperation` with `FOF_SILENT`, `FOF_NOERRORUI`, and `FOF_NOCONFIRMATION` or `FOF_RENAMEONCOLLISION` (`FOFX_RECYCLEONDELETE` + `FOF_WANTNUKEWARNING` for the Recycle Bin, plain delete for permanent); an `IFileOperationProgressSink` (`#[implement]`, needs `windows-core`) reports progress, takes Cancel, and records each top-level item's new path from `psiNewlyCreated` (the `$R` file for a recycled item); items deleted outright are found missing afterwards. Conflicts are planned before (`plan_paste`) |
| Restore from Recycle Bin | `MoveFileExW` of the `$R` file back to the original path (its folder remade if gone), then the `$I` record beside it deleted |
| Rename | in place in the list (`LVS_EDITLABELS`, wx's label-edit events); `fi_core::names::rename` is `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`, so it never overwrites and its errors are our own accessible messages |
| Undo | `fi_core::undo`: two stacks of steps; a step is a list of `fileop::Operation`s, and running one gives its inverse from the outcome (rename → rename back, move → move back, copy → recycle the copies, recycle ↔ restore, new item → recycle) |

## UI notes
- Each view (`view_pane.rs`): one-column `ListCtrl` (report mode, no header) so Win32 ListView multi-select keys work natively. Its accessible name is set on every navigation. Its model is `fi_core::view::View` (location, listing, history); a `Location` is a folder or the drive list.
- Navigation lists the target folder first and only then commits it to the view, so a failure changes nothing. A generation counter drops listings that arrive after the view has moved on.
- Renaming: the end-of-edit event is always vetoed; the rename runs inside it and the model moves the entry (`View::rename_entry`), rewriting only the rows between its old and new places, so focus returns from the edit box to the renamed item with its new name, and the watcher's later re-list finds nothing to change.
- Keys: the frame's char hook handles Tab / Shift+Tab (next/previous view) and passes other keys to the focused view (Backspace, Alt+Left, Alt+Up, Space). `ListCtrl` has no window events of its own in wxDragon, so column sizing hangs off the panel's size event.
- Detail announcement: one UI-thread task per view (sleep, then read the details on a background thread), replaced on every focus change or key press and dropped when the list loses focus; it announces through the polite live region. Reading is `fi_core::details`, shell calls `fi_core::shell`.
- "Last focused view": tracked in the frame (`main_window::Shared`) on each list's focus event; all File and Edit commands target it. Views are added and closed at runtime; closing one destroys its list, which cancels its tasks (`spawn_for`).
- File operations (`operations.rs`) run in order on one `wx_utils::tasks::Queue` thread, each with an `Arc<fileop::Progress>`. A UI task opens wx-utils' progress window only after 1 s; the window's work just mirrors that progress and passes Cancel on. The results are handed on once both the work and the window are done, whichever ends last.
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
