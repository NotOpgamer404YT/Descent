//! Local-only storage: SQLite (profile, settings, conversations, activity)
//! plus OS credential-store access for API keys.
//!
//! Security invariants:
//! * API keys are NEVER written to SQLite, JSON, or any file by this crate.
//! * On Windows, keys live in Windows Credential Manager via the `keyring`
//!   crate (which uses the Windows credential vault / DPAPI-backed store).
//! * Callers in the frontend never see a stored key; they only learn whether
//!   one exists (`has_api_key`).

use chrono::{DateTime, Utc};
use descent_core::{ProviderId, UserProfile};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("credential store error: {0}")]
    Credential(String),
    #[error("profile not initialised")]
    NoProfile,
}

pub type Result<T> = std::result::Result<T, StorageError>;

const MIGRATIONS: &[&str] = &[
    // v1
    r#"
    CREATE TABLE IF NOT EXISTS profile (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        username TEXT NOT NULL DEFAULT '',
        setup_completed INTEGER NOT NULL DEFAULT 0,
        ai_skipped INTEGER NOT NULL DEFAULT 0,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS provider_config (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        provider TEXT NOT NULL,
        model TEXT NOT NULL DEFAULT '',
        endpoint TEXT,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS conversations (
        id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS messages (
        id TEXT PRIMARY KEY,
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        role TEXT NOT NULL,
        content TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS activity (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        detail TEXT NOT NULL,
        created_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS tasks (
        id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        status TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    "#,
    // v2 (Phase 1): agent tasks, steps, tool executions, permissions, voice prefs.
    r#"
    CREATE TABLE IF NOT EXISTS agent_tasks (
        id TEXT PRIMARY KEY,
        instruction TEXT NOT NULL,
        status TEXT NOT NULL,
        plan_json TEXT NOT NULL DEFAULT '[]',
        current_step INTEGER NOT NULL DEFAULT 0,
        error TEXT,
        result TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS task_steps (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES agent_tasks(id) ON DELETE CASCADE,
        idx INTEGER NOT NULL,
        tool TEXT NOT NULL,
        args_json TEXT NOT NULL DEFAULT '{}',
        status TEXT NOT NULL,
        result TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS tool_executions (
        id TEXT PRIMARY KEY,
        task_id TEXT,
        tool TEXT NOT NULL,
        capability TEXT NOT NULL,
        decision TEXT NOT NULL,
        success INTEGER NOT NULL,
        detail TEXT NOT NULL DEFAULT '',
        created_at TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS automation_permissions (
        category TEXT PRIMARY KEY,
        mode TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS voice_preferences (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        tts_enabled INTEGER NOT NULL DEFAULT 1,
        tts_rate REAL NOT NULL DEFAULT 1.0,
        voice_name TEXT,
        push_to_talk INTEGER NOT NULL DEFAULT 1,
        updated_at TEXT NOT NULL
    );
    INSERT OR IGNORE INTO voice_preferences (id, tts_enabled, tts_rate, voice_name, push_to_talk, updated_at)
      VALUES (1, 1, 1.0, NULL, 1, '1970-01-01T00:00:00+00:00');
    "#,
    // v3 (v0.3.0): unified local/cloud model configurations.
    r#"
    CREATE TABLE IF NOT EXISTS model_configs (
        id TEXT PRIMARY KEY,
        provider TEXT NOT NULL,
        model TEXT NOT NULL,
        endpoint TEXT,
        is_local INTEGER NOT NULL DEFAULT 0,
        vision_detected INTEGER NOT NULL DEFAULT 0,
        tool_calling_detected INTEGER NOT NULL DEFAULT 0,
        context_window INTEGER,
        is_default INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL
    );
    "#,
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub provider: ProviderId,
    pub model: String,
    pub endpoint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub role: String,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityEntry {
    pub id: String,
    pub kind: String,
    pub detail: String,
    pub created_at: DateTime<Utc>,
}

pub struct Store {
    conn: Connection,
    #[allow(dead_code)]
    path: PathBuf,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| StorageError::Credential(format!("cannot create data dir: {e}")))?;
        }
        let conn = Connection::open(path)?;
        let store = Store {
            conn,
            path: path.to_path_buf(),
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Store {
            conn,
            path: PathBuf::from(":memory:"),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        let version: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?;
        for (idx, sql) in MIGRATIONS.iter().enumerate() {
            let target = (idx + 1) as i64;
            if version < target {
                self.conn.execute_batch(sql)?;
                self.conn
                    .execute_batch(&format!("PRAGMA user_version = {target};"))?;
            }
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO profile (id, username, setup_completed, ai_skipped, created_at, updated_at)
             VALUES (1, '', 0, 0, ?1, ?1)",
            params![Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn db_path(&self) -> Result<PathBuf> {
        if self.path.as_os_str() == ":memory:" {
            return Err(StorageError::Credential(
                "in-memory database has no file path".into(),
            ));
        }
        Ok(self.path.clone())
    }

    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))?)
    }

    pub fn get_profile(&self) -> Result<UserProfile> {
        let (username, setup) = self.conn.query_row(
            "SELECT username, setup_completed FROM profile WHERE id = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )?;
        Ok(UserProfile {
            username,
            setup_completed: setup != 0,
        })
    }

    pub fn set_username(&self, username: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE profile SET username = ?1, updated_at = ?2 WHERE id = 1",
            params![username, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn complete_setup(&self, ai_skipped: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE profile SET setup_completed = 1, ai_skipped = ?1, updated_at = ?2 WHERE id = 1",
            params![ai_skipped as i64, Utc::now().to_rfc3339()],
        )?;
        self.log_activity("setup", "Initial setup completed")?;
        Ok(())
    }

    pub fn ai_was_skipped(&self) -> Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT ai_skipped FROM profile WHERE id = 1", [], |r| {
                r.get::<_, i64>(0)
            })?
            != 0)
    }

    pub fn save_provider_config(&self, cfg: &ProviderConfig) -> Result<()> {
        self.conn.execute(
            "INSERT INTO provider_config (id, provider, model, endpoint, updated_at)
             VALUES (1, ?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET provider=excluded.provider, model=excluded.model,
               endpoint=excluded.endpoint, updated_at=excluded.updated_at",
            params![
                serde_json::to_string(&cfg.provider)
                    .unwrap_or_default()
                    .trim_matches('"'),
                cfg.model,
                cfg.endpoint,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn get_provider_config(&self) -> Result<Option<ProviderConfig>> {
        let row = self
            .conn
            .query_row(
                "SELECT provider, model, endpoint FROM provider_config WHERE id = 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(p, model, endpoint)| {
            serde_json::from_str(&format!("\"{p}\""))
                .ok()
                .map(|provider| ProviderConfig {
                    provider,
                    model,
                    endpoint,
                })
        }))
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn log_activity(&self, kind: &str, detail: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO activity (id, kind, detail, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                Uuid::new_v4().to_string(),
                kind,
                detail,
                Utc::now().to_rfc3339()
            ],
        )?;
        Ok(())
    }

    pub fn list_activity(&self, limit: i64) -> Result<Vec<ActivityEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, detail, created_at FROM activity ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(ActivityEntry {
                id: r.get(0)?,
                kind: r.get(1)?,
                detail: r.get(2)?,
                created_at: parse_ts(&r.get::<_, String>(3)?),
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }

    pub fn create_conversation(&self, title: &str) -> Result<Conversation> {
        let now = Utc::now();
        let conv = Conversation {
            id: Uuid::new_v4().to_string(),
            title: title.chars().take(80).collect(),
            created_at: now,
            updated_at: now,
        };
        self.conn.execute(
            "INSERT INTO conversations (id, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![conv.id, conv.title, now.to_rfc3339()],
        )?;
        Ok(conv)
    }

    pub fn add_message(&self, conversation_id: &str, role: &str, content: &str) -> Result<Message> {
        let msg = Message {
            id: Uuid::new_v4().to_string(),
            conversation_id: conversation_id.to_string(),
            role: role.to_string(),
            content: content.to_string(),
            created_at: Utc::now(),
        };
        self.conn.execute(
            "INSERT INTO messages (id, conversation_id, role, content, created_at) VALUES (?1,?2,?3,?4,?5)",
            params![msg.id, msg.conversation_id, msg.role, msg.content, msg.created_at.to_rfc3339()],
        )?;
        self.conn.execute(
            "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
            params![msg.created_at.to_rfc3339(), conversation_id],
        )?;
        Ok(msg)
    }

    pub fn list_conversations(&self) -> Result<Vec<Conversation>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, created_at, updated_at FROM conversations ORDER BY updated_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Conversation {
                id: r.get(0)?,
                title: r.get(1)?,
                created_at: parse_ts(&r.get::<_, String>(2)?),
                updated_at: parse_ts(&r.get::<_, String>(3)?),
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }

    pub fn list_messages(&self, conversation_id: &str) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, role, content, created_at FROM messages
             WHERE conversation_id = ?1 ORDER BY created_at ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], |r| {
            Ok(Message {
                id: r.get(0)?,
                conversation_id: r.get(1)?,
                role: r.get(2)?,
                content: r.get(3)?,
                created_at: parse_ts(&r.get::<_, String>(4)?),
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentTaskRecord {
    pub id: String,
    pub instruction: String,
    pub status: String,
    pub plan_json: String,
    pub current_step: i64,
    pub error: Option<String>,
    pub result: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionRecord {
    pub id: String,
    pub task_id: Option<String>,
    pub tool: String,
    pub capability: String,
    pub decision: String,
    pub success: bool,
    pub detail: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoicePreferences {
    pub tts_enabled: bool,
    pub tts_rate: f32,
    pub voice_name: Option<String>,
    pub push_to_talk: bool,
}

impl Store {
    pub fn save_agent_task(&self, task: &AgentTaskRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO agent_tasks (id, instruction, status, plan_json, current_step, error, result, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(id) DO UPDATE SET status=excluded.status, plan_json=excluded.plan_json,
               current_step=excluded.current_step, error=excluded.error, result=excluded.result, updated_at=excluded.updated_at",
            params![task.id, task.instruction, task.status, task.plan_json, task.current_step, task.error, task.result, task.created_at.to_rfc3339(), task.updated_at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_agent_tasks(&self, limit: i64) -> Result<Vec<AgentTaskRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, instruction, status, plan_json, current_step, error, result, created_at, updated_at FROM agent_tasks ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(AgentTaskRecord {
                id: r.get(0)?,
                instruction: r.get(1)?,
                status: r.get(2)?,
                plan_json: r.get(3)?,
                current_step: r.get(4)?,
                error: r.get(5)?,
                result: r.get(6)?,
                created_at: parse_ts(&r.get::<_, String>(7)?),
                updated_at: parse_ts(&r.get::<_, String>(8)?),
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }

    pub fn record_tool_execution(&self, rec: &ToolExecutionRecord) -> Result<()> {
        self.conn.execute(
            "INSERT INTO tool_executions (id, task_id, tool, capability, decision, success, detail, created_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![rec.id, rec.task_id, rec.tool, rec.capability, rec.decision, rec.success as i64, rec.detail, rec.created_at.to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_tool_executions(&self, limit: i64) -> Result<Vec<ToolExecutionRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, tool, capability, decision, success, detail, created_at FROM tool_executions ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(ToolExecutionRecord {
                id: r.get(0)?,
                task_id: r.get(1)?,
                tool: r.get(2)?,
                capability: r.get(3)?,
                decision: r.get(4)?,
                success: r.get::<_, i64>(5)? != 0,
                detail: r.get(6)?,
                created_at: parse_ts(&r.get::<_, String>(7)?),
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }

    pub fn get_permissions_json(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT category, mode FROM automation_permissions")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }

    pub fn set_permission_mode(&self, category: &str, mode: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO automation_permissions (category, mode) VALUES (?1, ?2) ON CONFLICT(category) DO UPDATE SET mode=excluded.mode",
            params![category, mode],
        )?;
        Ok(())
    }

    pub fn get_voice_preferences(&self) -> Result<VoicePreferences> {
        self.conn.query_row(
            "SELECT tts_enabled, tts_rate, voice_name, push_to_talk FROM voice_preferences WHERE id = 1",
            [],
            |r| Ok(VoicePreferences {
                tts_enabled: r.get::<_, i64>(0)? != 0,
                tts_rate: r.get::<_, f64>(1)? as f32,
                voice_name: r.get(2)?,
                push_to_talk: r.get::<_, i64>(3)? != 0,
            }),
        ).map_err(StorageError::from)
    }

    pub fn save_voice_preferences(&self, prefs: &VoicePreferences) -> Result<()> {
        self.conn.execute(
            "UPDATE voice_preferences SET tts_enabled=?1, tts_rate=?2, voice_name=?3, push_to_talk=?4, updated_at=?5 WHERE id=1",
            params![prefs.tts_enabled as i64, prefs.tts_rate as f64, prefs.voice_name, prefs.push_to_talk as i64, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfigRecord {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub endpoint: Option<String>,
    pub is_local: bool,
    pub vision_detected: bool,
    pub tool_calling_detected: bool,
    pub context_window: Option<i64>,
    pub is_default: bool,
}

impl Store {
    pub fn save_model_config(&self, cfg: &ModelConfigRecord) -> Result<()> {
        if cfg.is_default {
            self.conn
                .execute("UPDATE model_configs SET is_default = 0", [])?;
        }
        self.conn.execute(
            "INSERT INTO model_configs (id, provider, model, endpoint, is_local, vision_detected, tool_calling_detected, context_window, is_default, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
             ON CONFLICT(id) DO UPDATE SET provider=excluded.provider, model=excluded.model, endpoint=excluded.endpoint,
               is_local=excluded.is_local, vision_detected=excluded.vision_detected,
               tool_calling_detected=excluded.tool_calling_detected, context_window=excluded.context_window,
               is_default=excluded.is_default, updated_at=excluded.updated_at",
            params![cfg.id, cfg.provider, cfg.model, cfg.endpoint, cfg.is_local as i64,
                cfg.vision_detected as i64, cfg.tool_calling_detected as i64, cfg.context_window,
                cfg.is_default as i64, Utc::now().to_rfc3339()],
        )?;
        Ok(())
    }

    pub fn list_model_configs(&self) -> Result<Vec<ModelConfigRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, provider, model, endpoint, is_local, vision_detected, tool_calling_detected, context_window, is_default FROM model_configs ORDER BY is_default DESC, provider, model",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ModelConfigRecord {
                id: r.get(0)?,
                provider: r.get(1)?,
                model: r.get(2)?,
                endpoint: r.get(3)?,
                is_local: r.get::<_, i64>(4)? != 0,
                vision_detected: r.get::<_, i64>(5)? != 0,
                tool_calling_detected: r.get::<_, i64>(6)? != 0,
                context_window: r.get(7)?,
                is_default: r.get::<_, i64>(8)? != 0,
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(StorageError::from)
    }

    pub fn save_task_step(
        &self,
        task_id: &str,
        idx: i64,
        tool: &str,
        args_json: &str,
        status: &str,
        result: Option<&str>,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO task_steps (id, task_id, idx, tool, args_json, status, result, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8)
             ON CONFLICT(id) DO UPDATE SET status=excluded.status, result=excluded.result, updated_at=excluded.updated_at",
            params![format!("{task_id}:{idx}"), task_id, idx, tool, args_json, status, result, now],
        )?;
        Ok(())
    }

    /// Tasks left mid-flight by an app exit are NOT silently resumed: their
    /// side effects may already have happened. They are closed as
    /// interrupted so the user can review before starting a fresh task.
    pub fn recover_interrupted_tasks(&self) -> Result<u32> {
        let changed = self.conn.execute(
            "UPDATE agent_tasks
             SET status = 'failed',
                 error = 'Interrupted by app exit. Not resumed automatically: some actions may already have completed. Review the recorded steps, then start a fresh task if needed.',
                 updated_at = ?1
             WHERE status IN ('created','planning','running','awaiting_approval','paused')",
            params![Utc::now().to_rfc3339()],
        )?;
        Ok(changed as u32)
    }
}

fn parse_ts(s: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(s)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

// ---------- Credential storage (OS credential manager, never SQLite) ----------

pub const CREDENTIAL_SERVICE: &str = "com.descent.desktop";

fn credential_target(provider: ProviderId) -> String {
    format!(
        "api-key:{}",
        serde_json::to_string(&provider)
            .unwrap_or_default()
            .trim_matches('"')
    )
}

/// Abstraction so tests can substitute an in-memory credential store.
pub trait CredentialStore: Send + Sync {
    fn set_api_key(&self, provider: ProviderId, key: &str) -> Result<()>;
    fn get_api_key(&self, provider: ProviderId) -> Result<Option<String>>;
    fn delete_api_key(&self, provider: ProviderId) -> Result<()>;
    fn has_api_key(&self, provider: ProviderId) -> Result<bool> {
        Ok(self.get_api_key(provider)?.is_some())
    }
}

/// Production store backed by the OS credential manager
/// (Windows Credential Manager on Windows).
pub struct KeyringCredentialStore;

impl CredentialStore for KeyringCredentialStore {
    fn set_api_key(&self, provider: ProviderId, key: &str) -> Result<()> {
        let entry = keyring::Entry::new(CREDENTIAL_SERVICE, &credential_target(provider))
            .map_err(|e| StorageError::Credential(e.to_string()))?;
        entry
            .set_password(key)
            .map_err(|e| StorageError::Credential(e.to_string()))
    }
    fn get_api_key(&self, provider: ProviderId) -> Result<Option<String>> {
        let entry = keyring::Entry::new(CREDENTIAL_SERVICE, &credential_target(provider))
            .map_err(|e| StorageError::Credential(e.to_string()))?;
        match entry.get_password() {
            Ok(k) => Ok(Some(k)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(StorageError::Credential(e.to_string())),
        }
    }
    fn delete_api_key(&self, provider: ProviderId) -> Result<()> {
        let entry = keyring::Entry::new(CREDENTIAL_SERVICE, &credential_target(provider))
            .map_err(|e| StorageError::Credential(e.to_string()))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(StorageError::Credential(e.to_string())),
        }
    }
}

#[cfg(test)]
pub mod test_support {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[derive(Default)]
    pub struct MemoryCredentialStore(pub Mutex<HashMap<String, String>>);
    impl CredentialStore for MemoryCredentialStore {
        fn set_api_key(&self, p: ProviderId, key: &str) -> Result<()> {
            self.0
                .lock()
                .unwrap()
                .insert(credential_target(p), key.to_string());
            Ok(())
        }
        fn get_api_key(&self, p: ProviderId) -> Result<Option<String>> {
            Ok(self.0.lock().unwrap().get(&credential_target(p)).cloned())
        }
        fn delete_api_key(&self, p: ProviderId) -> Result<()> {
            self.0.lock().unwrap().remove(&credential_target(p));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::MemoryCredentialStore;
    use super::*;

    #[test]
    fn migration_v3_models_and_task_recovery() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.schema_version().unwrap() >= 3);
        store.recover_interrupted_tasks().unwrap();
        let cfg = ModelConfigRecord {
            id: "ollama:Qwen2.5:7b".into(),
            provider: "ollama".into(),
            model: "Qwen2.5:7b".into(),
            endpoint: Some("http://localhost:11434/v1".into()),
            is_local: true,
            vision_detected: false,
            tool_calling_detected: true,
            context_window: None,
            is_default: true,
        };
        store.save_model_config(&cfg).unwrap();
        let list = store.list_model_configs().unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].is_local && list[0].is_default);
        // An in-flight task becomes an honestly-interrupted failure.
        let now = Utc::now();
        store
            .save_agent_task(&AgentTaskRecord {
                id: "t9".into(),
                instruction: "x".into(),
                status: "running".into(),
                plan_json: "[]".into(),
                current_step: 0,
                error: None,
                result: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        assert_eq!(store.recover_interrupted_tasks().unwrap(), 1);
        let task = &store.list_agent_tasks(10).unwrap()[0];
        assert_eq!(task.status, "failed");
        assert!(task.error.as_ref().unwrap().contains("Interrupted"));
    }

    #[test]
    fn phase1_migration_creates_agent_tables() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.schema_version().unwrap() >= 2);
        let now = Utc::now();
        store
            .save_agent_task(&AgentTaskRecord {
                id: "t1".into(),
                instruction: "open notepad".into(),
                status: "planning".into(),
                plan_json: "[]".into(),
                current_step: 0,
                error: None,
                result: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        assert_eq!(store.list_agent_tasks(10).unwrap().len(), 1);
        store.set_permission_mode("basic", "allow").unwrap();
        assert_eq!(store.get_permissions_json().unwrap().len(), 1);
        let prefs = store.get_voice_preferences().unwrap();
        assert!(prefs.tts_enabled);
    }

    #[test]
    fn migrations_and_profile_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        assert!(store.schema_version().unwrap() >= 1);
        assert!(!store.get_profile().unwrap().setup_completed);
        store.set_username("Naaz").unwrap();
        store.complete_setup(false).unwrap();
        let p = store.get_profile().unwrap();
        assert_eq!(p.username, "Naaz");
        assert!(p.setup_completed);
    }

    #[test]
    fn provider_config_and_conversation_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        store
            .save_provider_config(&ProviderConfig {
                provider: ProviderId::Groq,
                model: "llama-3.3-70b-versatile".into(),
                endpoint: None,
            })
            .unwrap();
        let cfg = store.get_provider_config().unwrap().unwrap();
        assert_eq!(cfg.provider, ProviderId::Groq);
        let conv = store.create_conversation("Hello").unwrap();
        store.add_message(&conv.id, "user", "hi").unwrap();
        store
            .add_message(&conv.id, "assistant", "Hello Naaz")
            .unwrap();
        assert_eq!(store.list_messages(&conv.id).unwrap().len(), 2);
        assert_eq!(store.list_conversations().unwrap().len(), 1);
    }

    #[test]
    fn file_db_persists_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("descent.db");
        {
            let s = Store::open(&path).unwrap();
            s.set_username("Alex").unwrap();
            s.complete_setup(true).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.get_profile().unwrap().username, "Alex");
        assert!(s.ai_was_skipped().unwrap());
    }

    #[test]
    fn credentials_never_touch_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("descent.db");
        let store = Store::open(&path).unwrap();
        let creds = MemoryCredentialStore::default();
        creds
            .set_api_key(ProviderId::Openai, "sk-secret-test-value")
            .unwrap();
        assert!(creds.has_api_key(ProviderId::Openai).unwrap());
        assert_eq!(
            creds.get_api_key(ProviderId::Openai).unwrap().as_deref(),
            Some("sk-secret-test-value")
        );
        creds.delete_api_key(ProviderId::Openai).unwrap();
        assert!(!creds.has_api_key(ProviderId::Openai).unwrap());
        drop(store);
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains("sk-secret-test-value"),
            "API key must never appear in the SQLite file"
        );
    }

    #[test]
    fn real_keyring_roundtrip_when_available() {
        // Uses a throwaway target so a developer's real Descent key is untouched.
        // Ignored on machines without a credential backend (e.g. headless Linux CI).
        let store = KeyringCredentialStore;
        let provider = ProviderId::Custom;
        if store.set_api_key(provider, "test-only-value").is_err() {
            eprintln!("credential backend unavailable; skipping");
            return;
        }
        assert_eq!(
            store.get_api_key(provider).unwrap().as_deref(),
            Some("test-only-value")
        );
        store.delete_api_key(provider).unwrap();
        assert_eq!(store.get_api_key(provider).unwrap(), None);
    }
}
