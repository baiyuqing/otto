# ACP

[User manual](../user-manual.md)

## ACP agent server

`otto acp` runs Otto as an [Agent Client Protocol](https://agentclientprotocol.com)
(ACP) v1 agent: newline-delimited JSON-RPC 2.0 on stdin and stdout, started by
an ACP client as a child process. stdout carries only JSON-RPC frames;
warnings and diagnostics go to stderr.

```bash
otto acp [--config PATH] [--cwd PATH] [--model PROVIDER/MODEL_ID] ...
```

`acp` accepts `--config`, `--cwd`, `--model`, `--base-url`, `--thinking`,
the deprecated `--provider`, `--sandbox`, `--shell-timeout`, and
`--max-output-bytes`. It rejects `--ui`, `--prompt`, `--resume`,
`--continue`, `--no-session`, `--archive`, and the `serve`-only flags;
`--socket` is accepted only with `--attach`.

Local `otto acp` serves one workspace: `--cwd`, else the process working
directory. A request whose `cwd` resolves to another directory is rejected.
The workspace's sandbox and memory source are set up at startup as for `otto serve`;
MCP servers start when a session is created or loaded. A process may hold
several sessions. A second prompt in a session that is already running a turn
is admitted as guidance for that turn, which delivers it at the next safe
boundary and answers `end_turn`. While the turn waits for an approval, the
prompt is not admitted and Otto says so in a session message. When no turn
accepts guidance but the session is still occupied, for example between two
queued prompts or during a wake turn, the prompt waits until nothing runs or
waits and then runs (see [Background results start a wake turn](#background-results-start-a-wake-turn)).

### Methods

| Method | Behavior |
| --- | --- |
| `initialize` | Reports protocol version 1, `loadSession`, and `session/list`. `_meta.otto.channelContext` advertises structured per-turn channel metadata. `agentCapabilities._meta.otto.scheduleDelivery: true` advertises delivery of [`schedule`](safety-and-tools.md#schedule) items; a client that lists platforms (`telegram`) in `clientCapabilities._meta.otto.scheduleDelivery` receives them (see below). Prompts accept text only; images, audio, and embedded context are not accepted. No authentication methods: credentials come from environment variables and `otto login`. |
| `session/new` | Creates a session. No session file is written until the first prompt. |
| `session/load` | Opens a session of this workspace by its 32-character id, sends the stored conversation as `session/update` notifications, then responds. The response also carries `sessionId`. |
| `session/list` | The newest 20 sessions of the workspace, titled by session name or the last user message (truncated to 80 characters). |
| `session/prompt` | Runs one turn. Text blocks are joined with newlines; a `resource_link` block becomes a line `<name>: <uri>`. Optional `_meta.otto.channel` (`telegram`) selects fixed guidance for this turn without altering the user's text or permissions. Optional `_meta.otto.chat` (`<platform>:<chat id>`) is the turn's chat origin for [`schedule`](safety-and-tools.md#schedule); an invalid value, or a platform that differs from `_meta.otto.channel`, is ignored with a warning on stderr. Optional `_meta.otto.inputId` is the prompt's [`input_id`](servers-and-connectors.md#agent-server): a retry with the same value in the same session runs once, and a malformed value is rejected; `_meta.otto.requestId` only correlates logs. Returns `end_turn`, or `cancelled` after `session/cancel`. |
| `_otto/approvals/message` | Restricted pending-approval dialogue with `sessionId` and `text`; advertised by `_meta.otto.approvalDialogue`. Returns `null` or `{"text","queued"}`. Available in local and attach mode. |
| `_otto/approvals/list`, `watch`, `get`, `decide`, `withdraw` | Shared approval queue of the session, advertised by `_meta.otto.approvals`. Params: `sessionId`, and as needed `requestId`, `revision`, `after` (the event cursor of `watch`) and `optionId` (`approve` or `reject`, for `decide`). |
| `_otto/approval_mode/get\|set`, `_otto/approval_policy/get\|set` | Approval mode and policy of the session, advertised by `_meta.otto.approvalMode` and `approvalPolicy`; see [Safety and tools](safety-and-tools.md). |
| `session/cancel` | Cancels the session's running prompt and any pending permission request. |

`mcpServers` in `session/new` and `session/load` must be empty: MCP servers
come from Otto's own configuration (see [MCP servers](extensions.md#mcp-servers)). Otto
does not call the client's `fs/*` or `terminal/*` methods; tools run inside
Otto as in the other frontends.

### Scheduled items are sent with `_otto/schedule/deliver`

When the client lists platforms in `clientCapabilities._meta.otto.scheduleDelivery`,
the client may also declare `clientCapabilities._meta.otto.scheduleDeliveryChats`
as an array of `<platform>:<chat-id>` destinations. Each destination must
belong to an advertised platform. `otto-connect` supplies its admitted chats
by default; an empty array disables chat delivery. Otto advertises this
support as `agentCapabilities._meta.otto.scheduleDeliveryChats: true`.
Claims are limited to these destinations before acquiring a delivery lease.
Without the destination field, or with an empty array, Otto delivers nothing
to that connection. Disconnect removes the offer; a crashed connection's
offer expires after 90 s, refreshed every 15 s independently of slow sends.

Otto sends each eligible due item as the request
`_otto/schedule/deliver` with params `{"chat": "telegram:123", "text": "..."}`
and waits up to 60 s. A `result` with any value (`otto-connect` answers
`{}`) marks the item delivered; an error or no answer is a failed attempt
that Otto retries (see [`schedule`](safety-and-tools.md#schedule)). `otto acp` also runs the due
prompt items of those chats that were created in its workspace; with
`--attach`, `otto serve` runs them.

### `/compact` and `/context` are slash commands

After `session/new` and `session/load` has replied, Otto sends a
`session/update` of type `available_commands_update` listing `model`,
`context`, `compact`, `remember`, `steer`, `queue`, and `permissions`.
A `session/prompt` containing `/context`, `/compact [focus]`, `/model`,
`/model <provider>/<model_id>`, `/remember <args>` or `/permissions [<args>]`
(`/auto` is an unlisted alias of `/permissions`) is run by Otto itself and is
not sent to the task model. `/remember` is described under
[Local command history](memory-and-extensions.md#local-command-history) and
`/permissions` under [Safety and tools](safety-and-tools.md). Command names must match
whole words; `/compactx`, `/models` or a sentence that contains `/context` is a normal
prompt. `otto acp --attach` does the same, running the command on
`otto serve` through its existing HTTP APIs. Each command answers with one
`agent_message_chunk` and the stop reason `end_turn`; `session/cancel` during
`/compact` answers `cancelled`.
A command sent while a turn runs is never delivered to that turn as guidance.
Local ACP holds it until the running turn and the prompts waiting before it
have ended, then runs it, and `session/cancel` ends it while it waits. With
`--attach`, the command waits until this connection's running prompt and its
`/queue` follow-ups have ended, in arrival order with at most 16 waiting
commands, and `session/cancel` ends it while it waits. It does not wait for
turns that other clients start on `otto serve`.
`/steer <guidance>` bypasses the occupied
prompt slot and accepts guidance for that run. `/queue <prompt>` acknowledges acceptance immediately,
then streams the independent answer as later session updates. Local ACP holds
at most 16 waiting prompts, restored ones included, and answers `queue is full
(16 pending prompts)` for the 17th. A prompt queued while nothing runs or
waits starts at once and is not saved. A prompt that has to wait is saved with
the session before it is accepted (see [Sessions](sessions.md#sessions)).
Sending `/queue` again with an `input_id` that is already queued, running or
finished recently answers accepted again without queuing a second copy, also
when the queue is full. An `input_id` that the session already holds answers
`invalid params`. If the save outcome is unknown, `/queue` answers an error
that says the prompt may still run, and the prompt waits in this process. When
the process stops before saved prompts run, `session/load` in a new process
restores all of them, however many were saved, and runs them in their saved
order after the interrupted turn's resume. They run even when the token budget
withholds the wake turn. Their answers arrive as session updates. A repeated
`session/load` of a session that is already open does not restore again.
`session/cancel` cancels the running turn, the prompts waiting for the
session, and the queued prompts including their saved copies, and replies
`Canceled <n> queued follow-up prompt(s).` when it dropped any. When the saved
copies cannot be cleared, the queued prompts stay and Otto says so in a
message. On `otto acp --attach`, `session/cancel` cancels this connection's
follow-ups and the queue belongs to `otto serve`.

ACP advertises `_meta.otto.taskControl:true`. `_otto/tasks/steer` and
`_otto/tasks/control` use the bodies of `POST /v1/sessions/{id}/tasks/steer`
and `.../tasks/control` ([HTTP API](http-api.md)) plus `sessionId`; replies are
JSON-only, separate from the running prompt's updates.

- `/compact [focus]` summarizes earlier messages as in the other frontends
  and replies `Compacted the session context: <n> tokens before, about <m>
  tokens after (estimated).`, or `Nothing was compacted: the session has no
  earlier messages that can be summarized safely.`
- `/context` replies with plain text, one item per line: model, context
  window (`not configured` when unset), automatic compaction threshold (`off`
  when disabled), estimated tokens of the next request, the input tokens the
  provider reported last (omitted when unknown), and one line with the token
  count of each non-empty part (system prompt, tools, MCP tools, compaction
  summary, memory, messages), then, when session messages are not in the next
  request, `Not in next request: <N> session messages, <T> tokens`. It never
  includes the text or label of any part. When
  the session withholds dynamic content, the reply is "The context report is
  not available in this session."
- `/model` replies `Model <selector> (type <type>[, thinking <effort>])`,
  then `Configured models: <selectors>` and
  `Switch with /model <provider>/<model_id>.`; with no configured models the
  last two lines are `No models are configured; add one on the host to switch.`
- `/model <provider>/<model_id>` rebuilds this session's runner on that model
  and replies `Switched to model <selector> (type <type>).` A bare model ID
  answers ``model `X` has no provider; use /model <provider>/<model_id>``. It makes no model
  request and never writes the configuration file, so other sessions and the
  next start keep their model; an unknown selector answers with an error
  instead of a model turn. This is the same session-level switch as the TUI's
  `/model`, which additionally saves `default_model`. See [provider and model configuration](getting-started.md#providers-and-models).

During a prompt Otto sends assistant text as `agent_message_chunk`,
reasoning as `agent_thought_chunk`, and each tool call as a `tool_call`
followed by a `tool_call_update` with status `completed` or `failed`.
`bash` calls have kind `execute` and the command as title. When a tool call
changes the [session plan](servers-and-connectors.md#session-plan), Otto sends a `plan` update with the
whole plan.

### Elevated `bash` uses `session/request_permission`

When the model asks for an unsandboxed `bash` command (see
[`bash` sandbox policy](shell-sandbox.md#bash-sandbox-policy)), the turn finishes as in the
other frontends. Otto then sends `session/request_permission` with the
command and two options, **Allow once** and **Deny**. Allow once grants that
command and runs the retry turn inside the same `session/prompt`. Deny, a
cancelled request, or `session/cancel` ends the prompt; the approval stays
pending as when a TUI user does not enter `/approve`. There is no "always"
option over ACP.

### Background results start a wake turn

When a session is open and nothing runs or waits, a pending notification (a
fired `remind` timer, a finished sub-agent, or another inbox item) starts a
wake turn, as in the REPL. Queued prompts run before a wake turn. Otto checks
when the session is opened with `session/new` or `session/load`, when the
notification inbox or a sub-agent task changes, and when a prompt, a queued
prompt, a wake turn or `/compact` ends. A check that finds the session busy
with a direct operation such as a model switch repeats after 1 s. After a wake
turn fails, Otto retries it after 5 s, 30 s and 120 s, three times in all, and
then waits for the next change. The wake turn sends no `session/update` while it
runs, and an elevated `bash` request in it is denied. A `session/prompt` sent
while a wake turn runs, or while queued prompts run or wait, waits until none
runs or waits and then runs. `session/cancel` cancels both.

If the wake turn writes assistant text, Otto sends it after the turn as one
`agent_message_chunk` outside any prompt, with
`_meta: {"otto": {"wakeReply": true, "replyId": N}}`. `replyId` starts at 1
for each session and increases by one. A wake turn that writes no text sends
nothing.

### ACP agent server shutdown

End of file on stdin, `SIGINT`, or `SIGTERM` cancels every running prompt,
answers each with `cancelled`, closes every session, and exits `0`. A
`SIGTERM` while a session holds a lease first moves it, as for `otto serve`
(see [Continuing a session on another host](sessions.md#continuing-a-session-on-another-host)).
A client that kills the process with `SIGKILL` loses the assistant message
being streamed; everything Otto had already written to the session file
remains.

### `--attach` forwards requests to `otto serve`

```bash
otto acp --attach [--socket PATH]
```

`otto acp --attach` holds no session: it forwards each ACP method to a
running `otto serve` over its Unix socket. Other clients connected to the
same server can open the session at the same time. The relay runs no model or
tool and reads no provider credentials. The socket defaults to `[server].socket`, then
`~/.otto/otto.sock`; TCP is not supported. Unlike local ACP,
`session/new` and `session/load` select an admitted workspace using each
request's absolute `cwd`. `session/list` filters by its `cwd`, or uses the
connection's startup workspace when omitted. Admission stays in `otto serve`; ACP does not implicitly
trust directories (see [Workspaces](servers-and-connectors.md#workspaces)).

At startup it requests `GET /healthz`. If `otto serve` does not answer, it
prints `otto serve is not reachable at <path>: <error>` to stderr and exits
with status `1`.

| Method | Request to `otto serve` |
| --- | --- |
| `session/new` | `POST /v1/sessions` with the workspace. |
| `session/load` | `POST /v1/sessions` with `resume`, then `GET .../history`, sent as `session/update` notifications before the response. Any session id of the workspace can be loaded, including one older than the newest 20. |
| `session/list` | `GET /v1/sessions?workspace=...`. |
| `session/prompt` | `POST .../turns` with `"queue": true`. A prompt sent while the session runs another client's turn waits in `otto serve`'s queue (see [Turn queue](servers-and-connectors.md#turn-queue)). |
| `session/cancel` | Cancels the prompt's turn, queued or running. |

- Only turns started by this process are forwarded; turns from other
  clients of the same session are not sent as `session/update`. The
  exception is a wake turn that `otto serve` runs for the session: its text
  is sent as one tagged update, as in
  [`otto acp`](#background-results-start-a-wake-turn). The relay reads
  `GET /v1/sessions/{id}/wake-replies` once a second, starting after the
  newest reply that existed when the session was opened, so earlier replies
  are not sent again. Loading the session again replaces
  its notification subscription, including after another client closes and
  reopens that session.
- A turn that ends with an error answers the prompt with a JSON-RPC error
  carrying the redacted message.
- An elevated `bash` command sends `session/request_permission` while the
  turn waits (see [Approvals inside a turn](servers-and-connectors.md#approvals-inside-a-turn)).
  **Allow once** allows it; any other answer denies it. If another client
  decides first, the request is withdrawn with `$/cancel_request` and the
  turn continues with that decision.
- If the connection to `otto serve` fails, or a turn's event stream ends
  without its `turn_end` frame, every running prompt is answered with the
  JSON-RPC error `connection to otto serve lost` and the process exits with
  status `1`.

### Chat access goes through otto-connect

To use Otto from Telegram, run `otto-connect`, which starts `otto acp`, or
`otto acp --attach` to share the sessions of `otto serve`.
See [Chat connector](chat-connector.md#chat-connector).

### Not supported over ACP

- `session/resume`, `session/close`, `session/delete`, session modes and
  config options, and client-supplied MCP servers.
- Image, audio, and embedded-resource prompt content.
- Slash commands other than `/compact`, `/context`, `/model`, `/remember`,
  `/steer`, `/queue` and `/permissions` (`/auto`), such as `/approve`,
  `/skill` or `/sandbox`: text from the client reaches the model as a user
  message.
