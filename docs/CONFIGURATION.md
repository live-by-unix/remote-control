# Configuration

Remote-Control keeps two kinds of configuration strictly separate:

1. **Remote-Control settings** — stored in the SQLite `settings` table and
   editable in the UI (**Settings** page) or via `PUT /api/settings`.
2. **Devin CLI configuration** — Remote-Control reads and writes Devin's own
   files; Devin remains the source of truth. See
   [CONFIGURATION editor docs](#devin-configuration-editor) below.

## Server settings

| Key | Default | Description |
| --- | ------- | ----------- |
| `host` | `127.0.0.1` | Bind address. Use `0.0.0.0` or a Tailscale IP for LAN/VPN access. |
| `port` | `8787` | Listen port. |
| `session_ttl_days` | `30` | Auth session lifetime. |
| `login_rate_limit` | enabled | Per-IP login attempt throttling. |

Settings are applied on restart (`remote-control restart`).

## Environment variables

| Variable | Purpose |
| -------- | ------- |
| `REMOTE_CONTROL_HOME` | Override the data directory (database, logs). Default: platform data dir (`~/.local/share/remote-control` etc.). |
| `DEVIN_CLI` | Path to the `devin` executable if it is not on `PATH`. |
| `RUST_LOG` | Log filter (e.g. `remote_control=debug`). |

## Paths

| Path | Contents |
| ---- | -------- |
| `$REMOTE_CONTROL_HOME/remote-control.db` | SQLite database (WAL mode). |
| `$REMOTE_CONTROL_HOME/logs/` | Server logs. |
| `~/.config/remote-control/config.toml` | Optional static config (host/port overrides). |
| `~/.config/devin/config.json` | Devin CLI global config (user scope). |
| `~/.config/devin/mcp_config.json` | Devin CLI global MCP servers. |
| `<workspace>/.devin/config.json`, `<workspace>/.devin/mcp_config.json` | Project-scope Devin config. |

## Devin configuration editor

The **Configuration** page in the dashboard provides:

- A visual editor for common `config.json` keys (permissions allow/deny
  lists, theme, etc.).
- A raw JSON editor with syntax validation before saving.
- **Backups**: every write creates a timestamped backup under
  `~/.config/devin/backups/` (config) — list and restore from the UI or
  `GET /api/config/backups`.
- Scope selection: `user` (global) or a registered workspace (project).
- Concurrent-modification detection: if the file changed on disk since it
  was loaded, the UI warns before overwriting.

Writes are atomic (write-temp + rename) and JSONC comments in Devin config
files are preserved where possible.

## MCP configuration

MCP servers are stored in Devin's `mcp_config.json` files. Remote-Control
edits these files directly — enable/disable toggles Devin's own
`disabled` flag where the format supports it. Secrets in env vars are
stored in the file as usual but **never** returned by the API in clear	ext; responses contain redacted views.

See [MCP-MANAGEMENT.md](MCP-MANAGEMENT.md).
