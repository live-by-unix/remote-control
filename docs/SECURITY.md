# Security

Remote-Control is designed to be safe to expose on a LAN or tailnet —
but it is still a powerful control surface for your Devin CLI, so the
defaults are conservative.

## Authentication

- **First-run setup**: with zero users, `GET /api/setup` reports
  `needs_setup` and the UI walks through admin creation. There are no
  default credentials — you choose them.
- **Passwords**: Argon2id (via `argon2` crate), salted per user,
  PHC-format storage in SQLite. Minimum 10 characters enforced.
- **Sessions**: opaque random tokens; only the SHA-256 hash is stored.
  Cookie is `HttpOnly; SameSite=Strict; Path=/`; `Secure` is added
  automatically when the request arrives over HTTPS (or when behind a
  TLS proxy that sets `X-Forwarded-Proto: https`).
- **Expiry**: sessions expire (default 30 days, configurable). Logout
  deletes the session row.
- **Rate limiting**: login attempts are throttled per IP+username;
  repeated failures return `429` with `Retry-After`.

## CSRF & origin protection

- Every mutating request (`POST/PUT/PATCH/DELETE`) must carry the
  per-session `x-csrf-token` header, which is only returned in the
  login/setup JSON body — never in a readable cookie.
- If an `Origin` header is present it must match the server's own
  host/port (or an explicitly allowed origin); mismatches get `403`.

## WebSocket auth

`/ws` requires the same session cookie. Because browsers can't set
headers on WS upgrades, the cookie is the credential — `SameSite=Strict`
plus origin checks on the upgrade request prevent cross-site WS
hijacking. The WS endpoint also enforces the session lookup on every
reconnect.

## Authorization model

Single-admin model in v1.0.0: any authenticated session can do anything
the dashboard can do. The `users` table supports multiple accounts for
future RBAC; today the first user is the administrator.

## Audit & devices

- `audit_log` records logins, session create/close, prompt sends,
  workspace/MCP/config mutations — viewable in **Security**.
- `devices` tracks user-agents/IPs seen on authenticated requests;
  devices can be revoked (their sessions are deleted).

## Network exposure

- Default bind is `127.0.0.1:8787` — localhost only.
- Binding to `0.0.0.0`/LAN is an explicit operator choice; authentication
  is still mandatory for every endpoint except `/api/health` and the
  first-run setup endpoints.
- **HTTP is plaintext.** On untrusted networks use Tailscale or a TLS
  reverse proxy. Remote-Control does not pretend otherwise.

## Secrets hygiene

- MCP `env`/header secrets are redacted in API responses and DB caches.
- Devin credentials (`~/.local/share/devin/credentials.toml`) are never
  read by Remote-Control — auth is delegated to `devin auth status`.
- No telemetry, no external calls besides the configured Devin CLI.

## Dependency & artifact security

- `cargo audit` runs in CI on every push/PR.
- Releases are built by GitHub Actions from tagged commits; SHA-256
  checksums are published for every artifact.
- See [SECURITY.md](../SECURITY.md) for vulnerability reporting.
