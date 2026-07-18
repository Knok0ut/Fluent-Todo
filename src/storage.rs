use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use chrono::{DateTime, Local, TimeZone};
use rusqlite::{Connection, OptionalExtension, params};
use uuid::Uuid;

use crate::model::Todo;

pub struct Database {
    connection: Connection,
    path: PathBuf,
}

impl Database {
    pub fn open_default() -> Result<Self> {
        let directory = dirs::data_local_dir()
            .context("unable to locate the Windows local data directory")?
            .join("FluentTodo");
        fs::create_dir_all(&directory)
            .context("unable to create the application data directory")?;
        Self::open(directory.join("todos.db"))
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_owned();
        let connection = Connection::open(&path)
            .with_context(|| format!("unable to open database: {}", path.display()))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", "ON")?;

        let database = Self { connection, path };
        database.migrate()?;
        Ok(database)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn migrate(&self) -> Result<()> {
        self.connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS todos (
                id TEXT PRIMARY KEY NOT NULL,
                title TEXT NOT NULL,
                note TEXT NOT NULL DEFAULT '',
                completed INTEGER NOT NULL DEFAULT 0,
                due_at_ms INTEGER,
                remind_before_minutes INTEGER,
                reminder_sent_for_ms INTEGER,
                created_at_ms INTEGER NOT NULL,
                updated_at_ms INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_todos_due_at ON todos(completed, due_at_ms);
            PRAGMA user_version = 1;",
        )?;
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<Todo>> {
        let mut statement = self.connection.prepare(
            "SELECT id, title, note, completed, due_at_ms, remind_before_minutes,
                    reminder_sent_for_ms, created_at_ms, updated_at_ms
             FROM todos
             ORDER BY completed ASC, due_at_ms IS NULL ASC, due_at_ms ASC, created_at_ms DESC",
        )?;

        let rows = statement.query_map([], |row| {
            let id: String = row.get(0)?;
            let due_at_ms: Option<i64> = row.get(4)?;
            let reminder_sent_for_ms: Option<i64> = row.get(6)?;
            let created_at_ms: i64 = row.get(7)?;
            let updated_at_ms: i64 = row.get(8)?;

            Ok(Todo {
                id: Uuid::parse_str(&id).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        36,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?,
                title: row.get(1)?,
                note: row.get(2)?,
                completed: row.get::<_, i64>(3)? != 0,
                due_at: due_at_ms.map(from_millis).transpose()?,
                remind_before_minutes: row.get(5)?,
                reminder_sent_for: reminder_sent_for_ms.map(from_millis).transpose()?,
                created_at: from_millis(created_at_ms)?,
                updated_at: from_millis(updated_at_ms)?,
            })
        })?;

        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get(&self, id: Uuid) -> Result<Option<Todo>> {
        Ok(self.list()?.into_iter().find(|todo| todo.id == id))
    }

    pub fn save(&self, todo: &Todo) -> Result<()> {
        self.connection.execute(
            "INSERT INTO todos (
                id, title, note, completed, due_at_ms, remind_before_minutes,
                reminder_sent_for_ms, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                note = excluded.note,
                completed = excluded.completed,
                due_at_ms = excluded.due_at_ms,
                remind_before_minutes = excluded.remind_before_minutes,
                reminder_sent_for_ms = excluded.reminder_sent_for_ms,
                updated_at_ms = excluded.updated_at_ms",
            params![
                todo.id.to_string(),
                todo.title,
                todo.note,
                i64::from(todo.completed),
                todo.due_at.map(|date| date.timestamp_millis()),
                todo.remind_before_minutes,
                todo.reminder_sent_for.map(|date| date.timestamp_millis()),
                todo.created_at.timestamp_millis(),
                todo.updated_at.timestamp_millis(),
            ],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: Uuid) -> Result<bool> {
        Ok(self
            .connection
            .execute("DELETE FROM todos WHERE id = ?1", [id.to_string()])?
            > 0)
    }

    pub fn mark_reminder_sent(&self, id: Uuid, due_at: DateTime<Local>) -> Result<()> {
        self.connection.execute(
            "UPDATE todos SET reminder_sent_for_ms = ?1, updated_at_ms = ?2 WHERE id = ?3",
            params![
                due_at.timestamp_millis(),
                Local::now().timestamp_millis(),
                id.to_string()
            ],
        )?;
        Ok(())
    }

    pub fn count(&self) -> Result<usize> {
        self.connection
            .query_row("SELECT COUNT(*) FROM todos", [], |row| row.get::<_, i64>(0))
            .optional()?
            .map(|value| value as usize)
            .ok_or_else(|| anyhow::anyhow!("unable to read the task count"))
    }
}

fn from_millis(value: i64) -> rusqlite::Result<DateTime<Local>> {
    Local.timestamp_millis_opt(value).single().ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            "invalid timestamp".into(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;
    use tempfile::tempdir;

    #[test]
    fn persists_crud_and_deadline_fields() {
        let directory = tempdir().unwrap();
        let database = Database::open(directory.path().join("test.db")).unwrap();
        let now = Local::now();
        let mut todo = Todo::new("准备发布", now);
        todo.note = "检查安装包".into();
        todo.due_at = Some(now + Duration::hours(3));
        todo.remind_before_minutes = Some(60);

        database.save(&todo).unwrap();
        assert_eq!(database.count().unwrap(), 1);
        let loaded = database.get(todo.id).unwrap().unwrap();
        assert_eq!(loaded.title, "准备发布");
        assert_eq!(loaded.remind_before_minutes, Some(60));

        todo.completed = true;
        todo.updated_at = Local::now();
        database.save(&todo).unwrap();
        assert!(database.get(todo.id).unwrap().unwrap().completed);

        assert!(database.delete(todo.id).unwrap());
        assert_eq!(database.count().unwrap(), 0);
    }
}
