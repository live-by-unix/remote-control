//! SQLite persistence layer for Remote-Control.
//!
//! Remote-Control stores only its own metadata here. Devin CLI
//! configuration and MCP server definitions remain in Devin's own
//! config files, which are the source of truth.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::{Row, SqlitePool};
use std::str::FromStr;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("not found")]
    NotFound,
}

pub type Result<T> = std::result::Result<T, DbError>;

/// Database handle wrapper.
#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Open (creating if needed) the database at `path` and run migrations.
    pub async fn connect(path: &std::path::Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| sqlx::Error::Configuration(e.to_string().into()))?;
        }
        let opts = SqliteConnectOptions::from_str(&format!("sqlite:{}?mode=rwc", path.display()))
            .map_err(|e| sqlx::Error::Configuration(e.to_string().into()))?
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(8)
            .connect_with(opts)
            .await?;
        sqlx::migrate!("../../migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// In-memory database for tests (migrations applied).
    pub async fn connect_memory() -> Result<Self> {
        let pool = SqlitePool::connect("sqlite::memory:").await?;
        sqlx::migrate!("../../migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    // ---------- users / auth ----------

    pub async fn create_user(&self, username: &str, password_hash: &str) -> Result<i64> {
        let r = sqlx::query("INSERT INTO users (username, password_hash) VALUES (?, ?)")
            .bind(username)
            .bind(password_hash)
            .execute(&self.pool)
            .await?;
        Ok(r.last_insert_rowid())
    }

    pub async fn user_count(&self) -> Result<i64> {
        let row = sqlx::query("SELECT COUNT(*) AS c FROM users")
            .fetch_one(&self.pool)
            .await?;
        Ok(row.get::<i64, _>("c"))
    }

    pub async fn get_user_by_name(&self, username: &str) -> Result<Option<(i64, String)>> {
        let row = sqlx::query("SELECT id, password_hash FROM users WHERE username = ?")
            .bind(username)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.map(|r| (r.get::<i64, _>("id"), r.get::<String, _>("password_hash"))))
    }

    pub async fn create_auth_session(
        &self,
        id_hash: &str,
        user_id: i64,
        csrf_token: &str,
        expires_at: &str,
        ip: Option<&str>,
        user_agent: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO auth_sessions (id, user_id, csrf_token, expires_at, ip, user_agent)
             VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id_hash)
        .bind(user_id)
        .bind(csrf_token)
        .bind(expires_at)
        .bind(ip)
        .bind(user_agent)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Look up a live (non-expired, non-revoked) auth session.
    pub async fn get_auth_session(&self, id_hash: &str) -> Result<Option<AuthSession>> {
        let row = sqlx::query(
            "SELECT s.id, s.user_id, s.csrf_token, s.expires_at, s.revoked_at, u.username
             FROM auth_sessions s JOIN users u ON u.id = s.user_id
             WHERE s.id = ?",
        )
        .bind(id_hash)
        .fetch_optional(&self.pool)
        .await?;
        let Some(r) = row else { return Ok(None) };
        if r.get::<Option<String>, _>("revoked_at").is_some() {
            return Ok(None);
        }
        let expires: String = r.get("expires_at");
        if expires.as_str() <= now_rfc3339().as_str() {
            return Ok(None);
        }
        Ok(Some(AuthSession {
            id: r.get("id"),
            user_id: r.get("user_id"),
            csrf_token: r.get("csrf_token"),
            username: r.get("username"),
        }))
    }

    pub async fn revoke_auth_session(&self, id_hash: &str) -> Result<()> {
        sqlx::query("UPDATE auth_sessions SET revoked_at = ? WHERE id = ?")
            .bind(now_rfc3339())
            .bind(id_hash)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<()> {
        sqlx::query(
            "UPDATE auth_sessions SET revoked_at = ? WHERE user_id = ? AND revoked_at IS NULL",
        )
        .bind(now_rfc3339())
        .bind(user_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    // ---------- workspaces ----------

    pub async fn add_workspace(&self, name: &str, path: &str) -> Result<i64> {
        let r = sqlx::query(
            "INSERT INTO workspaces (name, path) VALUES (?, ?)
             ON CONFLICT(path) DO UPDATE SET name = excluded.name",
        )
        .bind(name)
        .bind(path)
        .execute(&self.pool)
        .await?;
        Ok(r.last_insert_rowid())
    }

    pub async fn remove_workspace(&self, id: i64) -> Result<()> {
        sqlx::query("DELETE FROM workspaces WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_workspaces(&self) -> Result<Vec<Workspace>> {
        let rows = sqlx::query(
            "SELECT w.*, (SELECT COUNT(*) FROM sessions s WHERE s.workspace_id = w.id) AS session_count
             FROM workspaces w ORDER BY w.is_default DESC, w.name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(workspace_from_row).collect())
    }

    pub async fn get_workspace(&self, id: i64) -> Result<Option<Workspace>> {
        let row = sqlx::query("SELECT * FROM workspaces WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(workspace_from_row))
    }

    pub async fn get_workspace_by_path(&self, path: &str) -> Result<Option<Workspace>> {
        let row = sqlx::query("SELECT * FROM workspaces WHERE path = ?")
            .bind(path)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(workspace_from_row))
    }

    pub async fn set_default_workspace(&self, id: i64) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE workspaces SET is_default = 0")
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE workspaces SET is_default = 1 WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn touch_workspace(&self, id: i64) -> Result<()> {
        sqlx::query("UPDATE workspaces SET last_seen_at = ? WHERE id = ?")
            .bind(now_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---------- acp instances ----------

    pub async fn upsert_acp_instance(&self, inst: &AcpInstance) -> Result<()> {
        sqlx::query(
            "INSERT INTO acp_instances (id, workspace_id, pid, status, agent_info, capabilities, started_at, last_active_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET pid=excluded.pid, status=excluded.status,
               agent_info=excluded.agent_info, capabilities=excluded.capabilities, last_active_at=excluded.last_active_at",
        )
        .bind(&inst.id)
        .bind(inst.workspace_id)
        .bind(inst.pid)
        .bind(&inst.status)
        .bind(&inst.agent_info)
        .bind(&inst.capabilities)
        .bind(&inst.started_at)
        .bind(&inst.last_active_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_acp_instance_status(&self, id: &str, status: &str) -> Result<()> {
        sqlx::query("UPDATE acp_instances SET status = ?, last_active_at = ? WHERE id = ?")
            .bind(status)
            .bind(now_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_acp_instances(&self) -> Result<Vec<AcpInstance>> {
        let rows = sqlx::query("SELECT * FROM acp_instances ORDER BY started_at DESC")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(acp_instance_from_row).collect())
    }

    // ---------- sessions ----------

    pub async fn upsert_session(&self, s: &SessionRow) -> Result<()> {
        sqlx::query(
            "INSERT INTO sessions (id, workspace_id, title, status, source, cwd, mode, model, raw, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET title=COALESCE(excluded.title, sessions.title),
               status=excluded.status, mode=excluded.mode, model=excluded.model,
               raw=COALESCE(excluded.raw, sessions.raw), updated_at=excluded.updated_at",
        )
        .bind(&s.id)
        .bind(s.workspace_id)
        .bind(&s.title)
        .bind(&s.status)
        .bind(&s.source)
        .bind(&s.cwd)
        .bind(&s.mode)
        .bind(&s.model)
        .bind(&s.raw)
        .bind(&s.created_at)
        .bind(&s.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_session(&self, id: &str) -> Result<Option<SessionRow>> {
        let row = sqlx::query("SELECT * FROM sessions WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(session_from_row))
    }

    pub async fn list_sessions(
        &self,
        workspace_id: Option<i64>,
        query: Option<&str>,
        limit: i64,
    ) -> Result<Vec<SessionRow>> {
        let mut sql = String::from("SELECT * FROM sessions WHERE 1=1");
        if workspace_id.is_some() {
            sql.push_str(" AND workspace_id = ?");
        }
        if query.is_some() {
            sql.push_str(" AND (title LIKE ? OR id LIKE ?)");
        }
        sql.push_str(" ORDER BY updated_at DESC LIMIT ?");
        let mut q = sqlx::query(&sql);
        if let Some(w) = workspace_id {
            q = q.bind(w);
        }
        let likes: Vec<String> = query
            .map(|t| vec![format!("%{t}%"), format!("%{t}%")])
            .unwrap_or_default();
        for l in &likes {
            q = q.bind(l.clone());
        }
        q = q.bind(limit);
        let rows = q.fetch_all(&self.pool).await?;
        Ok(rows.iter().map(session_from_row).collect())
    }

    // ---------- messages ----------

    pub async fn add_message(&self, m: &MessageRow) -> Result<i64> {
        let r = sqlx::query(
            "INSERT INTO messages (session_id, role, kind, content, tool_name, raw, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&m.session_id)
        .bind(&m.role)
        .bind(&m.kind)
        .bind(&m.content)
        .bind(&m.tool_name)
        .bind(&m.raw)
        .bind(&m.created_at)
        .execute(&self.pool)
        .await?;
        Ok(r.last_insert_rowid())
    }

    /// Insert a message, or append its content to the most recent message in
    /// the same session when role/kind/tool_name match and that message is
    /// newer than `merge_window_secs`. Used to coalesce streaming chunks
    /// (`agent_message_chunk`, `agent_thought_chunk`, …) into single rows.
    /// Returns (row, merged) where `row` always carries the full accumulated
    /// content and its database id.
    pub async fn append_or_insert_message(
        &self,
        m: &MessageRow,
        merge_window_secs: i64,
    ) -> Result<(MessageRow, bool)> {
        let last = sqlx::query(
            "SELECT * FROM (SELECT * FROM messages WHERE session_id = ? ORDER BY id DESC LIMIT 1)",
        )
        .bind(&m.session_id)
        .fetch_optional(&self.pool)
        .await?;
        if let Some(row) = last {
            let last_msg = message_from_row(&row);
            let fresh = chrono::DateTime::parse_from_rfc3339(&last_msg.created_at)
                .map(|t| {
                    (chrono::Utc::now() - t.with_timezone(&chrono::Utc)).num_seconds()
                        <= merge_window_secs
                })
                .unwrap_or(false);
            if fresh
                && last_msg.role == m.role
                && last_msg.kind == m.kind
                && last_msg.tool_name == m.tool_name
            {
                let last_id = last_msg.id.unwrap_or(0);
                sqlx::query("UPDATE messages SET content = content || ? WHERE id = ?")
                    .bind(&m.content)
                    .bind(last_id)
                    .execute(&self.pool)
                    .await?;
                let mut merged = last_msg;
                merged.content.push_str(&m.content);
                return Ok((merged, true));
            }
        }
        let mut row = m.clone();
        row.id = Some(self.add_message(m).await?);
        Ok((row, false))
    }

    pub async fn get_message(&self, id: i64) -> Result<Option<MessageRow>> {
        let row = sqlx::query("SELECT * FROM messages WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(row.as_ref().map(message_from_row))
    }

    pub async fn list_messages(&self, session_id: &str, limit: i64) -> Result<Vec<MessageRow>> {
        let rows = sqlx::query(
            "SELECT * FROM (SELECT * FROM messages WHERE session_id = ? ORDER BY id DESC LIMIT ?)
             ORDER BY id ASC",
        )
        .bind(session_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(message_from_row).collect())
    }

    pub async fn message_count(&self, session_id: &str) -> Result<i64> {
        let row = sqlx::query("SELECT COUNT(*) AS c FROM messages WHERE session_id = ?")
            .bind(session_id)
            .fetch_one(&self.pool)
            .await?;
        Ok(row.get::<i64, _>("c"))
    }

    // ---------- mcp metadata ----------

    pub async fn replace_mcp_metadata(&self, params: &McpMetadataParams) -> Result<()> {
        sqlx::query(
            "INSERT INTO mcp_metadata (workspace_id, scope, name, transport, source_file, disabled, redacted, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(workspace_id, scope, name) DO UPDATE SET transport=excluded.transport,
               source_file=excluded.source_file, disabled=excluded.disabled,
               redacted=excluded.redacted, updated_at=excluded.updated_at",
        )
        .bind(params.workspace_id)
        .bind(&params.scope)
        .bind(&params.name)
        .bind(&params.transport)
        .bind(&params.source_file)
        .bind(params.disabled as i64)
        .bind(params.redacted.to_string())
        .bind(now_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_mcp_metadata(
        &self,
        workspace_id: Option<i64>,
        scope: &str,
        name: &str,
    ) -> Result<()> {
        sqlx::query("DELETE FROM mcp_metadata WHERE workspace_id IS ? AND scope = ? AND name = ?")
            .bind(workspace_id)
            .bind(scope)
            .bind(name)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_mcp_metadata(&self, workspace_id: Option<i64>) -> Result<Vec<McpMeta>> {
        let rows = if let Some(w) = workspace_id {
            sqlx::query("SELECT * FROM mcp_metadata WHERE workspace_id = ? OR workspace_id IS NULL ORDER BY scope, name")
                .bind(w).fetch_all(&self.pool).await?
        } else {
            sqlx::query("SELECT * FROM mcp_metadata ORDER BY scope, name")
                .fetch_all(&self.pool)
                .await?
        };
        rows.iter()
            .map(|r| {
                Ok(McpMeta {
                    id: r.get("id"),
                    workspace_id: r.get("workspace_id"),
                    scope: r.get("scope"),
                    name: r.get("name"),
                    transport: r.get("transport"),
                    source_file: r.get("source_file"),
                    disabled: r.get::<i64, _>("disabled") != 0,
                    redacted: serde_json::from_str(&r.get::<String, _>("redacted"))
                        .unwrap_or(Value::Null),
                    updated_at: r.get("updated_at"),
                })
            })
            .collect()
    }

    // ---------- devices ----------

    pub async fn upsert_device(
        &self,
        id: &str,
        name: &str,
        ua: Option<&str>,
        ip: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO devices (id, name, user_agent, ip, last_seen_at) VALUES (?, ?, ?, ?, ?)
             ON CONFLICT(id) DO UPDATE SET last_seen_at = excluded.last_seen_at, ip = excluded.ip",
        )
        .bind(id)
        .bind(name)
        .bind(ua)
        .bind(ip)
        .bind(now_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_devices(&self) -> Result<Vec<Device>> {
        let rows = sqlx::query("SELECT * FROM devices ORDER BY created_at DESC")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .map(|r| Device {
                id: r.get("id"),
                name: r.get("name"),
                user_agent: r.get("user_agent"),
                ip: r.get("ip"),
                created_at: r.get("created_at"),
                last_seen_at: r.get("last_seen_at"),
                revoked_at: r.get("revoked_at"),
            })
            .collect())
    }

    pub async fn revoke_device(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE devices SET revoked_at = ? WHERE id = ?")
            .bind(now_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        // Also kill any auth sessions tied to this device id prefix if we stored it there.
        Ok(())
    }

    // ---------- audit ----------

    pub async fn audit(
        &self,
        actor: &str,
        action: &str,
        detail: Option<&str>,
        ip: Option<&str>,
    ) -> Result<()> {
        sqlx::query("INSERT INTO audit_logs (actor, action, detail, ip) VALUES (?, ?, ?, ?)")
            .bind(actor)
            .bind(action)
            .bind(detail)
            .bind(ip)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_audit(&self, limit: i64) -> Result<Vec<AuditEntry>> {
        let rows = sqlx::query("SELECT * FROM audit_logs ORDER BY id DESC LIMIT ?")
            .bind(limit)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows
            .iter()
            .map(|r| AuditEntry {
                id: r.get("id"),
                ts: r.get("ts"),
                actor: r.get("actor"),
                action: r.get("action"),
                detail: r.get("detail"),
                ip: r.get("ip"),
            })
            .collect())
    }

    // ---------- settings ----------

    pub async fn get_setting(&self, key: &str) -> Result<Option<Value>> {
        let row = sqlx::query("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some(r) => Ok(Some(serde_json::from_str(&r.get::<String, _>("value"))?)),
            None => Ok(None),
        }
    }

    pub async fn set_setting(&self, key: &str, value: &Value) -> Result<()> {
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(key).bind(value.to_string()).bind(now_rfc3339())
        .execute(&self.pool).await?;
        Ok(())
    }
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSession {
    pub id: String,
    pub user_id: i64,
    pub csrf_token: String,
    pub username: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Workspace {
    pub id: i64,
    pub name: String,
    pub path: String,
    pub is_default: bool,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub session_count: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AcpInstance {
    pub id: String,
    pub workspace_id: i64,
    pub pid: Option<i64>,
    pub status: String,
    pub agent_info: Option<String>,
    pub capabilities: Option<String>,
    pub started_at: String,
    pub last_active_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionRow {
    pub id: String,
    pub workspace_id: i64,
    pub title: Option<String>,
    pub status: String,
    pub source: String,
    pub cwd: Option<String>,
    pub mode: Option<String>,
    pub model: Option<String>,
    pub raw: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessageRow {
    pub id: Option<i64>,
    pub session_id: String,
    pub role: String,
    pub kind: String,
    pub content: String,
    pub tool_name: Option<String>,
    pub raw: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct McpMetadataParams {
    pub workspace_id: Option<i64>,
    pub scope: String,
    pub name: String,
    pub transport: Option<String>,
    pub source_file: String,
    pub disabled: bool,
    pub redacted: Value,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpMeta {
    pub id: i64,
    pub workspace_id: Option<i64>,
    pub scope: String,
    pub name: String,
    pub transport: Option<String>,
    pub source_file: String,
    pub disabled: bool,
    pub redacted: Value,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub user_agent: Option<String>,
    pub ip: Option<String>,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuditEntry {
    pub id: i64,
    pub ts: String,
    pub actor: String,
    pub action: String,
    pub detail: Option<String>,
    pub ip: Option<String>,
}

fn workspace_from_row(r: &sqlx::sqlite::SqliteRow) -> Workspace {
    Workspace {
        id: r.get("id"),
        name: r.get("name"),
        path: r.get("path"),
        is_default: r.get::<i64, _>("is_default") != 0,
        created_at: r.get("created_at"),
        last_seen_at: r.get("last_seen_at"),
        session_count: r.try_get("session_count").unwrap_or(0),
    }
}

fn acp_instance_from_row(r: &sqlx::sqlite::SqliteRow) -> AcpInstance {
    AcpInstance {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        pid: r.get("pid"),
        status: r.get("status"),
        agent_info: r.get("agent_info"),
        capabilities: r.get("capabilities"),
        started_at: r.get("started_at"),
        last_active_at: r.get("last_active_at"),
    }
}

fn session_from_row(r: &sqlx::sqlite::SqliteRow) -> SessionRow {
    SessionRow {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        title: r.get("title"),
        status: r.get("status"),
        source: r.get("source"),
        cwd: r.get("cwd"),
        mode: r.get("mode"),
        model: r.get("model"),
        raw: r.get("raw"),
        created_at: r.get("created_at"),
        updated_at: r.get("updated_at"),
    }
}

fn message_from_row(r: &sqlx::sqlite::SqliteRow) -> MessageRow {
    MessageRow {
        id: Some(r.get("id")),
        session_id: r.get("session_id"),
        role: r.get("role"),
        kind: r.get("kind"),
        content: r.get("content"),
        tool_name: r.get("tool_name"),
        raw: r.get("raw"),
        created_at: r.get("created_at"),
    }
}
