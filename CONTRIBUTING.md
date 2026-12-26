# Contributing

Thanks for your interest in Remote-Control.

## Development setup

```sh
git clone https://github.com/live-by-unix/remote-control.git
cd remote-control
cargo build
```

You will need:

- Rust 1.85+ (stable)
- A Devin CLI install for manual/integration testing (`devin auth status`)
- No Node.js or frontend toolchain — the UI is vanilla JS embedded at compile time

## Before opening a PR

```sh
cargo fmt
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release
```

All four must pass. CI runs the same checks.

## Project layout

- `crates/common` — paths, config, Devin binary detection
- `crates/database` — SQLx/SQLite layer + migrations (`migrations/`)
- `crates/acp-client` — JSON-RPC 2.0 client for `devin acp` over stdio
- `crates/devin-adapter` — Devin-specific logic: workspaces, sessions,
  MCP config files, config files, permission requests
- `crates/server` — Axum REST + WebSocket + auth + embedded static frontend
- `crates/cli` — `remote-control` binary and service management
- `frontend/` — vanilla JS SPA (no framework, no build step)

## Rules of the road

- **Do not invent Devin CLI behavior.** Every Devin interaction must go
  through the ACP adapter or documented CLI commands. If a capability is
  not exposed by the installed Devin version, surface a clear error.
- **Never expose secrets.** MCP env vars, tokens, and credentials must be
  redacted before they reach the API, UI, logs, or the database.
- Keep Devin's config files as the source of truth; SQLite stores
  Remote-Control metadata only.
- Add tests for new behavior. Mock `devin acp` for deterministic tests;
  never require a real Devin account in CI.
- Write docs for user-facing changes under `docs/`.

## Commit style

Short imperative subjects ("Add session cancel endpoint"). Group related
changes; keep PRs focused.

## License

By contributing you agree your contributions are licensed under the
project's BSD 3-Clause license.
