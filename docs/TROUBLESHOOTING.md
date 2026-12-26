# Troubleshooting

Run `remote-control doctor` first — it checks the binary, Devin CLI,
auth, database, and paths and prints remediation hints.

## Server won't start

- **Port in use**: `remote-control status` shows the configured port;
  change it in Settings or `serve --port`.
- **Data dir not writable**: check `REMOTE_CONTROL_HOME` permissions.
- **Logs**: `$REMOTE_CONTROL_HOME/logs/` (or `journalctl --user -u
  remote-control` on Linux, `log show`/`~/Library/Logs` on macOS).

## "Devin CLI not found"

- Install Devin CLI and ensure `devin` is on `PATH`, or set
  `DEVIN_CLI=/path/to/devin`.
- `devin auth status` must show you are logged in. Remote-Control never
  handles Devin credentials itself.

## "Not authenticated" from Devin

Run `devin auth login` in a terminal, then retry. The adapter re-checks
on each spawn, so no Remote-Control restart is needed.

## Sessions stuck "running"

Fixed in 1.0.0 (metadata updates no longer flip status). If you see it:

- The turn may genuinely still be running — check the conversation for
  streaming output.
- `POST /api/sessions/{id}/cancel` cancels; closing the session forces
  cleanup.
- If the `devin acp` process died, the next prompt respawns it; stale
  rows show `error` after the 120 s request timeout.

## Prompts fail with ACP errors

- `session/load` → "unsupported": the running Devin version didn't
  negotiate `loadSession`. Update Devin CLI.
- Permission requests timing out: unanswered requests auto-deny after
  10 minutes; answer them in the UI promptly.
- `devin acp` crashed: check `acp_instances.status = error` and logs;
  the adapter respawns automatically on next use.

## MCP servers not showing

- Verify the file exists: `~/.config/devin/mcp_config.json` (user) or
  `<workspace>/.devin/mcp_config.json` (project).
- Remote-Control parses JSONC — severe syntax errors are reported in the
  UI with the parse error; fix the file or restore a backup.
- Runtime "connected" status requires a live `devin acp` session that
  loaded the servers; config listing works without one.

## Can't reach the dashboard from another device

- Confirm `host` is `0.0.0.0` or the right interface IP (Settings →
  restart).
- Same network? Check firewall rules for port 8787.
- Prefer Tailscale: bind to the tailnet IP — see
  [NETWORKING.md](NETWORKING.md).
- Login page loads but API calls fail → clock skew or a proxy stripping
  cookies; check `Secure` cookie behavior behind TLS.

## Login problems

- Forgot password: stop the service, delete the `users` row is NOT
  supported — instead stop the service and remove
  `$REMOTE_CONTROL_HOME/remote-control.db` **only if you accept losing
  Remote-Control metadata** (workspaces/sessions re-sync; Devin data is
  untouched). Then restart and redo first-run setup.
- Repeated `429`: login rate limiting — wait a few minutes.
- Locked out after binding to LAN: you can always SSH/console in and run
  `remote-control serve` locally.

## Update failed

`remote-control update` only prints instructions. For binaries: download
the new archive, stop the service, replace the binary, `install` again
(config is preserved). For source: `git pull && cargo build --release`.
