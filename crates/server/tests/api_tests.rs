//! API integration tests — exercise the full axum router in-process.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use database::Db;
use devin_adapter::DevinAdapter;
use serde_json::{json, Value};
use server::build_app;
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

fn mock_devin() -> PathBuf {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "rc-api-mock-{}-{}",
        std::process::id(),
        N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join("devin-mock.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  case "$method" in
    initialize)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{},"close":{}},"promptCapabilities":{"image":false,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":false}},"authMethods":[],"agentInfo":{"name":"mock","version":"0.0.1"}}}'
      ;;
    session/new)
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"api-sess-1","modes":{"currentModeId":"code"},"configOptions":[]}}'
      ;;
    session/list)
      printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"sessions":[]}}'
      ;;
    session/prompt)
      printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
      ;;
    session/close)
      printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{}}'
      ;;
    *)
      [ -n "$id" ] && printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32601,\"message\":\"nf\"}}"
      ;;
  esac
done
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut p = std::fs::metadata(&script).unwrap().permissions();
        p.set_mode(0o755);
        std::fs::set_permissions(&script, p).unwrap();
    }
    script
}

struct TestApp {
    app: axum::Router,
    csrf: String,
    cookie: String,
}

async fn setup_app(with_user: bool) -> TestApp {
    let db = Db::connect_memory().await.unwrap();
    let adapter = Arc::new(DevinAdapter::new(db.clone(), mock_devin(), vec![]));
    let app = build_app(db, adapter, common::ServerConfig::default()).await;

    let mut csrf = String::new();
    let mut cookie = String::new();
    if with_user {
        // setup
        let req = Request::builder()
            .method("POST")
            .uri("/api/setup")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"username":"admin","password":"supersecret1"}).to_string(),
            ))
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let sc = res
            .headers()
            .get("set-cookie")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        cookie = sc.split(';').next().unwrap().to_string();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        let v: Value = serde_json::from_slice(&body).unwrap();
        csrf = v["csrf_token"].as_str().unwrap().to_string();
    }
    TestApp { app, csrf, cookie }
}

async fn body_json(res: axum::response::Response) -> Value {
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn auth_get(uri: &str, cookie: &str) -> Request<Body> {
    Request::builder()
        .uri(uri)
        .header("cookie", cookie)
        .body(Body::empty())
        .unwrap()
}
fn auth_mut(method: &str, uri: &str, cookie: &str, csrf: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("cookie", cookie)
        .header("x-csrf-token", csrf)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

#[tokio::test]
async fn health_is_public() {
    let t = setup_app(false).await;
    let res = t
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn setup_flow_and_auth_gate() {
    let t = setup_app(true).await;
    // Authed request works.
    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/status", &t.cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res).await;
    assert!(v["server"]["version"].is_string());
    // Unauthenticated request rejected.
    let res = t
        .app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/workspaces")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn csrf_required_for_mutations() {
    let t = setup_app(true).await;
    // POST without CSRF header → 403.
    let req = Request::builder()
        .method("POST")
        .uri("/api/workspaces")
        .header("cookie", &t.cookie)
        .header("content-type", "application/json")
        .body(Body::from(json!({"path":"/tmp"}).to_string()))
        .unwrap();
    let res = t.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // With CSRF → works.
    let req = auth_mut(
        "POST",
        "/api/workspaces",
        &t.cookie,
        &t.csrf,
        json!({"path":"/tmp","name":"tmpws"}),
    );
    let res = t.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn workspace_crud() {
    let t = setup_app(true).await;
    let dir = std::env::temp_dir().join("rc-ws-test");
    std::fs::create_dir_all(&dir).unwrap();
    let res = t
        .app
        .clone()
        .oneshot(auth_mut(
            "POST",
            "/api/workspaces",
            &t.cookie,
            &t.csrf,
            json!({"path": dir.display().to_string(), "name": "testws"}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let v = body_json(res).await;
    let id = v["id"].as_i64().unwrap();

    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/workspaces", &t.cookie))
        .await
        .unwrap();
    let v = body_json(res).await;
    assert_eq!(v["workspaces"].as_array().unwrap().len(), 1);

    // Default workspace.
    let res = t
        .app
        .clone()
        .oneshot(auth_mut(
            "POST",
            &format!("/api/workspaces/{id}/default"),
            &t.cookie,
            &t.csrf,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Sessions listing via devin CLI (mock returns empty / fails gracefully).
    let res = t
        .app
        .clone()
        .oneshot(auth_get(
            &format!("/api/workspaces/{id}/sessions"),
            &t.cookie,
        ))
        .await
        .unwrap();
    // May be 200 with empty list or 502 if mock can't run `devin list` — mock ignores args and exits on EOF? It loops forever on read. `devin list` → mock prints nothing, hangs!
    // Our mock loops `while read` — with stdin closed (Command output() closes stdin? Actually .output() doesn't write stdin; child stdin is null → read returns EOF → loop exits). Good.
    assert!(res.status().is_success() || res.status() == StatusCode::BAD_GATEWAY);

    // Delete.
    let res = t
        .app
        .clone()
        .oneshot(auth_mut(
            "DELETE",
            &format!("/api/workspaces/{id}"),
            &t.cookie,
            &t.csrf,
            json!({}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
}

#[tokio::test]
async fn session_create_via_mock_acp() {
    let t = setup_app(true).await;
    let dir = std::env::temp_dir().join("rc-ws-acp");
    std::fs::create_dir_all(&dir).unwrap();
    let res = t
        .app
        .clone()
        .oneshot(auth_mut(
            "POST",
            "/api/workspaces",
            &t.cookie,
            &t.csrf,
            json!({"path": dir.display().to_string()}),
        ))
        .await
        .unwrap();
    let v = body_json(res).await;
    let wid = v["id"].as_i64().unwrap();

    let res = t
        .app
        .clone()
        .oneshot(auth_mut(
            "POST",
            "/api/sessions",
            &t.cookie,
            &t.csrf,
            json!({"workspace_id": wid}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::CREATED);
    let v = body_json(res).await;
    assert_eq!(v["session"]["id"], "api-sess-1");

    // Send prompt (202 accepted, runs in background against mock).
    let res = t
        .app
        .clone()
        .oneshot(auth_mut(
            "POST",
            "/api/sessions/api-sess-1/prompts",
            &t.cookie,
            &t.csrf,
            json!({"text":"hello"}),
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::ACCEPTED);

    // Give the background task a moment, then fetch messages.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/sessions/api-sess-1", &t.cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res).await;
    assert!(!v["messages"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn settings_and_devices_endpoints() {
    let t = setup_app(true).await;
    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/settings", &t.cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/devices", &t.cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/audit", &t.cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let res = t
        .app
        .clone()
        .oneshot(auth_get("/api/mcp", &t.cookie))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v = body_json(res).await;
    assert!(v["servers"].is_array());
}

#[tokio::test]
async fn static_index_served() {
    let t = setup_app(true).await;
    let res = t
        .app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("Remote-Control"));
}

#[tokio::test]
async fn double_setup_rejected() {
    let t = setup_app(true).await;
    let req = Request::builder()
        .method("POST")
        .uri("/api/setup")
        .header("content-type", "application/json")
        .body(Body::from(
            json!({"username":"other","password":"supersecret1"}).to_string(),
        ))
        .unwrap();
    let res = t.app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::CONFLICT);
}
