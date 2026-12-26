# MCP Management

Remote-Control manages Devin CLI's MCP servers by editing Devin's own
configuration files — never a parallel config store.

## Files managed

| Scope | File |
| ----- | ---- |
| user (global) | `~/.config/devin/mcp_config.json` |
| project | `<workspace>/.devin/mcp_config.json` |

Format: JSONC (comments allowed). Remote-Control parses, edits, and
writes these files atomically with backups.

## Supported transports

Everything Devin CLI documents:

- **stdio** — `command` + `args` + optional `env`
- **http** — `url` (+ optional headers)
- **sse** — `url` (+ optional headers)

The UI distinguishes **configuration** (what's in the file) from
**runtime status** (whether the agent process reports the server
connected). Runtime status comes only from real signals — ACP
`_cognition.ai/output` MCP messages and `mcp login` results — and is
labeled as such; Remote-Control never claims a connection it didn't
observe.

## Operations

```
GET    /api/mcp                     list all servers (redacted configs)
POST   /api/mcp                     add server {scope, workspace_id?, name, config}
PATCH  /api/mcp/{name}              update fields / enabled state
DELETE /api/mcp/{name}              remove server
POST   /api/mcp/{name}/login        devin mcp login passthrough (OAuth)
POST   /api/mcp/{name}/logout       devin mcp logout passthrough
```

Server names are validated (`[a-zA-Z0-9_-]`), configs are schema-checked
per transport before writing, and duplicate names within a scope are
rejected.

## Secret handling

- `env` values and header values whose keys look secret-ish
  (`*token*`, `*key*`, `*secret*`, `*password*`, `authorization`) are
  **redacted** (`"•••"`) in every API response and in the `mcp_metadata`
  DB cache.
- Redaction is display-only: the real values stay in Devin's config file.
- Editing a redacted field preserves the stored secret (the UI sends back
  the redaction marker and the adapter keeps the existing value).
- Secrets never appear in logs, audit entries, or error messages.

## Enable/disable

Toggling writes Devin's `disabled` flag in the config file (supported
format) and refreshes `mcp_metadata`. Whether a running `devin acp`
process hot-reloads the change depends on the Devin version; the UI
notes that a session restart may be needed, and `_cognition.ai/mcp/
serversChanged` notifications refresh runtime status live when supported.

## Validation

- JSONC parse errors are reported with line context before any write.
- Missing required fields per transport (`command` for stdio, `url` for
  http/sse) are rejected with field-level errors.
- `mcp_get` returns the redacted stored config plus metadata
  (source file, scope, disabled flag, last-updated).
