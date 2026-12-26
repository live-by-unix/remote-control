# API Reference

Base URL: `http://<host>:<port>`. All endpoints return JSON.
Errors use `{"error": "<message>", "detail": <optional>}` with proper
HTTP status codes.

Auth: session cookie (`remote_control_session`) for reads; mutations
additionally require the `x-csrf-token` header (value returned at
login/setup). `GET /api/auth/me` returns the current session incl.
CSRF token for the SPA.

## Public

| Method | Path | Description |
| ------ | ---- | ----------- |
| GET | `/api/health` | `{"ok":true,"version":"…"}` |
| GET | `/api/setup` | `{"needs_setup":bool,"users":n}` |
| POST | `/api/setup` | `{username,password}` → creates admin, sets cookie |
| POST | `/api/auth/login` | `{username,password}` → session cookie + CSRF token |
| POST | `/api/auth/logout` | destroys session |

## Status & workspaces

| Method | Path | Description |
| ------ | ---- | ----------- |
| GET | `/api/status` | server, Devin CLI (version/auth/doctor), DB counts |
| GET | `/api/workspaces` | list workspaces |
| POST | `/api/workspaces` | `{name?, path}` register (path must exist) |
| DELETE | `/api/workspaces/{id}` | remove workspace (keeps Devin data) |
| POST | `/api/workspaces/{id}/default` | set default workspace |
| GET | `/api/workspaces/{id}/sessions` | sessions in workspace |
| GET | `/api/workspaces/{id}/acp-sessions` | raw ACP `session/list` |

## Sessions

| Method | Path | Body | Description |
| ------ | ---- | ---- | ----------- |
| GET | `/api/sessions` | — | merged live + discovered sessions |
| POST | `/api/sessions` | `{workspace_id}` | create via ACP `session/new` → 201 |
| GET | `/api/sessions/{id}` | — | session row + last 1000 messages |
| POST | `/api/sessions/{id}/load` | `{workspace_id}` | `session/load` (needs capability) |
| POST | `/api/sessions/{id}/prompts` | `{text}` | 202; turn runs async, streams via /ws |
| POST | `/api/sessions/{id}/cancel` | — | `session/cancel` |
| POST | `/api/sessions/{id}/close` | — | `session/close` if supported |
| POST | `/api/sessions/{id}/mode` | `{mode}` | `session/set_mode` |

## MCP

| Method | Path | Body | Description |
| ------ | ---- | ---- | ----------- |
| GET | `/api/mcp` | — | all servers, redacted configs, scopes |
| POST | `/api/mcp` | `{name, scope, workspace_id?, transport config…}` | add |
| PATCH | `/api/mcp/{name}` | partial config / `disabled` | update |
| DELETE | `/api/mcp/{name}` | — | remove from config file |
| POST | `/api/mcp/{name}/login` | `{scope,workspace_id?}` | `devin mcp login` |
| POST | `/api/mcp/{name}/logout` | same | `devin mcp logout` |

## Config

| Method | Path | Description |
| ------ | ---- | ----------- |
| GET | `/api/config?scope=user|project&workspace_id=` | `{path, content, valid_json, mtime, exists}` |
| PUT | `/api/config` | `{scope, workspace_id?, content}` — validated, atomic write, backup created |
| GET | `/api/config/backups` | list backups |
| GET | `/api/config/backups/{name}` | backup content |

## Security & settings

| Method | Path | Description |
| ------ | ---- | ----------- |
| GET | `/api/audit?limit=` | audit log entries |
| GET | `/api/devices` | known devices/sessions |
| POST | `/api/devices/{id}/revoke` | revoke device sessions |
| GET/PUT | `/api/settings` | Remote-Control settings (host, port, TTL…) |
| POST | `/api/auth/change-password` | `{current_password,new_password}` |
| POST | `/api/permissions/{request_id}` | `{decision: allow|deny}` — answer ACP permission request |

## WebSocket `/ws`

Authenticate with the session cookie. Server→client messages:

```json
{"type":"session_update","session_id":"…","update":{…}}   // raw ACP update
{"type":"message","session_id":"…","message":{…}}         // persisted message
{"type":"permission_request","request_id":"…","session_id":"…","params":{…}}
{"type":"session_status","session_id":"…","status":"idle"}
{"type":"mcp_changed","workspace_id":1}
{"type":"log","level":"info","message":"…"}
{"type":"status","data":{…}}                               // periodic status
```

Client→server: `{"type":"ping"}` → `{"type":"pong"}`.

Reconnect-safe: on reconnect the SPA re-fetches session state via REST;
the DB message cache is authoritative for history.
