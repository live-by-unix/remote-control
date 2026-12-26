# Prompt Center

The Prompt Center is the primary way to drive Devin: pick a workspace,
choose or create a session, compose a prompt, and watch the response
stream in live.

## Composer

- Multiline textarea (Enter sends, Shift+Enter newline; configurable).
- Workspace selector — required; determines which `devin acp` process
  and cwd the session uses.
- Session selector — existing live sessions, discovered CLI sessions
  (loadable), or **New session**.
- Mode picker — populated from the session's advertised modes
  (`accept-edits`, `smart`, `ask`, `plan`, `bypass`) via
  `session/set_mode`.
- Model picker — populated from `configOptions` (e.g.
  `swe-2-flash-medium`, `swe-1-6-slow`).
- Send / Cancel buttons with connection-state indicators.

## Sending a prompt

`POST /api/sessions/{id}/prompts {text}` returns `202 Accepted`
immediately; the turn runs in a background task:

1. User message persisted (`role=user`).
2. `session/prompt` sent over ACP.
3. `agent_message_chunk` / `agent_thought_chunk` /
   `tool_call(_update)` / `plan` notifications stream over `/ws` and are
   persisted to `messages`.
4. On resolution the session returns to `idle` (`error` on failure);
   `stopReason` and token usage are captured.

The UI never reports success before Devin confirms — the send button
shows "sending" until the 202, then live state comes from WebSocket.

## Cancel

`POST /api/sessions/{id}/cancel` sends the `session/cancel`
notification. Devin ends the turn with `stopReason: "cancelled"`; the UI
marks partial output accordingly.

## Display

- Markdown rendered client-side with HTML escaping first — content from
  Devin can never inject markup or scripts.
- Thought chunks shown in a collapsible "thinking" style, distinct from
  agent output.
- Tool calls rendered as activity rows (title, kind, status, duration
  when available).
- Timestamps on every message; hover actions: copy, permalink-style
  anchor.
- Search filters loaded messages client-side; server-side session list
  supports text search.

## Errors & edge cases

- Devin CLI missing/unauthenticated → composer disabled with the
  `/api/status` reason.
- ACP process crashed → session shows `error`; sending a prompt respawns
  the workspace client automatically.
- Session closed remotely → prompt returns 404/409 with a clear message.
- WebSocket disconnect → banner + auto-reconnect; messages are re-fetched
  via `GET /api/sessions/{id}` on reconnect (the DB cache is the source
  of truth for history).
