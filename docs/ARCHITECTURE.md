# Architecture

Remote-Control is a Rust workspace plus a dependency-free frontend.

## Crate layout

```
crates/
├── common/         ServerConfig, platform paths, Devin binary detection
├── database/       SQLx + SQLite: schema, migrations, typed queries
├── acp-client/     JSON-RPC 2.0 client for `devin acp` over stdio
├── devin-adapter/  Devin-specific facade: workspaces, sessions, MCP/config
│                   file management, permission requests, CLI parsing
├── server/         Axum HTTP server: REST, WebSocket, auth, static assets
└── cli/            `remote-control` binary: serve/install/service commands
frontend/           Vanilla HTML/CSS/JS SPA — embedded via rust-embed
migrations/         SQL migrations (0001_init.sql, …)
```

## Request flow

```
Browser ──HTTPS?/HTTP──► Axum router
                          ├── /api/*        REST handlers (auth middleware)
                          ├── /ws           WebSocket (session cookie auth)
                          └── /*            embedded frontend (rust-embed)
                                │
                                ▼
                     devin-adapter (Arc<DevinAdapter>)
                          │            │
                     SQLite Db    WorkspaceAcp { AcpClient }
                          │            │  spawn per workspace
                          │            ▼
                          │      `devin acp` process (stdio JSON-RPC)
                          ▼
                   Devin CLI config files (source of truth)
```

## Process model

- One `remote-control serve` process hosts everything.
- The adapter keeps **at most one `devin acp` child per workspace**. The
  child is spawned lazily on first use, supervised (exit detected, marked
  `error`), and respawned on demand — giving crash recovery without
  holding processes for unused workspaces.
- Each ACP client owns: stdin writer (mutex), pending request map
  (id → oneshot), broadcast channels for agent→client messages and
  requests requiring responses (e.g. `session/request_permission`).

## Data ownership

| Data | Owner |
| ---- | ----- |
| Workspaces, sessions, messages, devices, audit, settings | SQLite (`remote-control.db`) |
| Devin settings & MCP servers | Devin CLI config files (`~/.config/devin/*`, `.devin/*`) |
| Live session state (modes, usage, commands) | ACP notifications → broadcast → WebSocket |

SQLite caches a **redacted** copy of MCP config for fast listing; edits
always go to the real files.

## Concurrency

- `broadcast` channels fan out ACP events to WebSocket subscribers.
- `RwLock<HashMap<workspace_id, WorkspaceAcp>>` guards the process table.
- Permission requests are answered through `client_requests` → adapter →
  `session/request_permission` response, with a 10-minute expiry so a
  dropped browser can't wedge a turn forever.
- DB writes from the notification pump are serialized through SQLx's
  connection pool; message inserts are idempotent per ACP update.

## Failure handling

- ACP process crash → instance row marked `error`; next use respawns.
- `devin` binary missing/auth failure → surfaced via `/api/status` and
  `doctor`, endpoints return structured errors instead of panicking.
- Malformed JSON-RPC → logged, skipped; pending requests time out (120 s).
- DB locked/corrupt → migrations are transactional; `doctor` reports.

## Frontend

Single-page app in `frontend/` (no framework, no build step): hash-based
routing, `fetch` wrapper with CSRF header injection, `WebSocket` client
with auto-reconnect, small Markdown renderer that escapes HTML before
formatting. Assets are embedded into the binary with `rust-embed`, so the
release artifact is one self-contained executable/archive.
