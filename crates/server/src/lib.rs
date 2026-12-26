//! Remote-Control HTTP/WebSocket server.
//!
//! Axum application exposing the REST API, `/ws` event stream, static
//! frontend assets, first-run setup, Argon2id authentication, CSRF
//! protection and audit logging.

use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
use argon2::Argon2;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use database::Db;
use devin_adapter::DevinAdapter;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::Mutex;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::trace::TraceLayer;
use tracing::warn;

/// Shared application state.
pub struct AppState {
    pub db: Db,
    pub adapter: Arc<DevinAdapter>,
    pub config: common::ServerConfig,
    /// Login rate limiter: ip -> (attempts, window_start_epoch).
    login_attempts: Mutex<HashMap<String, (u32, i64)>>,
}

pub type SharedState = Arc<AppState>;

/// Authenticated principal attached to requests.
#[derive(Clone)]
pub struct AuthCtx {
    pub session_hash: String,
    pub user_id: i64,
    pub username: String,
    pub csrf_token: String,
}

// ---------------- password hashing ----------------

fn hash_password(password: &str) -> Result<String, argon2::password_hash::Error> {
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default()
        .hash_password(password.as_bytes(), &salt)?
        .to_string())
}

fn verify_password(hash: &str, password: &str) -> bool {
    use argon2::password_hash::PasswordVerifier;
    let Ok(parsed) = argon2::PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

fn random_token() -> String {
    use rand::RngCore;
    let mut buf = [0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}

// ---------------- errors ----------------

fn api_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({"error": msg.into()}))).into_response()
}

fn adapter_err(e: devin_adapter::AdapterError) -> Response {
    api_err(StatusCode::BAD_GATEWAY, e.to_string())
}

// ---------------- middleware ----------------

/// Extract client IP (best effort behind proxies we trust only on localhost).
fn client_ip(headers: &HeaderMap, addr: Option<SocketAddr>) -> Option<String> {
    if let Some(a) = addr {
        return Some(a.ip().to_string());
    }
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Resolve the auth session from the cookie. Public endpoints opt out.
async fn auth_middleware(
    State(state): State<SharedState>,
    mut req: axum::extract::Request,
    next: Next,
) -> Response {
    let path = req.uri().path().to_string();
    let method = req.method().clone();

    // Always-public endpoints.
    let public = matches!(path.as_str(), "/api/health")
        || path == "/api/setup"
        || path == "/api/auth/login"
        || path.starts_with("/ws")
        || !path.starts_with("/api/");
    if public {
        // /ws handles its own auth inside the handler.
        return next.run(req).await;
    }

    // First-run gate: everything requires setup to be completed.
    if state.db.user_count().await.unwrap_or(0) == 0 && path != "/api/setup" {
        return api_err(StatusCode::PRECONDITION_REQUIRED, "setup_required");
    }

    let headers = req.headers().clone();
    let cookie_token = extract_cookie(&headers, common::SESSION_COOKIE);
    let Some(token) = cookie_token else {
        return api_err(StatusCode::UNAUTHORIZED, "authentication required");
    };
    let hash = sha256_hex(&token);
    let Some(sess) = state.db.get_auth_session(&hash).await.ok().flatten() else {
        return api_err(StatusCode::UNAUTHORIZED, "session expired or invalid");
    };

    // CSRF: mutating verbs must carry the token header.
    if matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        let provided = headers
            .get(common::CSRF_HEADER)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if provided != sess.csrf_token {
            return api_err(StatusCode::FORBIDDEN, "invalid or missing CSRF token");
        }
        // Origin validation when an Origin header is present.
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            if !origin_allowed(origin, &req) {
                return api_err(StatusCode::FORBIDDEN, "origin not allowed");
            }
        }
    }

    // Record device presence (throttled by upsert).
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(300).collect::<String>());
    let ip = client_ip(&headers, req.extensions().get::<SocketAddr>().copied());
    let dev_name = device_name(&ua);
    let dev_id = sha256_hex(&format!("{}|{}", sess.id, ip.clone().unwrap_or_default()));
    let _ = state
        .db
        .upsert_device(&dev_id, &dev_name, ua.as_deref(), ip.as_deref())
        .await;

    req.extensions_mut().insert(AuthCtx {
        session_hash: hash,
        user_id: sess.user_id,
        username: sess.username,
        csrf_token: sess.csrf_token,
    });
    next.run(req).await
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .find_map(|c| {
            let c = c.trim();
            c.strip_prefix(&format!("{name}=")).map(|v| v.to_string())
        })
}

fn origin_allowed(origin: &str, req: &axum::extract::Request) -> bool {
    // Allow same-origin: compare host of origin vs Host header.
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if let Ok(u) = url::Url::parse(origin) {
        if let Some(h) = u.host_str() {
            let origin_host = match u.port() {
                Some(p) => format!("{h}:{p}"),
                None => h.to_string(),
            };
            return origin_host == host;
        }
    }
    false
}

fn device_name(ua: &Option<String>) -> String {
    let ua = ua.clone().unwrap_or_default();
    let lower = ua.to_lowercase();
    if lower.contains("iphone") {
        "iPhone".into()
    } else if lower.contains("ipad") {
        "iPad".into()
    } else if lower.contains("android") {
        "Android".into()
    } else if lower.contains("macintosh") || lower.contains("mac os") {
        "Mac".into()
    } else if lower.contains("windows") {
        "Windows".into()
    } else if lower.contains("linux") {
        "Linux".into()
    } else {
        "Unknown device".into()
    }
}

// ---------------- auth endpoints ----------------

#[derive(Deserialize)]
struct SetupRequest {
    username: String,
    password: String,
}

#[derive(Serialize)]
struct SessionResponse {
    username: String,
    csrf_token: String,
}

async fn setup_status(State(state): State<SharedState>) -> Json<Value> {
    let count = state.db.user_count().await.unwrap_or(0);
    Json(json!({"needs_setup": count == 0, "users": count}))
}

async fn setup(State(state): State<SharedState>, Json(req): Json<SetupRequest>) -> Response {
    if state.db.user_count().await.unwrap_or(0) > 0 {
        return api_err(StatusCode::CONFLICT, "setup already completed");
    }
    if req.username.trim().len() < 3 || req.username.len() > 64 {
        return api_err(StatusCode::BAD_REQUEST, "username must be 3-64 characters");
    }
    if req.password.len() < 10 {
        return api_err(
            StatusCode::BAD_REQUEST,
            "password must be at least 10 characters",
        );
    }
    let hash = match hash_password(&req.password) {
        Ok(h) => h,
        Err(e) => return api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    if state
        .db
        .create_user(req.username.trim(), &hash)
        .await
        .is_err()
    {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, "failed to create user");
    }
    let _ = state.db.audit("setup", "admin_created", None, None).await;
    create_session_response(&state, req.username.trim(), None, None).await
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
    password: String,
}

async fn login(
    State(state): State<SharedState>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Response {
    // Rate limit: 10 attempts / 5 min per IP.
    let ip = client_ip(&headers, None).unwrap_or_else(|| "unknown".into());
    {
        let mut map = state.login_attempts.lock().await;
        let now = Utc::now().timestamp();
        let entry = map.entry(ip.clone()).or_insert((0, now));
        if now - entry.1 > 300 {
            *entry = (0, now);
        }
        entry.0 += 1;
        if entry.0 > 10 {
            return api_err(
                StatusCode::TOO_MANY_REQUESTS,
                "too many login attempts; try again later",
            );
        }
    }
    let Some((user_id, hash)) = state
        .db
        .get_user_by_name(req.username.trim())
        .await
        .ok()
        .flatten()
    else {
        return api_err(StatusCode::UNAUTHORIZED, "invalid credentials");
    };
    if !verify_password(&hash, &req.password) {
        let _ = state
            .db
            .audit("anonymous", "login_failed", Some(&req.username), Some(&ip))
            .await;
        return api_err(StatusCode::UNAUTHORIZED, "invalid credentials");
    }
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    create_session_response(&state, &req.username, Some(user_id), ua).await
}

async fn create_session_response(
    state: &AppState,
    username: &str,
    user_id_opt: Option<i64>,
    ua: Option<&str>,
) -> Response {
    let user_id = match user_id_opt {
        Some(id) => id,
        None => match state.db.get_user_by_name(username).await.ok().flatten() {
            Some((id, _)) => id,
            None => return api_err(StatusCode::INTERNAL_SERVER_ERROR, "user lookup failed"),
        },
    };
    let token = random_token();
    let csrf = random_token();
    let expires = (Utc::now() + Duration::days(30)).to_rfc3339();
    let token_hash = sha256_hex(&token);
    if state
        .db
        .create_auth_session(&token_hash, user_id, &csrf, &expires, None, ua)
        .await
        .is_err()
    {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to create session",
        );
    }
    let _ = state.db.audit(username, "login", None, None).await;
    let cookie = format!(
        "{}={}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
        common::SESSION_COOKIE,
        token,
        30 * 24 * 3600
    );
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(SessionResponse {
            username: username.to_string(),
            csrf_token: csrf,
        }),
    )
        .into_response()
}

async fn logout(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
) -> Response {
    let _ = state.db.revoke_auth_session(&ctx.session_hash).await;
    let _ = state.db.audit(&ctx.username, "logout", None, None).await;
    let cookie = format!(
        "{}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0",
        common::SESSION_COOKIE
    );
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(json!({"ok": true})),
    )
        .into_response()
}

#[derive(Deserialize)]
struct ChangePassword {
    current_password: String,
    new_password: String,
}

async fn change_password(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Json(req): Json<ChangePassword>,
) -> Response {
    if req.new_password.len() < 10 {
        return api_err(
            StatusCode::BAD_REQUEST,
            "new password must be at least 10 characters",
        );
    }
    let Some((_, hash)) = state
        .db
        .get_user_by_name(&ctx.username)
        .await
        .ok()
        .flatten()
    else {
        return api_err(StatusCode::INTERNAL_SERVER_ERROR, "user not found");
    };
    if !verify_password(&hash, &req.current_password) {
        return api_err(StatusCode::UNAUTHORIZED, "current password incorrect");
    }
    let new_hash = match hash_password(&req.new_password) {
        Ok(h) => h,
        Err(e) => return api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    };
    // Update password: reuse create path is not possible; do it directly.
    let res = sqlx::query("UPDATE users SET password_hash = ? WHERE username = ?")
        .bind(&new_hash)
        .bind(&ctx.username)
        .execute(state.db.pool())
        .await;
    if res.is_err() {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to update password",
        );
    }
    // Revoke all other sessions for safety.
    let _ = state.db.revoke_all_user_sessions(ctx.user_id).await;
    let _ = state
        .db
        .audit(&ctx.username, "password_changed", None, None)
        .await;
    Json(json!({"ok": true})).into_response()
}

// ---------------- status ----------------

async fn status(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
) -> Json<Value> {
    let devin = state.adapter.probe_status().await;
    let workspaces = state.db.list_workspaces().await.unwrap_or_default();
    let sessions = state
        .db
        .list_sessions(None, None, 500)
        .await
        .unwrap_or_default();
    let running = sessions.iter().filter(|s| s.status == "running").count();
    let instances = state.db.list_acp_instances().await.unwrap_or_default();
    let active_instances = instances.iter().filter(|i| i.status == "ready").count();
    let cfg = &state.config;
    Json(json!({
        "server": {
            "version": common::VERSION,
            "host": cfg.host,
            "port": cfg.port,
            "data_dir": common::data_dir().display().to_string(),
            "uptime_secs": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        },
        "devin": devin,
        "counts": {
            "workspaces": workspaces.len(),
            "sessions": sessions.len(),
            "running_sessions": running,
            "acp_instances_ready": active_instances,
        },
        // Lets the SPA restore its in-memory CSRF token after a page reload;
        // the token is only ever returned to the authenticated session.
        "session": {
            "username": ctx.username,
            "csrf_token": ctx.csrf_token,
        },
    }))
}

async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": common::VERSION}))
}

// ---------------- workspaces ----------------

#[derive(Deserialize)]
struct WorkspaceRequest {
    path: String,
    name: Option<String>,
}

async fn list_workspaces(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({"workspaces": state.db.list_workspaces().await.unwrap_or_default()}))
}

async fn add_workspace(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Json(req): Json<WorkspaceRequest>,
) -> Response {
    let path = PathBuf::from(&req.path);
    match state
        .adapter
        .register_workspace(&path, req.name.as_deref())
        .await
    {
        Ok(id) => {
            let _ = state
                .db
                .audit(&ctx.username, "workspace_add", Some(&req.path), None)
                .await;
            let ws = state.db.get_workspace(id).await.ok().flatten();
            (
                StatusCode::CREATED,
                Json(json!({"id": id, "workspace": ws})),
            )
                .into_response()
        }
        Err(e) => api_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

async fn remove_workspace(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Path(id): Path<i64>,
) -> Response {
    let _ = state.db.remove_workspace(id).await;
    let _ = state
        .db
        .audit(
            &ctx.username,
            "workspace_remove",
            Some(&id.to_string()),
            None,
        )
        .await;
    Json(json!({"ok": true})).into_response()
}

async fn set_default_workspace(State(state): State<SharedState>, Path(id): Path<i64>) -> Response {
    match state.db.set_default_workspace(id).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

// ---------------- sessions ----------------

#[derive(Deserialize)]
struct SessionsQuery {
    workspace_id: Option<i64>,
    q: Option<String>,
    limit: Option<i64>,
}

async fn list_sessions_db(
    State(state): State<SharedState>,
    Query(q): Query<SessionsQuery>,
) -> Json<Value> {
    let rows = state
        .db
        .list_sessions(q.workspace_id, q.q.as_deref(), q.limit.unwrap_or(200))
        .await
        .unwrap_or_default();
    Json(json!({"sessions": rows}))
}

async fn workspace_sessions(State(state): State<SharedState>, Path(id): Path<i64>) -> Response {
    match state.adapter.list_sessions(id).await {
        Ok(list) => Json(json!({"sessions": list})).into_response(),
        Err(e) => adapter_err(e),
    }
}

async fn acp_session_list(State(state): State<SharedState>, Path(id): Path<i64>) -> Response {
    match state.adapter.acp_session_list(id).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => adapter_err(e),
    }
}

#[derive(Deserialize)]
struct CreateSessionRequest {
    workspace_id: i64,
}

async fn create_session(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Json(req): Json<CreateSessionRequest>,
) -> Response {
    match state.adapter.create_session(req.workspace_id).await {
        Ok(s) => {
            let _ = state
                .db
                .audit(&ctx.username, "session_create", Some(&s.id), None)
                .await;
            (StatusCode::CREATED, Json(json!({"session": s}))).into_response()
        }
        Err(e) => adapter_err(e),
    }
}

#[derive(Deserialize)]
struct LoadSessionRequest {
    workspace_id: i64,
}

async fn load_session(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    Json(req): Json<LoadSessionRequest>,
) -> Response {
    match state.adapter.load_session(req.workspace_id, &id).await {
        Ok(s) => Json(json!({"session": s})).into_response(),
        Err(e) => adapter_err(e),
    }
}

async fn get_session(State(state): State<SharedState>, Path(id): Path<String>) -> Response {
    let Some(s) = state.db.get_session(&id).await.ok().flatten() else {
        return api_err(StatusCode::NOT_FOUND, "session not found");
    };
    let messages = state.db.list_messages(&id, 1000).await.unwrap_or_default();
    Json(json!({"session": s, "messages": messages})).into_response()
}

#[derive(Deserialize)]
struct PromptRequest {
    text: String,
}

async fn send_prompt(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Path(id): Path<String>,
    Json(req): Json<PromptRequest>,
) -> Response {
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return api_err(StatusCode::BAD_REQUEST, "prompt text is empty");
    }
    if text.len() > 100_000 {
        return api_err(StatusCode::BAD_REQUEST, "prompt too large");
    }
    // Ensure the session exists in our DB.
    if state.db.get_session(&id).await.ok().flatten().is_none() {
        return api_err(
            StatusCode::NOT_FOUND,
            "session not found; load or create it first",
        );
    }
    let adapter = state.adapter.clone();
    let sid = id.clone();
    let uname = ctx.username.clone();
    let db = state.db.clone();
    // Run the turn in the background; updates stream over /ws and persist.
    tokio::spawn(async move {
        let _ = db.audit(&uname, "prompt_send", Some(&sid), None).await;
        if let Err(e) = adapter.send_prompt(&sid, &text).await {
            warn!("prompt failed for {}: {}", sid, e);
        }
    });
    (
        StatusCode::ACCEPTED,
        Json(json!({"ok": true, "session_id": id})),
    )
        .into_response()
}

async fn cancel_session(State(state): State<SharedState>, Path(id): Path<String>) -> Response {
    match state.adapter.cancel_session(&id).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => adapter_err(e),
    }
}

async fn close_session(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Path(id): Path<String>,
) -> Response {
    match state.adapter.close_session(&id).await {
        Ok(()) => {
            let _ = state
                .db
                .audit(&ctx.username, "session_close", Some(&id), None)
                .await;
            Json(json!({"ok": true})).into_response()
        }
        Err(e) => adapter_err(e),
    }
}

#[derive(Deserialize)]
struct ModeRequest {
    mode: String,
}

async fn set_session_mode(
    State(state): State<SharedState>,
    Path(id): Path<String>,
    Json(req): Json<ModeRequest>,
) -> Response {
    match state.adapter.set_session_mode(&id, &req.mode).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => adapter_err(e),
    }
}

// ---------------- MCP ----------------

#[derive(Deserialize)]
struct McpQuery {
    workspace_id: Option<i64>,
}

async fn list_mcp(State(state): State<SharedState>, Query(q): Query<McpQuery>) -> Response {
    match state.adapter.list_mcp(q.workspace_id).await {
        Ok(list) => Json(json!({"servers": list})).into_response(),
        Err(e) => adapter_err(e),
    }
}

#[derive(Deserialize)]
struct McpAddRequest {
    workspace_id: Option<i64>,
    scope: Option<String>,
    name: String,
    transport: Option<String>,
    url: Option<String>,
    command: Option<String>,
    args: Option<Vec<String>>,
    env: Option<HashMap<String, String>>,
    headers: Option<HashMap<String, String>>,
}

async fn add_mcp(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Json(req): Json<McpAddRequest>,
) -> Response {
    let scope = req.scope.clone().unwrap_or_else(|| {
        if req.workspace_id.is_some() {
            "local".into()
        } else {
            "user".into()
        }
    });
    if !matches!(scope.as_str(), "user" | "project" | "local") {
        return api_err(StatusCode::BAD_REQUEST, "scope must be user|project|local");
    }
    let transport = req.transport.clone().unwrap_or_else(|| {
        if req.url.is_some() {
            "http".into()
        } else {
            "stdio".into()
        }
    });
    if !matches!(transport.as_str(), "stdio" | "http" | "sse") {
        return api_err(StatusCode::BAD_REQUEST, "transport must be stdio|http|sse");
    }
    let env = req.env.clone().unwrap_or_default();
    let headers = req.headers.clone().unwrap_or_default();
    let args = req.args.clone().unwrap_or_default();
    match state
        .adapter
        .mcp_add(
            req.workspace_id,
            &scope,
            &req.name,
            &transport,
            req.url.as_deref(),
            req.command.as_deref(),
            &args,
            &env,
            &headers,
        )
        .await
    {
        Ok(()) => {
            let _ = state
                .db
                .audit(&ctx.username, "mcp_add", Some(&req.name), None)
                .await;
            (StatusCode::CREATED, Json(json!({"ok": true}))).into_response()
        }
        Err(e) => adapter_err(e),
    }
}

#[derive(Deserialize)]
struct McpPatch {
    enabled: Option<bool>,
    scope: Option<String>,
    workspace_id: Option<i64>,
}

async fn patch_mcp(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Path(name): Path<String>,
    Query(q): Query<McpQuery>,
    Json(req): Json<McpPatch>,
) -> Response {
    let scope = req
        .scope
        .clone()
        .or_else(|| q.workspace_id.map(|_| "local".to_string()))
        .unwrap_or_else(|| "user".into());
    let ws = req.workspace_id.or(q.workspace_id);
    if let Some(enabled) = req.enabled {
        match state
            .adapter
            .mcp_set_enabled(ws, &scope, &name, enabled)
            .await
        {
            Ok(()) => {
                let _ = state
                    .db
                    .audit(
                        &ctx.username,
                        if enabled { "mcp_enable" } else { "mcp_disable" },
                        Some(&name),
                        None,
                    )
                    .await;
                return Json(json!({"ok": true})).into_response();
            }
            Err(e) => return adapter_err(e),
        }
    }
    api_err(StatusCode::BAD_REQUEST, "nothing to update")
}

#[derive(Deserialize)]
struct McpNameQuery {
    scope: Option<String>,
    workspace_id: Option<i64>,
}

async fn delete_mcp(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Path(name): Path<String>,
    Query(q): Query<McpNameQuery>,
) -> Response {
    let scope = q.scope.clone().unwrap_or_else(|| "user".into());
    match state
        .adapter
        .mcp_remove(q.workspace_id, &scope, &name)
        .await
    {
        Ok(()) => {
            let _ = state
                .db
                .audit(&ctx.username, "mcp_remove", Some(&name), None)
                .await;
            Json(json!({"ok": true})).into_response()
        }
        Err(e) => adapter_err(e),
    }
}

async fn mcp_login(
    State(state): State<SharedState>,
    Path(name): Path<String>,
    Query(q): Query<McpNameQuery>,
) -> Response {
    match state.adapter.mcp_login(q.workspace_id, &name).await {
        Ok(out) => Json(json!({"ok": true, "output": out})).into_response(),
        Err(e) => adapter_err(e),
    }
}

async fn mcp_logout(
    State(state): State<SharedState>,
    Path(name): Path<String>,
    Query(q): Query<McpNameQuery>,
) -> Response {
    match state.adapter.mcp_logout(q.workspace_id, &name).await {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => adapter_err(e),
    }
}

// ---------------- config ----------------

#[derive(Deserialize)]
struct ConfigQuery {
    scope: Option<String>,
    workspace_id: Option<i64>,
}

async fn get_config(State(state): State<SharedState>, Query(q): Query<ConfigQuery>) -> Response {
    let scope = q.scope.clone().unwrap_or_else(|| "user".into());
    match state.adapter.get_config(q.workspace_id, &scope).await {
        Ok(c) => Json(json!({"config": c})).into_response(),
        Err(e) => adapter_err(e),
    }
}

#[derive(Deserialize)]
struct PutConfigRequest {
    scope: String,
    workspace_id: Option<i64>,
    content: String,
    expected_mtime: Option<i64>,
}

async fn put_config(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Json(req): Json<PutConfigRequest>,
) -> Response {
    match state
        .adapter
        .put_config(
            req.workspace_id,
            &req.scope,
            &req.content,
            req.expected_mtime,
        )
        .await
    {
        Ok(c) => {
            let _ = state
                .db
                .audit(&ctx.username, "config_write", Some(&c.path), None)
                .await;
            Json(json!({"config": c})).into_response()
        }
        Err(e) => api_err(StatusCode::BAD_REQUEST, e.to_string()),
    }
}

async fn list_backups(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({"backups": state.adapter.list_backups().await.unwrap_or_default()}))
}

async fn get_backup(State(state): State<SharedState>, Path(name): Path<String>) -> Response {
    match state.adapter.get_backup(&name).await {
        Ok(content) => Json(json!({"name": name, "content": content})).into_response(),
        Err(e) => api_err(StatusCode::NOT_FOUND, e.to_string()),
    }
}

// ---------------- audit / devices / settings ----------------

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
}

async fn list_audit(State(state): State<SharedState>, Query(q): Query<LimitQuery>) -> Json<Value> {
    Json(json!({"entries": state.db.list_audit(q.limit.unwrap_or(200)).await.unwrap_or_default()}))
}

async fn list_devices(State(state): State<SharedState>) -> Json<Value> {
    Json(json!({"devices": state.db.list_devices().await.unwrap_or_default()}))
}

async fn revoke_device(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Path(id): Path<String>,
) -> Response {
    // Devices map to auth sessions by id prefix; revoke matching sessions.
    let _ = state.db.revoke_device(&id).await;
    // Revoke auth sessions whose hash begins with the device id.
    let rows = sqlx::query("SELECT id FROM auth_sessions WHERE revoked_at IS NULL")
        .fetch_all(state.db.pool())
        .await
        .unwrap_or_default();
    for r in rows {
        let sid: String = r.get("id");
        let prefix: String = id.chars().take(16).collect();
        if !prefix.is_empty() && sid.starts_with(&prefix) {
            let _ = state.db.revoke_auth_session(&sid).await;
        }
    }
    let _ = state
        .db
        .audit(&ctx.username, "device_revoke", Some(&id), None)
        .await;
    Json(json!({"ok": true})).into_response()
}

async fn get_settings(State(state): State<SharedState>) -> Json<Value> {
    let cfg = &state.config;
    Json(json!({
        "host": cfg.host,
        "port": cfg.port,
        "devin_binary": if cfg.devin_binary.is_empty() { Value::Null } else { json!(cfg.devin_binary) },
        "devin_binary_detected": common::find_devin_binary(&cfg.devin_binary).map(|p| p.display().to_string()),
        "devin_args": cfg.devin_args,
        "workspace_roots": cfg.workspace_roots,
        "acp_idle_timeout_minutes": cfg.acp_idle_timeout_minutes,
        "data_dir": common::data_dir().display().to_string(),
        "version": common::VERSION,
    }))
}

#[derive(Deserialize)]
struct SettingsRequest {
    host: Option<String>,
    port: Option<u16>,
    devin_binary: Option<String>,
    devin_args: Option<Vec<String>>,
    workspace_roots: Option<Vec<String>>,
    acp_idle_timeout_minutes: Option<u64>,
}

async fn put_settings(
    State(state): State<SharedState>,
    axum::extract::Extension(ctx): axum::extract::Extension<AuthCtx>,
    Json(req): Json<SettingsRequest>,
) -> Response {
    let mut cfg = state.config.clone();
    if let Some(h) = req.host {
        cfg.host = h;
    }
    if let Some(p) = req.port {
        if p == 0 {
            return api_err(StatusCode::BAD_REQUEST, "invalid port");
        }
        cfg.port = p;
    }
    if let Some(b) = req.devin_binary {
        cfg.devin_binary = b;
    }
    if let Some(a) = req.devin_args {
        cfg.devin_args = a;
    }
    if let Some(w) = req.workspace_roots {
        cfg.workspace_roots = w;
    }
    if let Some(t) = req.acp_idle_timeout_minutes {
        cfg.acp_idle_timeout_minutes = t;
    }
    if cfg.host != "127.0.0.1" && cfg.host != "localhost" && cfg.host != "::1" {
        // Non-localhost bind is allowed but we warn loudly in audit.
        let _ = state
            .db
            .audit(
                &ctx.username,
                "settings_bind_nonlocal",
                Some(&cfg.host),
                None,
            )
            .await;
    }
    if cfg.save().is_err() {
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to persist settings",
        );
    }
    let _ = state
        .db
        .audit(&ctx.username, "settings_update", None, None)
        .await;
    Json(json!({"ok": true, "restart_required": true})).into_response()
}

// ---------------- permissions ----------------

#[derive(Deserialize)]
struct PermissionResponse {
    option_id: Option<String>,
}

async fn respond_permission(
    State(state): State<SharedState>,
    Path(request_id): Path<String>,
    Json(req): Json<PermissionResponse>,
) -> Response {
    match state
        .adapter
        .respond_permission(&request_id, req.option_id.as_deref())
        .await
    {
        Ok(()) => Json(json!({"ok": true})).into_response(),
        Err(e) => adapter_err(e),
    }
}

// ---------------- WebSocket ----------------

async fn ws_handler(
    ws: WebSocketUpgrade,
    State(state): State<SharedState>,
    headers: HeaderMap,
) -> Response {
    // Authenticate via cookie — WS cannot rely on middleware ordering here
    // because /ws is public in auth_middleware; enforce here.
    let authed = match extract_cookie(&headers, common::SESSION_COOKIE) {
        Some(token) => {
            let hash = sha256_hex(&token);
            state
                .db
                .get_auth_session(&hash)
                .await
                .ok()
                .flatten()
                .is_some()
        }
        None => false,
    };
    if !authed {
        return api_err(StatusCode::UNAUTHORIZED, "authentication required");
    }
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

async fn handle_socket(socket: WebSocket, state: SharedState) {
    use futures::{SinkExt, StreamExt};
    let (mut sender, mut receiver) = socket.split();
    let mut events = state.adapter.events.subscribe();

    // Send hello.
    let hello = json!({"type":"hello","version":common::VERSION});
    let _ = sender.send(WsMessage::Text(hello.to_string().into())).await;

    loop {
        tokio::select! {
            ev = events.recv() => {
                match ev {
                    Ok(evt) => {
                        let text = serde_json::to_string(&evt).unwrap_or_default();
                        if sender.send(WsMessage::Text(text.into())).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
            msg = receiver.next() => {
                match msg {
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Ok(WsMessage::Ping(p))) => {
                        let _ = sender.send(WsMessage::Pong(p)).await;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(_)) => break,
                }
            }
        }
    }
}

// ---------------- app builder ----------------

pub async fn build_app(db: Db, adapter: Arc<DevinAdapter>, config: common::ServerConfig) -> Router {
    let state: SharedState = Arc::new(AppState {
        db,
        adapter,
        config,
        login_attempts: Mutex::new(HashMap::new()),
    });

    // Background sync: refresh the sessions table from `devin list` for every
    // workspace so dashboard pages reflect sessions created outside
    // Remote-Control. The first tick fires immediately.
    {
        let sync_state = Arc::clone(&state);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
            loop {
                tick.tick().await;
                let workspaces = match sync_state.db.list_workspaces().await {
                    Ok(w) => w,
                    Err(_) => continue,
                };
                for w in workspaces {
                    if let Err(e) = sync_state.adapter.list_sessions(w.id).await {
                        tracing::debug!("session sync failed for workspace {}: {e}", w.id);
                    }
                }
            }
        });
    }

    let api = Router::new()
        .route("/api/health", get(health))
        .route("/api/setup", get(setup_status).post(setup))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/change-password", post(change_password))
        .route("/api/status", get(status))
        .route("/api/workspaces", get(list_workspaces).post(add_workspace))
        .route("/api/workspaces/{id}", delete(remove_workspace))
        .route("/api/workspaces/{id}/default", post(set_default_workspace))
        .route("/api/workspaces/{id}/sessions", get(workspace_sessions))
        .route("/api/workspaces/{id}/acp-sessions", get(acp_session_list))
        .route("/api/sessions", get(list_sessions_db).post(create_session))
        .route("/api/sessions/{id}", get(get_session))
        .route("/api/sessions/{id}/load", post(load_session))
        .route("/api/sessions/{id}/prompts", post(send_prompt))
        .route("/api/sessions/{id}/cancel", post(cancel_session))
        .route("/api/sessions/{id}/close", post(close_session))
        .route("/api/sessions/{id}/mode", post(set_session_mode))
        .route("/api/mcp", get(list_mcp).post(add_mcp))
        .route("/api/mcp/{name}", patch(patch_mcp).delete(delete_mcp))
        .route("/api/mcp/{name}/login", post(mcp_login))
        .route("/api/mcp/{name}/logout", post(mcp_logout))
        .route("/api/config", get(get_config).put(put_config))
        .route("/api/config/backups", get(list_backups))
        .route("/api/config/backups/{name}", get(get_backup))
        .route("/api/audit", get(list_audit))
        .route("/api/devices", get(list_devices))
        .route("/api/devices/{id}/revoke", post(revoke_device))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/permissions/{request_id}", post(respond_permission))
        .route("/ws", get(ws_handler))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    let app = Router::new()
        .merge(api)
        .fallback(static_handler)
        .layer(DefaultBodyLimit::max(4 * 1024 * 1024))
        .layer(TraceLayer::new_for_http())
        .with_state(state);

    // Security headers for all responses.
    app.layer(SetResponseHeaderLayer::if_not_present(
        header::HeaderName::from_static("x-content-type-options"),
        header::HeaderValue::from_static("nosniff"),
    ))
    .layer(SetResponseHeaderLayer::if_not_present(
        header::HeaderName::from_static("x-frame-options"),
        header::HeaderValue::from_static("DENY"),
    ))
    .layer(SetResponseHeaderLayer::if_not_present(
        header::HeaderName::from_static("referrer-policy"),
        header::HeaderValue::from_static("strict-origin-when-cross-origin"),
    ))
}

use axum::extract::DefaultBodyLimit;
use sqlx::Row;

// ---------------- embedded frontend ----------------

#[derive(rust_embed::RustEmbed)]
#[folder = "../../frontend"]
struct FrontendAssets;

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        _ => "application/octet-stream",
    }
}

async fn static_handler(PathUri(uri): PathUri) -> Response {
    let path = uri.path().trim_start_matches('/');
    // Never serve API-looking paths as static.
    if path.starts_with("api/") || path == "api" {
        return api_err(StatusCode::NOT_FOUND, "not found");
    }
    let asset_path = if path.is_empty() { "index.html" } else { path };
    if let Some(file) = FrontendAssets::get(asset_path) {
        let body = file.data.into_owned();
        return (
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, content_type(asset_path)),
                (header::CACHE_CONTROL, "no-store"),
            ],
            body,
        )
            .into_response();
    }
    // SPA fallback: unknown non-file paths get index.html.
    if !asset_path.contains('.') {
        if let Some(file) = FrontendAssets::get("index.html") {
            return (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                file.data.into_owned(),
            )
                .into_response();
        }
    }
    api_err(StatusCode::NOT_FOUND, "not found")
}

/// Extractor for the request path inside the fallback handler.
struct PathUri(Uri);

impl<S> axum::extract::FromRequestParts<S> for PathUri
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;
    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(PathUri(parts.uri.clone()))
    }
}
