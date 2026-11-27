use anyhow::Context;
use rusqlite::{Connection, params};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::models::{InboxMessage, SessionRecord};

#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    pub fn open<P: AsRef<Path>>(path: P) -> anyhow::Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).context("Failed to create database parent directory")?;
        }

        let conn = Connection::open(path)
            .with_context(|| format!("Failed to open SQLite database at {}", path.display()))?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;",
        )?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };

        db.init_tables()?;
        Ok(db)
    }

    fn init_tables(&self) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS sessions (
                session_id TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                title TEXT,
                workspace TEXT,
                host TEXT,
                last_active_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS message_mappings (
                telegram_message_id INTEGER PRIMARY KEY,
                chat_id INTEGER NOT NULL,
                session_id TEXT NOT NULL,
                source TEXT NOT NULL,
                created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS inbox_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id TEXT NOT NULL,
                source TEXT NOT NULL,
                user_id INTEGER NOT NULL,
                content TEXT NOT NULL,
                is_reply BOOLEAN NOT NULL DEFAULT 0,
                reply_to_telegram_msg_id INTEGER,
                consumed BOOLEAN NOT NULL DEFAULT 0,
                created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS active_user_targets (
                user_id INTEGER PRIMARY KEY,
                session_id TEXT NOT NULL,
                updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            );",
        )?;

        // Migrate existing sessions tables that predate the host column
        let mut stmt = conn.prepare("PRAGMA table_info(sessions)")?;
        let has_host = stmt
            .query_map([], |row| row.get::<_, String>(1))?
            .filter_map(Result::ok)
            .any(|col| col == "host");
        if !has_host {
            conn.execute("ALTER TABLE sessions ADD COLUMN host TEXT", [])?;
        }

        Ok(())
    }

    pub fn upsert_session(
        &self,
        session_id: &str,
        source: &str,
        title: Option<&str>,
        workspace: Option<&str>,
        host: Option<&str>,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (session_id, source, title, workspace, host, last_active_at)
             VALUES (?1, ?2, ?3, ?4, ?5, CURRENT_TIMESTAMP)
             ON CONFLICT(session_id) DO UPDATE SET
                 source = excluded.source,
                 title = COALESCE(excluded.title, sessions.title),
                 workspace = COALESCE(excluded.workspace, sessions.workspace),
                 host = COALESCE(excluded.host, sessions.host),
                 last_active_at = CURRENT_TIMESTAMP;",
            params![session_id, source, title, workspace, host],
        )?;
        Ok(())
    }

    pub fn save_message_mapping(
        &self,
        telegram_message_id: i32,
        chat_id: i64,
        session_id: &str,
        source: &str,
    ) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO message_mappings (telegram_message_id, chat_id, session_id, source, created_at)
             VALUES (?1, ?2, ?3, ?4, CURRENT_TIMESTAMP)
             ON CONFLICT(telegram_message_id) DO UPDATE SET
                 chat_id = excluded.chat_id,
                 session_id = excluded.session_id,
                 source = excluded.source;",
            params![telegram_message_id, chat_id, session_id, source],
        )?;
        Ok(())
    }

    pub fn get_session_by_telegram_message(
        &self,
        telegram_message_id: i32,
    ) -> anyhow::Result<Option<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT session_id, source FROM message_mappings WHERE telegram_message_id = ?1",
        )?;
        let mut rows = stmt.query(params![telegram_message_id])?;

        if let Some(row) = rows.next()? {
            let session_id: String = row.get(0)?;
            let source: String = row.get(1)?;
            Ok(Some((session_id, source)))
        } else {
            Ok(None)
        }
    }

    pub fn save_inbox_message(
        &self,
        session_id: &str,
        source: &str,
        user_id: i64,
        content: &str,
        is_reply: bool,
        reply_to_id: Option<i32>,
    ) -> anyhow::Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO inbox_messages 
             (session_id, source, user_id, content, is_reply, reply_to_telegram_msg_id, consumed, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, CURRENT_TIMESTAMP)",
            params![session_id, source, user_id, content, is_reply, reply_to_id],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn get_unconsumed_messages(
        &self,
        session_id: &str,
        mark_consumed: bool,
    ) -> anyhow::Result<Vec<InboxMessage>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, session_id, source, user_id, content, is_reply, reply_to_telegram_msg_id, consumed, created_at
             FROM inbox_messages
             WHERE session_id = ?1 AND consumed = 0
             ORDER BY id ASC",
        )?;

        let rows = stmt.query_map(params![session_id], |row| {
            Ok(InboxMessage {
                id: row.get(0)?,
                session_id: row.get(1)?,
                source: row.get(2)?,
                user_id: row.get(3)?,
                content: row.get(4)?,
                is_reply: row.get(5)?,
                reply_to_telegram_msg_id: row.get(6)?,
                consumed: row.get(7)?,
                created_at: row.get(8)?,
            })
        })?;

        let mut messages = Vec::new();
        for r in rows {
            messages.push(r?);
        }

        if mark_consumed && !messages.is_empty() {
            conn.execute(
                "UPDATE inbox_messages SET consumed = 1 WHERE session_id = ?1 AND consumed = 0",
                params![session_id],
            )?;
        }

        Ok(messages)
    }

    pub fn mark_session_messages_consumed(&self, session_id: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE inbox_messages SET consumed = 1 WHERE session_id = ?1 AND consumed = 0",
            params![session_id],
        )?;
        Ok(())
    }

    pub fn get_session_host(&self, session_id: &str) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT host FROM sessions WHERE session_id = ?1")?;
        let mut rows = stmt.query(params![session_id])?;
        if let Some(row) = rows.next()? {
            Ok(row.get(0)?)
        } else {
            Ok(None)
        }
    }

    pub fn list_recent_sessions(&self, limit: usize) -> anyhow::Result<Vec<SessionRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT session_id, source, title, workspace, host, last_active_at
             FROM sessions
             ORDER BY last_active_at DESC
             LIMIT ?1",
        )?;

        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = stmt.query_map(params![limit], |row| {
            Ok(SessionRecord {
                session_id: row.get(0)?,
                source: row.get(1)?,
                title: row.get(2)?,
                workspace: row.get(3)?,
                host: row.get(4)?,
                last_active_at: row.get(5)?,
            })
        })?;

        let mut sessions = Vec::new();
        for r in rows {
            sessions.push(r?);
        }
        Ok(sessions)
    }

    pub fn get_user_target_session(&self, user_id: i64) -> anyhow::Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT session_id FROM active_user_targets WHERE user_id = ?1")?;
        let mut rows = stmt.query(params![user_id])?;

        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    pub fn set_user_target_session(&self, user_id: i64, session_id: &str) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO active_user_targets (user_id, session_id, updated_at)
             VALUES (?1, ?2, CURRENT_TIMESTAMP)
             ON CONFLICT(user_id) DO UPDATE SET
                 session_id = excluded.session_id,
                 updated_at = CURRENT_TIMESTAMP;",
            params![user_id, session_id],
        )?;
        Ok(())
    }

    pub fn clear_user_target_session(&self, user_id: i64) -> anyhow::Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM active_user_targets WHERE user_id = ?1",
            params![user_id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_host_migration_and_lookup() {
        let dir = std::env::temp_dir().join(format!("agent_bot_test_{}", std::process::id()));
        let db_path = dir.join("test.db");
        let _ = fs::remove_dir_all(&dir);

        // Simulate legacy DB without `host` column
        fs::create_dir_all(&dir).unwrap();
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE sessions (
                    session_id TEXT PRIMARY KEY,
                    source TEXT NOT NULL,
                    title TEXT,
                    workspace TEXT,
                    last_active_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
                );",
            )
            .unwrap();
        }

        let db = Database::open(&db_path).unwrap();
        db.upsert_session("sess-1", "agy", Some("Test"), Some("/tmp"), Some("my-mac"))
            .unwrap();
        assert_eq!(
            db.get_session_host("sess-1").unwrap().as_deref(),
            Some("my-mac")
        );

        let sessions = db.list_recent_sessions(5).unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].host.as_deref(), Some("my-mac"));

        let _ = fs::remove_dir_all(&dir);
    }
}
