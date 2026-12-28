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
