# Development

## Prerequisites

- Rust stable (1.85+), `cargo`
- Devin CLI installed for manual testing (`devin auth status`)
- No Node.js/npm — the frontend is dependency-free vanilla JS

## Build & test

```sh
cargo build                  # debug build
cargo build --release        # release (frontend embedded via rust-embed)
cargo test --workspace       # all tests (no real Devin account needed)
cargo fmt --check            # formatting
cargo clippy --workspace --all-targets -- -D warnings
```

## Layout

See [ARCHITECTURE.md](ARCHITECTURE.md). Key entry points:

- `crates/server/src/lib.rs` — router, handlers, auth middleware, WS hub
- `crates/devin-adapter/src/lib.rs` — all Devin-specific logic
- `crates/acp-client/src/lib.rs` — JSON-RPC transport
- `crates/database/src/lib.rs` + `migrations/` — persistence
- `frontend/js/pages.js` — UI pages; `api.js`/`ws.js` — clients

## Testing strategy

- **Unit tests** live next to code (`#[cfg(test)]`) — parsing, redaction,
  JSONC handling.
- **DB tests** (`crates/database/tests/db_tests.rs`) run against
  in-memory SQLite.
- **ACP tests** (`crates/acp-tests`) spawn a mock agent shell script
  implementing the JSON-RPC handshake — deterministic, no Devin needed.
- **API tests** (`crates/server/tests/api_tests.rs`) boot the real Axum
  app on an ephemeral port with a temp `REMOTE_CONTROL_HOME` and the
  mock ACP binary via `DEVIN_CLI`.
- **Manual/integration**: point `DEVIN_CLI` at real `devin` and exercise
  the UI; this is how ACP quirks (e.g. status transitions, vendor
  notifications) get verified.

When adding an endpoint: add an API test covering auth (401 without
cookie), CSRF (403 without token), happy path, and validation errors.

## Frontend conventions

- ES modules? No — plain scripts loaded in order (`api`, `ui`, `md`,
  `ws`, `pages`, `app`). Globals via `window.RC` namespace objects.
- `api.js` wraps fetch: injects `x-csrf-token`, parses errors.
- `ws.js` maintains the socket, dispatches events to page subscribers,
  auto-reconnects with backoff.
- `md.js` escapes HTML then applies a small Markdown subset — never
  inject raw HTML from Devin content.
- Styling: CSS custom properties in `frontend/css/app.css`; dark-first,
  mobile breakpoints at ~820px and ~520px.
- After editing `frontend/`, rebuild (`cargo build`) — assets are
  embedded at compile time. For UI iteration run `cargo run -p cli --
  serve` and hard-refresh.

## Debugging

- `RUST_LOG=debug remote-control serve` for trace logs.
- ACP wire traffic: set `RUST_LOG=acp_client=debug` (JSON-RPC lines are
  logged at debug in the reader task).
- Inspect the DB directly: `sqlite3 $REMOTE_CONTROL_HOME/remote-control.db`
  (WAL — read-only queries are safe while running).

## Releasing

See [RELEASING.md](RELEASING.md). Short version: tag `vX.Y.Z`, push,
the release workflow builds all targets, signs nothing but publishes
SHA-256 checksums, and attaches archives to the GitHub Release.
