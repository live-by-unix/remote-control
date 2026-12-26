//! Minimal Agent Client Protocol (ACP) client over stdio.
//!
//! Speaks newline-delimited JSON-RPC 2.0 to `devin acp`. Supports the
//! baseline ACP methods plus Devin's observed extensions, capability
//! negotiation, cancellation, and agent→client requests such as
//! `session/request_permission`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, oneshot, Mutex};
use tracing::{debug, warn};

#[derive(Debug, Error)]
pub enum AcpError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("process exited")]
    Exited,
    #[error("request timed out")]
    Timeout,
    #[error("rpc error {code}: {message}")]
    Rpc { code: i64, message: String },
    #[error("protocol error: {0}")]
    Protocol(String),
}

pub type Result<T> = std::result::Result<T, AcpError>;

/// Pending client→agent requests awaiting a response.
type PendingMap = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value>>>>>;

/// An ACP message received from the agent (notification or agent→client request).
#[derive(Debug, Clone)]
pub enum AgentMessage {
    /// A notification (no id) — e.g. `session/update`, `session/update`-adjacent
    /// vendor notifications.
    Notification { method: String, params: Value },
    /// An agent→client request expecting a response (e.g. `session/request_permission`).
    Request {
        id: Value,
        method: String,
        params: Value,
    },
}

/// Handle to a running ACP agent process.
pub struct AcpClient {
    writer: Mutex<tokio::process::ChildStdin>,
    pending: PendingMap,
    /// Broadcast of every agent→client message.
    pub messages: broadcast::Sender<AgentMessage>,
    /// Channel of agent→client requests that need a response. The owner
    /// (adapter) answers via `respond`/`respond_error`.
    /// `(id, method, params)`.
    pub client_requests: broadcast::Sender<(Value, String, Value)>,
    next_id: AtomicI64,
    child: Mutex<Child>,
    pid: u32,
    initialized: Mutex<bool>,
}

/// Client capabilities we advertise during `initialize`.
#[derive(Debug, Clone, Serialize)]
pub struct ClientCapabilities {
    pub fs: FsCapabilities,
    pub terminal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FsCapabilities {
    #[serde(rename = "readTextFile")]
    pub read_text_file: bool,
    #[serde(rename = "writeTextFile")]
    pub write_text_file: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct InitializeParams {
    #[serde(rename = "protocolVersion")]
    pub protocol_version: u32,
    #[serde(rename = "clientCapabilities")]
    pub client_capabilities: ClientCapabilities,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_info: Option<ClientInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClientInfo {
    pub name: String,
    pub title: String,
    pub version: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InitializeResult {
    #[serde(rename = "protocolVersion")]
    pub protocol_version: u32,
    #[serde(rename = "agentCapabilities")]
    pub agent_capabilities: Value,
    #[serde(default)]
    pub auth_methods: Vec<AuthMethod>,
    #[serde(rename = "agentInfo", default)]
    pub agent_info: Option<Value>,
    #[serde(default)]
    pub meta: Option<Value>,
    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AuthMethod {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

impl Default for InitializeParams {
    fn default() -> Self {
        Self {
            protocol_version: 1,
            client_capabilities: ClientCapabilities {
                fs: FsCapabilities {
                    read_text_file: false,
                    write_text_file: false,
                },
                terminal: false,
                meta: None,
            },
            client_info: Some(ClientInfo {
                name: "remote-control".into(),
                title: "Remote-Control".into(),
                version: common::VERSION.into(),
            }),
        }
    }
}

/// Capabilities advertised by the agent, flattened for easy checks.
#[derive(Debug, Clone, Default)]
pub struct AgentCapabilities {
    pub raw: Value,
    pub load_session: bool,
    pub session_list: bool,
    pub session_delete: bool,
    pub session_close: bool,
    pub session_resume: bool,
    pub prompt_image: bool,
    pub prompt_embedded_context: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
}

impl AgentCapabilities {
    pub fn from_initialize(res: &InitializeResult) -> Self {
        let caps = &res.agent_capabilities;
        let sc = caps
            .get("sessionCapabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let pc = caps
            .get("promptCapabilities")
            .cloned()
            .unwrap_or(Value::Null);
        let mc = caps.get("mcpCapabilities").cloned().unwrap_or(Value::Null);
        Self {
            raw: caps.clone(),
            load_session: caps
                .get("loadSession")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            session_list: sc.get("list").map(|v| !v.is_null()).unwrap_or(false),
            session_delete: sc.get("delete").map(|v| !v.is_null()).unwrap_or(false),
            session_close: sc.get("close").map(|v| !v.is_null()).unwrap_or(false),
            session_resume: sc.get("resume").map(|v| !v.is_null()).unwrap_or(false),
            prompt_image: pc.get("image").and_then(Value::as_bool).unwrap_or(false),
            prompt_embedded_context: pc
                .get("embeddedContext")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            mcp_http: mc.get("http").and_then(Value::as_bool).unwrap_or(false),
            mcp_sse: mc.get("sse").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

impl AcpClient {
    /// Spawn `devin acp` (or the given binary+args) in `cwd`.
    pub async fn spawn(
        program: &PathBuf,
        args: &[String],
        cwd: &std::path::Path,
    ) -> Result<Arc<Self>> {
        let mut cmd = Command::new(program);
        cmd.arg("acp").args(args).current_dir(cwd);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = cmd.spawn()?;
        let pid = child.id().unwrap_or(0);
        let stdin = child
            .stdin
            .take()
            .ok_or(AcpError::Protocol("no stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or(AcpError::Protocol("no stdout".into()))?;

        let (msg_tx, _) = broadcast::channel::<AgentMessage>(1024);
        let (req_tx, _) = broadcast::channel::<(Value, String, Value)>(64);
        let pending: PendingMap = Default::default();

        // Reader task: parse stdout lines.
        {
            let pending = pending.clone();
            let msg_tx = msg_tx.clone();
            let req_tx = req_tx.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stdout).lines();
                loop {
                    match lines.next_line().await {
                        Ok(Some(line)) => {
                            if line.trim().is_empty() {
                                continue;
                            }
                            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                                debug!(
                                    "acp: non-json stdout line: {}",
                                    &line[..line.len().min(200)]
                                );
                                continue;
                            };
                            Self::dispatch_incoming(v, &pending, &msg_tx, &req_tx).await;
                        }
                        Ok(None) => break,
                        Err(e) => {
                            warn!("acp reader error: {}", e);
                            break;
                        }
                    }
                }
            });
        }

        Ok(Arc::new(Self {
            writer: Mutex::new(stdin),
            pending,
            messages: msg_tx,
            client_requests: req_tx,
            next_id: AtomicI64::new(1),
            child: Mutex::new(child),
            pid,
            initialized: Mutex::new(false),
        }))
    }

    async fn dispatch_incoming(
        v: Value,
        pending: &PendingMap,
        msg_tx: &broadcast::Sender<AgentMessage>,
        req_tx: &broadcast::Sender<(Value, String, Value)>,
    ) {
        // Response to a client request.
        if let (Some(id), Some(result)) = (
            v.get("id").and_then(Value::as_i64),
            v.get("result").or_else(|| v.get("error")),
        ) {
            if v.get("error").is_some() || v.get("result").is_some() {
                let mut map = pending.lock().await;
                if let Some(tx) = map.remove(&id) {
                    if let Some(err) = v.get("error") {
                        let _ = tx.send(Err(AcpError::Rpc {
                            code: err.get("code").and_then(Value::as_i64).unwrap_or(-1),
                            message: err
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown")
                                .to_string(),
                        }));
                    } else {
                        let _ = tx.send(Ok(result.clone()));
                    }
                }
                return;
            }
        }
        // Agent→client request (has id + method).
        if v.get("method").is_some() && v.get("id").is_some() {
            let id = v.get("id").cloned().unwrap_or(Value::Null);
            let method = v
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let params = v.get("params").cloned().unwrap_or(Value::Null);
            let _ = req_tx.send((id, method, params));
            return;
        }
        // Notification.
        if let Some(method) = v.get("method").and_then(Value::as_str) {
            let params = v.get("params").cloned().unwrap_or(Value::Null);
            let _ = msg_tx.send(AgentMessage::Notification {
                method: method.to_string(),
                params,
            });
        }
    }

    /// Raw JSON-RPC request. Returns the `result` value.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let msg = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let line = serde_json::to_string(&msg)? + "\n";
        {
            let mut w = self.writer.lock().await;
            if w.write_all(line.as_bytes()).await.is_err() {
                self.pending.lock().await.remove(&id);
                return Err(AcpError::Exited);
            }
            w.flush().await?;
        }
        match tokio::time::timeout(std::time::Duration::from_secs(120), rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(AcpError::Protocol("responder dropped".into())),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(AcpError::Timeout)
            }
        }
    }

    /// Notification (no response expected), e.g. `session/cancel`.
    pub async fn notify(&self, method: &str, params: Value) -> Result<()> {
        let msg = json!({"jsonrpc":"2.0","method":method,"params":params});
        let line = serde_json::to_string(&msg)? + "\n";
        let mut w = self.writer.lock().await;
        w.write_all(line.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    /// Send a response to an agent→client request.
    pub async fn respond(&self, id: &Value, result: Value) -> Result<()> {
        let msg = json!({"jsonrpc":"2.0","id":id,"result":result});
        let line = serde_json::to_string(&msg)? + "\n";
        let mut w = self.writer.lock().await;
        w.write_all(line.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    /// Send a JSON-RPC error response to an agent→client request.
    pub async fn respond_error(&self, id: &Value, code: i64, message: &str) -> Result<()> {
        let msg = json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}});
        let line = serde_json::to_string(&msg)? + "\n";
        let mut w = self.writer.lock().await;
        w.write_all(line.as_bytes()).await?;
        w.flush().await?;
        Ok(())
    }

    /// Perform the ACP `initialize` handshake. Must be called once.
    pub async fn initialize(&self, params: &InitializeParams) -> Result<InitializeResult> {
        let v = self
            .request("initialize", serde_json::to_value(params)?)
            .await?;
        let res: InitializeResult = serde_json::from_value(v)?;
        *self.initialized.lock().await = true;
        Ok(res)
    }

    /// `session/new`
    pub async fn session_new(&self, cwd: &str, mcp_servers: Value) -> Result<Value> {
        self.request(
            "session/new",
            json!({"cwd": cwd, "mcpServers": mcp_servers}),
        )
        .await
    }

    /// `session/load` — resume an existing session (requires `loadSession` cap).
    pub async fn session_load(
        &self,
        session_id: &str,
        cwd: &str,
        mcp_servers: Value,
    ) -> Result<Value> {
        self.request(
            "session/load",
            json!({"sessionId": session_id, "cwd": cwd, "mcpServers": mcp_servers}),
        )
        .await
    }

    /// `session/list`
    pub async fn session_list(&self, cwd: Option<&str>, cursor: Option<&str>) -> Result<Value> {
        let mut params = json!({});
        if let Some(c) = cwd {
            params["cwd"] = json!(c);
        }
        if let Some(c) = cursor {
            params["cursor"] = json!(c);
        }
        self.request("session/list", params).await
    }

    /// `session/prompt` — blocks until the turn completes; updates arrive
    /// as `session/update` notifications on `self.messages`.
    pub async fn session_prompt(&self, session_id: &str, prompt: Value) -> Result<Value> {
        self.request(
            "session/prompt",
            json!({"sessionId": session_id, "prompt": prompt}),
        )
        .await
    }

    /// `session/cancel` notification.
    pub async fn session_cancel(&self, session_id: &str) -> Result<()> {
        self.notify("session/cancel", json!({"sessionId": session_id}))
            .await
    }

    /// `session/close`
    pub async fn session_close(&self, session_id: &str) -> Result<()> {
        self.request("session/close", json!({"sessionId": session_id}))
            .await
            .map(|_| ())
    }

    /// `session/set_mode`
    pub async fn session_set_mode(&self, session_id: &str, mode_id: &str) -> Result<Value> {
        self.request(
            "session/set_mode",
            json!({"sessionId": session_id, "modeId": mode_id}),
        )
        .await
    }

    /// `session/set_config_option`
    pub async fn session_set_config_option(
        &self,
        session_id: &str,
        config_id: &str,
        value: &str,
    ) -> Result<Value> {
        self.request(
            "session/set_config_option",
            json!({"sessionId": session_id, "configId": config_id, "value": value}),
        )
        .await
    }

    /// `authenticate`
    pub async fn authenticate(&self, method_id: &str) -> Result<Value> {
        self.request("authenticate", json!({"methodId": method_id}))
            .await
    }

    /// Terminate the child process.
    pub async fn shutdown(&self) {
        let mut child = self.child.lock().await;
        let _ = child.start_kill();
        let _ = child.wait().await;
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }
}
