//! ACP protocol tests using a mock agent script.

use acp_client::{AcpClient, AgentMessage, InitializeParams};
use serde_json::json;
use std::path::PathBuf;

/// Path to a fake `devin` executable that speaks ACP over stdio.
fn mock_devin(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rc-acp-mock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = dir.join(format!("devin-mock-{}.sh", tag));
    std::fs::write(
        &script,
        r#"#!/bin/sh
# Mock ACP agent: reads JSON-RPC lines, responds appropriately.
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  case "$method" in
    initialize)
      printf '%s\n' '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"sessionCapabilities":{"list":{},"close":{}},"promptCapabilities":{"image":false,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":false}},"authMethods":[],"agentInfo":{"name":"mock","version":"0.0.1"}}}'
      ;;
    session/new)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock-sess-1","update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"mock-sess-1","modes":{"currentModeId":"code","availableModes":[{"id":"code","name":"Code"}]},"configOptions":[{"id":"model","currentValue":"mock-model"}]}}'
      ;;
    session/list)
      printf '%s\n' '{"jsonrpc":"2.0","id":3,"result":{"sessions":[{"sessionId":"mock-sess-1","cwd":"/tmp"}]}}'
      ;;
    session/prompt)
      printf '%s\n' '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"mock-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hello from mock"}}}}'
      printf '%s\n' '{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}'
      ;;
    session/cancel)
      ;;
    session/close)
      printf '%s\n' '{"jsonrpc":"2.0","id":5,"result":{}}'
      ;;
    *)
      [ -n "$id" ] && printf '%s\n' "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32601,\"message\":\"method not found\"}}"
      ;;
  esac
done
"#,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();
    }
    script
}

/// Spawn the mock agent, retrying briefly — Linux can return ETXTBSY
/// when exec'ing a script immediately after writing it.
async fn spawn_mock(script: &std::path::Path) -> acp_client::AcpClient {
    for attempt in 0..20 {
        match AcpClient::spawn(script, &[], PathBuf::from("/tmp").as_path()).await {
            Ok(c) => return c,
            Err(acp_client::AcpError::Io(e))
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < 19 =>
            {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(e) => panic!("spawn failed: {e}"),
        }
    }
    unreachable!()
}

#[tokio::test]
async fn initialize_and_capabilities() {
    let script = mock_devin("init");
    // AcpClient::spawn appends "acp" arg; our mock ignores args.
    let client = spawn_mock(&script).await;
    let init = client
        .initialize(&InitializeParams::default())
        .await
        .unwrap();
    assert_eq!(init.protocol_version, 1);
    assert_eq!(init.agent_capabilities["loadSession"], json!(true));
    client.shutdown().await;
}

#[tokio::test]
async fn session_lifecycle() {
    let script = mock_devin("lifecycle");
    let client = spawn_mock(&script).await;
    client
        .initialize(&InitializeParams::default())
        .await
        .unwrap();

    // Collect notifications.
    let mut rx = client.messages.subscribe();

    let new = client.session_new("/tmp", json!([])).await.unwrap();
    assert_eq!(new["sessionId"], "mock-sess-1");

    let list = client.session_list(Some("/tmp"), None).await.unwrap();
    assert_eq!(list["sessions"][0]["sessionId"], "mock-sess-1");

    let res = client
        .session_prompt("mock-sess-1", json!([{"type":"text","text":"hi"}]))
        .await
        .unwrap();
    assert_eq!(res["stopReason"], "end_turn");

    // We should have received the session/update notifications.
    let mut saw_chunk = false;
    while let Ok(msg) = rx.try_recv() {
        if let AgentMessage::Notification { method, params } = msg {
            if method == "session/update"
                && params["update"]["sessionUpdate"] == "agent_message_chunk"
            {
                saw_chunk = true;
            }
        }
    }
    assert!(saw_chunk, "expected agent_message_chunk notification");

    client.session_cancel("mock-sess-1").await.unwrap();
    client.session_close("mock-sess-1").await.unwrap();
    client.shutdown().await;
}

#[tokio::test]
async fn unknown_method_returns_rpc_error() {
    let script = mock_devin("unknown");
    let client = spawn_mock(&script).await;
    client
        .initialize(&InitializeParams::default())
        .await
        .unwrap();
    let err = client.request("bogus/method", json!({})).await;
    assert!(matches!(
        err,
        Err(acp_client::AcpError::Rpc { code: -32601, .. })
    ));
    client.shutdown().await;
}

#[test]
fn capabilities_parsing() {
    let res = acp_client::InitializeResult {
        protocol_version: 1,
        agent_capabilities: json!({
            "loadSession": true,
            "sessionCapabilities": {"list": {}, "delete": {}, "resume": {}},
            "promptCapabilities": {"image": true, "embeddedContext": true},
            "mcpCapabilities": {"http": true, "sse": true}
        }),
        auth_methods: vec![],
        agent_info: None,
        meta: None,
        extra: Default::default(),
    };
    let caps = acp_client::AgentCapabilities::from_initialize(&res);
    assert!(caps.load_session && caps.session_list && caps.session_delete && caps.session_resume);
    assert!(caps.prompt_image && caps.prompt_embedded_context);
    assert!(caps.mcp_http && caps.mcp_sse);
}
