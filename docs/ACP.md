# ACP Protocol Notes

Remote-Control speaks the [Agent Client Protocol](https://agentclientprotocol.com/)
with Devin CLI's `devin acp` subcommand: newline-delimited JSON-RPC 2.0
over the child's stdin/stdout.

## Transport

- Framing: one JSON object per line (`\n`-delimited), UTF-8.
- Direction: client→agent requests/notifications on stdin; agent→client
  responses, notifications, and requests on stdout.
- stderr is captured for diagnostics only (never parsed for protocol).

## Handshake

```
→ {"jsonrpc":"2.0","id":1,"method":"initialize","params":{
     "protocolVersion":1,
     "clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},
                           "terminal":true},
     "clientInfo":{"name":"remote-control","version":"1.0.0"}}}
← {"jsonrpc":"2.0","id":1,"result":{
     "protocolVersion":…,
     "agentCapabilities":{ "loadSession":…, "sessionCapabilities":{…} },
     "agentInfo":{…}, "authMethods":[…] }}
```

Observed Devin capabilities include `loadSession`, session
list/delete/close, and MCP http+sse transports. All are treated as
optional and checked before use.

## Methods used

| Method | Direction | Purpose |
| ------ | --------- | ------- |
| `initialize` | c→a | handshake + capabilities |
| `session/new` | c→a | create session in a cwd |
| `session/load` | c→a | resume a session (if supported) |
| `session/prompt` | c→a | send prompt blocks; resolves with `stopReason` |
| `session/cancel` | c→a notif | cancel in-flight turn |
| `session/set_mode` | c→a | switch session mode |
| `session/list` | c→a | list agent-known sessions |
| `session/close` | c→a | close session (if supported) |
| `session/update` | a→c notif | streaming updates (see below) |
| `session/request_permission` | a→c req | permission prompt → we respond allow/deny |
| `_cognition.ai/output` | a→c notif | Devin log/output channel |
| `_cognition.ai/mcp/serversChanged` | a→c notif | MCP runtime status changed |
| `_cognition.ai/agent_stopped` | a→c notif | turn finished (`cause`, stats) |

## `session/update` payload

`params.update.sessionUpdate` discriminates the update kind:

- `user_message_chunk`, `agent_message_chunk`, `agent_thought_chunk` —
  content blocks (`{type:"text", text}` or richer blocks)
- `tool_call`, `tool_call_update` — tool activity (title, kind, status,
  locations, raw input/output)
- `plan` — agent plan entries
- `available_commands_update` — slash commands the agent advertises
- `current_mode_update`, `session_info_update`, `usage_update` — metadata

Only content/tool kinds mark a session `running`; metadata updates never
flip status (they can arrive after `stopReason`).

## `session/prompt` response

```json
{"stopReason":"end_turn","usage":{"totalTokens":…},
 "_meta":{"cognition.ai/userMessageId":"…"}}
```

`stopReason` values observed: `end_turn`, `cancelled`, `refusal`,
`max_tokens`, `max_turn_requests`. The request resolves only when the
turn truly ends — Remote-Control surfaces the stop reason in the UI.

## Timeouts & recovery

- Requests: 120 s timeout → `AcpError::Timeout`, pending entry removed.
- Process exit: reader task ends; pending requests fail with
  `AcpError::Exited`; instance marked `error` in the DB; next use
  respawns `devin acp`.
- Permission requests unanswered for 10 minutes are auto-denied to avoid
  wedging a turn.

## Vendor extensions

`_cognition.ai/*` notifications are Devin-specific and version-dependent.
The adapter treats them as best-effort: unknown methods are ignored,
known ones enrich the UI (MCP connection logs, turn stats, agent stop
signals used for accurate idle status).
