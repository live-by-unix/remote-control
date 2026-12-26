# Devin CLI Integration

Remote-Control integrates with **Devin CLI** (not Devin Cloud). All
integration is isolated in `crates/devin-adapter` + `crates/acp-client`.

## Binary detection

`common::find_devin()` resolves the executable in this order:

1. `DEVIN_CLI` environment variable
2. `devin` on `PATH` (plus common install locations)

`remote-control doctor` and `GET /api/status` report the resolved path,
`devin --version`, `devin auth status`, and `devin doctor` results.

## ACP over stdio

The primary channel is `devin acp`, which speaks newline-delimited
JSON-RPC 2.0 (Agent Client Protocol). `acp-client` implements:

- `initialize` handshake with capability negotiation
  (`loadSession`, `session/list`, `session/close`, MCP http/sse support)
- `session/new`, `session/load`, `session/prompt`, `session/cancel`,
  `session/set_mode`, `session/list`, `session/close`
- Agent→client requests (`session/request_permission`) answered by the
  adapter with user decisions relayed over the WebSocket
- Broadcast of all notifications (`session/update`,
  `_cognition.ai/output`, `_cognition.ai/mcp/serversChanged`,
  `_cognition.ai/agent_stopped`, …) to the server event bus

Requests have a 120-second timeout; ids are monotonically increasing
i64s. Unknown agent methods get a JSON-RPC error response.

## Capability handling

Capabilities are captured at `initialize` and stored per instance.
Optional methods (`session/close`, `session/load`, MCP transport
variants) are only invoked when negotiated — otherwise the UI shows the
operation as unsupported rather than failing silently.

## Session discovery

Two sources, merged in `DevinAdapter::list_sessions`:

- **Live ACP sessions** — sessions this server created/loaded, with live
  status (`running`/`idle`/`closed`).
- **Historical sessions** — `devin list --format json` run inside each
  registered workspace. Output is parsed into `SessionInfo`; sessions not
  currently attached are marked `historical`/`imported` accordingly.

The UI distinguishes live vs. discovered sessions explicitly.

## Session lifecycle

```
create  → session/new (cwd=workspace path) → row(source="acp", status="idle")
load    → session/load (requires negotiated loadSession capability)
prompt  → session/prompt blocks until stopReason; chunks stream live
cancel  → session/cancel notification
close   → session/close (if supported) → status="closed"
```

Mode/model switching uses the `configOptions`/`modes` advertised in
`session/new` responses (`accept-edits`, `smart`, `ask`, `plan`,
`bypass`; models e.g. `swe-2-flash-medium`).

## MCP & config files

Devin's real config files are edited directly:

- `~/.config/devin/mcp_config.json` — user-scope MCP servers
- `<workspace>/.devin/mcp_config.json` — project scope
- `~/.config/devin/config.json` — global config
- `<workspace>/.devin/config.json` — project config

Files are parsed as JSONC (comments tolerated), written atomically with
`.bak` backups, and scanned for secret-looking keys (`token`, `key`,
`secret`, `password`, `authorization`) which are redacted in API
responses. `mcp login`/`logout` delegate to `devin mcp login|logout`.

## Error philosophy

If Devin CLI is missing, unauthenticated, or too old for a feature, the
API returns a structured error (`{"error": "...", "detail": ...}`) and
the UI displays it. Remote-Control never fabricates sessions, statuses,
or MCP connection state.
