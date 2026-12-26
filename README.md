# Remote-Control

[![CI](https://github.com/live-by-unix/remote-control/actions/workflows/ci.yml/badge.svg)](https://github.com/live-by-unix/remote-control/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/live-by-unix/remote-control)](https://github.com/live-by-unix/remote-control/releases)
[![License: BSD-3-Clause](https://img.shields.io/badge/License-BSD--3--Clause-blue.svg)](LICENSE)
[![Demo](https://img.shields.io/badge/demo-GitHub_Pages-blue)](https://live-by-unix.github.io/remote-control/)

**Self-hosted, cross-device web dashboard for managing [Devin CLI](https://docs.devin.ai/cli) sessions, conversations, prompts, MCP servers, and configuration.**

Run Remote-Control on your Mac mini, open Safari on your iPad, and drive your Devin CLI sessions from anywhere on your network — no cloud account, no subscription, no telemetry.

## Features

- **Live ACP integration** — talks to `devin acp` over JSON-RPC stdio: session create/load, prompts, cancellation, permission requests, streaming `session/update` events, and Devin's `_cognition.ai/*` extensions.
- **Multiple workspaces** — register any directory; each gets its own supervised ACP process with crash recovery.
- **Session discovery** — merges live ACP sessions with `devin list --format json` history.
- **Prompt Center** — multiline composer, streaming responses, tool-call activity, mode/model selection (`accept-edits`, `smart`, `ask`, `plan`, `bypass`).
- **Conversation viewer** — safe Markdown rendering, timestamps, search, copy.
- **MCP management** — visual editor for `mcp_config.json` (user + project scope): stdio/HTTP/SSE servers, enable/disable, secret redaction, OAuth login/logout passthrough.
- **Configuration** — visual + raw JSON editor for Devin CLI config with validation, atomic writes, backups and restore.
- **Security** — first-run admin setup, Argon2id hashing, secure cookies, CSRF tokens, origin checks, login rate limiting, device revocation, audit log.
- **Self-contained binary** — frontend is embedded; single executable per platform.

## Demo

A static, clearly-labeled demo of the dashboard UI is published on GitHub Pages:

**https://live-by-unix.github.io/remote-control/**

The demo uses illustrative data only — it is not connected to a real Devin installation.

## Installation

### Prebuilt binaries

Download the archive for your platform from the [latest release](https://github.com/live-by-unix/remote-control/releases/latest), extract it, and run:

```sh
./remote-control install    # detects Devin CLI, initializes the database, installs a background service
./remote-control start      # or run `serve` in the foreground
./remote-control status     # verify it is running
```

Then open `http://127.0.0.1:8787` and complete the first-run setup wizard.

### From source

Requires Rust 1.85+ and a working Devin CLI (`devin` on `PATH`, or set `DEVIN_CLI`).

```sh
git clone https://github.com/live-by-unix/remote-control.git
cd remote-control
cargo build --release
./target/release/remote-control install
```

### Supported platforms

| OS      | Architectures            | Artifact                          |
| ------- | ------------------------ | --------------------------------- |
| macOS   | ARM64 (Apple Silicon)    | `remote-control-aarch64-apple-darwin.tar.gz` |
| macOS   | x86_64 (Intel)           | `remote-control-x86_64-apple-darwin.tar.gz`  |
| Linux   | x86_64                   | `remote-control-x86_64-unknown-linux-gnu.tar.gz` |
| Linux   | ARM64                    | `remote-control-aarch64-unknown-linux-gnu.tar.gz` |
| Windows | x86_64                   | `remote-control-x86_64-pc-windows-msvc.zip` |

Windows ARM64 is not built in v1.0.0. Linux builds are `x86-64-v3`-compatible
glibc binaries; on older CPUs use `cargo build --release` from source.

### Devin CLI requirement

Remote-Control manages **Devin CLI**, not Devin Cloud. You need Devin CLI
installed and authenticated (`devin auth status`). Remote-Control verifies
this during `install` and `doctor`.

## Quick start

1. `remote-control install` — initializes `~/.local/share/remote-control/`
   (database, logs) and `~/.config/remote-control/` (settings), detects the
   `devin` binary, and installs a user-level background service
   (launchd on macOS, systemd user unit on Linux).
2. Open `http://127.0.0.1:8787` — you'll be walked through admin account
   creation.
3. Register a workspace (e.g. your projects directory).
4. Open **Prompt Center**, pick the workspace, start a session, and send a
   prompt. Responses stream live over WebSocket.

### Remote access (phones, tablets, other machines)

By default the server binds to `127.0.0.1:8787`. For LAN/VPN access set
`host` in settings (e.g. `0.0.0.0` or your Tailscale IP) and restart. Remote
access requires authentication — it is enforced, never optional.

**Plain HTTP is not encrypted.** For use outside localhost, prefer:

- **Tailscale** (recommended): bind to your tailnet IP; WireGuard encrypts
  everything end-to-end.
- **TLS reverse proxy**: put Caddy/nginx in front and terminate TLS there.

See [docs/NETWORKING.md](docs/NETWORKING.md) and [docs/SECURITY.md](docs/SECURITY.md).

## Architecture

```
Browser (vanilla JS SPA, embedded in binary)
   │  REST /api/*  +  WebSocket /ws
   ▼
server (Axum) ── auth/CSRF/rate-limit ──► SQLite (SQLx, WAL)
   │
   ▼
devin-adapter ──► acp-client ──stdio JSON-RPC──► devin acp (one process per workspace)
   │
   └──► Devin CLI config files (~/.config/devin/*, .devin/*) — source of truth
```

SQLite stores Remote-Control metadata only (workspace registry, session
index, message cache, devices, audit log). Devin's own config files remain
the source of truth for Devin settings and MCP servers.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and
[docs/DEVIN-INTEGRATION.md](docs/DEVIN-INTEGRATION.md).

## CLI reference

```
remote-control serve      # foreground server (what the service runs)
remote-control install    # detect Devin, init DB, install service
remote-control start|stop|restart|status
remote-control doctor     # diagnose install, Devin CLI, database
remote-control update     # update instructions
remote-control uninstall  # remove service; keeps data unless --purge
```

Environment variables: `REMOTE_CONTROL_HOME` (data dir override),
`DEVIN_CLI` (Devin binary path override).

## Documentation

Full docs live in [`docs/`](docs/):

- [Installation](docs/INSTALLATION.md) · [Configuration](docs/CONFIGURATION.md)
- [Architecture](docs/ARCHITECTURE.md) · [Devin integration](docs/DEVIN-INTEGRATION.md)
- [ACP protocol](docs/ACP.md) · [Sessions](docs/SESSIONS.md) · [Prompts](docs/PROMPTS.md)
- [MCP management](docs/MCP-MANAGEMENT.md) · [Security](docs/SECURITY.md)
- [Networking](docs/NETWORKING.md) · [API](docs/API.md) · [Database](docs/DATABASE.md)
- [Troubleshooting](docs/TROUBLESHOOTING.md) · [Development](docs/DEVELOPMENT.md)
- [Releasing](docs/RELEASING.md) · [FAQ](docs/FAQ.md)

## Development

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

The frontend is vanilla JS in `frontend/` — no build step, embedded at
compile time via `rust-embed`. See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).

## Security

Report vulnerabilities via [SECURITY.md](SECURITY.md). Remote-Control never
stores Devin credentials, never exposes MCP secrets through the API or UI,
and keeps all data on your machine.

## License

[BSD 3-Clause](LICENSE) © 2026 live-by-unix.

## Acknowledgments

Built on [Devin CLI](https://docs.devin.ai/cli) and the
[Agent Client Protocol](https://agentclientprotocol.com/).
