use chrono::{DateTime, Duration, Local};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::i18n::Language;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Todo {
    pub id: Uuid,
    pub title: String,
    pub note: String,
    pub completed: bool,
    pub due_at: Option<DateTime<Local>>,
    pub remind_before_minutes: Option<i64>,
    pub reminder_sent_for: Option<DateTime<Local>>,
    pub created_at: DateTime<Local>,
    pub updated_at: DateTime<Local>,
}

impl Todo {
    pub fn new(title: impl Into<String>, now: DateTime<Local>) -> Self {
        Self {
            id: Uuid::new_v4(),
            title: title.into().trim().to_owned(),
            note: String::new(),
            completed: false,
            due_at: None,
            remind_before_minutes: None,
            reminder_sent_for: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn notification_at(&self) -> Option<DateTime<Local>> {
        let due_at = self.due_at?;
        let minutes = self.remind_before_minutes?;
        Some(due_at - Duration::minutes(minutes.max(0)))
    }

    pub fn needs_notification(&self, now: DateTime<Local>) -> bool {
        if self.completed {
            return false;
        }

        let Some(due_at) = self.due_at else {
            return false;
        };
        let Some(notification_at) = self.notification_at() else {
            return false;
        };

        self.reminder_sent_for != Some(due_at) && now >= notification_at
    }

    pub fn is_overdue(&self, now: DateTime<Local>) -> bool {
        !self.completed && self.due_at.is_some_and(|due| due < now)
    }

    pub fn reset_reminder(&mut self) {
        self.reminder_sent_for = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum TodoFilter {
    Today,
    Upcoming,
    #[default]
    All,
    Completed,
}

impl TodoFilter {
    pub const ALL: [Self; 4] = [Self::Today, Self::Upcoming, Self::All, Self::Completed];

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::Today => language.pick("今天", "Today"),
            Self::Upcoming => language.pick("即将到期", "Due soon"),
            Self::All => language.pick("全部", "All"),
            Self::Completed => language.pick("已完成", "Completed"),
        }
    }

    pub fn matches(self, todo: &Todo, now: DateTime<Local>) -> bool {
        match self {
            Self::Today => {
                !todo.completed
                    && todo
                        .due_at
                        .is_some_and(|due| due.date_naive() == now.date_naive())
            }
            Self::Upcoming => {
                !todo.completed
                    && todo
                        .due_at
                        .is_some_and(|due| due >= now && due <= now + Duration::hours(24))
            }
            Self::All => !todo.completed,
            Self::Completed => todo.completed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn local_at(timestamp: i64) -> DateTime<Local> {
        Local.timestamp_opt(timestamp, 0).single().unwrap()
    }

    #[test]
    fn notification_fires_at_configured_lead_time_once() {
        let now = local_at(1_750_000_000);
        let mut todo = Todo::new("交付版本", now);
        todo.due_at = Some(now + Duration::hours(2));
        todo.remind_before_minutes = Some(60);

        assert!(!todo.needs_notification(now + Duration::minutes(59)));
        assert!(todo.needs_notification(now + Duration::minutes(60)));

        todo.reminder_sent_for = todo.due_at;
        assert!(!todo.needs_notification(now + Duration::minutes(61)));
    }

    #[test]
    fn completed_items_never_notify() {
        let now = local_at(1_750_000_000);
        let mut todo = Todo::new("已完成", now);
        todo.due_at = Some(now);
        todo.remind_before_minutes = Some(0);
        todo.completed = true;
        assert!(!todo.needs_notification(now));
    }

    #[test]
    fn upcoming_contains_only_the_next_24_hours() {
        let now = local_at(1_750_000_000);
        let mut todo = Todo::new("即将到期", now);

        todo.due_at = Some(now + Duration::hours(24));
        assert!(TodoFilter::Upcoming.matches(&todo, now));

        todo.due_at = Some(now + Duration::hours(24) + Duration::seconds(1));
        assert!(!TodoFilter::Upcoming.matches(&todo, now));

        todo.due_at = Some(now - Duration::seconds(1));
        assert!(!TodoFilter::Upcoming.matches(&todo, now));

        todo.due_at = Some(now + Duration::hours(1));
        todo.completed = true;
        assert!(!TodoFilter::Upcoming.matches(&todo, now));
    }
}
