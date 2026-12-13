# Chat connector guide

[User manual](../user-manual.md)

## Chat connector

`otto-connect` connects Telegram chats to Otto through ACP.
It is a separate Go program in `chat-connector/`: it starts one `otto acp` child,
by default a local agent or `otto acp --attach` to share the sessions of
`otto serve`, and maps each chat to one Otto session. Provider selection and authentication
always belong to that Otto runtime. For example, a Claude key must be present
in the environment of `otto acp` or `otto serve`, never in `connect.toml` or the
connector process when it connects to an existing server. Restart the Otto
runtime after changing its model configuration or credentials; restarting only the
connector does not update a running server.

The connector sends the current channel separately from the user's text,
including after a session is resumed or shared. Otto adds fixed
Telegram guidance to that turn's system context, so it can adapt
replies without assuming you can see its local terminal. This context does
not change tool availability or permissions and does not carry over to a
later turn from another frontend. With an older ACP agent that does not
advertise this capability, the connector retains the previous text-prefix
behavior for channel hints.

Each prompt carries `chat:<platform>:<chat id>:<message id>` as
`_meta.otto.inputId`, so a message the platform redelivers, or one the
connector sends again after a restart, runs once in its session.

### Building and running

Building requires Go 1.27.5 (the version in `chat-connector/go.mod`). If the
`go` on `PATH` is older and `GOTOOLCHAIN=local`, Go refuses to build. Pass the
newer toolchain with `make connect-build GO=<path to go1.27.5>/bin/go`.

```bash
make connect-build                 # writes target/otto-connect
export OTTO_CONNECT_TELEGRAM_TOKEN=<bot token from @BotFather>   # for [telegram]
target/otto-connect [--config PATH] [--log-level debug|info|warn|error]
```

`otto-connect` runs in the foreground and logs to stderr. `--log-level`
(default `info`) sets the lowest level that is written. An unknown value exits
with status 2 and an error that lists the four values. `SIGINT` or
`SIGTERM` sends `session/cancel` for every running prompt, stops polling
Telegram, closes the agent's stdin, and kills the agent if it has not exited
5 s later. Otto stops its running commands and MCP servers when its input
closes, so the 5 s is the time it gets to do that. The connector gives a
stopped agent the same 5 s in every other case where it stops one. A config
error or a token that Telegram rejects (HTTP 401 or 404 from `getMe`) exits with status 1 and `otto-connect: <message>`. A 401 or 404
from `getUpdates` while the connector runs, as after the token is revoked in
@BotFather, ends it the same way, with a message that the token was rejected
while polling and no token in it.

At most one `otto-connect` runs per user. At startup it takes an exclusive
lock on `~/.otto/connect/state.json.lock` and holds it until it exits; a
second `otto-connect` exits with status 1 and
`otto-connect: another otto-connect is running (pid <pid>); stop it before starting a new one`.

### Chat connector configuration

`~/.config/otto/connect.toml`, or the file given with `--config`:

```toml
[agent]
command = ["otto", "acp"]          # the default; resolved through PATH
workspace = "/Users/me/work"       # required, absolute

[telegram]
token_env = "OTTO_CONNECT_TELEGRAM_TOKEN"
chats = ["123456789"]
senders = ["123456789"]

[metrics]
listen = "127.0.0.1:9465"          # the default; "" turns the endpoint off
```

- The `[telegram]` section is required.
- The agent process starts with `workspace` as its working directory, and
  every session uses it as `cwd`. Otto flags go into `command`, for example
  `["otto", "acp", "--model", "claude/MODEL_ID"]`.
- The Telegram bot token is read from the environment variable that
  `token_env` names; an empty or unset variable fails startup. A `token` key
  in the file, like any unknown key, fails the config load. The agent process
  is started without this variable, so tools run by Otto cannot read it.
- `otto acp` inherits the rest of the environment and reads its provider key
  as usual (the provider's `api_key_env` variable or `OTTO_API_KEY`), or uses
  the `chatgpt` provider after `otto login`. For Claude, export the selected
  API-key variable (and optional `workspace_id_env`) in the environment that
  starts `otto acp`; `otto-connect` never reads, stores, or forwards either
  value.
- State is kept in `~/.otto/connect/state.json` (mode `0600`): the session id
  of each chat and the Telegram update offset.
- `[metrics].listen` is the loopback address of the connector's `/metrics`
  and `/healthz` endpoints. Only `127.0.0.1`, `::1`, and `localhost` are
  accepted. If the port cannot be bound, the connector logs
  `metrics_listen_failed` and runs without the endpoint.
- Log lines contain chat ids, sender ids, and errors. The connector does not
  log message text. The lines that `otto acp` writes to its own stderr are
  logged at debug level (`agent stderr: ...`) because they can hold paths,
  provider error bodies and prompt fragments. With the default `--log-level
  info` they are not written, and `--log-level debug` writes them. When the agent exits during a turn,
  its last 20 stderr lines are logged at warn level as `chat_agent_exited` and
  are never sent to the chat. See [Logs, metrics, and request correlation](observability.md#logs-metrics-and-request-correlation).

### Sharing sessions with `otto serve`

With `command = ["otto", "acp", "--attach"]`, the agent process is the
relay described in [`--attach` forwards requests to `otto serve`](acp.md#--attach-forwards-requests-to-otto-serve):
sessions, models, and tools run in `otto serve`. Other clients connected to
that server can open the same sessions.

```toml
[agent]
command = ["otto", "acp", "--attach"]   # add "--socket", "/path" for a non-default socket
workspace = "/Users/me/work"            # the same workspace the serve clients use
```

- Start `otto serve` before `otto-connect`. The relay reads no provider
  credentials; the serve process needs them.
- Turns submitted by the chat and by other clients of the same session wait
  in the server's turn queue and run one after the other. The chat gets
  replies to its own turns. A wake turn that serve runs for the session, such
  as a fired `remind` timer, is sent to the chat while the connector has the
  session open.
- Use `/sessions` and `/use` (see [Commands](#commands)) to bind a chat to a
  session that was started in another client.

### The serve and connect supervisor script

`scripts/otto-serve-connect.sh` supervises `otto serve` and the connector as a
pair. Serve listens on its Unix socket, and the connector's `connect.toml` sets
`[agent] command = ["otto", "acp", "--attach"]`, so each chat session is an
`otto acp --attach` process that relays to serve over that socket:

```bash
scripts/otto-serve-connect.sh start     # otto serve plus otto-connect
scripts/otto-serve-connect.sh status
scripts/otto-serve-connect.sh restart   # both; `restart serve` or `restart connect` for one
scripts/otto-serve-connect.sh logs connect
scripts/otto-serve-connect.sh stop
```

Build the two programs first (`make build`, `make connect-build`), or install
them and set `OTTO_BIN` and `OTTO_CONNECT_BIN`.

It reads the same `otto.env` as [the launcher](getting-started.md#launcher-script), so the
provider and model selector, base URL, workspace, sandbox mode, thinking effort
and shell limits are shared with the terminal frontends:

| Setting | Meaning |
| --- | --- |
| `OTTO_BIN`, `OTTO_CONNECT_BIN` | the two binaries; empty uses `<checkout>/otto` and `<checkout>/target/otto-connect`, then `PATH` |
| `OTTO_SERVE_CONNECT_SOCKET` | absolute path of the Unix socket serve binds (`--socket`); empty uses `~/.otto/otto.sock`. A different path must also appear in `connect.toml` as `command = ["otto", "acp", "--attach", "--socket", "<path>"]` |
| `OTTO_CONNECT_CONFIG` | `connect.toml` to run; empty uses `~/.config/otto/connect.toml` |
| `OTTO_CWD` | workspace serve starts in; empty uses `[agent].workspace` from `connect.toml` |
| `OTTO_LISTEN` | optional TCP address for the `otto serve` HTTP API (`--listen`) |
| `OTTO_SERVE_EXTRA_ARGS` | extra `otto serve` options, appended verbatim |
| `OTTO_SERVE_CONNECT_HOME` | state and log directory; empty uses `~/.local/state/otto-serve-connect` |
| `OTTO_UI`, `OTTO_EXTRA_ARGS` | not used: `otto serve` accepts neither `--ui` nor `--prompt` |

The connector attaches over the Unix socket without a token. The script always
passes `--socket` to `otto serve`, because `--listen` alone opens only the TCP
listener.

Startup validates the absolute workspace and the connector `[agent]` table:
`command` must be the attach command (with the matching `--socket` when the
socket is not the default), and `address` and `token_env` must be absent. A
different connector workspace warns because serve can admit several. Keep
checks enabled; `OTTO_SERVE_CONNECT_SKIP_CHECKS=1` delegates this validation to
the operator.

`start` backgrounds the supervisor; `run` stays foreground for a supervisor or
terminal. Connect starts after serve answers `GET /healthz` on the socket (checked with `curl`, or `python3` when curl is absent), or after 20 s. Exited
processes restart with 1–60 s exponential delay, reset after 60 s uptime; five
fast failures stop the stack. Inspect logs/config/credentials before
restarting. SIGTERM/SIGINT stop connect first, cancelling prompts, then serve.
SIGUSR1 restarts serve; SIGUSR2 restarts connect. After a serve restart,
connect reloads the chat session on the next message; old running turns were
cancelled.

`OTTO_SERVE_CONNECT_HOME` holds PID/state and `supervisor.log`, `serve.log`,
`connect.log` (directory `0700`, files `0600`). `start` retains one previous
log generation; `logs` follows. Protect them: serve logs can contain its HTTP
token URL and connector logs contain chat/sender IDs. The connector's platform
token comes from the launching environment or ignored `otto.env`, never a
committed supervisor file. For launchd or another supervisor use
`otto-serve-connect.sh run` with private environment/credential injection.
Restart the relevant processes after upgrades or changes.

### Admission

A message is handled only when its chat id is in `chats` and its sender id
is in `senders`. An empty list admits nothing, and startup logs a warning
that the platform will ignore all messages. A rejected message gets no reply
and is logged as `chat_rejected` with its `chat_id` and `sender_id`; send the
bot a message and read that log line to find the ids to add. In a Telegram
private chat the chat id equals the user id; Telegram group ids are negative
numbers.

In a Telegram group, a message must also mention the bot (`@BotName`), reply
to one of the bot's messages, or be a command addressed to it
(`/stop@BotName`). With BotFather's privacy mode on (the default), Telegram
delivers only such messages to the bot.


### Messages and replies

- On Telegram, `otto-connect` converts the Markdown of Otto's replies to
  Telegram formatting and sends the text with message entities, not with a
  parse mode. Backslash escapes and HTML entity references are resolved,
  except inside inline code. Bold, italic, strikethrough, inline code, links, block quotes, and
  fenced or indented code blocks (with the language of the fence) keep their
  formatting. Headings are bold lines. Images become a link on their alt
  text. When the visible text of a link or image differs from its URL, the URL
  follows it in parentheses, so the destination is readable. A link or image
  whose destination is not an `http://` or `https://` URL keeps only its text.
  That covers relative file paths and `tg://` deep links. Bullet and numbered lists are written as "•" and "N." lines, nested
  two spaces per level. Tables are sent as monospace blocks with padded
  columns; the padding counts characters, so East Asian wide characters do
  not align. Raw HTML such as `<id>` is shown as written. Messages from the
  connector itself (command output, errors, permission requests) stay plain
  text. If Telegram rejects a formatted part with status 400, that part is
  resent as plain text.
- Each chat has one Otto session. The first message creates it. At startup
  `otto-connect` loads the session of each chat of a configured platform,
  once per session, so timers armed before a restart fire again; a session
  that fails to load is logged as a warning and the chat keeps it. After a
  restart of the agent, the next message loads it.
  The replayed history of a loaded session is not sent to the chat.
- If the session cannot be loaded (for example, without `--attach`, it is
  open in the TUI or in `otto serve`), the chat gets "The previous session
  could not be loaded; started a new one." and the message runs in a new
  session.
- One task prompt runs per chat at a time. Further natural text is interpreted
  as guidance, a separate follow-up, or a read-only question (see
  [Active-task guidance and model follow-ups](servers-and-connectors.md#active-task-guidance-and-model-follow-ups)).
  Waiting input uses a bounded queue of at most 10. A message beyond that gets "Queue is full (10 messages); the
  message was not queued." Chats on different sessions run concurrently.
  Persisted chat bindings outside the current chats/senders allowlists are not
  restored, and background replies recheck admission before sending.
  Chats bound to the same session (with `/use`) take turns: one prompt runs
  on a session at a time, and when three or more chats wait for the same
  session, the order in which they run is not guaranteed.
- The text of a wake turn (a fired `remind` timer, a finished sub-agent, or
  another notification that Otto handles while no prompt runs; see
  [Background results start a wake turn](acp.md#background-results-start-a-wake-turn))
  is sent to every chat bound to that session, formatted like other replies
  and not as a reply to a message. If that chat has a prompt running, the
  wake text is sent after that prompt's reply.
- An item created with [`schedule`](safety-and-tools.md#schedule) in a chat is delivered to that
  chat as Markdown, not as a reply to a message, also after `/new` or `/use`.
  Otto sends the text over ACP; `otto-connect` sends it only to a chat id
  listed in `chats` of a configured platform and keeps no copy, so Otto
  retries a failed send. `otto-connect` connects to Otto at startup, also when
  no chat has a session yet, and connects again after the Otto process exits.
- The reply is sent when the turn ends, as a reply to the message that
  started it. It contains the assistant text only: reasoning and tool calls
  are not sent, and text before and after a tool call is separated by a
  blank line. Telegram replies are plain text, split at line boundaries into
  parts of at most 4096 characters, and the chat shows "typing" while the
  turn runs. The connector keeps at most 1 MiB (1,048,576 bytes) of reply text
  per turn. It drops the text after that and ends the reply with "Reply
  truncated at 1 MiB."
- Only text is sent to Otto. A photo, file, or other attachment gets
  "Attachments are not supported and were ignored."; a Telegram caption is
  sent as the prompt.
- A message received by the platform more than 30 minutes before
  `otto-connect` reads it is not run; the chat gets a notice with the
  message's time.
- Each Telegram message is acknowledged once it is queued or rejected. A
  crash therefore does not run a message twice. The connector keeps waiting
  messages only in memory, in each chat's own queue (at most 10 per chat, see
  above). Messages waiting there when `otto-connect` crashes, is killed, or
  restarts are lost. Telegram does not deliver them again, because it already
  received the acknowledgement, and the connector does not write them to
  `state.json`. The sender must send them again.

### Commands

A message whose whole text is one of these commands (for `/use`, the
command and its argument) is handled by `otto-connect` and not sent to Otto,
except `/compact`, `/context`, and `/skill`, which are sent to
Otto as typed for agent-side command handling, and `/model <provider>/<model_id>`, which the
connector forwards to Otto as a prompt. Bare `/model` is answered by the
connector itself.
Any other text, including other words starting with `/`, is a prompt.

| Command | Effect |
| --- | --- |
| `/new` | The chat's next message starts a new session. The old session stays in Otto's session store. |
| `/stop` | Cancels the running turn (reply "Stopped.") and clears the chat's queue. With nothing running: "Nothing is running." |
| `/steer <guidance>` | Delivers guidance directly to the active task at its next safe boundary. Refuses idle tasks and pending approval; does not interrupt an in-flight tool. |
| `/queue <prompt>` | Queues an independent prompt without model routing. Starts immediately when idle, otherwise waits behind the task and any approval. The connector replies "Accepted as a separate prompt; its answer will be sent separately." when the prompt enters its own per-chat queue, before Otto has received it. A prompt that waits there is lost if the connector stops (see above). |
| `/compact [focus]` | Sent to Otto as a prompt; `otto acp` runs it as `/compact` (see [`/compact` and `/context` are slash commands](acp.md#compact-and-context-are-slash-commands)) and replies with the token counts before and after. Like any prompt it waits in the chat's queue behind a running turn. |
| `/context` | Sent to Otto as a prompt; `otto acp` replies with the token counts of the next request, part by part. It waits in the chat's queue like any prompt. |
| `/model` | Answered by `otto-connect`: it posts the models from the local `~/.config/otto/config.toml` (`[providers.<name>.models]`), one line each as `provider/model_id`, plus one button per model. Choosing a button switches the conversation exactly as `/model <provider>/<model_id>` does. On a platform without buttons the same list is posted as text. It makes no model request. The list covers the user configuration only (a workspace's `.otto/config.toml` is not read), and it marks the configured `default_model`, not the session's current one. |
| `/model <provider>/<model_id>` | Sent to Otto as a prompt; `otto acp` rebuilds this session on the named model, replies "Switched to model …", and leaves the configuration file and every other session unchanged. It works whether the connector runs `otto acp` or `otto acp --attach`, uses no model request, and is therefore the way to move off a model whose quota is exhausted. An unknown selector answers with an error. |
| `/allow` | Answers the pending permission request with its allow option. The option is `allow_once` when the request offers one. When the request offers only `allow_always` (Otto's sandbox read access request), `/allow` selects it and the approval is permanent. In a group or supergroup, a bare `/allow` decides nothing: use the button or `/allow <id>`. See [Permission requests](#permission-requests). |
| `/deny` | Answers the pending permission request with Deny. |
| `/sessions` | Lists the 10 newest sessions of the workspace, one per line: `*` for the chat's session or a space, the first 8 characters of the id, the last change as `YYYY-MM-DD HH:MM` (`-` when unknown), and the title (`(untitled)` when empty). With none: "No sessions." |
| `/use <id>` | Binds the chat to a session and loads it. `<id>` is a full session id (32 hex characters) or a prefix of at least 4 characters, of a session that `session/list` returns, which for Otto are the newest 20 sessions of the workspace. An id that is not listed is refused, also a full one. Reply: "Using session `<id>`: `<title>`". |

At startup `otto-connect` sets the Telegram bot's command menu to these
commands, including `/compact`, `/context`, `/model`, `/skill`, `/steer`, and `/queue`, and to `/models` and `/config` (see
[Provider and model management](#provider-and-model-management)): `setMyCommands`
for the default scope, then `deleteMyCommands` for the `all_private_chats` and
`all_group_chats` scopes, whose lists Telegram would show instead. Lists set
for a single chat, for chat administrators, or for a specific language are not
changed. It also uses `setChatMenuButton` to select the commands menu for the
bot default and every configured private chat; group IDs are skipped because
this API applies to private chats. This replaces any custom Web App menu button
for those private chats. A failed call is logged and the connector continues.

`/use` replies with one of these when it does not switch:

| Case | Reply |
| --- | --- |
| No argument | "Usage: /use <session id>" |
| Prefix shorter than 4 characters | "A session id prefix needs at least 4 characters." |
| Prefix matches several listed sessions | "\"`<prefix>`\" matches `<n>` sessions; use more characters." |
| Prefix matches no listed session | "No listed session starts with \"`<prefix>`\"." |
| A full id that no listed session has | "No listed session has the id \"`<id>`\". /use accepts only sessions that /sessions lists." |
| A message of the chat is running or queued | "A message is running or queued; /use is refused. Send /stop first." |
| The agent refuses the load | "Error: could not load session `<id>`: `<error>`" |

A message that arrives while `/use` is loading gets "A session switch is in
progress; the message was not queued." A failed `session/list` call in
`/sessions` or `/use` gets "Error: session/list failed: `<error>`".

### Provider and model management

When the connector starts `otto acp --attach`, the same admitted chat senders
can manage models ([format](getting-started.md#providers-and-models)) through
the running `otto serve`:

```text
/config
/config models
/config show <provider>
/models <provider>
/config add <provider>/<model_id> [--thinking <level>]
/config set <provider>/<model_id> thinking <level>
/config use <provider>/<model_id>
/config remove <provider>/<model_id>
/config confirm <id>
/config cancel <id>
```

`/config` and `/config models` list the default model and each
`provider/model_id`. `show <provider>` adds the endpoint and API-key
**variable name**, never its value. `/models <provider>` queries the provider's
model IDs through `GET /v1/config/models`; it reports an error for `chatgpt`.
`add` creates a model entry, `set` changes its `thinking`, `use` sets
`default_model`, and `remove` deletes the entry.

Management requires `otto acp --attach` and a running server. Direct ACP rejects
these commands without sending them to the model; `/model <provider>/<model_id>`
still switches the current conversation in either deployment without saving
config.

Each mutation calls `POST /v1/config/changes` and returns a redacted preview
and an id. The same chat and sender must `/config confirm <id>` within ten
minutes, or `/config cancel <id>`. No raw TOML, arbitrary writes or credential
values are accepted. Chat cannot create or edit providers: creating a provider
or changing its `base_url`, `api_key_env`, `api_version` or `workspace_id_env`
is host-only, so chat cannot change where server environment credentials are
sent.

Restart `otto serve` after saving; existing sessions never silently switch.
On failed previews search connector/server logs for `request_id`. Logs contain
IDs/selectors/outcomes, not text, config bytes or credential values.

### Permission requests

When Otto asks to run an unsandboxed `bash` command (see
[Elevated Bash permission requests](acp.md#elevated-bash-uses-sessionrequest_permission)),
the chat gets the command with **Approve** and **Deny** buttons (Telegram inline
keyboard). The first button click or `/allow` or
`/deny` from an admitted sender in that chat answers it once. Buttons are bound
to that request; old cards cannot answer a newer request. After a decision,
cancellation, or expiry, the connector replaces the buttons with the final status.
The card shows the request id on its "Request:" line. In a private chat, a
bare `/allow` answers the pending request. In a group or supergroup, a bare
`/allow` gets "In a group, /allow needs a request id" and decides nothing,
because it would answer whichever request is pending when it is read. Use the
button or `/allow <id>` with the id from the "Request:" line. `/deny` needs no
id. Admitted senders are still all allowed to decide.

If the request offers only an `allow_always` option, the card says "This
approval is permanent." and names that option's title, the allow button is
labelled **Allow always**, and the final status reads "Approved (always)."
The connector never picks `allow_always` when `allow_once` is offered.
If sending the card fails, it falls back to text commands. `/stop`
cancels it and any request waiting behind it.

When Otto sends a second request while one is pending, the second one waits.
Its card appears when the first is decided, expired, cancelled or answered
elsewhere. Requests are shown in the order they arrived, one at a time per
chat. Only the shown card accepts `/allow`, `/deny` and its buttons, and a
`/allow <id>` with the id of a request that is still waiting does not decide it. A
waiting request that Otto withdraws never gets a card and gets no notice. The
10-minute timeout starts when a request's card is shown. With no answer after
10 minutes the request is denied and the
chat gets "Permission request timed out; denied." `/allow` or `/deny` with
no pending request gets "No pending request."

With `--attach`, other clients can see the same request through
`otto serve`. When another client decides it first, serve's own
10-minute timeout denies it, or the turn ends before an answer, the relay
withdraws the request (`$/cancel_request`) and the chat gets "permission
request answered elsewhere". A later `/allow` or `/deny` gets "No pending
request."

### Telegram timeouts and retries

Each Bot API call has a deadline: `getUpdates` ends after the long-poll
timeout plus 10 s, and every other call after 30 s. A `getUpdates` that times
out is retried after the normal backoff. A reply part that fails with a
transport error, a timeout, or a 5xx response is sent again after 1 s, 2 s,
and 4 s, then dropped with a `chat_reply_failed` log line. A 429 response
is retried after its `retry_after` up to 3 attempts. Other 4xx responses are
not retried. A retry after a transport error can deliver a reply twice
if Telegram accepted the first request. The connector prefers a duplicate to a
lost reply.

### Agent process exits

If `otto acp` exits, each running turn ends and its chat gets one message
with the exit status only ("The agent process exited (exit status 1).
Details are in the connector log."). The last 20 lines of the agent's stderr
go to the connector log at warn level (`chat_agent_exited`) with the chat id,
never to the chat. The same rule applies to other command errors: the chat
shows the message of an error that Otto returned, and any other error is
replaced with a fixed text and logged. The next
message starts the agent again. After consecutive exits within 60 s of a
start, the restart waits 1 s, then 2 s, 4 s, and so on up to 60 s.

With `--attach`, the relay exits with status 1 when `otto serve` stops or
the socket connection breaks, and a relay started while serve is not
running exits with status 1 and the stderr line "otto serve is not reachable
at `<path>`: `<error>`". Both reach the chat as an agent exit. Restart
`otto serve`; the next message starts the relay again.

### Not supported by otto-connect

- Streaming partial replies; the reply is sent when the turn ends.
- Images, files, and other attachments.
- Running as a login service (launchd or systemd).

Previous: [ACP](acp.md) · [Documentation index](../README.md) · Next: [Logs and diagnostics](observability.md)
