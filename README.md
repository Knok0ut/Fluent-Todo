# Fluent Todo

[简体中文](README.zh-CN.md)

Fluent Todo is a lightweight Windows desktop task widget built with Rust and egui. It combines local-first task management, deadline reminders, a system tray workflow, and an optional desktop-pinned mode in a polished Fluent-inspired interface.

## Screenshot

![Fluent Todo running on Windows](assets/fluent-todo-screenshot.png)

## Features

- Create, view, edit, complete, search, filter, and delete tasks.
- Add notes, deadlines, and per-task reminder lead times.
- Choose dates and times with animated wheel pickers using drag, mouse wheel, or click input.
- Highlight unfinished tasks due within the next 24 hours with a red status dot.
- Send native Windows deadline notifications while the app remains in the system tray.
- Pin the widget to the Explorer desktop layer without covering normal applications.
- Double-click the tray icon or choose **Open Fluent Todo** to unpin and bring the window to the front.
- Switch the interface, tray menu, status messages, and notifications between English and Simplified Chinese.
- Persist tasks locally in SQLite with reminder deduplication.

## Lightweight by design

- Native Rust application with no Electron, browser engine, Node.js, or WebView runtime.
- Uses egui with the lightweight Glow renderer.
- Ships as a single executable of roughly 19 MB, plus an optional MSI installer.
- Stores data directly in a local SQLite database; no server, account, or network connection is required.
- Runs quietly in the system tray and checks reminders at a small fixed interval.

## Language

Use the **EN / 中文** button in the title bar to switch languages. The selection is saved and restored the next time the app starts.

## Data and privacy

Task data is stored outside the repository at:

```text
%LOCALAPPDATA%\FluentTodo\todos.db
```

The database contains personal Todo items and must never be committed. The repository `.gitignore` excludes SQLite databases, eframe window preferences, local application-data folders, build output, and workspace-local tool caches.

Fluent Todo is local-first and does not upload task content.

## Requirements

- Windows 10 version 1903 or later; Windows 11 is recommended.
- Rust stable for development. The repository selects `stable-x86_64-pc-windows-gnu`, so Visual Studio is not required.

## Development

```powershell
cargo run
cargo test --all-targets
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

Closing the window hides Fluent Todo to the system tray. Use **Quit** in the tray menu to end the process completely.

## Build the MSI installer

Install [WiX Toolset 3.14.1](https://github.com/wixtoolset/wix3/releases/tag/wix3141rtm) and make `candle.exe` and `light.exe` available on `PATH`, then run:

```powershell
.\installer\build-installer.ps1
```

For the portable WiX binaries, pass the extracted directory explicitly:

```powershell
.\installer\build-installer.ps1 -WixBin D:\tools\wix314
```

The installer is written to `dist\FluentTodo-0.1.8-x64.msi`. It creates a Start menu shortcut with `System.AppUserModel.ID=Codex.FluentTodo`, allowing notifications to use the correct application identity.

## Desktop pin implementation

Desktop pinning uses Explorer's undocumented WorkerW desktop host. Fluent Todo attaches to the visible desktop-icon host, restores normal window styles when opened from the tray, and falls back safely if the shell host is unavailable. Task data is not affected by desktop-host failures.

## License

[MIT](LICENSE)
