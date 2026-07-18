use anyhow::Result;
use chrono::{DateTime, Local};

use crate::{i18n::Language, model::Todo};

pub trait NotificationSender {
    fn send_deadline(&self, todo: &Todo, now: DateTime<Local>, language: Language) -> Result<()>;
}

pub fn due_notifications(todos: &[Todo], now: DateTime<Local>) -> Vec<&Todo> {
    todos
        .iter()
        .filter(|todo| todo.needs_notification(now))
        .collect()
}

#[cfg(target_os = "windows")]
pub struct WindowsNotificationSender;

#[cfg(target_os = "windows")]
impl NotificationSender for WindowsNotificationSender {
    fn send_deadline(&self, todo: &Todo, now: DateTime<Local>, language: Language) -> Result<()> {
        use tauri_winrt_notification::{Sound, Toast};

        let due_at = todo.due_at.expect("deadline notification requires due_at");
        let heading = if due_at <= now {
            language.pick("任务已到截止时间", "Task deadline reached")
        } else {
            language.pick("任务即将到期", "Task due soon")
        };
        let detail = if language == Language::English {
            format!("Due: {}", due_at.format("%b %d, %H:%M"))
        } else {
            format!("截止：{}", due_at.format("%m月%d日 %H:%M"))
        };

        let show = |app_id: &str| {
            Toast::new(app_id)
                .title(heading)
                .text1(&todo.title)
                .text2(&detail)
                .sound(Some(Sound::Default))
                .show()
        };

        show(crate::APP_ID)
            .or_else(|_| show(Toast::POWERSHELL_APP_ID))
            .map_err(|error| anyhow::anyhow!("Failed to send Windows notification: {error}"))
    }
}
