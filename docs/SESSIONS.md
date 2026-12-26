# Sessions

Remote-Control manages two session sources, always labeled in the UI:

| Source | Meaning |
| ------ | ------- |
| `acp` (live) | Created or loaded through `devin acp` in this Remote-Control instance. Full prompt/cancel/mode support. |
| `cli` (discovered) | Found via `devin list --format json` in a workspace. Historical; can be **loaded** into a live ACP session when the agent supports `session/load`. |

## Session row fields

`sessions` table: `id` (Devin session id, e.g. `military-clownfish`),
`workspace_id`, `title`, `status`
(`starting|idle|running|closed|error`), `mode`, `model`, `source`,
`raw` (last ACP session info JSON), timestamps.

`messages` table caches streamed content: `role`
(`user|agent|thought|tool|system`), `kind`
(`text|tool_call|tool_result|plan|error|raw`), `content`, `tool_name`,
`raw` update JSON, `created_at`.

## Lifecycle endpoints

```
GET  /api/sessions                    list (DB + merged CLI discovery)
POST /api/sessions                    {workspace_id} → session/new via ACP
GET  /api/sessions/{id}               session + last 1000 messages
POST /api/sessions/{id}/load          {workspace_id} → session/load
POST /api/sessions/{id}/prompts       {text} → session/prompt (async, 202)
POST /api/sessions/{id}/cancel        session/cancel notification
POST /api/sessions/{id}/close         session/close (if negotiated)
POST /api/sessions/{id}/mode          {mode} → session/set_mode
GET  /api/workspaces/{id}/sessions    sessions for a workspace
GET  /api/workspaces/{id}/acp-sessions  raw ACP session/list passthrough
```

## Status semantics

- `idle` — session exists, no turn in flight.
- `running` — set when an active `session/update` kind arrives
  (message/thought chunks, tool calls, plans) **or** when a prompt is
  submitted; cleared when `session/prompt` resolves or
  `_cognition.ai/agent_stopped` fires.
- `closed` — explicitly closed via API.
- `error` — last operation failed; detail in `raw`/logs.

Metadata updates (`usage_update`, `available_commands_update`,
`session_info_update`) never change status — they can legally arrive
after the turn ends.

## Resuming historical sessions

If `agentCapabilities.loadSession` was negotiated at `initialize`, a
discovered CLI session can be loaded: `POST /api/sessions/{id}/load`
with its workspace. The adapter calls `session/load`, then the session
behaves like a live one. If the capability is absent the endpoint
returns a structured "unsupported" error and the UI disables the action.

## Multi-session safety

- Each workspace has at most one `devin acp` process; multiple sessions
  multiplex over it via `sessionId`.
- Prompt submission is serialized per session row; concurrent prompts to
  the same session are rejected by Devin itself (ACP returns an error
  which we surface).
- The WebSocket broadcasts every `session/update` tagged with
  `sessionId`, so multiple browser tabs/devices stay in sync.
