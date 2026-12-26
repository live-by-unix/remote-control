# Database

SQLite via SQLx (WAL mode, foreign keys on). The database lives at
`$REMOTE_CONTROL_HOME/remote-control.db` (default
`~/.local/share/remote-control/remote-control.db`).

Migrations are embedded and applied automatically on startup
(`migrations/0001_init.sql`, …). All migrations run inside a transaction.

## Design rule

**SQLite stores Remote-Control metadata only.** Devin's own config files
(`~/.config/devin/*`, `.devin/*`) are the source of truth for Devin
settings and MCP servers. `mcp_metadata` and the config endpoints cache
*redacted* snapshots for fast UI rendering — they are never written back
to Devin except through the file-editing code paths.

## Schema (v1)

### `users`
`id`, `username` (unique), `password_hash` (Argon2id PHC), `created_at`.

### `auth_sessions`
`id`, `user_id` FK, `token_hash` (SHA-256 of cookie token — raw token
never stored), `csrf_token`, `expires_at`, `created_at`, `last_seen_at`,
`user_agent`, `ip`, `revoked_at`.

### `devices`
`id` (hash of session+ip), `name`, `user_agent`, `ip`, `created_at`,
`last_seen_at`, `revoked_at`.

### `workspaces`
`id`, `name`, `path` (canonicalized, must exist), `is_default`,
`session_count`, `created_at`, `last_seen_at`.

### `acp_instances`
`id`, `workspace_id` FK, `pid`, `status`
(`starting|ready|error|stopped`), `agent_info`, `capabilities` (JSON),
`started_at`, `last_active_at`.

### `sessions`
`id` (Devin session id), `workspace_id` FK, `title`, `status`
(`idle|running|closed|error`), `mode`, `model`, `source`
(`acp|cli`), `raw` (last ACP info JSON), `created_at`, `updated_at`.

### `messages`
`id`, `session_id` FK, `role` (`user|agent|thought|tool|system`),
`kind`, `content`, `tool_name`, `raw`, `created_at`. Indexed on
`(session_id, created_at)`.

### `mcp_metadata`
`id`, `workspace_id` (nullable = user scope), `scope`
(`user|project`), `name`, `transport`, `source_file`, `disabled`,
`redacted` (JSON snapshot, secrets masked), `updated_at`.
Unique on `(workspace_id, scope, name)` — upserted on every MCP scan.

### `audit_log`
`id`, `username`, `action`, `target`, `detail`, `ip`, `created_at`.
Indexed on `created_at`.

### `settings`
`key` PK, `value` (JSON), `updated_at`.

## Transactions & integrity

- FK enforcement is ON (`PRAGMA foreign_keys = ON`).
- WAL mode + `busy_timeout` for concurrent readers/writer.
- Session/message writes from the ACP pump are individual upserts;
  multi-row invariants (workspace+session) use transactions where needed.
- `ON DELETE CASCADE` cleans messages when a session row is removed.

## Backup & recovery

- The whole DB is a single file — back it up by copying it (use
  `VACUUM INTO` or stop the service first for a consistent snapshot).
- Devin config backups live separately under `~/.config/devin/backups/`.
- If the DB is corrupt, `remote-control doctor` reports it; restore from
  a file backup and restart — sessions re-sync from Devin on next use.
