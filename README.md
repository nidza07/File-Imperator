# File Imperator

An accessible file manager for Windows.

## Credits

- [Accessware](https://github.com/accessware), for the crates File Imperator is built on: [patois](https://github.com/accessware/patois) (translations), [wx-utils](https://github.com/accessware/wx-utils), [doorbell](https://github.com/accessware/doorbell) (single instance), [logkeeper](https://github.com/accessware/logkeeper) (logging) and [shipfitter](https://github.com/accessware/shipfitter) (Windows resources).
- Allen Dang, for [wxDragon](https://github.com/AllenDang/wxDragon), the native GUI toolkit every window is built with.
- Microsoft, for [windows-rs](https://github.com/microsoft/windows-rs) (the `windows` and `windows-core` crates), through which File Imperator uses Explorer's own shell: file operations, the clipboard, context menus.
- trypsynth, for [live-region](https://github.com/trypsynth/live-region), which speaks File Imperator's announcements through screen readers.
- James Scholes, for the idea of secondary actions: a context-menu command of your choice for each file type, run with Shift+Enter.
