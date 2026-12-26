//! Devin CLI integration adapter.
//!
//! Isolates all Devin-specific behaviour: ACP process management, session
//! discovery (`devin list`, ACP `session/list`), prompt execution, MCP
//! management via `devin mcp`, and Devin config file editing.
//!
//! Devin's own configuration files remain the source of truth; the
//! adapter never invents commands or config fields — everything here is
//! backed by documented `devin` CLI behaviour.

use acp_client::{AcpClient, AcpError, AgentCapabilities, AgentMessage, InitializeParams};
use database::{Db, MessageRow, SessionRow};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex, RwLock};
use tracing::{debug, info, warn};
use uuid::Uuid;

/// Events emitted by the adapter, forwarded to WebSocket clients.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AdapterEvent {
    /// Raw ACP session/update payload.
    SessionUpdate { session_id: String, update: Value },
    /// A fully persisted chat message.
    Message {
        session_id: String,
        message: MessageRow,
    },
    /// Agent asked the client for permission on a tool call.
    PermissionRequest {
        request_id: String,
        session_id: String,
        params: Value,
    },
    /// Permission request resolved/expired.
    PermissionResolved { request_id: String },
    /// ACP process lifecycle notice.
    AcpStatus {
        workspace_id: i64,
        status: String,
        detail: Option<String>,
    },
    /// MCP servers changed on disk.
    McpChanged { workspace_id: Option<i64> },
    /// Catch-all log line for the UI activity feed.
    Log { level: String, message: String },
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterError {
    #[error("devin CLI not found")]
    DevinNotFound,
    #[error("devin CLI error: {0}")]
    Devin(String),
    #[error("acp error: {0}")]
    Acp(#[from] AcpError),
    #[error("database error: {0}")]
    Db(#[from] database::DbError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, AdapterError>;

/// Per-workspace ACP connection state.
struct WorkspaceAcp {
    client: Arc<AcpClient>,
    capabilities: AgentCapabilities,
}

/// Pending client-side permission requests awaiting a UI decision.
struct PendingPermission {
    client: Arc<AcpClient>,
    rpc_id: Value,
}

/// The Devin integration facade used by the HTTP server.
pub struct DevinAdapter {
    db: Db,
    devin_binary: PathBuf,
    devin_args: Vec<String>,
    workspaces: RwLock<HashMap<i64, Arc<WorkspaceAcp>>>,
    /// workspace_id -> workspace path cache.
    ws_paths: RwLock<HashMap<i64, PathBuf>>,
    pending_permissions: Arc<Mutex<HashMap<String, PendingPermission>>>,
    /// Broadcast channel consumed by the WebSocket endpoint.
    pub events: broadcast::Sender<AdapterEvent>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DevinStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub binary_path: Option<String>,
    pub authenticated: Option<bool>,
    pub auth_detail: Option<String>,
    pub doctor_ok: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionInfo {
    #[serde(flatten)]
    pub row: SessionRow,
    pub message_count: i64,
    /// True when the session is currently running a prompt turn.
    pub running: bool,
}

impl DevinAdapter {
    pub fn new(db: Db, devin_binary: PathBuf, devin_args: Vec<String>) -> Self {
        let (events, _) = broadcast::channel(512);
        Self {
            db,
            devin_binary,
            devin_args,
            workspaces: RwLock::new(HashMap::new()),
            ws_paths: RwLock::new(HashMap::new()),
            pending_permissions: Arc::new(Mutex::new(HashMap::new())),
            events,
        }
    }

    fn emit(&self, ev: AdapterEvent) {
        let _ = self.events.send(ev);
    }

    // ---------------- Devin CLI probing ----------------

    /// Locate and probe the Devin CLI installation.
    pub async fn probe_status(&self) -> DevinStatus {
        let mut st = DevinStatus {
            installed: self.devin_binary.is_file(),
            version: None,
            binary_path: Some(self.devin_binary.display().to_string()),
            authenticated: None,
            auth_detail: None,
            doctor_ok: None,
        };
        if !st.installed {
            return st;
        }
        // `devin --version`
        match tokio::process::Command::new(&self.devin_binary)
            .arg("--version")
            .output()
            .await
        {
            Ok(out) => {
                st.version = Some(String::from_utf8_lossy(&out.stdout).trim().to_string());
            }
            Err(e) => {
                st.installed = false;
                st.auth_detail = Some(format!("failed to execute: {e}"));
            }
        }
        // `devin auth status`
        if let Ok(out) = tokio::process::Command::new(&self.devin_binary)
            .args(["auth", "status"])
            .output()
            .await
        {
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            let lower = text.to_lowercase();
            st.authenticated = Some(
                out.status.success()
                    && (lower.contains("logged in")
                        || lower.contains("authenticated")
                        || lower.contains("\"authenticated\":true")
                        || lower.contains("\"authenticated\": true")),
            );
            st.auth_detail = Some(text.trim().chars().take(500).collect());
        }
        // `devin doctor --json` (best effort)
        if let Ok(out) = tokio::process::Command::new(&self.devin_binary)
            .args(["doctor", "--json"])
            .output()
            .await
        {
            st.doctor_ok = Some(out.status.success());
        }
        st
    }

    async fn run_devin(&self, cwd: &Path, args: &[&str]) -> Result<std::process::Output> {
        tokio::process::Command::new(&self.devin_binary)
            .args(args)
            .current_dir(cwd)
            .output()
            .await
            .map_err(|e| AdapterError::Devin(format!("spawn failed: {e}")))
    }

    // ---------------- Workspaces ----------------

    /// Register a workspace directory.
    pub async fn register_workspace(&self, path: &Path, name: Option<&str>) -> Result<i64> {
        if !path.is_dir() {
            return Err(AdapterError::Other(format!(
                "not a directory: {}",
                path.display()
            )));
        }
        let canon = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let display = canon.display().to_string();
        let name = name.map(|s| s.to_string()).unwrap_or_else(|| {
            canon
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| display.clone())
        });
        let id = self.db.add_workspace(&name, &display).await?;
        self.ws_paths.write().await.insert(id, canon.clone());
        self.db.touch_workspace(id).await?;
        Ok(id)
    }

    pub async fn workspace_path(&self, id: i64) -> Result<PathBuf> {
        if let Some(p) = self.ws_paths.read().await.get(&id) {
            return Ok(p.clone());
        }
        let ws = self
            .db
            .get_workspace(id)
            .await?
            .ok_or(AdapterError::Other("workspace not found".into()))?;
        let p = PathBuf::from(&ws.path);
        self.ws_paths.write().await.insert(id, p.clone());
        Ok(p)
    }

    // ---------------- ACP process management ----------------

    /// Get or lazily spawn the ACP client for a workspace.
    pub(crate) async fn acp_for(self: &Arc<Self>, workspace_id: i64) -> Result<Arc<WorkspaceAcp>> {
        if let Some(w) = self.workspaces.read().await.get(&workspace_id) {
            return Ok(w.clone());
        }
        let path = self.workspace_path(workspace_id).await?;
        let client = AcpClient::spawn(&self.devin_binary, &self.devin_args, &path).await?;
        let instance_id = Uuid::new_v4().to_string();
        let pid = client.pid() as i64;
        self.db
            .upsert_acp_instance(&database::AcpInstance {
                id: instance_id.clone(),
                workspace_id,
                pid: Some(pid),
                status: "starting".into(),
                agent_info: None,
                capabilities: None,
                started_at: chrono::Utc::now().to_rfc3339(),
                last_active_at: None,
            })
            .await?;
        self.emit(AdapterEvent::AcpStatus {
            workspace_id,
            status: "starting".into(),
            detail: None,
        });

        // Subscribe to agent traffic BEFORE initialize so early
        // notifications (e.g. MCP server connect messages) aren't lost.
        let mut req_rx = client.client_requests.subscribe();
        let client_for_perms = client.clone();
        let perms = self.pending_permissions.clone();
        let db_for_perms = self.db.clone();
        let events_for_perms = self.events.clone();
        tokio::spawn(async move {
            loop {
                match req_rx.recv().await {
                    Ok((id, method, params)) => {
                        if method == "session/request_permission" {
                            let request_id = Uuid::new_v4().to_string();
                            let session_id = params
                                .get("sessionId")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            perms.lock().await.insert(
                                request_id.clone(),
                                PendingPermission {
                                    client: client_for_perms.clone(),
                                    rpc_id: id.clone(),
                                },
                            );
                            let _ = db_for_perms
                                .audit(
                                    "devin",
                                    "permission_request",
                                    Some(&params.to_string()),
                                    None,
                                )
                                .await;
                            let _ = events_for_perms.send(AdapterEvent::PermissionRequest {
                                request_id: request_id.clone(),
                                session_id,
                                params: params.clone(),
                            });
                            // Auto-expire after 10 minutes.
                            let rid = request_id.clone();
                            let perms2 = perms.clone();
                            let client2 = client_for_perms.clone();
                            let req_id = id.clone();
                            let events3 = events_for_perms.clone();
                            tokio::spawn(async move {
                                tokio::time::sleep(std::time::Duration::from_secs(600)).await;
                                if perms2.lock().await.remove(&rid).is_some() {
                                    let _ = client2
                                        .respond_error(
                                            &req_id,
                                            -32800,
                                            "permission request timed out",
                                        )
                                        .await;
                                    let _ = events3
                                        .send(AdapterEvent::PermissionResolved { request_id: rid });
                                }
                            });
                        } else {
                            // Unknown client method: reply method-not-found.
                            let _ = client_for_perms
                                .respond_error(
                                    &id,
                                    -32601,
                                    &format!("unsupported client method: {method}"),
                                )
                                .await;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });

        // Notifications pump.
        {
            let client2 = client.clone();
            let this = self.clone();
            let ws_id = workspace_id;
            tokio::spawn(async move {
                let mut rx = client2.messages.subscribe();
                loop {
                    match rx.recv().await {
                        Ok(AgentMessage::Notification { method, params }) => {
                            this.handle_notification(ws_id, &method, &params).await;
                        }
                        Ok(AgentMessage::Request { .. }) => {}
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });
        }

        // Initialize handshake.
        let init = client.initialize(&InitializeParams::default()).await?;
        let caps = AgentCapabilities::from_initialize(&init);
        info!(
            "acp initialized for ws {}: load_session={} list={}",
            workspace_id, caps.load_session, caps.session_list
        );
        self.db
            .set_acp_instance_status(&instance_id, "ready")
            .await?;
        self.emit(AdapterEvent::AcpStatus {
            workspace_id,
            status: "ready".into(),
            detail: init
                .agent_info
                .as_ref()
                .and_then(|v| v.get("title").and_then(Value::as_str))
                .map(String::from),
        });
        self.db
            .upsert_acp_instance(&database::AcpInstance {
                id: instance_id.clone(),
                workspace_id,
                pid: Some(pid),
                status: "ready".into(),
                agent_info: init.agent_info.as_ref().map(|v| v.to_string()),
                capabilities: Some(caps.raw.to_string()),
                started_at: chrono::Utc::now().to_rfc3339(),
                last_active_at: None,
            })
            .await?;

        let wsa = Arc::new(WorkspaceAcp {
            client,
            capabilities: caps,
        });
        self.workspaces
            .write()
            .await
            .insert(workspace_id, wsa.clone());
        Ok(wsa)
    }

    async fn handle_notification(&self, workspace_id: i64, method: &str, params: &Value) {
        match method {
            "session/update" => {
                let session_id = params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let update = params.get("update").cloned().unwrap_or(Value::Null);
                let kind = update
                    .get("sessionUpdate")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                debug!("session/update {} kind={}", session_id, kind);

                if let Some((role, msg_kind, content, tool_name)) =
                    parse_session_update(&kind, &update)
                {
                    if !content.is_empty() {
                        let row = MessageRow {
                            id: None,
                            session_id: session_id.clone(),
                            role: role.to_string(),
                            kind: msg_kind.to_string(),
                            content,
                            tool_name,
                            raw: Some(update.to_string()),
                            created_at: chrono::Utc::now().to_rfc3339(),
                        };
                        // Coalesce streaming chunks into one row, but only
                        // mid-turn: `_cognition.ai/agent_stopped` flips the
                        // session to idle at turn end, so a chunk arriving
                        // while status is idle starts a fresh message and
                        // consecutive turns never merge.
                        let running = self
                            .db
                            .get_session(&session_id)
                            .await
                            .ok()
                            .flatten()
                            .map(|s| s.status == "running")
                            .unwrap_or(false);
                        let persisted = if running {
                            self.db.append_or_insert_message(&row, 1800).await
                        } else {
                            self.db.add_message(&row).await.map(|id| {
                                let mut r = row.clone();
                                r.id = Some(id);
                                (r, false)
                            })
                        };
                        if let Ok((row, _merged)) = persisted {
                            let _ = self.events.send(AdapterEvent::Message {
                                session_id: session_id.clone(),
                                message: row,
                            });
                        }
                    }
                }
                let _ = self.events.send(AdapterEvent::SessionUpdate {
                    session_id: session_id.clone(),
                    update,
                });
                // Only mark the session as running for updates that represent
                // active turn work; metadata updates (usage, commands, mode,
                // info) can arrive after the turn has already ended.
                const ACTIVE_KINDS: &[&str] = &[
                    "user_message_chunk",
                    "agent_message_chunk",
                    "agent_thought_chunk",
                    "tool_call",
                    "tool_call_update",
                    "plan",
                ];
                if !session_id.is_empty() && ACTIVE_KINDS.contains(&kind.as_str()) {
                    if let Ok(Some(s)) = self.db.get_session(&session_id).await {
                        if s.status != "running" {
                            let mut s = s;
                            s.status = "running".into();
                            s.updated_at = chrono::Utc::now().to_rfc3339();
                            let _ = self.db.upsert_session(&s).await;
                        }
                    }
                }
            }
            "_cognition.ai/agent_stopped" => {
                if let Some(sid) = params.get("sessionId").and_then(Value::as_str) {
                    if let Ok(Some(s)) = self.db.get_session(sid).await {
                        if s.status == "running" {
                            let mut s = s;
                            s.status = "idle".into();
                            s.updated_at = chrono::Utc::now().to_rfc3339();
                            let _ = self.db.upsert_session(&s).await;
                        }
                    }
                }
            }
            "_cognition.ai/output" => {
                let msg = params.get("message").and_then(Value::as_str).unwrap_or("");
                let level = params
                    .get("level")
                    .and_then(Value::as_str)
                    .unwrap_or("info");
                let _ = self.events.send(AdapterEvent::Log {
                    level: level.to_string(),
                    message: msg.to_string(),
                });
            }
            "_cognition.ai/mcp/serversChanged" => {
                let _ = self.events.send(AdapterEvent::McpChanged {
                    workspace_id: Some(workspace_id),
                });
            }
            _ => {
                debug!("acp notification {} ws={}", method, workspace_id);
            }
        }
    }

    // ---------------- Sessions ----------------

    /// List sessions: prefer ACP `session/list` when the workspace has a live
    /// client; otherwise fall back to `devin list --format json`.
    pub async fn list_sessions(&self, workspace_id: i64) -> Result<Vec<SessionInfo>> {
        let path = self.workspace_path(workspace_id).await?;
        // Try ACP first if a client exists (don't spawn one just for listing —
        // spawning is expensive; CLI list is cheap and authoritative for cwd).
        let cli_json = self
            .run_devin(&path, &["list", "--format", "json"])
            .await
            .map_err(|e| AdapterError::Devin(e.to_string()))?;
        let text = String::from_utf8_lossy(&cli_json.stdout).to_string();
        let mut out: Vec<SessionInfo> = Vec::new();
        if cli_json.status.success() {
            if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) {
                for item in items {
                    if let Some(info) = parse_cli_session(&item, workspace_id, &path) {
                        out.push(info);
                    }
                }
            } else {
                // Some versions print human-readable picker output even with
                // --format json on TTY; surface as error detail.
                warn!(
                    "devin list json parse failed: {}",
                    &text[..text.len().min(300)]
                );
            }
        } else {
            let stderr = String::from_utf8_lossy(&cli_json.stderr).to_string();
            return Err(AdapterError::Devin(format!(
                "devin list failed: {}",
                stderr.chars().take(300).collect::<String>()
            )));
        }
        // Merge ACP-known live sessions (running status).
        let live: Vec<SessionRow> = self
            .db
            .list_sessions(Some(workspace_id), None, 500)
            .await?
            .into_iter()
            .filter(|s| s.source == "acp")
            .collect();
        for s in live {
            if !out.iter().any(|i| i.row.id == s.id) {
                let count = self.db.message_count(&s.id).await.unwrap_or(0);
                out.push(SessionInfo {
                    running: s.status == "running",
                    message_count: count,
                    row: s,
                });
            } else if let Some(slot) = out.iter_mut().find(|i| i.row.id == s.id) {
                slot.row.status = s.status.clone();
                slot.row.updated_at = s.updated_at.clone();
                slot.running = s.status == "running";
            }
        }
        // Persist discoveries so /api/sessions reflects sessions created
        // outside Remote-Control (e.g. directly in the Devin CLI).
        for info in &out {
            let mut row = info.row.clone();
            if let Ok(Some(existing)) = self.db.get_session(&row.id).await {
                // A CLI listing reports "idle"; don't downgrade a session the
                // adapter knows is running.
                if existing.status == "running" {
                    row.status = "running".into();
                }
            }
            let _ = self.db.upsert_session(&row).await;
        }
        Ok(out)
    }

    /// Create a new ACP session in a workspace.
    pub async fn create_session(self: &Arc<Self>, workspace_id: i64) -> Result<SessionRow> {
        let wsa = self.acp_for(workspace_id).await?;
        let path = self.workspace_path(workspace_id).await?;
        let res = wsa
            .client
            .session_new(&path.display().to_string(), json!([]))
            .await?;
        let session_id = res
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AdapterError::Other("session/new returned no sessionId".into()))?
            .to_string();
        let mode = res
            .pointer("/modes/currentModeId")
            .and_then(Value::as_str)
            .map(String::from);
        let model = extract_model(&res);
        let now = chrono::Utc::now().to_rfc3339();
        let row = SessionRow {
            id: session_id.clone(),
            workspace_id,
            title: None,
            status: "idle".into(),
            source: "acp".into(),
            cwd: Some(path.display().to_string()),
            mode,
            model,
            raw: Some(res.to_string()),
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_session(&row).await?;
        Ok(row)
    }

    /// Resume an existing session via `session/load` (requires capability).
    pub async fn load_session(
        self: &Arc<Self>,
        workspace_id: i64,
        session_id: &str,
    ) -> Result<SessionRow> {
        let wsa = self.acp_for(workspace_id).await?;
        if !wsa.capabilities.load_session {
            return Err(AdapterError::Other(
                "this Devin CLI version does not support session/load".into(),
            ));
        }
        let path = self.workspace_path(workspace_id).await?;
        let res = wsa
            .client
            .session_load(session_id, &path.display().to_string(), json!([]))
            .await?;
        let mode = res
            .pointer("/modes/currentModeId")
            .and_then(Value::as_str)
            .map(String::from);
        let now = chrono::Utc::now().to_rfc3339();
        let row = SessionRow {
            id: session_id.to_string(),
            workspace_id,
            title: None,
            status: "idle".into(),
            source: "acp".into(),
            cwd: Some(path.display().to_string()),
            mode,
            model: extract_model(&res),
            raw: Some(res.to_string()),
            created_at: now.clone(),
            updated_at: now,
        };
        self.db.upsert_session(&row).await?;
        Ok(row)
    }

    /// Send a prompt to a session, streaming updates via events.
    /// Returns immediately with the ACP `session/prompt` response once the
    /// turn completes — callers wanting streaming should subscribe to events.
    pub async fn send_prompt(self: &Arc<Self>, session_id: &str, text: &str) -> Result<Value> {
        // Find which workspace owns this session.
        let s = self
            .db
            .get_session(session_id)
            .await?
            .ok_or_else(|| AdapterError::Other("unknown session".into()))?;
        // Persist user message.
        let _ = self
            .db
            .add_message(&MessageRow {
                id: None,
                session_id: session_id.to_string(),
                role: "user".into(),
                kind: "text".into(),
                content: text.to_string(),
                tool_name: None,
                raw: None,
                created_at: chrono::Utc::now().to_rfc3339(),
            })
            .await;
        let mut s2 = s.clone();
        s2.status = "running".into();
        s2.updated_at = chrono::Utc::now().to_rfc3339();
        self.db.upsert_session(&s2).await?;

        let wsa = self.acp_for(s.workspace_id).await?;
        let prompt = json!([{
            "type": "text",
            "text": text,
        }]);
        let res = wsa.client.session_prompt(session_id, prompt).await;
        let now = chrono::Utc::now().to_rfc3339();
        let mut s3 = s;
        s3.status = if res.is_ok() { "idle" } else { "error" }.into();
        s3.updated_at = now;
        self.db.upsert_session(&s3).await?;
        match res {
            Ok(v) => Ok(v),
            Err(e) => {
                self.emit(AdapterEvent::Log {
                    level: "error".into(),
                    message: format!("prompt failed for {session_id}: {e}"),
                });
                Err(AdapterError::Acp(e))
            }
        }
    }

    /// Cancel the in-flight turn for a session.
    pub async fn cancel_session(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let s = self
            .db
            .get_session(session_id)
            .await?
            .ok_or_else(|| AdapterError::Other("unknown session".into()))?;
        let wsa = self.acp_for(s.workspace_id).await?;
        wsa.client.session_cancel(session_id).await?;
        Ok(())
    }

    /// Close an ACP session if the agent supports it.
    pub async fn close_session(self: &Arc<Self>, session_id: &str) -> Result<()> {
        let s = self
            .db
            .get_session(session_id)
            .await?
            .ok_or_else(|| AdapterError::Other("unknown session".into()))?;
        let wsa = self.acp_for(s.workspace_id).await?;
        if wsa.capabilities.session_close {
            let _ = wsa.client.session_close(session_id).await;
        }
        let mut s2 = s;
        s2.status = "closed".into();
        s2.updated_at = chrono::Utc::now().to_rfc3339();
        self.db.upsert_session(&s2).await?;
        Ok(())
    }

    /// Switch session mode (e.g. plan/accept-edits) when supported.
    pub async fn set_session_mode(self: &Arc<Self>, session_id: &str, mode: &str) -> Result<()> {
        let s = self
            .db
            .get_session(session_id)
            .await?
            .ok_or(AdapterError::Other("unknown session".into()))?;
        let wsa = self.acp_for(s.workspace_id).await?;
        wsa.client.session_set_mode(session_id, mode).await?;
        let mut s2 = s;
        s2.mode = Some(mode.to_string());
        s2.updated_at = chrono::Utc::now().to_rfc3339();
        self.db.upsert_session(&s2).await?;
        Ok(())
    }

    /// List sessions via ACP `session/list` for richer metadata when the
    /// agent advertises the capability.
    pub async fn acp_session_list(self: &Arc<Self>, workspace_id: i64) -> Result<Value> {
        let wsa = self.acp_for(workspace_id).await?;
        if !wsa.capabilities.session_list {
            return Err(AdapterError::Other(
                "this Devin CLI version does not advertise session/list".into(),
            ));
        }
        let path = self.workspace_path(workspace_id).await?;
        wsa.client
            .session_list(Some(&path.display().to_string()), None)
            .await
            .map_err(AdapterError::Acp)
    }

    // ---------------- Permission responses ----------------

    /// Resolve a pending permission request from the UI.
    pub async fn respond_permission(
        &self,
        request_id: &str,
        option_id: Option<&str>,
    ) -> Result<()> {
        let pending = self
            .pending_permissions
            .lock()
            .await
            .remove(request_id)
            .ok_or_else(|| AdapterError::Other("permission request not found or expired".into()))?;
        let outcome = match option_id {
            Some(oid) => json!({"outcome": "selected", "optionId": oid}),
            None => json!({"outcome": "cancelled"}),
        };
        pending
            .client
            .respond(&pending.rpc_id, json!({"outcome": outcome}))
            .await?;
        self.emit(AdapterEvent::PermissionResolved {
            request_id: request_id.to_string(),
        });
        Ok(())
    }

    // ---------------- MCP management ----------------

    /// List configured MCP servers across scopes for a workspace.
    /// Reads Devin's mcp_config.json files directly and redacts secrets.
    pub async fn list_mcp(&self, workspace_id: Option<i64>) -> Result<Vec<McpServerView>> {
        let mut out = Vec::new();
        // User scope.
        if let Some(user_file) = user_mcp_config_path() {
            out.extend(self.scan_mcp_file(&user_file, None, "user").await?);
        }
        if let Some(ws_id) = workspace_id {
            let ws_path = self.workspace_path(ws_id).await?;
            let devin_dir = ws_path.join(".devin");
            for (file, scope) in [
                (devin_dir.join("mcp_config.json"), "project"),
                (devin_dir.join("mcp_config.local.json"), "local"),
            ] {
                out.extend(self.scan_mcp_file(&file, Some(ws_id), scope).await?);
            }
        }
        Ok(out)
    }

    async fn scan_mcp_file(
        &self,
        path: &Path,
        workspace_id: Option<i64>,
        scope: &str,
    ) -> Result<Vec<McpServerView>> {
        let mut out = Vec::new();
        let Ok(text) = tokio::fs::read_to_string(path).await else {
            return Ok(out);
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            return Ok(out);
        };
        let Some(servers) = v.get("mcpServers").and_then(Value::as_object) else {
            return Ok(out);
        };
        for (name, cfg) in servers {
            let disabled = cfg
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let transport = if cfg.get("url").is_some() {
                cfg.get("transport")
                    .and_then(Value::as_str)
                    .unwrap_or("http")
                    .to_string()
            } else {
                "stdio".to_string()
            };
            let redacted = redact_config(cfg);
            // Persist metadata for the dashboard.
            let _ = self
                .db
                .replace_mcp_metadata(&database::McpMetadataParams {
                    workspace_id,
                    scope: scope.to_string(),
                    name: name.clone(),
                    transport: Some(transport.clone()),
                    source_file: path.display().to_string(),
                    disabled,
                    redacted: redacted.clone(),
                })
                .await;
            out.push(McpServerView {
                name: name.clone(),
                scope: scope.to_string(),
                workspace_id,
                transport,
                disabled,
                config: redacted,
                source_file: path.display().to_string(),
            });
        }
        Ok(out)
    }

    /// Add an MCP server via `devin mcp add`.
    #[allow(clippy::too_many_arguments)]
    pub async fn mcp_add(
        &self,
        workspace_id: Option<i64>,
        scope: &str,
        name: &str,
        transport: &str,
        url: Option<&str>,
        command: Option<&str>,
        args: &[String],
        env: &HashMap<String, String>,
        headers: &HashMap<String, String>,
    ) -> Result<()> {
        validate_mcp_name(name)?;
        let cwd = match workspace_id {
            Some(id) => self.workspace_path(id).await?,
            None => dirs::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        };
        let mut argv: Vec<String> = vec!["mcp".into(), "add".into(), name.to_string()];
        argv.push("-s".into());
        argv.push(scope.to_string());
        match transport {
            "http" | "sse" => {
                let u = url
                    .ok_or_else(|| AdapterError::Other("url required for http transport".into()))?;
                argv.push("--url".into());
                argv.push(u.to_string());
                if transport == "sse" {
                    // devin mcp add infers http; sse is set via config file. We
                    // add then patch transport in the file.
                }
                for (k, v) in headers {
                    argv.push("-H".into());
                    argv.push(format!("{k}: {v}"));
                }
            }
            _ => {
                let cmd = command.ok_or_else(|| {
                    AdapterError::Other("command required for stdio transport".into())
                })?;
                argv.push("--command".into());
                argv.push(cmd.to_string());
                for a in args {
                    argv.push(a.clone());
                }
                for (k, v) in env {
                    argv.push("-e".into());
                    argv.push(format!("{k}={v}"));
                }
            }
        }
        self.run_devin_args(&cwd, &argv.iter().map(String::as_str).collect::<Vec<_>>())
            .await?;
        // For explicit sse transport, patch the config file.
        if transport == "sse" {
            self.patch_mcp_transport(workspace_id, scope, name, "sse")
                .await?;
        }
        self.emit(AdapterEvent::McpChanged { workspace_id });
        Ok(())
    }

    async fn patch_mcp_transport(
        &self,
        workspace_id: Option<i64>,
        scope: &str,
        name: &str,
        transport: &str,
    ) -> Result<()> {
        let path = mcp_config_path(
            workspace_id,
            scope,
            self.workspace_path_opt(workspace_id).await?,
        );
        let mut v: Value = serde_json::from_str(
            &tokio::fs::read_to_string(&path)
                .await
                .unwrap_or_else(|_| "{}".into()),
        )
        .unwrap_or_else(|_| json!({}));
        if let Some(srv) = v.pointer_mut(&format!("/mcpServers/{name}")) {
            srv["transport"] = json!(transport);
            let tmp = path.with_extension("tmp");
            tokio::fs::write(&tmp, serde_json::to_string_pretty(&v)?).await?;
            tokio::fs::rename(&tmp, &path).await?;
        }
        Ok(())
    }

    async fn workspace_path_opt(&self, id: Option<i64>) -> Result<PathBuf> {
        match id {
            Some(i) => self.workspace_path(i).await,
            None => Ok(dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"))),
        }
    }

    /// Remove an MCP server via `devin mcp remove`.
    pub async fn mcp_remove(
        &self,
        workspace_id: Option<i64>,
        scope: &str,
        name: &str,
    ) -> Result<()> {
        let cwd = self.workspace_path_opt(workspace_id).await?;
        self.run_devin_args(&cwd, &["mcp", "remove", "-s", scope, name])
            .await?;
        let _ = self.db.delete_mcp_metadata(workspace_id, scope, name).await;
        self.emit(AdapterEvent::McpChanged { workspace_id });
        Ok(())
    }

    /// Enable/disable an MCP server via `devin mcp enable|disable`.
    pub async fn mcp_set_enabled(
        &self,
        workspace_id: Option<i64>,
        scope: &str,
        name: &str,
        enabled: bool,
    ) -> Result<()> {
        let cwd = self.workspace_path_opt(workspace_id).await?;
        let action = if enabled { "enable" } else { "disable" };
        self.run_devin_args(&cwd, &["mcp", action, "-s", scope, name])
            .await?;
        self.emit(AdapterEvent::McpChanged { workspace_id });
        Ok(())
    }

    /// Show details for one server via `devin mcp get`.
    pub async fn mcp_get(
        &self,
        workspace_id: Option<i64>,
        _scope: &str,
        name: &str,
    ) -> Result<String> {
        let cwd = self.workspace_path_opt(workspace_id).await?;
        let out = self.run_devin_args(&cwd, &["mcp", "get", name]).await?;
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    /// Trigger `devin mcp login` (OAuth). Returns captured output; the CLI
    /// opens a browser — mainly useful on the host machine.
    pub async fn mcp_login(&self, workspace_id: Option<i64>, name: &str) -> Result<String> {
        let cwd = self.workspace_path_opt(workspace_id).await?;
        let out = self.run_devin_args(&cwd, &["mcp", "login", name]).await?;
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }

    pub async fn mcp_logout(&self, workspace_id: Option<i64>, name: &str) -> Result<()> {
        let cwd = self.workspace_path_opt(workspace_id).await?;
        self.run_devin_args(&cwd, &["mcp", "logout", name]).await?;
        Ok(())
    }

    async fn run_devin_args(&self, cwd: &Path, args: &[&str]) -> Result<std::process::Output> {
        let out = tokio::process::Command::new(&self.devin_binary)
            .args(args)
            .current_dir(cwd)
            .output()
            .await
            .map_err(|e| AdapterError::Devin(format!("spawn failed: {e}")))?;
        if !out.status.success() {
            return Err(AdapterError::Devin(format!(
                "devin {} failed: {}",
                args.first().copied().unwrap_or(""),
                String::from_utf8_lossy(&out.stderr)
                    .chars()
                    .take(500)
                    .collect::<String>()
            )));
        }
        Ok(out)
    }

    // ---------------- Config management ----------------

    /// Read a Devin config file for a scope.
    /// scope: "user" | "project" | "local"; workspace required except user.
    pub async fn get_config(&self, workspace_id: Option<i64>, scope: &str) -> Result<ConfigFile> {
        let path = self.config_path_for(workspace_id, scope).await?;
        let (content, mtime, exists) = match tokio::fs::read_to_string(&path).await {
            Ok(c) => {
                let mtime = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis() as i64);
                (c, mtime, true)
            }
            Err(_) => (String::new(), None, false),
        };
        let parsed = parse_json_with_comments(&content);
        let valid = parsed.is_some() || content.trim().is_empty();
        Ok(ConfigFile {
            scope: scope.to_string(),
            workspace_id,
            path: path.display().to_string(),
            exists,
            content,
            mtime,
            valid_json: valid,
        })
    }

    /// Write a Devin config file atomically with backup + mtime guard.
    pub async fn put_config(
        &self,
        workspace_id: Option<i64>,
        scope: &str,
        content: &str,
        expected_mtime: Option<i64>,
    ) -> Result<ConfigFile> {
        // Validate: must parse as JSON (comments tolerated, stripped for check).
        if !content.trim().is_empty() && parse_json_with_comments(content).is_none() {
            return Err(AdapterError::Other(
                "invalid JSON (comments are supported but must be well-formed)".into(),
            ));
        }
        let path = self.config_path_for(workspace_id, scope).await?;
        // Concurrent-modification guard.
        if let Ok(meta) = std::fs::metadata(&path) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
            if let (Some(expected), Some(actual)) = (expected_mtime, mtime) {
                if expected != actual {
                    return Err(AdapterError::Other(
                        "config file changed on disk since you loaded it; reload and retry".into(),
                    ));
                }
            }
        }
        if path.exists() {
            // Backup before overwrite.
            let backup_dir = common::backups_dir();
            let _ = tokio::fs::create_dir_all(&backup_dir).await;
            let stamp = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
            let backup = backup_dir.join(format!(
                "{}-{}-{}.bak",
                scope,
                workspace_id
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| "user".into()),
                stamp
            ));
            let _ = tokio::fs::copy(&path, &backup).await;
        }
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let tmp = path.with_extension("rc-tmp");
        tokio::fs::write(&tmp, content).await?;
        tokio::fs::rename(&tmp, &path).await?;
        self.db
            .audit(
                "admin",
                "config_write",
                Some(&path.display().to_string()),
                None,
            )
            .await?;
        self.get_config(workspace_id, scope).await
    }

    async fn config_path_for(&self, workspace_id: Option<i64>, scope: &str) -> Result<PathBuf> {
        match scope {
            "user" => Ok(user_config_path()),
            "project" => {
                let ws = workspace_id.ok_or(AdapterError::Other("workspace required".into()))?;
                Ok(self
                    .workspace_path(ws)
                    .await?
                    .join(".devin")
                    .join("config.json"))
            }
            "local" => {
                let ws = workspace_id.ok_or(AdapterError::Other("workspace required".into()))?;
                Ok(self
                    .workspace_path(ws)
                    .await?
                    .join(".devin")
                    .join("config.local.json"))
            }
            _ => Err(AdapterError::Other(format!(
                "unknown config scope: {scope}"
            ))),
        }
    }

    /// List available backup files.
    pub async fn list_backups(&self) -> Result<Vec<BackupInfo>> {
        let dir = common::backups_dir();
        let mut out = Vec::new();
        let mut rd = match tokio::fs::read_dir(&dir).await {
            Ok(r) => r,
            Err(_) => return Ok(out),
        };
        while let Ok(Some(e)) = rd.next_entry().await {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("bak") {
                let meta = e.metadata().await.ok();
                out.push(BackupInfo {
                    name: p
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default(),
                    size: meta.as_ref().map(|m| m.len()).unwrap_or(0),
                    modified: meta
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_millis() as i64),
                });
            }
        }
        out.sort_by(|a, b| b.name.cmp(&a.name));
        Ok(out)
    }

    /// Read a backup file's content.
    pub async fn get_backup(&self, name: &str) -> Result<String> {
        // Prevent path traversal.
        if name.contains('/') || name.contains('\\') || name.contains("..") {
            return Err(AdapterError::Other("invalid backup name".into()));
        }
        Ok(tokio::fs::read_to_string(common::backups_dir().join(name)).await?)
    }
}

// ---------------- helpers ----------------

fn extract_model(res: &Value) -> Option<String> {
    res.pointer("/configOptions")
        .and_then(Value::as_array)
        .and_then(|opts| {
            opts.iter()
                .find(|o| o.get("id").and_then(Value::as_str) == Some("model"))
        })
        .and_then(|o| o.get("currentValue"))
        .and_then(Value::as_str)
        .map(String::from)
}

/// Parse a `devin list --format json` item defensively.
fn parse_cli_session(item: &Value, workspace_id: i64, ws_path: &Path) -> Option<SessionInfo> {
    let id = item
        .get("id")
        .or_else(|| item.get("sessionId"))
        .or_else(|| item.get("session_id"))
        .and_then(Value::as_str)?
        .to_string();
    let title = item
        .get("title")
        .or_else(|| item.get("name"))
        .or_else(|| item.get("first_message"))
        .and_then(Value::as_str)
        .map(String::from);
    let cwd = item
        .get("cwd")
        .or_else(|| item.get("directory"))
        .or_else(|| item.get("path"))
        .and_then(Value::as_str)
        .map(String::from)
        .unwrap_or_else(|| ws_path.display().to_string());
    let updated = item
        .get("updated_at")
        .or_else(|| item.get("updatedAt"))
        .or_else(|| item.get("last_activity"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let created = item
        .get("created_at")
        .or_else(|| item.get("createdAt"))
        .and_then(Value::as_str)
        .unwrap_or(&updated)
        .to_string();
    Some(SessionInfo {
        running: false,
        message_count: 0,
        row: SessionRow {
            id,
            workspace_id,
            title,
            status: "idle".into(),
            source: "cli".into(),
            cwd: Some(cwd),
            mode: None,
            model: None,
            raw: Some(item.to_string()),
            created_at: created,
            updated_at: if updated.is_empty() {
                chrono::Utc::now().to_rfc3339()
            } else {
                updated
            },
        },
    })
}

/// Map an ACP `session/update` payload to a persistable message.
/// Returns (role, kind, content, tool_name).
fn parse_session_update(
    kind: &str,
    update: &Value,
) -> Option<(&'static str, &'static str, String, Option<String>)> {
    let block_text = |b: &Value| -> Option<String> {
        if b.get("type").and_then(Value::as_str) == Some("text") {
            b.get("text").and_then(Value::as_str).map(String::from)
        } else {
            None
        }
    };
    let content_text = |c: &Value| -> String {
        match c {
            Value::String(s) => s.clone(),
            Value::Object(_) => block_text(c).unwrap_or_default(),
            Value::Array(blocks) => blocks.iter().filter_map(block_text).collect(),
            _ => String::new(),
        }
    };
    match kind {
        "agent_message_chunk" => Some(("agent", "text", content_text(&update["content"]), None)),
        "agent_thought_chunk" => Some(("thought", "text", content_text(&update["content"]), None)),
        "user_message_chunk" => Some(("user", "text", content_text(&update["content"]), None)),
        "tool_call" => {
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("tool call");
            let kind_str = update
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("other");
            let status = update
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("pending");
            Some((
                "tool",
                "tool_call",
                format!("{title} ({kind_str}, {status})"),
                update
                    .get("title")
                    .and_then(Value::as_str)
                    .map(String::from),
            ))
        }
        "tool_call_update" => {
            let title = update
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("tool update");
            let status = update.get("status").and_then(Value::as_str).unwrap_or("");
            Some((
                "tool",
                "tool_result",
                format!("{title} → {status}"),
                update
                    .get("title")
                    .and_then(Value::as_str)
                    .map(String::from),
            ))
        }
        "plan" => {
            let entries = update.get("entries").cloned().unwrap_or(Value::Null);
            Some(("system", "plan", format!("Plan update: {}", entries), None))
        }
        "notice" => {
            let text = update
                .get("message")
                .or_else(|| update.get("content"))
                .map(content_text)
                .unwrap_or_default();
            Some(("notice", "notice", text, None))
        }
        _ => None,
    }
}

fn validate_mcp_name(name: &str) -> Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(AdapterError::Other(
            "server name must be 1-64 chars of [a-zA-Z0-9_-]".into(),
        ));
    }
    Ok(())
}

/// Redact secret-looking values from an MCP server config for API/UI use.
fn redact_config(cfg: &Value) -> Value {
    let mut v = cfg.clone();
    redact_value(&mut v);
    v
}

fn redact_value(v: &mut Value) {
    match v {
        Value::Object(map) => {
            for (k, val) in map.iter_mut() {
                let key_lower = k.to_lowercase();
                let secretish = key_lower.contains("secret")
                    || key_lower.contains("token")
                    || key_lower.contains("key")
                    || key_lower.contains("password")
                    || key_lower == "authorization";
                match val {
                    Value::Object(_) | Value::Array(_) => redact_value(val),
                    Value::String(s)
                        if secretish
                            // Preserve ${env:VAR}/${file:path} references — they
                            // are not literal secrets.
                            && !(s.starts_with("${env:") || s.starts_with("${file:")) =>
                    {
                        *s = "•••redacted•••".to_string();
                    }
                    _ => {}
                }
            }
        }
        Value::Array(arr) => {
            for item in arr.iter_mut() {
                redact_value(item);
            }
        }
        _ => {}
    }
}

/// Parse JSON that may contain `//` and `/* */` comments (Devin config format).
fn parse_json_with_comments(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok().or_else(|| {
        // Naive comment stripper: handles strings correctly enough for config files.
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        let mut in_str = false;
        let mut esc = false;
        while let Some(c) = chars.next() {
            if in_str {
                out.push(c);
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    in_str = false;
                }
                continue;
            }
            match c {
                '"' => {
                    in_str = true;
                    out.push(c);
                }
                '/' if chars.peek() == Some(&'/') => {
                    while let Some(&n) = chars.peek() {
                        if n == '\n' {
                            break;
                        }
                        chars.next();
                    }
                }
                '/' if chars.peek() == Some(&'*') => {
                    chars.next();
                    let mut prev = '\0';
                    for n in chars.by_ref() {
                        if prev == '*' && n == '/' {
                            break;
                        }
                        prev = n;
                    }
                }
                _ => out.push(c),
            }
        }
        serde_json::from_str(&out).ok()
    })
}

/// `~/.config/devin/config.json` (Windows: %APPDATA%\devin\config.json).
pub fn user_config_path() -> PathBuf {
    #[cfg(windows)]
    {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("devin")
            .join("config.json")
    }
    #[cfg(not(windows))]
    {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("devin")
            .join("config.json")
    }
}

/// `~/.config/devin/mcp_config.json` (Windows: %APPDATA%\devin\mcp_config.json).
pub fn user_mcp_config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        Some(dirs::config_dir()?.join("devin").join("mcp_config.json"))
    }
    #[cfg(not(windows))]
    {
        Some(
            dirs::home_dir()?
                .join(".config")
                .join("devin")
                .join("mcp_config.json"),
        )
    }
}

fn mcp_config_path(_workspace_id: Option<i64>, scope: &str, ws_path: PathBuf) -> PathBuf {
    match scope {
        "user" => {
            user_mcp_config_path().unwrap_or_else(|| ws_path.join(".devin").join("mcp_config.json"))
        }
        "project" => ws_path.join(".devin").join("mcp_config.json"),
        "local" => ws_path.join(".devin").join("mcp_config.local.json"),
        _ => ws_path.join(".devin").join("mcp_config.json"),
    }
}

/// Public view of one MCP server.
#[derive(Debug, Clone, Serialize)]
pub struct McpServerView {
    pub name: String,
    pub scope: String,
    pub workspace_id: Option<i64>,
    pub transport: String,
    pub disabled: bool,
    pub config: Value,
    pub source_file: String,
}

/// Config file view returned by GET /api/config.
#[derive(Debug, Clone, Serialize)]
pub struct ConfigFile {
    pub scope: String,
    pub workspace_id: Option<i64>,
    pub path: String,
    pub exists: bool,
    pub content: String,
    pub mtime: Option<i64>,
    pub valid_json: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BackupInfo {
    pub name: String,
    pub size: u64,
    pub modified: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_with_comments_parses() {
        let text = r#"{
            // line comment
            "a": 1, /* block */ "b": "http://x//not-comment"
        }"#;
        let v = parse_json_with_comments(text).unwrap();
        assert_eq!(v["a"], 1);
        assert_eq!(v["b"], "http://x//not-comment");
    }

    #[test]
    fn invalid_json_rejected() {
        assert!(parse_json_with_comments("{not json").is_none());
    }

    #[test]
    fn secrets_redacted_but_refs_kept() {
        let cfg = json!({
            "command": "npx",
            "env": {"API_KEY": "sk-live-123", "TOKEN": "${env:MY_TOKEN}"},
            "headers": {"Authorization": "Bearer abc"}
        });
        let r = redact_config(&cfg);
        assert_eq!(r["env"]["API_KEY"], "•••redacted•••");
        assert_eq!(r["env"]["TOKEN"], "${env:MY_TOKEN}");
        assert_eq!(r["headers"]["Authorization"], "•••redacted•••");
        assert_eq!(r["command"], "npx");
    }

    #[test]
    fn session_update_parsing() {
        let u =
            json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"hi"}});
        let (role, kind, content, _) = parse_session_update("agent_message_chunk", &u).unwrap();
        assert_eq!((role, kind, content.as_str()), ("agent", "text", "hi"));

        let u2 =
            json!({"sessionUpdate":"tool_call","title":"exec","kind":"execute","status":"pending"});
        let (role, kind, content, tool) = parse_session_update("tool_call", &u2).unwrap();
        assert_eq!(role, "tool");
        assert_eq!(kind, "tool_call");
        assert_eq!(tool.as_deref(), Some("exec"));
        assert!(content.contains("exec"));

        assert!(parse_session_update("available_commands_update", &json!({})).is_none());
    }

    #[test]
    fn cli_session_parsing() {
        let item = json!({"id":"abc-123","title":"Fix bug","cwd":"/x","updated_at":"2026-01-01T00:00:00Z"});
        let s = parse_cli_session(&item, 7, Path::new("/x")).unwrap();
        assert_eq!(s.row.id, "abc-123");
        assert_eq!(s.row.workspace_id, 7);
        assert_eq!(s.row.title.as_deref(), Some("Fix bug"));
    }

    #[test]
    fn mcp_name_validation() {
        assert!(validate_mcp_name("my-server_1").is_ok());
        assert!(validate_mcp_name("").is_err());
        assert!(validate_mcp_name("bad name!").is_err());
        assert!(validate_mcp_name(&"x".repeat(65)).is_err());
    }
}
