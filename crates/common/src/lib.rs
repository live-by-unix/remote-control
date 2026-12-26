//! Shared types, configuration paths and helpers for Remote-Control.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Product version, kept in sync with Cargo.toml.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default HTTP bind address.
pub const DEFAULT_HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 8787;

/// Remote-Control data directory name.
pub const DATA_DIR_NAME: &str = "remote-control";

/// Name of the session cookie.
pub const SESSION_COOKIE: &str = "rc_session";
/// Name of the CSRF token header expected on mutating requests.
pub const CSRF_HEADER: &str = "x-csrf-token";

/// Resolve the Remote-Control data directory.
///
/// Order: `REMOTE_CONTROL_HOME` env var, then
/// `~/.local/share/remote-control` (macOS/Linux) or
/// `%APPDATA%\remote-control` (Windows).
pub fn data_dir() -> PathBuf {
    if let Ok(p) = std::env::var("REMOTE_CONTROL_HOME") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(DATA_DIR_NAME)
}

/// Path of the SQLite database file.
pub fn database_path() -> PathBuf {
    data_dir().join("remote-control.db")
}

/// Path of the server configuration file (host/port/devin binary).
pub fn config_path() -> PathBuf {
    data_dir().join("config.json")
}

/// Path of the PID file used by `remote-control start/stop/status`.
pub fn pid_path() -> PathBuf {
    data_dir().join("remote-control.pid")
}

/// Directory where Devin CLI configuration backups are stored.
pub fn backups_dir() -> PathBuf {
    data_dir().join("backups")
}

/// Directory where Remote-Control writes its own logs.
pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// Server-side persisted settings (non-secret).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    /// Address to bind, e.g. `127.0.0.1` or `0.0.0.0`.
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    /// Path to the `devin` executable. Empty means auto-detect.
    #[serde(default)]
    pub devin_binary: String,
    /// Optional extra arguments passed to `devin acp`.
    #[serde(default)]
    pub devin_args: Vec<String>,
    /// Directory scanned for additional workspaces (optional).
    #[serde(default)]
    pub workspace_roots: Vec<String>,
    /// Session idle timeout in minutes before an ACP process is reaped.
    #[serde(default = "default_idle_timeout")]
    pub acp_idle_timeout_minutes: u64,
}

fn default_host() -> String {
    DEFAULT_HOST.to_string()
}
fn default_port() -> u16 {
    DEFAULT_PORT
}
fn default_idle_timeout() -> u64 {
    30
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            devin_binary: String::new(),
            devin_args: Vec::new(),
            workspace_roots: Vec::new(),
            acp_idle_timeout_minutes: default_idle_timeout(),
        }
    }
}

impl ServerConfig {
    /// Load config from disk, returning defaults when absent or corrupt.
    pub fn load() -> Self {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Atomically persist config to disk.
    pub fn save(&self) -> std::io::Result<()> {
        let dir = data_dir();
        std::fs::create_dir_all(&dir)?;
        let tmp = dir.join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap())?;
        std::fs::rename(&tmp, config_path())
    }

    /// Socket address string for the HTTP server.
    pub fn bind_addr(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// Locate the Devin CLI executable.
///
/// Resolution order: explicit path in config, `DEVIN_CLI` env var,
/// `devin` on PATH.
pub fn find_devin_binary(configured: &str) -> Option<PathBuf> {
    if !configured.is_empty() {
        let p = PathBuf::from(configured);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(p) = std::env::var("DEVIN_CLI") {
        if !p.is_empty() {
            let p = PathBuf::from(p);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    // Search PATH manually so we can also probe common install locations.
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(if cfg!(windows) { "devin.exe" } else { "devin" });
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    // Homebrew / common locations as fallback.
    let home = dirs::home_dir()?;
    let candidates = [
        home.join(".local/bin/devin"),
        home.join(".devin/bin/devin"),
        PathBuf::from("/opt/homebrew/bin/devin"),
        PathBuf::from("/usr/local/bin/devin"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

/// Structured API error envelope returned by the REST API.
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ApiError {
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

impl ApiError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self {
            error: msg.into(),
            code: None,
            details: None,
        }
    }
    pub fn with_code(mut self, code: &str) -> Self {
        self.code = Some(code.to_string());
        self
    }
}

/// De-duplicate and normalise a filesystem path for workspace identity.
pub fn canonicalize_loose(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}
