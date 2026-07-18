pub mod i18n;
pub mod model;
pub mod reminder;
pub mod storage;

#[cfg(target_os = "windows")]
pub mod windows;

pub const APP_ID: &str = "Codex.FluentTodo";
pub const APP_NAME: &str = "Fluent Todo";
