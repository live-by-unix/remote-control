# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.0.5] - 2026-12-26

### Fixed

- Streaming responses rendered as dozens of tiny bubbles — every ACP
  `agent_message_chunk`/`agent_thought_chunk` was persisted as its own
  message row. Chunks are now coalesced into a single message while a turn
  is running (turn boundary = `_cognition.ai/agent_stopped` → idle), live
  WebSocket events update the existing bubble in place, and history loads
  show one bubble per message.

## [1.0.4] - 2026-12-26

### Fixed

- Every mutating request failed with `invalid or missing CSRF token` after
  a page reload: the CSRF token only lived in memory from the login/setup
  response. `/api/status` now returns the session's `username` and
  `csrf_token`, and the SPA restores them on boot.

## [1.0.3] - 2026-12-26

### Fixed

- Conversations page crashed on every render with `Cannot set properties of
  null (setting 'innerHTML')`: the detail pane called `empty(null, ...)`.
  Replaced with a plain element, and `empty()`/`loading()` now no-op on
  null containers as a safeguard.

## [1.0.2] - 2026-12-26

### Fixed

- Conversations page could crash with `Cannot set properties of null` when
  the 20-second auto-refresh (or a navigation) re-rendered the page while a
  session-list or session-detail request was still in flight; detached-node
  lookups are now guarded.

## [1.0.1] - 2026-12-26

### Fixed

- Frontend boot crash (`Cannot access 'Pages' before initialization`) caused
  by assigning `Pages.openSession` inside the pages IIFE before the binding
  initialized; `openSession` is now exposed via the returned object.
- PWA manifest referenced `icon-192.png`/`icon-512.png` assets that were never
  shipped, producing 404s; icons now point at the existing `favicon.svg`.
- Dashboard data went stale: sessions discovered via `devin list` are now
  persisted to the sessions table (without downgrading running sessions), a
  background task re-syncs discovery for all workspaces every 60 seconds,
  read-only pages auto-refresh every 20 seconds and on tab focus, and
  embedded assets are served with `Cache-Control: no-store`.
- Page loaders no longer fire authenticated API requests while the login or
  setup views are shown, eliminating 401/428 console spam after logout or
  before first-run setup completes.

## [1.0.0] - 2026-12-26

### Added

- Self-hosted web dashboard for managing Devin CLI from any device.
- ACP (Agent Client Protocol) integration over `devin acp` stdio JSON-RPC:
  capability negotiation, session create/load/prompt/cancel/close, mode and
  model selection, live `session/update` streaming, permission requests,
  and Devin `_cognition.ai/*` extension notifications.
- Workspace registry with per-workspace ACP process supervision, crash
  recovery, and CLI session discovery via `devin list --format json`.
- Prompt Center with multiline composer, streaming responses, tool activity,
  timestamps, copy, and session search.
- Conversation viewer with safe Markdown rendering (untrusted HTML is never
  executed).
- MCP management for Devin CLI config files (`mcp_config.json`, project
  `.devin/mcp_config.json`): list/add/edit/enable/disable/remove for stdio,
  HTTP, and SSE servers, with secret redaction and JSONC support.
- Configuration editor for `~/.config/devin/config.json` and project config
  with validation, atomic writes, backups, and restore.
- Authentication: first-run setup, Argon2id password hashing, secure session
  cookies, CSRF protection, origin validation, login rate limiting, device
  tracking and revocation, audit log.
- REST API (`/api/*`) and WebSocket (`/ws`) for live updates.
- `remote-control` CLI: `serve`, `install`, `start`, `stop`, `restart`,
  `status`, `doctor`, `update`, `uninstall` with launchd/systemd service
  integration.
- SQLite persistence via SQLx migrations (workspaces, sessions, messages,
  MCP metadata, users, auth sessions, devices, audit log, settings).
- Responsive dark-first PWA-style frontend (vanilla HTML/CSS/JS, no framework).
- Embedded static assets so release binaries are fully self-contained.
- Automated tests: database, ACP protocol (mock agent), API integration
  (mock ACP), adapter unit tests.
- GitHub Actions CI, cross-platform release builds, and GitHub Pages demo.

### Known limitations

- Devin Cloud sessions are not supported in v1.0.0 (Devin CLI only).
- Cross-machine management is not supported; all workspaces live on the host
  running Remote-Control.
- Plain-HTTP LAN access is not encrypted; use Tailscale/VPN or a TLS
  reverse proxy for remote access.
- Windows ARM64 builds are not produced (toolchain/dependency constraints).
