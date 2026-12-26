# FAQ

## Do I need a Devin Cloud account?

No. Remote-Control manages **Devin CLI** running on your own machine.
You need Devin CLI installed and authenticated (`devin auth status`),
but there is no Remote-Control cloud service, account, or telemetry.

## Does Remote-Control see my Devin credentials?

No. Authentication is delegated to the Devin CLI — Remote-Control runs
`devin auth status` and never reads `credentials.toml` or tokens.

## Is my data sent anywhere?

No. Everything stays on the host: SQLite DB, logs, and Devin config
files. The only network traffic is between your browser and the
Remote-Control server, plus whatever Devin CLI itself does.

## Can I manage Devin on another computer?

Not in v1.0.0. Run one Remote-Control instance per machine; each manages
its own local Devin CLI. You can still reach each dashboard remotely
(e.g. via Tailscale).

## Plain HTTP on my LAN — is that safe?

Authentication is enforced, but HTTP traffic is readable to anyone who
can sniff the network. For anything beyond a trusted home LAN, use
Tailscale (encrypted, zero config) or a TLS reverse proxy. See
[NETWORKING.md](NETWORKING.md).

## Will it work with my Devin CLI version?

Developed and tested against Devin CLI 3000.12.x. Optional ACP
capabilities (session load/close, MCP transports) are negotiated at
runtime — if your version lacks one, the feature is hidden/disabled with
a clear message rather than failing.

## My MCP server shows "configured" but not "connected"

Remote-Control shows configuration from Devin's files and runtime status
only from signals the agent actually reports (`_cognition.ai/output`,
MCP login results). If Devin hasn't connected the server in a live
session, no status is shown — by design.

## Can multiple people use one Remote-Control?

v1.0.0 is single-admin. The schema supports multiple users; multi-user
RBAC is on the roadmap. For shared machines, use separate OS users or
separate Remote-Control instances bound to different ports/Tailscale
tags.

## How do I back up?

- Remote-Control metadata: copy `$REMOTE_CONTROL_HOME/remote-control.db`
  (stop the service first, or use `VACUUM INTO`).
- Devin config: files under `~/.config/devin/` and each workspace's
  `.devin/` — Remote-Control keeps timestamped backups of every edit.
- Everything is plain files — `rsync`/`tar` your home config dirs.

## Where are logs?

`$REMOTE_CONTROL_HOME/logs/` (default `~/.local/share/remote-control/logs/`).
Service logs also go to launchd (`log show --predicate 'process ==
"remote-control"'`), journald (`journalctl --user -u remote-control`),
or the Windows event/log file depending on how you run it.

## How do I reset everything?

`remote-control uninstall --purge` removes the service **and** the data
dir. Your Devin CLI install and `~/.config/devin` are untouched. To keep
metadata but reset auth, delete `remote-control.db` while stopped and
re-run setup.
