# Servers and connectors

Related pages: [HTTP API reference](http-api.md) · [ACP](acp.md) · [Chat connector guide](chat-connector.md) · [Logs and diagnostics](observability.md).

Previous: [Safety and tools](safety-and-tools.md) · [Documentation index](../README.md) · Next: [Automation](automation.md)

## Agent server

`otto serve` runs Otto as a long-lived HTTP+JSON+SSE frontend, instead of the
TUI or REPL. One process holds the startup workspace (`--cwd`, default `.`)
and, when `[server].workspace_roots` or a trusted directory admits others, any number of additional
workspaces loaded on first use; it manages any number of sessions across all
loaded workspaces. Turns in different sessions run concurrently. A session
runs one turn at a time; a turn requested while another runs is queued when
the request asks for it, and otherwise returns `409` (see
[Turn queue](servers-and-connectors.md#turn-queue)). It listens on a Unix domain socket (the default),
a TCP port, or both.

Clients authenticated by the server token or Unix-socket permissions share
one user's authority over the server; there is no per-client session ACL.
Different sessions have separate histories, turn queues and event streams.
Clients loading the same session intentionally share its conversation and
approval state. A resume request naming a workspace must match the session's
workspace, including when the session is already open, or it returns `404`.
New sessions use the selected workspace's resolved provider and model settings
and sandbox; a loaded workspace has its own sandbox reload and read grants.

```bash
otto serve [--socket PATH] [--listen HOST:PORT]
```

`serve` accepts the same startup flags as the interactive frontends
(`--config`, `--cwd`, `--model`, `--base-url`, the deprecated
`--provider`, `--thinking`, `--sandbox`, `--shell-timeout`, `--max-output-bytes`) plus
`--socket` and `--listen`. It rejects `--ui`, `--prompt`, `--resume`, `--continue`,
`--archive`, and `--no-session`.

Release builds abort on panic: a panic in any task, including one handling a
single request, ends the whole `otto serve` process with SIGABRT (exit status
134) after Otto kills the sandboxed bash and MCP stdio process groups it
started. Run a long-lived server under a supervisor that restarts it, such as
[`scripts/otto-serve-connect.sh run`](chat-connector.md#the-serve-and-connect-supervisor-script). Debug and test builds unwind.

### First-run configuration

After installing Otto with `make install` (see [installation](../../README.md#install-from-source)),
clients may launch `otto serve --listen 127.0.0.1:0 --cwd /absolute/workspace`
with an empty HOME and no selected model. The normal authenticated server is
available for setup; no provider is selected implicitly. Read
`GET /v1/config/providers` for provider tables and their configured models.
`GET /v1/config/models?provider=NAME` queries that provider's live catalog and
still requires its connection and credentials; ChatGPT does not support catalog
listing. API keys remain environment variables, never config values.

Review changes with `POST /v1/config/changes`, then confirm each returned `id`
with `POST /v1/config/changes/{id}`. Configure a provider, model and default
model. Confirmation returns `saved_restart_required`: stop and restart the
server with the same HOME/workspace and the required API-key environment (or
use `otto login` for ChatGPT). Until that restart, session creation returns
HTTP `503` with error code `configuration_required` and setup instructions.
`otto setup` followed by restart is also supported. Other frontends still
require a model at startup. Existing listener authentication and workspace
permissions also apply during setup; do not expose an unauthenticated proxy.

To verify setup after restarting, create a session with `POST /v1/sessions`;
missing credentials or an invalid configured model must be corrected rather
than silently falling back. Upgrades use the same stop/reinstall/restart
procedure described in the installation guide.

### Listener

With both `--socket` and `--listen` on the command line, Otto opens both
listeners and serves the same sessions on each: requests on the socket carry
no token, requests on the TCP port need the token. A browser uses the TCP
URL; local clients can use the socket at the same time. Otherwise one
listener is opened, resolved in this order: `--listen` > `--socket` >
`[server].listen` > `[server].socket` > the built-in default
`~/.otto/otto.sock`. The config file cannot select both.

**Callers.** Every caller that authenticates, with the TCP token or through the
Unix socket (including `otto acp --attach`), is the owner: it
has the authority of the account Otto runs as and may perform every operation,
including trusting directories and changing provider configuration. Keep the
token as secret as that account's credentials. Each API operation is still
authorized before its handler runs, and the `http_request` log line names the
caller as `principal=owner`.

**Unix socket.** Otto creates a missing parent directory with mode `0700`,
creates the socket file with mode `0600`, and refuses to start if a live
server already owns that path. A socket file left by a process that did not
run the normal shutdown, for example after `SIGKILL` or a second `SIGTERM`,
is replaced at the next start. File permissions are the only access control;
requests carry no token.

**Loopback TCP.** `--listen HOST:PORT` with a loopback host (`127.0.0.1`,
`::1`, or the literal `localhost`, mapped to `127.0.0.1` without a DNS lookup)
is the default TCP form and needs no configuration. Port `0` picks a free
port. Otto generates a random access token for the process and prints one
line to stdout before serving:

```
otto serve: http://127.0.0.1:PORT/?token=<token>
```

Use the printed host/port and token to connect API clients or the separate
otto-plus frontend. The printed URL itself no longer serves a page.

Every `/v1/` request must then carry `Authorization: Bearer <token>`; a
missing or wrong token returns `401` with `WWW-Authenticate: Bearer`. The
token is accepted from that header only, never from a query parameter. On a
loopback listener `/healthz` and `/metrics` need no token; `/` and `/assets/`
are not served. The random token is never logged and is not persisted;
restarting the process issues a new one. There is no CORS: a loopback port is
meant for a browser or client on the same machine.

**Token from the environment.** When `OTTO_SERVER_TOKEN` is set in the
environment of `otto serve`, that value is the access token instead of a
random one, so clients keep working across restarts. The value is 32 to 4000
bytes of printable ASCII without spaces (bytes 33 to 126); any other value
fails startup. The token is never written to stdout; the startup line then
reads `otto serve: http://HOST:PORT/ (token from OTTO_SERVER_TOKEN)`. The
variable is redacted from logs and errors and is not passed to sandboxed
commands. Rotating the token means changing the variable and restarting the
process. The variable is ignored when no TCP listener is bound.

**TLS.** `[server].tls_cert` and `[server].tls_key` name PEM files (`~` is
expanded) holding the certificate chain and the matching private key. Both
keys are set together, or neither; one without the other fails config
resolution. With both set, the TCP listener terminates TLS (TLS 1.2 and 1.3,
server certificate only, no client certificates, HTTP/1.1) and the startup
line uses `https://`. The files are read once at startup; a renewed
certificate needs a restart. The settings are ignored when only the Unix
socket is served.

```toml
[server]
listen = "0.0.0.0:8443"
tls_cert = "/etc/otto/tls/fullchain.pem"
tls_key = "/etc/otto/tls/privkey.pem"
```

**Non-loopback TCP.** A `--listen` or `[server].listen` host other than a
loopback address (for example `0.0.0.0`, `::`, or the machine's own IP
literal; hostnames are not resolved) is accepted only when TLS is configured
and `OTTO_SERVER_TOKEN` is set. Without both, startup fails with an error
naming the three requirements, so a plain-HTTP or random-token listener can
never be exposed to the network. On such a listener every path except
`GET /healthz` needs the token, including `/metrics` (its session labels
carry session ids and model names) and unmatched paths, which answer `401`
instead of `404`. Each `http_request` log line carries the client address as
`peer`. The token grants the same authority the host user has over the
server, including approving elevated Bash commands, so treat it as that
user's credential: restrict the source addresses that can reach the port with
a firewall or security group, inject the token from the supervisor's secret
store, and use a certificate the client trusts (a private CA or a public
one). A TLS handshake that fails or does not finish within 5 seconds is
closed and logged as `tls_handshake_failed` with the peer address. At most 64
handshakes are in flight at once; a further connection is closed and logged as
`tls_handshake_dropped`. Established connections are not limited by that
count.

```bash
OTTO_SERVER_TOKEN=<token> otto serve --cwd /srv/work --listen 0.0.0.0:8443
# prints: otto serve: https://0.0.0.0:8443/ (token from OTTO_SERVER_TOKEN)
curl -s --cacert ca.pem -H "Authorization: Bearer $OTTO_SERVER_TOKEN" https://host.example:8443/v1/info
```

### Workspaces

The startup workspace is loaded when the process starts. `[server].workspace_roots`
(default empty) lists directories under which another workspace may be
loaded on first use, from a session create naming it or from
`POST /v1/workspaces`. A path is admitted when it is absolute and, after
resolving symlinks and canonicalizing it, it is an existing directory that is either the startup
workspace, a descendant of one canonicalized root (a root itself is
admitted), or a trusted directory or its descendant. An unadmitted path returns `403` with `code: "WORKSPACE_NOT_ADMITTED"`;
a relative, missing, or non-directory path returns `400` with
`code: "INVALID_WORKSPACE"`.
With the default empty `workspace_roots` and no trusted directories, only
the startup workspace is admitted and the server behaves as a
single-workspace process.

Trusted directories come from the config file's `[projects]` tables, which
`otto trust <dir>` writes:

```bash
otto trust ~/src/app   # prints: Trusted /Users/me/src/app.
```

`otto trust` requires an existing directory and stores its canonical path.
Running it again for a directory already listed writes nothing. The write
takes a backup and is refused if another process changed the file in
between (see [Backups of the config file](getting-started.md#backups-of-the-config-file)).
A running `otto serve` re-reads `[projects]` on every admission, so a
directory trusted after it started is admitted without a restart. A trusted
path that no longer resolves is skipped. If the config file cannot be read
or parsed at that moment, no trusted directory is admitted until it can.
Trust affects admission only; the sandbox and approval policy are the same
for every workspace.

- `GET /v1/workspaces` lists loaded workspaces, startup first, then by path:
  `{"startup": path, "roots": [path...], "workspaces": [{"path", "open_sessions", "workflows"}...]}`.
- `POST /v1/workspaces {"path": "..."}` admits and loads a workspace,
  returning one `workspaces` entry: `201` when it was newly loaded, `200`
  when it was already loaded. With `"trust": true`, a path refused as
  `403 WORKSPACE_NOT_ADMITTED` is first recorded as trusted in the config
  file, as `otto trust` does, and then loaded; an already admitted path
  records nothing. A path that is not an existing directory is still `400`.
- `GET /v1/fs/dirs?path=...` lists the subdirectories of an absolute
  directory for the web UI's folder picker:
  `{"path", "parent", "roots": [path...], "dirs": [{"name", "path"}...]}`.
  Listing is limited to the home directory, the `workspace_roots`, and their
  descendants, checked after resolving symlinks; without `path` it lists the
  home directory. Only directory names are returned, names starting with `.`
  are left out, and `parent` is `null` at the top of a root. `400
  INVALID_PATH` for a relative path or a non-directory, `403
  PATH_NOT_ALLOWED` outside those directories.
- `POST /v1/sessions` takes an optional `"workspace"`; the default is the
  startup workspace. `GET /v1/sessions` and `GET/POST /v1/workflows` take an
  optional `?workspace=`; absent, `GET /v1/sessions` covers every loaded
  workspace, and the workflow list and start use the startup workspace.
  Run-scoped workflow routes (`GET /v1/workflows/{id}`, `.../resume`,
  `.../fork`, `.../cancel`, and the approval routes) search every loaded
  workspace for the run or request id. Every workspace value is admitted
  before any lookup, so an unadmitted path is `403` even for a read.
- `POST /v1/sandbox/reload` reloads every loaded workspace's sandbox and
  keeps the single-workspace `409` guard: it fails while any open session in
  any loaded workspace has a turn running, and also fails `409` if any
  workspace's reload itself errors. With one loaded workspace the response is
  unchanged, the reloaded sandbox object; with more than one, it adds a
  `workspaces` array with each workspace's own reload result. The sandbox
  object has the optional string array `inert_read_paths`, which lists
  `read_paths` entries that are not below any denied path, and the optional
  string array `skipped_deny_paths`, which lists built-in denylist entries that
  contain a writable root and are not applied. Each array is present only when
  it is non-empty.
- Each loaded workspace with a workflow database keeps its own file lock
  (`~/.otto/workflow-locks/{key}.lock`); while another process holds it, the
  workspace has no workflow controller (`GET/POST /v1/workflows` returns the
  same `501` a single-workspace server returns when workflows are disabled,
  and `GET /v1/workspaces` reports `workflows: false`), while its sessions
  and turns still work. The server composes the controller when the lock is
  free at the next `GET/POST /v1/workflows` request for that workspace, the
  next session start in it or the next workflow tool call of a session in it.
  A workspace has one controller: the workflow
  routes, `GET /v1/workspaces`, `DELETE /v1/workspaces` (`409` while a run is
  active), `/metrics` and server shutdown all use it.
- `DELETE /v1/workspaces?path=...` unloads a workspace and removes it from
  the persisted list: `204` on success, `404 WORKSPACE_NOT_FOUND` when it is
  neither loaded nor listed, `409 WORKSPACE_IS_STARTUP` for the startup
  workspace, and `409 WORKSPACE_IN_USE` while a session in it is open or a
  workflow run in it is active. A listed path whose directory no longer
  exists can still be removed. Nothing on disk under the workspace changes.
- A workspace newly loaded by any request that names it
  (`POST /v1/workspaces`, or a `workspace` on a session or workflow request)
  is added to `~/.otto/serve-workspaces.json` (`{"workspaces": [path...]}`,
  sorted, one file shared by every `otto serve` process). The startup
  workspace is not written. At startup, after the startup workspace, each
  listed path is admitted against the current `workspace_roots` and loaded;
  a path that is missing, not admitted, or fails to load is skipped with a
  `warning:` line on stderr and stays in the file. An unreadable or
  unparsable file is a warning and an empty list. If the file cannot be
  written, the workspace stays loaded and stderr gets
  `warning: cannot save workspace list: <error>`. `DELETE /v1/workspaces`
  removes an entry.

### Cross-workspace deliveries

A session can hand work to a **different** admitted repository instead of
editing its own. The entry point is the parent-only `start_delivery_task`
tool; ordinary sub-agents never receive it.

- Arguments: `target` (absolute path of an admitted primary Git checkout),
  `objective` (the goal for the isolated target task), optional `branch`
  (a new branch; defaults to `agent/<objective slug>`) and optional
  `source_refs` (bounded references already selected from this conversation,
  never filesystem paths).
- The source workspace stays read-only. Only a bounded, hashed handoff packet
  of the selected context reaches the target; the delivery runner never
  receives a source root or handle.
- The call asks you to authorize exactly one target together with its primary
  checkout, Git directory, HEAD/base, the new branch, the target worktree path
  and the handoff digest. Nothing is created before that decision, and any
  change to those facts requires a fresh authorization. The target must
  already be an admitted workspace (`otto trust` or a configured
  `workspace_roots` entry); an approval never persists trust.
- After approval Otto creates `TARGET/.otto/delivery-worktrees/<delivery-id>`
  and runs the task there as its own session and runner. A completion notice is
  appended to this conversation, and the result is readable with
  `GET /v1/sessions/{source_session}/deliveries/{approval_id}`, which returns
  only `approval_id`, `state` (`running`, `succeeded`, `failed`, `canceled`,
  `unknown`), `result` and `error`.
- A failure or a cancellation keeps the worktree for inspection. Recovery never
  repeats the worktree creation or the target turn: an interrupted delivery is
  reported as `unknown`, and retrying is an explicit new decision.
- GitHub credentials, network access, protected Git metadata writes, `push`
  and pull-request creation keep their own approval and permission boundaries;
  a delivery does not inherit them. Delivery is available in `otto serve`
  sessions (HTTP, ACP and the attached TUI); the local CLI frontends have no
  target registry and do not offer the tool.

### Turn queue

`POST /v1/sessions/{id}/turns` with `"queue": true` starts the turn at once
when the session has no running or queued turn and no compaction, and
otherwise appends it to the session's queue with status `queued`. Queued
turns start one at a time in arrival order, each after the previous turn
ends. A session queues at most 16 turns; the 17th request returns
`409 queue_full`. Without `"queue": true` the request returns
`409 turn_active` while a turn runs or is queued.

A queued turn has an id and can be read, followed and cancelled through the
turn routes. Its event stream sends nothing until it starts. Cancelling it
removes it from the queue and ends it `canceled`. A server-started wake turn
(`trigger` `task` or `recovery`) starts only when no turn is running or queued.
`POST .../compact` returns `409 turn_active` while a turn runs or is queued.
Queued turns are saved with the session before they are accepted (see
[Sessions](sessions.md#sessions)); `503 input_not_persisted` means the turn definitely
was not saved or queued. `503 input_commit_unknown` means it may be queued;
retry only with the same `input_id`. On shutdown, queued turns end `canceled` for the
clients connected then, but stay saved: when the session is next opened they
run in order, after the interrupted turn's automatic resume, with their
original turn ids, so `GET .../turns/{turn_id}` and an `input_id` retry find
them again. Cancelling a queued turn or deleting its session removes it for
good.

Each `POST .../turns` response carries the header `Otto-Turn-Id` with the
turn's id. In the event stream of a turn started by a client, the first frame
is `user_message` with the prompt `text`, and `image: true` when an image was
attached (the image data is not repeated). Delivered in-turn queued guidance also
emits `user_message` with its text, so clients retain a visible user transcript
entry after the queued banner clears. Wake turns have no initial `user_message`,
but may emit one if user guidance is delivered while they run.
The last frame of every turn is `turn_end` with `status` (`ok`, `error`, or
`canceled`) and, for `error`, the error text. Both frames are kept in the
turn's event buffer, so a reader that resumes with `?after=N` receives them
as well. Turn errors are redacted of configured secrets before they are
stored, returned, sent in `agent_error` or `turn_end`, or logged.

### Otto's own help and approval controls

The agent can consult `otto_help` for the user manual embedded in the installed
executable. An empty topic lists section titles; `capabilities` lists this
session's actual tool names and descriptions. Other topics match a section
title case-insensitively. A phrase that differs only by generic words such as
`commands`, `help`, or `topic` also opens the section when exactly one title
matches; for example, `Memory commands` opens `Memory`. Unknown or ambiguous
topics remain errors and include up to five related section titles when their
meaningful words overlap the index. User commands and HTTP/ACP APIs are not
automatically model-callable tools.

`approval_pending` queries the pending requests visible to this session. `approval_revoke` withdraws it by exact ID. It cannot approve, undo an
executed command, remove permanent grants, or affect another session. It
refuses a workspace approval such as a workflow gate, which only a person
decides, and a request of another session.

While approval waits, you can ask why it is needed or ask Otto to withdraw it.
This conversation has only help, approval query/withdrawal and queue tools;
normal tasks keep waiting in the frontend's queue. In the TUI, press `Esc` to
dismiss the panel without deciding; `/approve` opens pending requests again.
Telegram supports this with Otto; other ACP agents keep the ordinary
queue.
Explicit Deny/No, `/deny` in chat and `/stop` continue to work.

### Parent goals

Ask Otto to set a persistent goal in an ordinary parent conversation. For
example: “Set a persistent goal: fix duplicate exports. Repeating the same
request should create one file, and the export tests should pass.” If a
material acceptance criterion is missing, Otto can save a draft and ask a
focused question. An ordinary request does not by itself opt into a goal.

The parent owns the goal and its acceptance evidence. Child agents receive
bounded assignments and cannot mark the goal achieved. A parent waiting for
children can yield the turn without closing the goal. The current goal state
is stored in the session and supplied separately from compacted history.

Ask Otto to pause, resume, or cancel the goal explicitly. Pausing preserves
work; cancelling closes the goal without reversing prior effects. A blocked
or interrupted run is not proof the goal failed. The default allows two
retries after the initial attempt, and retries need a changed approach. If
Otto exhausts that allowance, inspect the unmet criteria before authorizing
further work. A final reply without a disposition does not mark the goal
achieved.

The retry count is saved with the goal. Execution token limits still use
Otto's existing turn budgets; there is no separate cumulative token budget
for a goal across restarts or separate user turns. Pausing or cancelling the
goal does not stop already running child work. Use the child task controls if
that work also needs to stop.

### Session plan

For work of three or more steps, the main task model keeps a short plan with
the `update_plan` tool: up to 20 steps, each one line of at most 200
characters with the status `pending`, `in_progress`, or `completed`, and at
most one step `in_progress`. Each call replaces the whole plan; an empty list
clears it. The tool records progress only and runs nothing. Sub-agents do not
get it.

The plan is saved with the session as an `otto.plan` record, so it survives
Otto stopping, `--resume`, `/resume`, and `/fork` (a fork keeps the plan in
force at its cut). When a compaction summarizes the call that set the plan,
the summary carries the current plan as a `<plan>` checklist, so the model
keeps it.

Where it appears:

- **TUI:** one line above the status line, `Plan 2/5 · <step in progress>`,
  dropped first when the terminal is short. It works with `--attach`.
- **ACP:** a `plan` `session/update` after every change, with every entry at
  priority `medium`; `session/load` sends the current plan after the history.
- **HTTP:** a `plan_updated` SSE event (see [Events](http-api.md#events)) and the session
  object's `plan` field.

### Active-task guidance and model follow-ups

In Telegram, speak naturally while Otto is working: “investigate
first, do not change files yet” can guide the active task; “after this, write a
report” can become a separate follow-up; a progress question can get a read-only
answer. This is enabled by default. A short, isolated model dialogue chooses
the action using the original task and recent progress. It has only routing and
help tools, cannot execute task tools or grant approval, and has a 30-second
limit. Ambiguous input can produce a clarification without changing the task.

Guidance is delivered unchanged at the next safe provider boundary, after the
current provider request and any already-requested tool batch finish. Acceptance
does not mean an in-flight tool was interrupted or its effects undone. Pending
guidance belongs to that exact run and is discarded on failure/cancellation;
it cannot leak into the next task. While approval waits, the existing
approval-only dialogue continues to apply.

The main task model can call `task_queue` with a nonblank `prompt` of at most
32,000 UTF-8 bytes to schedule a separate follow-up within your objective. It
uses FIFO order with at most 16 accepted follow-ups per logical task, including
follow-ups scheduled by other follow-ups. These are labelled as agent-originated
context and cannot create user authority. ACP/server keep them behind approval;
denial, cancellation, or failure clears remaining model follow-ups. Direct
terminal prompts that end awaiting approval clear remaining follow-ups with a
visible, stored notice; resubmit them after resolving approval. Accepted
follow-ups are also saved with the session (see [Sessions](sessions.md#sessions)): when
the Otto process stops during the task, they run, in order, after the turn
that automatically resumes it, and a step that already ran is not run again.
A follow-up that definitely cannot be saved is not queued and `task_queue`
returns an error. An uncertain commit remains queued and the error says not to
submit different replacement text. The `otto serve` and ACP turn queues are saved too (see
[Turn queue](servers-and-connectors.md#turn-queue)).

Tool schemas and the applicable operation policy accompany each task request
outside the mutable transcript. Compaction and session reload preserve this
capability information; `otto_help` describes the installed version and actual
tools. Parent-to-child guidance continues to use `agent_send`.

For deterministic chat control, use `/steer <guidance>` or `/queue <prompt>`.
Both accept nonblank text of at most 32,000 UTF-8 bytes. `/steer` refuses idle or
approval-waiting tasks; `/queue` starts immediately when idle and otherwise
waits in the existing chat queue, including during approval. Queued prompts get
their own answer. `/stop` clears pending chat input and cancels active work.
An old agent queues natural messages using the previous behavior and reports
explicit steering as unsupported; upgrade and restart both Otto and its
connector to use natural routing.

### Approvals inside a turn

When a prepared tool call in a serve turn waits for approval, the turn does not end. Its stream emits `approval_requested` with
`approval_id`, `tool_call_id`, `command`, and `justification`, and the turn
stays `running` while it waits; other turns queue behind it.
`POST /v1/sessions/{id}/approvals/{approval_id}` with `{"decision":"allow"}`
or `{"decision":"deny"}` decides it, from any client:

- The first decision returns `200 {"decision": ...}`. A later decision for
  the same request returns `409 approval_decided`; an id that is not waiting
  returns `409 approval_failed`.
- `allow` authorizes the prepared call and the server executes that exact call
  inside the same turn, with the same turn id and stream. The client sends no prompt.
- `{"decision":"allow","always":true}` first excludes the command from the
  sandbox as `/approve <id> always` does, then allows it as above. The `200`
  body adds `"always":true` and `followup`. A command that cannot be excluded
  returns `400 approval_always_failed`, and the approval keeps waiting.
- `deny` prevents the prepared action and later calls in that batch from running;
  the model receives the decision before replanning.
- An execution request without a decision expires after 10 minutes.
- Each outcome emits `approval_decided` with `approval_id` and `decision`
  (`allow`, `deny`, or `timeout`). Cancelling the turn during the wait ends
  it `canceled`.

The neutral `/v1/approvals` API also exposes scoped queues, decisions with
feedback, withdrawal, and application outcomes. Approval does not imply that
the operation succeeded.

### Web UI

The browser frontend now lives in
[otto-plus](https://github.com/baiyuqing/otto-plus). Follow its README for
setup, building, and hosting; the [UI guide](https://github.com/baiyuqing/otto-plus/blob/main/docs/web-ui.md)
describes the migrated features. Otto retains the authenticated HTTP API.
It no longer embeds static files: `/` and `/assets/` return `404`, and
`serve --open` is removed. Start `otto serve --listen 127.0.0.1:8787`, then
open the separate frontend URL with the token from Otto's startup output.
The frontend's same-origin proxy forwards `/v1` with bearer authentication.
