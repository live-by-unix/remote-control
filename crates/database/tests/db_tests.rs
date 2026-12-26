//! Database layer tests — run against in-memory SQLite.

use database::Db;

#[tokio::test]
async fn migrations_create_schema() {
    let db = Db::connect_memory().await.unwrap();
    // All core tables exist and accept writes.
    db.create_user("alice", "hash").await.unwrap();
    assert_eq!(db.user_count().await.unwrap(), 1);
    let id = db.add_workspace("ws", "/tmp/ws").await.unwrap();
    assert!(db.get_workspace(id).await.unwrap().is_some());
}

#[tokio::test]
async fn auth_session_lifecycle() {
    let db = Db::connect_memory().await.unwrap();
    let uid = db.create_user("bob", "hash").await.unwrap();
    let now = chrono::Utc::now();
    let expires = (now + chrono::Duration::days(1)).to_rfc3339();
    db.create_auth_session("tokhash", uid, "csrf123", &expires, Some("127.0.0.1"), None)
        .await
        .unwrap();
    let s = db.get_auth_session("tokhash").await.unwrap().unwrap();
    assert_eq!(s.username, "bob");
    assert_eq!(s.csrf_token, "csrf123");
    db.revoke_auth_session("tokhash").await.unwrap();
    assert!(db.get_auth_session("tokhash").await.unwrap().is_none());
}

#[tokio::test]
async fn expired_session_rejected() {
    let db = Db::connect_memory().await.unwrap();
    let uid = db.create_user("carol", "hash").await.unwrap();
    let expires = (chrono::Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
    db.create_auth_session("deadbeef", uid, "csrf", &expires, None, None)
        .await
        .unwrap();
    assert!(db.get_auth_session("deadbeef").await.unwrap().is_none());
}

#[tokio::test]
async fn workspace_default_and_listing() {
    let db = Db::connect_memory().await.unwrap();
    let a = db.add_workspace("A", "/a").await.unwrap();
    let b = db.add_workspace("B", "/b").await.unwrap();
    db.set_default_workspace(b).await.unwrap();
    let ws = db.list_workspaces().await.unwrap();
    assert_eq!(ws.len(), 2);
    assert!(ws[0].is_default);
    assert_eq!(ws[0].id, b);
    let _ = a;
}

#[tokio::test]
async fn session_and_messages_roundtrip() {
    let db = Db::connect_memory().await.unwrap();
    let wid = db.add_workspace("ws", "/w").await.unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    db.upsert_session(&database::SessionRow {
        id: "sess-1".into(),
        workspace_id: wid,
        title: Some("test".into()),
        status: "idle".into(),
        source: "acp".into(),
        cwd: Some("/w".into()),
        mode: None,
        model: None,
        raw: None,
        created_at: now.clone(),
        updated_at: now,
    })
    .await
    .unwrap();
    db.add_message(&database::MessageRow {
        id: None,
        session_id: "sess-1".into(),
        role: "user".into(),
        kind: "text".into(),
        content: "hello".into(),
        tool_name: None,
        raw: None,
        created_at: chrono::Utc::now().to_rfc3339(),
    })
    .await
    .unwrap();
    let msgs = db.list_messages("sess-1", 10).await.unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0].content, "hello");
    let sessions = db.list_sessions(Some(wid), Some("test"), 10).await.unwrap();
    assert_eq!(sessions.len(), 1);
}

#[tokio::test]
async fn mcp_metadata_upsert_and_delete() {
    let db = Db::connect_memory().await.unwrap();
    db.replace_mcp_metadata(&database::McpMetadataParams {
        workspace_id: None,
        scope: "user".into(),
        name: "github".into(),
        transport: Some("http".into()),
        source_file: "/cfg/mcp.json".into(),
        disabled: false,
        redacted: serde_json::json!({"url":"https://x"}),
    })
    .await
    .unwrap();
    let list = db.list_mcp_metadata(None).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "github");
    db.delete_mcp_metadata(None, "user", "github")
        .await
        .unwrap();
    assert!(db.list_mcp_metadata(None).await.unwrap().is_empty());
}

#[tokio::test]
async fn settings_roundtrip() {
    let db = Db::connect_memory().await.unwrap();
    assert!(db.get_setting("k").await.unwrap().is_none());
    db.set_setting("k", &serde_json::json!({"a":1}))
        .await
        .unwrap();
    assert_eq!(
        db.get_setting("k").await.unwrap(),
        Some(serde_json::json!({"a":1}))
    );
}

#[tokio::test]
async fn audit_and_devices() {
    let db = Db::connect_memory().await.unwrap();
    db.audit("admin", "login", None, Some("127.0.0.1"))
        .await
        .unwrap();
    db.upsert_device("dev1", "iPhone", Some("ua"), Some("1.2.3.4"))
        .await
        .unwrap();
    let audit = db.list_audit(10).await.unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].action, "login");
    let devs = db.list_devices().await.unwrap();
    assert_eq!(devs[0].name, "iPhone");
    db.revoke_device("dev1").await.unwrap();
    assert!(db.list_devices().await.unwrap()[0].revoked_at.is_some());
}

#[tokio::test]
async fn append_or_insert_merges_stream_chunks() {
    let db = Db::connect_memory().await.unwrap();
    let ws = db.add_workspace("ws", "/tmp/ws").await.unwrap();
    let now = chrono::Utc::now().to_rfc3339();
    db.upsert_session(&database::SessionRow {
        id: "s1".into(),
        workspace_id: ws,
        title: None,
        status: "running".into(),
        source: "acp".into(),
        cwd: None,
        mode: None,
        model: None,
        raw: None,
        created_at: now.clone(),
        updated_at: now.clone(),
    })
    .await
    .unwrap();
    let mk = |content: &str| database::MessageRow {
        id: None,
        session_id: "s1".into(),
        role: "agent".into(),
        kind: "text".into(),
        content: content.into(),
        tool_name: None,
        raw: None,
        created_at: now.clone(),
    };
    let (r1, merged1) = db
        .append_or_insert_message(&mk("Hello"), 1800)
        .await
        .unwrap();
    assert!(!merged1);
    let (r2, merged2) = db
        .append_or_insert_message(&mk(" world"), 1800)
        .await
        .unwrap();
    assert!(merged2);
    assert_eq!(r1.id, r2.id);
    assert_eq!(r2.content, "Hello world");
    // Different kind does not merge.
    let mut tool = mk("call");
    tool.kind = "tool".into();
    let (_r3, merged3) = db.append_or_insert_message(&tool, 1800).await.unwrap();
    assert!(!merged3);
    // Stale messages outside the window do not merge.
    let mut old = mk("old");
    old.created_at = (chrono::Utc::now() - chrono::Duration::hours(2)).to_rfc3339();
    let (_r4, _) = db.append_or_insert_message(&old, 1800).await.unwrap();
    let (_r5, merged5) = db.append_or_insert_message(&mk("new"), 1800).await.unwrap();
    assert!(!merged5);
    let msgs = db.list_messages("s1", 100).await.unwrap();
    assert_eq!(msgs.len(), 4);
}
