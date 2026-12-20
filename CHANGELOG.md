# Changelog

Weekly notes for changes on `main` and links to published release notes.
See the [user manual](docs/user-manual.md) for current behavior and the
[changelog rules](docs/development/workflow.md#changelog) for maintenance.

## Unreleased

- A sandboxed command now returns soon after its main process exits and its
  process group is gone. It could return up to the cancellation grace
  (`[agent].cancellation_grace`, 5 s by default) later when the group was not
  observed gone at the exit: on macOS the process-group check briefly answers
  `EPERM` after the exit, and a background process with redirected output
  (for example `cmd >/dev/null 2>&1 &`) exits on the `SIGTERM` sent at the
  exit only after that check. On macOS the delay could make the Seatbelt
  startup self-test exceed its 5 s budget, which left the `bash` tool
  unavailable (`unknown tool: bash`) until otto restarted. After the exit,
  otto now checks the group again at intervals that grow from 1 ms to 50 ms.

### Week of 2026-12-14

- While a sandboxed command is being cancelled or its process group is
  being cleaned up, otto now waits for the next cleanup step instead of
  polling without pause; one cancellation with a 2 s grace used to take
  about 56,000 loop iterations.
- A `remove_model` change from `POST /v1/config/changes` of the
  [HTTP API](docs/manual/http-api.md) now removes a provider's last model
  written as a dotted key (`models."m" = {}` under `[providers.x]`); it used
  to be refused and leave the file unchanged. A configuration edit of a
  dotted key with a quoted part that contains `=` is no longer refused, and a
  `default_model` ID that contains the DEL character (U+007F) is written as
  `\x7f` instead of being refused.
- The [local TUI](docs/manual/interactive-use.md) shows code blocks with a
  dimmed language label and a two-column indent instead of `──` rule lines,
  and long code lines wrap at any column without dropping characters. Code
  inside a blockquote shows the `│` quote bar.
- [Memory](docs/manual/memory-and-extensions.md) rejects more credential
  formats before sending content to the plugin, including English and Chinese
  password and API key assignments and sensitive metadata fields.
- The [local TUI](docs/manual/interactive-use.md) shows live model wait time,
  the last model request duration in the footer, and tool execution times
  without expanding the transcript.

- [Durable workflows](docs/manual/automation.md#durable-workflows) are back,
  redesigned around Argo Workflows style YAML in `.otto/workflows/*.yaml`:
  DAG and step templates, `agent`, `tool` (direct tool and MCP calls) and
  `suspend` steps, retries with backoff, timeouts, fan-out, `onExit` and
  `templateRef`. Use `otto workflow`, the `workflow_submit`, `workflow_list`,
  `workflow_get`, `workflow_decide` and `workflow_stop` tools, or
  `/v1/workflows*` on `otto serve`. Submits take an idempotency key, decisions
  and stops take `expected_revision`, and after a crash an attempt with an
  unknown effect pauses the run instead of repeating. Runs are stored in
  `~/.otto/workflow-runs.db`; the old TOML definitions and `workflows.db` are
  not read. The `otto-workflow` skill explains how to write them. Approval
  requests of workflow tool steps appear in the TUI, the REPL and `otto serve`
  (a pinned `workflow worker` session), and waiting gates and finished runs
  are announced as `[workflow]` notices.

- Sessions remember their model and reasoning effort. Resuming with `/resume`,
  `--resume` or `--continue` keeps the session's own model instead of switching
  to the current one, and a new session starts with the workspace's most recently
  used model and effort, falling back to `default_model`. Explicit `--model`,
  `OTTO_MODEL` and `--thinking` still win. See
  [sessions](docs/manual/sessions.md#session-lifecycle).

- Claude Sonnet 4.5 is now treated as a 200K-token model, matching Anthropic's
  model table; it was previously treated as 1M, which delayed compaction until
  requests failed. Claude Fable 5.2 and the Mythos 5 family have known 1M-token
  limits.

- [Image input](docs/manual/interactive-use.md#image-input) now works in both
  local and attached TUIs. Confirm a dropped path with `F10`, remove numbered
  attachments with `Alt+1` through `Alt+4`, or paste a screenshot on macOS.

- Local context compaction can reuse a cached conversation prefix when generating
  a summary. [Sessions and context](docs/manual/sessions.md) explains the fallback.

- `make install` and the Docker image include `otto-guide` for questions about
  setup, commands and configuration. Start with the [quickstart](docs/quickstart.md)
  or [cookbook](docs/cookbook.md).

- Local TUI memory lookup shows which recalled records the assistant reports
  using or not using, without treating missing reports as non-use.

- The cumulative turn token budget is unlimited by default. Explicit
  `[agent.budget].max_tokens` values still apply; the model-call and active-time
  defaults are unchanged.

- Plain-text submissions in the idle local TUI appear in the session immediately,
  without entering the input queue. Esc withdraws the submission and restores
  the draft during a one-second window before the model turn starts.

- The TUI rewrites every terminal cell once after each turn ends, which
  removes stale one-column background stripes that could remain in the
  transcript after a streamed reply (seen in Ghostty).

- Added recovery hints when `OTTO_TRANSCRIPT_KEY` is empty, reaches an
  unsupported command or build, or does not match the requested transcript
  type. The Markdown memory installer now reports how to retry before building
  or changing the installed plugin.

- Added the bundled `plugins/markdown-memory/` memory plugin, which stores
  memories as Markdown files in `~/.otto/memory` and `<workspace>/.otto/memory`.
  To let it write there, the `memory` command of the package selected by
  `[memory] backend = "plugin:<package>"` may now write `~/.otto/memory`;
  other plugin commands and Bash are unchanged. Otto creates both directories
  and rejects a symbolic link in their path. See
  [Markdown memory plugin](docs/manual/memory-and-extensions.md#markdown-memory-plugin).

- Removed the local TUI `/memory-trend` diagnostic command, including per-turn
  process-memory sampling and private JSON snapshot export.

- The TUI `/context` panel presents request costs as a single expandable
  hierarchy, with explicit group/detail actions and explanatory item details.
  Estimated totals and excluded history are separated from request composition;
  duplicate cost-summary rows are removed. The F5 Session Inspector is unchanged.

- TUI transcripts hide automatically approved (`auto-mode`) approval cards,
  without moving a scrolled transcript. Approval records and explicit approval
  inspection are unchanged; failed or unknown application status stays visible.

- Up/Down in TUI popup choice lists now wraps between the first and last
  choice, including vertical action menus while skipping disabled actions.
  Page navigation, document scrolling and input history keep their behavior.

- The TUI uses pinned `tui-markdown` for Markdown layout, with viewport-aware
  tables and decoded-control escaping. Code fences now use symmetric `──`
  boundaries; nested lists retain the library's four-column indentation.

### Week of 2026-12-07

- TUI Markdown tables use terminal display width rather than character count
  to align Chinese and other wide text. Tables now have box-drawing borders
  and bold headers instead of ASCII pipe/plus separators.

- The full-screen TUI gives code blocks visible opening/closing boundaries,
  preserves consecutive blank lines inside them, and distinguishes inline code
  with a background color. Blockquotes use a vertical bar rather than a literal
  Markdown `>` marker. Nested-list and code indentation are covered by a
  transcript screen regression test.

- Telegram chat connector (`otto-connect`) changes:
  - When `otto acp` exits during a turn, the chat now gets only the exit status
    ("The agent process exited (exit status 1). Details are in the connector
    log."). The last 20 stderr lines of the agent go to the connector log at
    warn level (`chat_agent_exited`, with the chat id) and no longer reach the
    chat. Other raw errors (transport and filesystem errors) in command replies
    are also replaced with a fixed text and logged. Only messages that Otto
    returns are still shown.
  - Telegram API calls have deadlines: `getUpdates` ends after the poll timeout
    plus 10 s and every other call after 30 s. A reply part that fails with a
    transport error, a timeout, or a 5xx response is resent after 1 s, 2 s and
    4 s, and may be delivered twice. Other 4xx responses are not retried.
  - When a permission request offers only `allow_always` (the sandbox read
    access request), the card says "This approval is permanent.", names the
    option, and labels the button **Allow always**. `/allow` still selects
    that option. The `/allow` command description no longer says "once".
  - In a group chat, a bare `/allow` decides nothing. Use the button or
    `/allow <id>` with the id from the "Request:" line of the approval message.
    Private chats keep bare `/allow`.
  - A link in a model reply whose text differs from its URL is now shown as
    `text (URL)`, and `tg://` links are no longer sent as links.
  - The manual now states that messages waiting in the connector's own chat
    queue are lost if the connector stops, and that `/queue` replies when the
    prompt enters that queue. See the
    [chat connector](docs/manual/chat-connector.md#messages-and-replies).
  - Building the chat connector now requires Go 1.27.5. `make connect-check`
    and `make connect-build` accept `GO=<path to go>` to select the toolchain.
  - The connector's ACP client library (`acp-go-sdk`) is updated from v0.13.5
    to v0.14.0. Client-side fixes in it: an inbound request now waits for
    notifications that arrived earlier on the same connection, so a permission
    request is no longer handled before the updates sent before it.
    Notification handlers can make requests without deadlocking, and the
    deadlocks after a lost cancel and with nested requests are closed. The data
    race on the connection logger is fixed. Decoding of unknown values follows
    the schema's default-on-error hints.
  - A long reply or a long history replay no longer makes the connector stop the
    agent. The ACP library closes its connection when 1024 notifications wait
    for the handler, and the chat then saw "The agent process exited (signal:
    killed)". The connector now takes each update at once, queues it without a
    bound and hands it to the chat in the order sent. A permission request and
    the end of a turn still wait for the updates sent before them.
  - Loading a session with a long history no longer risks stopping the agent.
    The connector now removes the replayed history from the agent's output
    before the ACP library reads it. The library closes its connection when its
    reader gets 1024 notifications ahead of its handler, and a replay of
    thousands of updates could do that even though the connector ignores them.
  - A permission request that arrives while another is pending now waits for
    its turn. Before, the connector answered it `reject_once` at once and told
    the chat nothing. The cards appear one at a time in arrival order. `/stop`
    cancels all of them, and a request that Otto withdraws while waiting never
    gets a card. See the
    [chat connector](docs/manual/chat-connector.md#permission-requests).
  - `/use <id>` now accepts only a session that `session/list` returns. A full
    32-character id that is not listed used to be loaded when the workspace had
    it. Otto lists the newest 20 sessions of the workspace, so an older session
    cannot be bound to a chat by id.
  - The connector keeps at most 1 MiB of reply text per turn. It used to hold
    the whole reply in memory. A longer reply is cut at 1 MiB and ends with
    "Reply truncated at 1 MiB."
  - The lines that `otto acp` writes to stderr are logged at debug level, not
    info, so they are not in the connector log by default. They can hold paths
    and prompt fragments. The last 20 lines are still logged at warn level when
    the agent exits during a turn.
  - A token that Telegram rejects while the connector runs (HTTP 401 or 404 from
    `getUpdates`, for example after the token is revoked) now ends `otto-connect`
    with status 1 and a message that names the condition. It used to retry every
    30 s without end and never exit.
  - Stopping the connector, or the connector stopping a chat's agent, could
    leave the commands and MCP servers that Otto had started running. The
    connector killed `otto acp` at once, before Otto's cleanup ran. It now
    closes the agent's input, gives Otto 5 s to stop them, and kills the agent
    only if it is still running. This replaces the earlier 10 s wait on
    shutdown.
  - `otto-connect` has a `--log-level` flag (`debug`, `info`, `warn` or
    `error`, default `info`). `--log-level debug` writes the `otto acp` stderr
    lines, which are logged at debug level. An unknown value exits with status 2
    and lists the valid values.
- ACP: queued prompts that `session/load` restores now run when the token
  budget withholds the wake turn. They used to wait indefinitely.
- ACP: `session/load` restores every saved queued prompt. Before, prompts
  beyond the 16th stayed in the journal and did not run.
- ACP: a failed wake turn is retried after 5 s, 30 s and 120 s, three times in
  all. It used to be retried every 5 s without limit.
- ACP: a `session/prompt` sent between two queued prompts waits until the queue
  ends and then runs. It used to fail with "a prompt is already running".
- ACP: a slash command (`/compact`, `/context`, `/model`, `/remember`,
  `/permissions`, `/auto`) sent in a second `session/prompt` while a turn runs
  was delivered to that turn as guidance, so the model received the command
  text. Local ACP now holds the command until the running turn and the prompts
  waiting before it end, then runs it, and `session/cancel` ends it while it
  waits. With `--attach`, the command waits until this connection's running prompt
  and its `/queue` follow-ups have ended (not for turns that other clients
  start on `otto serve`), and `session/cancel` ends it while it waits.
- ACP: `/queue` with an `input_id` that is already queued answers accepted when
  the queue is full. It used to answer "queue is full".
- ACP: when the save of a queued prompt has an unknown outcome, the prompt still
  runs in this process and `/queue` answers the same error. It used to run only
  after a restart, or not at all.
- After a restart that left an interrupted turn, the wake turn that resumes it
  now runs the follow-up prompts the interrupted task had scheduled, once each
  and in order. It used to fail with "a task is already active" before running
  them: in `otto serve` the recovery turn ended with an error status, and in
  ACP a wake failure was logged and the wake was retried.

- Breaking: the memory command protocol no longer has the operations
  `prepare`, `apply`, `operation_status` and `feedback`. Otto never sent them.
  A plugin description that declares one of them fails validation, and a
  description lists at most 6 capabilities. The capability fields
  `supports_reviewed_changes` and `tracks_completion` and the receipt field
  `operation_ref` are removed. A plugin that still sends them keeps working.
  The protocol version stays 1. See the
  [memory command protocol](docs/manual/memory-and-extensions.md#memory-command-protocol).
  Related changes:
  - The `memory_extension` parameter of `otto_app::run::run_process` is
    removed, together with `run_with_extensions` and the `MemoryExtension`
    type. A host can no longer embed a memory service. Memory comes only from
    `[memory] backend = "plugin:<package>"`.
  - The organization scope is removed. `/remember --scope organization` is a
    usage error (only `user` and `workspace` remain), the `memory_search`,
    `remember` and `forget` tools no longer accept `organization` as a scope
    value, and Otto no longer sends `organization_id` to a memory plugin. A
    plugin that returns `organization_id` in a memory reference keeps working,
    because Otto ignores it.
  - The capability effect `store_evidence` and the `mode` field of `observe`
    requests are removed. A description that declares `store_evidence` fails
    validation, and `observe` requests no longer carry `mode` (it was always
    `learn`).
  - `otto --help` no longer lists `otto eval memory-retraction`.

- `otto serve` now runs queued turns, wake turns and the restore of queued
  turns through one scheduler per session, shared with ACP. Visible changes:
  - `GET /v1/status` counts the queued turns restored after a restart and not
    yet run in `queued`. While such turns wait, the limit of 16 queued turns
    also counts them, so a new queued turn is refused with `409 queue_full`
    sooner.
  - A wake turn that fails is retried 5 s, 30 s and 120 s after the failure.
    Before, a failed wake turn was retried only when the next notification
    arrived or a user turn ended. After the third retry fails, the next
    notification or the end of a turn starts it again.
  - A sub-agent notification that arrives during a compaction is handled when
    the compaction ends. Before, it waited for the next turn to end.
  - Queued turns restored after a restart no longer keep waiting when the wake
    turn that precedes them fails before it starts. They run after that
    failure.
  - A wake turn gets `trigger` `recovery` only when it actually resumes an
    interrupted turn. When the interrupted turn has used its automatic resume,
    the wake turn has `trigger` `task`.
  - A wake check that finds the session occupied by a model switch or a fork is
    repeated after 1 s. Before, a notification that arrived during such an
    operation waited for the next trigger.

- `otto serve` and ACP: when saving a queued input leaves the journal in an
  unknown state, the input stays queued in memory and runs in this process.
  The request still fails with `503 input_commit_unknown` as before. Before,
  the input ran only after a restart, or never.

- `otto serve`: when `DELETE /v1/sessions/{id}` cannot clear the queued turns
  from the journal, it answers `503 queue_not_persisted` or
  `503 queue_commit_unknown` and changes nothing. The running turn is not
  cancelled, the queued turns stay queued and run in order, and the session
  stays open.

- The sandbox now withholds more environment variables that are likely to hold
  a secret. A sandboxed command no longer receives a variable whose name ends
  in `PASSWORD`, `PASSWD`, `PWD`, `_KEY` or `_DSN` (for example `PGPASSWORD`,
  `MYSQL_PWD`, `STRIPE_KEY`, `GPG_KEY` and `SENTRY_DSN`), or whose value is a
  URL with a password (`DATABASE_URL=postgres://user:secret@host/db`). `PWD`,
  `OLDPWD`, names ending in `_PUBLIC_KEY` and proxy variables are unchanged.
  A command that needs one of these variables fails until you add its exact
  name to `[sandbox] allow_env`; the restored value is still redacted from
  output.

- Extended the built-in sandbox read denylist. A sandboxed command can no
  longer read these paths below your home directory: `.otto/sessions` (Otto's
  session transcripts), `.config/helm`, `.config/op`, `.oci`, `.pgpass`,
  `.my.cnf`, `.vault-token`, `.yarnrc.yml`, `.gradle/gradle.properties`,
  `.composer/auth.json`, `.local/share/fish/fish_history`, `.python_history`,
  `.node_repl_history`, `.psql_history`, `.mysql_history`, and the
  `Library/Application Support` profiles of Brave (`BraveSoftware`),
  `Microsoft Edge` and `Arc`. A tool that reads one of these files (a Gradle
  build that reads `~/.gradle/gradle.properties`, for example) now gets a
  read denial. To allow one path, add it to `[sandbox] read_paths`, use
  `/sandbox allow <path>`, or approve the `sandbox_read_path` request. See
  [shell sandbox](docs/manual/shell-sandbox.md#a-sandboxed-command-reads-every-path-except-the-read-denylist).

- Removed Prometheus metrics from `otto serve`. `GET /metrics` no longer exists
  (it answers `404`, or `401` on a non-loopback listener without the token),
  and the `otto_*` and `process_*` metric families are no longer exported.
  Remove the `otto serve` scrape job from your Prometheus configuration. No
  configuration key or command-line flag changes, and `otto-connect` keeps its
  own `/metrics` endpoint. Related changes:
  - The usage store (`~/.otto/usage.db`), `GET /v1/usage`,
    `GET /v1/usage/daily` and `otto storage window-peaks` are unchanged.
  - Structured log lines and the diagnostic file records, including
    `automatic_memory_operation`, `turn_stalled` and `turn_budget_exceeded`,
    are unchanged.

- Removed the TypeSafe skill contract check. Otto no longer reads
  `TYPESAFE_API_KEY`, no longer sends `SKILL.md` to `api.typesafe.ai` on the
  first delegation to a skill, and no longer opens the check result store
  `~/.otto/skill-checks.db`. You can delete that file. Related changes:
  - The `[skills] typesafe_skill_check` setting is removed. A config file that
    sets it fails to load with an unknown-field error until you delete the
    key.
  - `/skill <name>` and the TUI skill detail view no longer show a
    `Contract check:` line.
  - `GET /v1/sessions/{id}/skill-manager/{name}` no longer returns the
    `contract_check` field.
  Skills with `input` and `output` frontmatter still register skill-derived
  agents.

- Removed the workflow engine. The `workflow_list`, `workflow_inspect`,
  `workflow_start` and `workflow_status` tools, `otto workflow`, the TUI
  workflow observer (`F7`) and the `/workflows` command, and the HTTP routes
  `/v1/workflows*`, `/v1/observer/workflows*` and
  `/v1/sessions/{id}/workflow-definitions` no longer exist. Otto no longer
  reads workflow definition files (`~/.otto/workflows/*.toml`,
  `.otto/workflows/*.toml`) or the workflow store (`~/.otto/workflows.db`, the
  `~/.otto/workflow-sessions` directory and `~/.otto/workflow-locks`). You can
  delete them. Related changes:
  - The `[agent] workflow_step_timeout` setting is removed. A config file that
    sets it fails to load with an unknown-field error until you delete the key.
  - `GET /v1/workspaces` entries no longer have a `workflows` field.
  - The `otto_workflow_runs` and `otto_workflow_steps` metrics and the
    `workflow_*` diagnostic log events are removed.
  - `otto serve` no longer validates a workspace's runtime configuration when
    it loads the workspace.
  Agent `write_policy` and `write_paths` frontmatter, the approval store and
  existing session files are unchanged.

- Removed external ACP sub-agents. The `agent` tool no longer accepts
  `acp:codex`, `acp:claude` or `acp:pi`, and returns the unknown-agent error
  for those names. Otto no longer starts `codex-acp`, `claude-agent-acp` or
  `pi-acp` processes. Otto's own sub-agents and the `agent_*` and `task_*`
  tools are unchanged, and so is `otto acp` (Otto as an ACP server).

- Claude Code `hooks.json` and the manifest `hooks` field of `claude` and
  `codex` plugin packages are no longer run or inspected by `otto plugin trust`.
  The package still loads its skills and MCP servers, and Otto reports one
  warning per package: `plugin <name>: Claude Code hooks are not supported and
  were ignored`. `otto plugin inspect` no longer reports `claude_hooks`.
- Plugin hooks and custom tools can no longer use Lua handlers. A package whose
  manifest sets `lua` fails to load with `Lua handlers are no longer supported`
  naming the hook or tool, and other packages still load. The `mlua` dependency
  and `docs/development/lua-plugin-security.md` are removed.

- Removed `otto eval memory-retraction`, the `otto-eval` crate and the `eval`
  build feature of `otto-app`. The embedded dataset
  `testdata/memory-eval/retraction/items.jsonl` is removed with them.

- Removed the `submit_verification` tool and the `<verification_policy>`
  section of the system prompt. No part of Otto read the accepted verdict, so
  models no longer see the tool and the prompt no longer describes it.

- Approval, sub-agent task and session data written by Otto 0.4.8 and earlier
  is no longer migrated. An `~/.otto/approvals.db` last opened by Otto 0.4.5 or
  earlier is rejected with "unsupported approval database version". An
  `~/.otto/tasks.db` last opened by Otto 0.4.8 or earlier is rejected with a
  startup warning, and sub-agent tasks are not recorded. Delete the file to
  start fresh. Sessions written before provider-call spans show no estimated
  provider spans in the trace, and a session recorded without a model selector
  no longer resumes on the provider of `default_model`.

- Local TUI input submitted during a running turn stays visible while steering
  admission is pending. Uncertain admission keeps a recoverable row; Esc can
  request a step interrupt behind the pending admission instead of cancelling
  the whole turn before its queued-guidance snapshot arrives.

- The default `[agent].shell_timeout` is now 180s (was 120s). A configured value
  still takes precedence.

- TUI `bash` cards show the command's exit status for successful commands too,
  as `run_process` cards already did.

- The TUI footer labels current context usage with its token count, window and
  percentage, separately from cumulative input/output and cache statistics.
  Usage moves to a second footer row when it cannot fit beside context;
  `/session` retains the detailed breakdown. Repeated input across model calls
  is not confused with context occupancy or the automatic compaction threshold.

- Added the `chatgpt/gpt-6.3-astra` model preset and context/output limits,
  retaining existing defaults and the conservative 272,000-token working
  window. Updated ChatGPT model discovery to Codex compatibility version
  0.177.1, invalidating earlier-version catalog caches. Account access is still
  required; this does not add native audio/video or persistent reasoning.

- Breaking: Otto no longer has a built-in memory store. Memory comes only from
  a plugin source (`[memory] backend = "plugin:<package>"`). With no backend
  configured there is no memory, and Otto does not migrate or read data of
  the removed store. Removed:
  - the `files`, `turso`, `sqlite` and `remote` backends, `auto_learn_project`
    and the `<project_memory>` prompt block. `[memory]` now accepts only
    `enabled`, `backend`, `required`, `require_encryption`, `recall_tokens`,
    `max_results` and `workspace_ids`. A config file that sets another key
    fails to load, and a `backend` other than empty or `plugin:<package>` is a
    configuration error;
  - the `otto memory` subcommand, the `/memory` commands (also as an ACP
    available command) and the `/memory workspace` inspector;
  - the `/v1/sessions/{id}/memory/*` HTTP routes (with their `memory_conflict`,
    `memory_unsupported` and `memory_unavailable` errors), the
    `_otto/memory/pending` and `_otto/memory/review` ACP methods and the
    `memoryReview` capability;
  - the memory review queue, memory proposals and advice, and the TUI memory
    review panels;
  - the chat connector `/memory` command, its accept and reject actions and
    its memory candidate cards. `/remember` reaches Otto as an ordinary slash
    command;
  - the `otto eval` targets `project-conventions` and layer 2 of
    `memory-retraction` (the `--layer` flag).

  `/remember` and the `memory_search`, `remember` and `forget` tools forward to
  the configured plugin. The `remember` tool input no longer carries
  `applicability`, `condition_changed`, `evidence`, `topic` or standing fields.
  Retraction notices, compaction summary invalidation, recall rendering and
  the layer 3 evaluation stay. Session entries written only by the removed
  features, such as memory candidate approvals, are no longer interpreted. See
  [the decision record](docs/specs/2026-12-12-remove-builtin-memory-store.md).

- The memory command protocol of plugin memory sources gains an optional
  read-only `lifecycle` operation. Otto asks it once per step for the state of
  recalled records (`active`, `needs_review`, `superseded`, `retracted`,
  `expired`, `forgotten`, `unknown`) to show retraction notices. A plugin that
  does not declare `lifecycle` yields no retraction notices. Otto no longer
  reads the `otto.state` and `otto.superseded_by` metadata keys of `inspect`
  results for this, and the manual no longer lists the unused `reflect`
  operation.

- Claude requests read the prompt cache again across tool-loop steps while a
  goal is set. The per-request goal snapshot previously held the last cache
  breakpoint, so each step re-wrote the conversation at the cache-write price.
  Claude also retries HTTP 529 `overloaded_error` like 429 and 503, and model
  listing follows `/v1/models` pagination instead of stopping at the first 20
  models.

- Opening a new database file from several threads or processes at once no
  longer fails with "writer busy". The switch to WAL mode now retries
  SQLITE_BUSY for up to 5 seconds, which the SQLite busy timeout does not cover.

- During a turn, Enter in the local TUI now sends guidance to the current
  turn, matching `--attach`. Use `/queue <message>` in either TUI for a
  separate turn.

- `bash` returns redacted stdout and stderr directly, at most 4 KiB per
  stream, and the session transcript keeps the same text. A longer stream keeps
  its beginning and end and reports the omitted byte count. Temporary command
  logs under `.otto/tool-output/` and the `return_stdout` argument are removed,
  so reading command output no longer takes separate `read` steps. Command
  output stored by earlier versions is sent to the model as stored.

- Native sub-agent attempts stop after 64 admitted tool calls if the model
  requests more. Sub-agent deadlines default to five minutes.

- TUI cards for stored `run_process` calls preview commands while running and retain the preview
  alongside the exit status when finished. Press Ctrl+O to inspect literal arguments.

- The idle local TUI batches consecutive text submissions into one prompt
  after one second of quiet. Esc brings pending text back for editing.

- Otto's built-in prompt directs plan confirmations and ordinary choices to
  the conversation instead of opening approval dialogs. Sandbox permission
  requests and mandatory runtime reviews keep their existing approval flows.

- The model-facing `run_process` tool is replaced by `bash` again. `bash`
  runs a command string with the configured shell and accepts an optional
  `timeout_seconds` (1 to 3600) for a slow check. The sandbox, approval and
  `[sandbox] excluded_commands` policies are those of `bash` before
  `run_process`, and ordinary commands run without per-call approval.
  Existing transcripts are not rewritten.

- Provider diagnostics report tool-result text bytes and repeated result counts
  by tool, without logging the results themselves.

- Shorter instructions and tool definitions reduce the fixed context Otto sends.
  Plan and follow-up guidance now lives in the corresponding tool definitions.

- Removed the model-facing `session_recall` and `otto_help` tools. Existing
  session history, context compaction, and the user-facing `/help` command
  are unchanged.

- The built-in `ls`, `find`, and `grep` tools were removed. Use shell `ls`
  and `find` through `bash` to browse directories and find files. Use installed
  `rg` (ripgrep) to respect ignore rules or search file contents. Bash sandbox
  and approval rules still apply.

- The encrypted `/resume` picker displays session names or opening prompt
  previews decrypted in memory. Unreadable sessions still show their IDs.

- Set `OTTO_TRANSCRIPT_KEY` to encrypt new local TUI, REPL and `--prompt`
  transcripts as `.jsonl.ottoenc`. Reopen one with the same passphrase and
  `--resume <path>` or `--continue`; a missing or wrong passphrase never falls
  back to plaintext. In the TUI, `/resume` switches to another encrypted
  transcript with the same passphrase, which Otto keeps in memory until exit,
  and mouse selection copies the decrypted text to the clipboard as
  plaintext. Only transcripts are encrypted: tools, MCP, plugins, sub-agents,
  memory, approvals, scheduled tasks, `/new`, archive, delete and the other
  slash commands work as without a passphrase, and session sidecar files stay
  plaintext. Sub-agent transcripts are written encrypted beside the session
  transcript, with a key derived from the session's key, `/fork` writes a new
  encrypted transcript, and workflows started from the session write
  encrypted step transcripts. An encrypted transcript has the plaintext size
  limits: 256 MiB per file and 16 MiB per entry. An encrypted transcript left
  mid-turn or with unanswered tool calls reopens as a plaintext one does, and
  an incomplete last record is removed on reopen, its encrypted bytes kept in
  `<id>.jsonl.ottoenc.torn`. A sub-agent interrupted with the session is
  marked interrupted and can be resumed, as in plaintext mode. Existing
  plaintext sessions are unchanged.

- Development: the Cargo packages `otto-app` and `otto-runtime` are renamed to
  `otto-cli` and `otto-application`. Every crate directory is `crates/<name>`
  with the `otto-` prefix removed, for example `crates/cli`. Use
  `cargo build -p otto-cli` and `cargo test -p otto-cli`.
  The executable is still `otto`, and the command-line flags, configuration,
  session format, `otto serve` wire format and Cargo feature names are
  unchanged. See the [architecture guide](docs/development/architecture.md).

- The TUI no longer shows `#` before headings in assistant replies. Bold text
  marked with `**` next to Chinese or Japanese punctuation, for example
  `**结论：**正文`, now renders bold instead of showing the asterisks.

## Weekly archive

- [2026-11-30](docs/changelog/2026-11-30.md)
- [2026-11-23](docs/changelog/2026-11-23.md)
- [2026-11-16](docs/changelog/2026-11-16.md)
- [2026-11-09](docs/changelog/2026-11-09.md)
- [2026-11-02](docs/changelog/2026-11-02.md)

## 0.5.0 - 2026-11-07

[Release notes](docs/changelog/releases.md#050---2026-11-07)

## 0.4.8 - 2026-10-08

[Release notes](docs/changelog/releases.md#048---2026-10-08)

## 0.4.5 - 2026-10-07

[Release notes](docs/changelog/releases.md#045---2026-10-07)

## 0.4.4 - 2026-10-07

[Release notes](docs/changelog/releases.md#044---2026-10-07)

## Earlier compatibility

[Release notes](docs/changelog/releases.md#earlier-compatibility)
