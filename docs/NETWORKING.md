# Networking

## Default

```
remote-control serve
# → http://127.0.0.1:8787   (localhost only)
```

## Configuration

Set `host`/`port` in **Settings** (applies on restart) or via flags:

```sh
remote-control serve --host 0.0.0.0 --port 8787
```

`host` accepts `127.0.0.1`, `0.0.0.0`, a specific interface IP, or a
hostname. `port` 1–65535.

## Access patterns

### 1. Localhost (default)

Only processes on the same machine can reach the dashboard. Safe
without TLS.

### 2. LAN

Bind to `0.0.0.0` (or the machine's LAN IP). Any device on the network
can reach the login page — **authentication is required**, but traffic
is plaintext HTTP. Anyone on the LAN can see session content. Use only
on networks you trust, or combine with option 3.

Firewall note: on macOS allow the port in **System Settings → Network →
Firewall** if prompted; on Linux ensure no firewall rule blocks it.

### 3. VPN / Tailscale (recommended for remote access)

```sh
# On the host:
remote-control serve --host 100.x.y.z   # your tailnet IP
# or bind 0.0.0.0 and rely on Tailscale ACLs
```

Then open `http://<tailscale-hostname>:8787` from any tailnet device
(iPhone, iPad, laptop). WireGuard encrypts everything; no certificate
management needed. Tailscale also gives you identity-aware access
controls for free.

### 4. TLS reverse proxy (internet-facing)

Only do this behind a proper proxy — Remote-Control itself speaks HTTP:

```caddyfile
rc.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

Keep Remote-Control bound to `127.0.0.1` and let the proxy terminate
TLS. The app detects `X-Forwarded-Proto: https` and marks cookies
`Secure`. HSTS is the proxy's job.

## What is exposed

| Path | Auth required |
| ---- | ------------- |
| `/`, `/assets/*`, JS/CSS | No (static app shell) |
| `/api/health` | No |
| `/api/setup*` | Only until first admin exists |
| `/api/auth/*` | Login is public (rate-limited); logout needs session |
| Everything else `/api/*`, `/ws` | Yes — session cookie |

The setup endpoints shut themselves permanently once a user exists;
there is no window where an attacker can claim the admin account after
first run.

## Hardening checklist

- [ ] Strong admin password (≥12 chars).
- [ ] Bind to localhost or tailnet IP, not `0.0.0.0`, unless required.
- [ ] TLS via proxy or Tailscale for anything off-box.
- [ ] Keep Remote-Control updated (`remote-control update`).
- [ ] Review **Security → Access logs** periodically; revoke unknown
      devices.
- [ ] Don't expose the SQLite data dir or `~/.config/devin` over any
      share — they contain session metadata and MCP secrets.
