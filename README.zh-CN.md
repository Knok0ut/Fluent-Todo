# Fluent Todo

[English](README.md)

Fluent Todo 是一款使用 Rust 与 egui 构建的轻量级 Windows 桌面待办小组件。它提供本地优先的任务管理、截止时间提醒、系统托盘工作流，以及精致的 Fluent 风格界面和可选桌面固定模式。

## 运行截图

![Fluent Todo Windows 运行界面](assets/fluent-todo-screenshot.png)

## 功能

- 创建、查看、编辑、完成、搜索、筛选和删除任务。
- 为每项任务添加备注、截止时间和独立的提前提醒时间。
- 使用带动画的滚轮选择日期和时间，支持鼠标拖动、滚轮和点击操作。
- 未来 24 小时内存在未完成任务时，在“即将到期”卡片显示红点。
- 应用驻留托盘时继续发送 Windows 原生截止时间通知。
- 将小组件固定到 Explorer 桌面层，不遮挡普通应用窗口。
- 双击托盘图标或选择“打开 Fluent Todo”时，自动解除固定并置于前台。
- 在简体中文和英文之间切换界面、托盘菜单、状态消息和通知。
- 使用 SQLite 本地持久化任务，并避免重复提醒。

## 轻量化设计

- 原生 Rust 应用，不包含 Electron、浏览器引擎、Node.js 或 WebView 运行时。
- 使用 egui 与轻量级 Glow 渲染器。
- Release 可执行文件约 19 MB，并提供可选 MSI 安装包。
- 数据直接保存在本地 SQLite 中，无需服务器、账号或网络连接。
- 安静驻留系统托盘，以固定的小时间间隔检查提醒。

## 语言切换

点击标题栏中的 **EN / 中文** 按钮切换语言。语言选择会保存，并在下次启动时恢复。

## 数据与隐私

任务数据保存在仓库外部：

```text
%LOCALAPPDATA%\FluentTodo\todos.db
```

数据库包含个人 Todo 内容，绝不能提交到 Git。仓库的 `.gitignore` 已排除 SQLite 数据库、eframe 窗口偏好、本地应用数据目录、构建产物以及工作区内的工具缓存。

Fluent Todo 采用本地优先设计，不会上传任务内容。

## 环境要求

- Windows 10 1903 或更高版本，推荐 Windows 11。
- 开发环境使用 Rust stable。仓库默认选择 `stable-x86_64-pc-windows-gnu`，无需 Visual Studio。

## 开发与测试

```powershell
cargo run
cargo test --all-targets
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

关闭窗口会将 Fluent Todo 隐藏到系统托盘。需要完全结束进程时，请使用托盘菜单中的“退出”。

## 构建 MSI 安装包

安装 [WiX Toolset 3.14.1](https://github.com/wixtoolset/wix3/releases/tag/wix3141rtm)，并确保 `candle.exe` 与 `light.exe` 位于 `PATH`，然后运行：

```powershell
.\installer\build-installer.ps1
```

使用便携版 WiX 工具时，可以直接指定解压目录：

```powershell
.\installer\build-installer.ps1 -WixBin D:\tools\wix314
```

安装包输出到 `dist\FluentTodo-0.1.8-x64.msi`。安装程序会创建带 `System.AppUserModel.ID=Codex.FluentTodo` 的开始菜单快捷方式，以便通知使用正确的应用身份。

## 桌面固定实现

桌面固定使用 Explorer 未公开的 WorkerW 桌面宿主。Fluent Todo 会附着到桌面图标所在的可见宿主，从托盘打开时恢复普通窗口样式，并在宿主不可用时安全回退。桌面宿主故障不会影响任务数据。

## 许可证

[MIT](LICENSE)
