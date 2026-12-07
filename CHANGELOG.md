# Changelog

Notable resulting changes, newest first. This is a curated summary, not a
commit ledger; Git and release tags retain the full history. See the
[user manual](docs/user-manual.md) for current behavior and the
[changelog rules](docs/development/workflow.md#changelog) for maintenance.

## Unreleased

- `session_recall` accepts an empty `refs` list when searching; reading still
  requires at least one reference.

- The TUI shows a temporary notice when a prompt is already active. Repeated attempts no longer add busy messages to the workspace.

- Local session history, including archives, expires after seven days of family
  inactivity. Stop and upgrade all instances sharing a session directory before
  restarting; older versions must not access it afterward.

- Agents can search earlier messages on the current conversation branch with
  `session_recall` and read matching records to check details after compaction.

- Agents that exchange messages through Rex panes now mark them with an
  `[agent-message …]` header that names the sender, its pane, a message `id`
  and, in a reply, `in-reply-to`. The new bundled `agent-message` skill writes
  the header, and the system prompt reads such input as the other agent's
  message, not as the user's instruction. The `rex` skill is unchanged. The
  header is an unverified convention; see
  [Messages between agents in Rex panes](docs/manual/interactive-use.md#messages-between-agents-in-rex-panes).
  
- Automatic memory recall now sends the project's `MEMORY.md` to the model: all
  active workspace records, one line each, grouped by topic and ordered by
  creation time, byte-identical to the file when the recall token budget is not
  exceeded. `max_results` now limits only user-scope records; `recall_tokens`
  cuts the project text at a record boundary and a notice states how many
  records were not sent. `MEMORY.md` no longer contains source or record links.

- Local diagnostics and Prometheus metrics distinguish automatic memory recall
  latency from rendering and per-provider-step lifecycle checks. No record
  identifiers or content are included in these measurements.

- `otto memory recall-trial` compares configured and all-fit memory budgets
  locally, reporting anonymous counts and estimated memory-message tokens.

- The local chat now shows which memories automatic recall returned before the
  assistant replies. No command is needed; standing preferences are shown
  separately from the other records returned for the turn.

- In the local terminal, `/memory workspace` compares this project's memory with
  the last request sent in the current session. It distinguishes a returned
  record from a revision whose inclusion can actually be verified.

- ChatGPT model discovery now requests the newer Codex catalog. On first discovery
  after upgrading, Otto refreshes the previous version's cache automatically.

- Workflow guidance now uses concise selection rules instead of six always-loaded
  examples. It recommends delegation only when available and keeps status checks,
  human gate handoffs and no-session notification limits explicit.

- `/context` breaks down the estimated cost of the system prompt and highlights
  the largest tool definitions without adding those costs to the total twice.

- Open the read-only Session Inspector with `F5` to compare request context
  with the conversation timeline without leaving the current draft.

- In the terminal UI, draft and sent prompts use the terminal’s default background.
  Click the tool detail hint to expand or collapse output, just as with `Ctrl+O`;
  dragging still selects text.

- The terminal UI start screen shows a colored half-block `otto` wordmark with
  the version, the workspace and a help hint beside it (the hint column is
  omitted below 57 columns); the line REPL prints the same wordmark without
  color.
- The terminal UI footer shows the project and model as colored labels and
  context use as an 8-cell bar (green below 70%, yellow from 70%, red from 90%);
  approval mode `YOLO`/`NEVER` and an off or unavailable sandbox are red.
- Bash no longer treats a shell lookup such as `command -v gh` as an external
  write. A subsequent command that actually creates a PR still requires review.

- Developers can test an encrypted session journal with the opt-in
  `otto-session` Cargo feature `draft-encrypted-sessions`, and check macOS
  Keychain authorization with the [signed-app acceptance procedure](docs/development/macos-keychain-acceptance.md).
  Neither enables encrypted chat or changes how existing sessions are stored.
- In the terminal UI, the default transcript view shows the content of each
  tool call: `⏺ edit(path)` with `Added N lines, removed M lines` and the diff
  with line numbers (at most 12 rows), `⏺ bash(command)` with up to 4 output
  lines (a call loaded from session history shows
  `stdout N bytes · stderr M bytes`, since history keeps only the byte counts),
  `Read N lines` for `read`, and up to 4 output lines for other tools;
  longer results end with `… +K lines (Ctrl+O)`. Consecutive successful tool
  calls are no longer folded into `N tools completed · Ctrl+O to expand`;
  every call is its own block with a blank row between blocks. The `Ctrl+O`
  view is unchanged. See
  [Interactive use](docs/manual/interactive-use.md).
- In the local terminal UI, an input queued while a turn runs is shown above
  the composer, one row per input (`[ID] <first line>`, at most 4 rows, then
  `+K more`), and no longer scrolls with the transcript. It is appended to the
  transcript when the turn that takes it starts, directly before the reply.
  Between taking and delivery the row reads `sending`; a turn that ends
  without delivery evidence leaves an `uncertain` row until `/recover <ID>` or
  a later delivery. The `[Queued next input]` transcript row and the
  `N queued (next: ...)` banner are removed; see
  [Local input IDs and recovery](docs/manual/interactive-use.md#local-input-ids-and-recovery).
- The terminal input area now sits between two horizontal rules, with a blank
  row separating it from the status bar.
- `GET` and `HEAD /v1/streams/sessions/{id}/turns/{turn_id}` read the events
  of one turn as a stream with the same request forms as the session event
  stream. The stream is closed when the turn's events are complete:
  `Stream-Closed: true` on catch-up and long-poll responses and
  `streamClosed` in the last SSE `control` event, so a Durable Streams client
  reads a turn to its end without interpreting `turn_end`; see
  [Turn event stream](docs/manual/http-api.md#turn-event-stream).
- `GET` and `HEAD /v1/streams/sessions/{id}` read the events of all turns of
  a session as one stream, from an offset: catch-up (a JSON array per
  request), long-poll (waits up to 30 s) and SSE (closed by the server after
  60 s). A client that keeps the offset of its last response receives every
  event once across a lost connection, a session eviction and a server
  restart. The routes implement the read operations of the Durable Streams
  protocol; see
  [Session event stream](docs/manual/http-api.md#session-event-stream).
- `otto serve` stores the events of each turn in `<session-id>.events/` beside
  the session file. `GET /v1/sessions/{id}/turns/{turn_id}/events` now answers
  for earlier turns and after a session eviction, a server restart or a
  takeover by another host, not only for the most recent turn in memory. An
  event reaches readers after it was written and `fsync`ed; a turn the
  previous process did not finish ends with `turn_end` status `interrupted`.
  New settings `[server].event_sync_interval` (default `"50ms"`) and
  `[server].event_retention` (default `"168h"`), a log event
  `event_log_failed` and a counter `otto_event_log_failures_total`; see
  [Turn event log](docs/manual/http-api.md#turn-event-log). Memory held for a
  running turn's events no longer grows with the length of the turn.
  `otto acp --attach` answers the prompt of an `interrupted` turn with a
  JSON-RPC error, and the attached terminal UI reports the turn as failed.

- The TUI and `otto --attach` report the number of queued or running sub-agent
  tasks to the terminal as a child status record (`id=subagents`), so the
  terminal can show that sub-agents still run after the root record reached
  `done` or `idle`.
  The record is cleared when the count reaches 0, on suspend and on exit.

- The terminal shows where input goes during a running turn and what Esc will
  do, including when an approval would remain pending.

- The TUI folds runs of successful tool calls into a single summary while keeping
  failures visible. Press `Ctrl+O` to inspect the individual calls.

- The terminal distinguishes session-ledger token totals from the transcript
  fallback and breaks recorded calls down by main, child and other consumers.
  Missing OpenAI-style cached counters no longer count as confirmed zeroes.
  ChatGPT diagnostics identify adjacent request prefix changes without logging
  request content.

- The TUI transcript keeps tool calls concise by default and exposes recorded
  arguments/output in details; approval notices distinguish pending requests from
  resolved outcomes. The composer divider stays quiet without queue/status hints,
  and the responsive footer preserves warnings and project/model identity ahead
  of lower-priority details as terminal space shrinks.

- With the built-in files backend, Otto can save a project convention from
  an ordinary user turn and recall it in a new session in the same workspace.
  Save receipts show the record and the project's generated Markdown index.

- Durable mailboxes now expose entries only after a successful or explicitly
  uncertain commit, retain entries when acknowledgement persistence fails,
  fsync sidecar deletion, validate and bound restored queues, assign stable IDs
  to legacy entries, unregister dropped wake listeners, and fence child-mailbox
  migration against concurrent sends. HTTP input admission distinguishes
  definite `input_not_persisted` failures from `input_commit_unknown`.

- The terminal now has one primary-screen state and one FIFO action queue.
  Local TUI slash actions entered during an active turn are retained and run
  after orderly cancellation instead of being dropped.

- `otto eval memory-retraction` now gives each output directory a versioned run
  manifest and single-writer lease. Compatible reruns reuse completed rows and
  atomically rebuild deterministic artifacts; changed models, settings,
  datasets, prompts or legacy output directories are rejected instead of being
  silently mixed into a misleading report. Reports include the full build
  identity, dataset hashes, compaction settings and per-invocation usage.

- `otto workflow` rejects unrelated session flags and cancels an awaited run
  on Ctrl-C. Noninteractive services ignore interactive UI preferences, and
  `--prompt @file` reads at most one byte past its 1 MiB limit.
- Setup prompts are visible before input. `otto sandbox setup` now explains
  Seatbelt's denylist and previews command exclusions before saving.
- `otto serve` retires secondary workspaces' private sandbox directories and
  no longer blocks unrelated registry queries while composing a workspace.

- Context compaction now budgets the fixed system-prompt and tool overhead,
  preserves request-local full tool results in automatic checkpoints, and
  refuses provider-hook expansions that exceed a known hard input limit before
  sending the request.

- `/sandbox` explains Bash's live filesystem and network boundary and lists
  active command exclusions. Bash approval titles distinguish one command
  inside or outside Seatbelt from a saved read grant. A replacement sandbox
  that is already active reports old-runtime cleanup failure as a warning,
  not a rejected change.

- Contributor documentation now includes a 10-minute quickstart for routing a
  change, tracing its contracts and selecting focused verification.

- The terminal input now uses a dim divider and `❯` instead of a titled box,
  freeing one row while keeping queued-input hints and drag-to-copy.

- Otto's default guidance skips restatements and routine tool-call updates for
  simple tasks, and allows targeted source checks of delegated findings without
  repeating the child's investigation.

- Session archive and permanent delete report writer conflicts independently of
  diagnostic wording. Scheduled sessions now log close failures without changing
  the outcome of an already completed prompt.

- The local TUI adds `/memory-trend` for a bounded 128-sample per-turn numeric
  trend (process RSS bytes, cached TUI history entry count, available outstanding
  sub-agent count) and `/memory-trend json` for private versioned JSON export,
  without a listener or conversation text.

- The server OpenAPI document describes configuration change preview requests
  and successful responses as structured schemas.

- An idle local Otto session no longer prevents another local session from
  starting a workflow in the same workspace. Active runs and pending human
  approvals remain protected by a single owner.
  
- The local TUI now shows each submitted body in the transcript as soon as its
  local save succeeds, with status available by stable input ID and an inline
  withdraw affordance only while withdrawal is possible. No slash command is
  needed to see a submission. Enter submits directly while idle and queues the
  next turn while busy. Ctrl+Enter requests interruption and prioritizes the
  next prompt when the terminal supports modified keys; otherwise it has no
  effect. The next prompt is not a rollback of work already done. Ctrl+U
  withdraws the queued next input and keeps the draft; with nothing queued it
  clears the draft.

- The terminal UI shows a workflow activity hint on the main page. Press `F7`
  to follow a run's dependency graph and step status, or choose a past run,
  without interrupting the conversation. Attached terminals observe the
  workspace on the server. The page colors steps by status, shows each step's
  duration and attempt count, selects the first failed step when a run opens,
  and at 120 columns or more keeps the selected step's details, including its
  full error, beside the graph, together with the recent assistant text and
  tool calls of its current attempt, its attempts, approval request, prompt,
  result and events. `i` shows the run's model, times and input, and
  `t` the run's events.

- `GET /v1/observer/workflows`, `GET /v1/observer/workflows/{run}`,
  `.../{run}/steps/{step}`, `.../{run}/steps/{step}/transcript` and
  `.../{run}/events` let other programs poll a workspace's workflow runs, step
  graphs, step attempts, approval requests, prompt and result excerpts, the
  assistant text and tool calls of an attempt, and run events. They read the workflow database without taking the
  workflow lock, so they answer while another Otto process runs the workflows.

- In the terminal UI, `/workflows` lists the current workspace's workflow
  definitions by name and description without starting a run, calling the
  model, or acquiring the workflow runtime lock.

- The terminal UI clears model and reasoning update banners after five seconds,
  even when no further input arrives.

- Workflow discovery explains when a referenced Agent cannot be resolved and
  project Agent directories were not searched because executable trust is
  missing. The trust requirement is unchanged.

- In the terminal UI, dragging a text selection to the top or bottom of the
  transcript now scrolls and extends the selection, so releasing the mouse can
  copy text across several screens.

- Workflow and agent definitions are read when they are used: each start,
  `workflow_list`, `workflow_inspect` and `otto workflow run` reads the current
  `.otto/workflows/*.toml` and `AGENT.md` files, so a new or edited definition
  needs no restart of the owning process. A started run keeps its stored
  snapshot. A conversational `workflow_start` stores the definition its
  approval showed and is refused when the files changed after the approval.
  Discovery warnings are written to the process log at each start. A TUI, REPL
  or ACP session that was built while another process held the workspace's
  workflow lock now takes the lock at its next workflow tool call; before, the
  lock error remained until the session was started or resumed again.

- Workflow runs have a new status, `canceling`. Rejecting a gate or canceling
  a run while attempts still run records the decision, cancels the other
  steps, and keeps the run `canceling` until the attempts have stopped; each
  is recorded `canceled` and the run becomes `canceled`, also after a crash.
  Before, the run was recorded `canceled` while sibling attempts still ran.
  The value appears in run JSON, `WorkflowRun.status` of the HTTP API and the
  `otto_workflow_runs{status}` metric; `otto workflow reject` prints the run
  once it is `canceled`. A `~/.otto/workflows.db` created before this change
  cannot store the value: its workflow tables are recreated at the first open,
  which removes the stored runs, and one warning line is printed.

- Workflow gates follow their steps. When a step failure, a cancel or the
  rejection of another gate cancels a waiting gate, its approval request is
  canceled in the same transaction and the approval surfaces stop showing it;
  at startup, approvals of gates that are no longer pending are superseded.
  Before, the gate of a failed run stayed pending: rejecting it recorded the
  `failed` run as `canceled`, which `--retry` then refused, and approving it
  recorded a success that a fork copied, so the gate's dependents ran in the
  fork. Answering such a request is now a conflict that changes nothing.
  `otto workflow approve|reject` and `POST /v1/workflows/requests/{id}/...`
  return an error when the approval was decided but the gate did not record
  it, instead of reporting success. A fork of a fork now references the
  original run's attempts. See [workflows](docs/manual/automation.md).

- The model tools `approval_revoke` and `request_approval` with a
  `subject_ref` refuse workspace approvals, such as workflow gates, and
  requests of another session. Before, the model could withdraw a workflow
  gate, and the approval service applied the withdrawal as a rejection that
  canceled the run. The CLI, HTTP, TUI and chat approval surfaces still decide
  gates.

- A workflow driver that stops on an error writes `workflow_driver_error`
  with the run status that followed, instead of `workflow_run_paused` for a
  run that may be `waiting` or final.

- Security fix: an agent's `write_policy` now limits Bash, and `owned_paths`
  matches the resolved path. Before, a `read_only`, `propose_only` or
  `owned_paths` agent could write any workspace file through Bash, and
  `docs/../src/lib.rs` passed `docs/**`. Bash of a `read_only` or
  `propose_only` agent now writes only its private directories, and of an
  `owned_paths` agent only the matching paths; without the Seatbelt sandbox
  such a Bash call fails. `write` and `edit` paths are resolved before
  matching, `*` matches within one path segment, and invalid `write_paths`
  patterns are rejected when the definition loads. Workflow validation now
  checks handoff steps and counts `bash` as a write tool. See
  [automation](docs/manual/automation.md#write-policies-limit-edit-write-and-bash).

- `otto serve` now uses a workflow controller that is composed after a
  workspace loaded, for example when another process held the workspace's
  workflow lock at load and released it later. Before, the workflow routes
  returned `501`, `GET /v1/workspaces` reported `workflows: false`,
  `DELETE /v1/workspaces` ignored the workspace's active runs and shutdown did
  not close that controller. The server composes the controller on the next
  workflow request or session start in the workspace, and `/metrics` counts
  runs of every loaded workspace. See
  [servers](docs/manual/servers-and-connectors.md#agent-server).

- `otto workflow --help` and `otto workflow help` print the workflow commands
  and exit with status 0; before, they exited with status 2. `otto workflow`
  accepts the global flags (`--cwd`, `--config`, `--model`) before the command,
  so `resume` and `fork` can use the `--model` of the run. See
  [automation](docs/manual/automation.md).

- `GET /v1/workflows` list items no longer carry the run `input` or the step
  `prompt`, `result` and `error`; `GET /v1/workflows/{id}` returns them. A
  page of 200 runs was not bounded by size before. See
  [servers](docs/manual/servers-and-connectors.md).

- Workflow runs no longer stay `running` without an owner after a crash, a
  graceful close or a step timeout. A run with an interrupted step, or with a
  ready step that no attempt claimed, is now `paused` and stays `paused` across
  restarts, so `otto workflow resume --retry` works. A step timeout no longer
  starts steps queued for `[agents].max_parallel`. `otto workflow resume`
  without `--retry` now starts the ready steps of a paused run that has no
  failed or interrupted step, and is rejected for a failed run. Approving a
  gate of a paused run keeps the run paused instead of recording it as
  `canceled`. See [workflows](docs/manual/automation.md).

- Starting or forking a workflow run is rejected before the run is stored when
  any step's prompt plus the run input exceeds 64 KiB. Before, the run was
  stored and paused at that step, and every retry failed the same way. See
  [automation](docs/manual/automation.md).

- `otto workflow run`, `resume`, `fork` and `approve` wait until the run
  settles even when its driver relaunches; before, they could exit while the
  run was still being driven. Two concurrent cancels of one workflow run, or a
  cancel during shutdown, now all return instead of one waiting forever.

- An `after_tool` hook `content` replacement of a Bash result that returned a
  summary, or of a Read result that returned a Bash log excerpt, now reaches
  the model and the session transcript, as for other tools. Before, the model
  kept the Bash summary or saw the replacement for one step only, and the
  transcript kept the summary or the omitted-excerpt placeholder. See
  [extensions](docs/manual/memory-and-extensions.md).

- `/context` can show the last request sent to the provider, with the memory
  message at its position, list items in request order with the estimated
  tokens after each, and search item labels and text. `GET
  /v1/sessions/{id}/context` returns `last_sent` and an item `position`; see
  [interactive use](docs/manual/interactive-use.md).

- `/context` lists the session messages whose text is not in the next request,
  with the reason: replaced by the compaction summary, user message cut or
  dropped in the summary's `<user-messages>` block, or changed by the request
  projection. A search also matches them. `GET /v1/sessions/{id}/context`
  returns them as `not_in_request`, and ACP `/context` adds a count line. The
  comparison is with the next request, not the last sent one; see
  [interactive use](docs/manual/interactive-use.md).

- Source and Docker builds now use the pinned Rust 1.100.1 toolchain.

- Parent sessions can keep an explicit goal with observable acceptance criteria.
  Otto retains the current goal through context compaction and checks its
  disposition before ending execution. Child agents report assignments; the
  parent owns acceptance and retry decisions.

### Changed defaults

- Bash sends the model execution status, stream sizes and temporary log paths.
  Use `read` for selected lines, or request complete filtered stdout up to 1 KiB
  with `return_stdout: true`. Both are available on the next ordinary model step.
  Resuming a conversation summarizes old Bash previews in model context
  and keeps them in the transcript. The agent prompt also directs related
  lookups toward a single local pipeline or script when they answer one question.

- Every turn now has a hard budget of 4,200,000 tokens, 54 model calls and 40
  minutes of active time (`[agent.budget].max_tokens`, `max_steps` and
  `max_duration`); the defaults are twice the 99th percentile of 150 local turns.
  Interactive turns had no default deadline before; `max_duration` is a new
  default limit that counts active time, not wall-clock time. The tokens and the
  active time are shared by a root turn (new user, schedule or chat input) and by
  everything it starts: sub-agents, workflow steps, wake and follow-up turns.
  Active time is the time during which a holder of the budget runs and at least
  one running holder is not waiting for your approval; idle time, such as the
  hours before a timer fires, and time spent waiting for an approval do not
  count. The model-call limit counts one turn of the controller, across the
  continuation after a Bash approval, so an approval no longer resets the budget;
  each sub-agent, workflow step, wake turn and follow-up turn counts its own
  calls. A turn that reaches a limit ends with a `budget exceeded:` error that
  names the key, and the session continues with the next prompt. A sub-agent
  stops at its own next check when a shared limit is reached; a workflow step
  that stops this way fails its run and is not retried. A wake turn is not
  started once the shared tokens or active time are used up: every frontend
  shows one notice per root turn that the notifications are held, they are
  delivered with your next input, and `otto --prompt` exits with an error
  instead. A turn that used to run longer now stops; raise a limit, or set it to
  `0` (`"0"` for `max_duration`) to disable it. Budgets are not persisted;
  recovered work starts with a new budget. Stops are logged as
  `turn_budget_exceeded` (with `budget_id`; `limit` is `tokens`, `steps` or
  `duration`), skipped wake turns as `turn_budget_wake_skipped`, and `otto serve`
  counts stops in `otto_turn_stops_total` (`reason="budget_duration"` for the
  active time) and shows the held-notification notice as an entry of
  `GET /v1/sessions/{id}/wake-replies`. See [Turn budget](docs/manual/limits.md#turn-budget).

### Breaking changes

- A config file that contains `[agent].max_turns` or a `[web]` table (including
  `[web].allow_hosts`) now fails to load with an unknown-field error that names
  the key. Delete those lines; neither key had any effect. The new
  [Limits and deadlines](docs/manual/limits.md) page lists every deadline and
  limit with its default and effect.

### Added

- A bundled `rex` skill lets the model control the Rex terminal that Otto runs
  in (tabs, panes, commands in other panes, their output). It reads the guide
  from the installed `rex` CLI and requests escalation for commands that reach
  the Rex server, because the Bash sandbox blocks Unix sockets. Run
  `make install` to install it. See
  [Rex pane control](docs/manual/interactive-use.md#rex-pane-control).

- The local macOS TUI accepts clipboard screenshots and explicitly selected
  PNG/JPEG attachments in prompts to image-capable models. Unsaved drafts
  show removable attachment labels without uploading the images.
- ChatGPT, Claude and DeepSeek ship with model presets in `otto setup` and
  `/model`. Existing defaults and custom settings are preserved; the official
  DeepSeek integration uses the OpenAI-compatible API with thinking disabled.

- Plugin and standalone hooks can run on two new events around each model
  request of the agent loop. `before_provider_call` receives the request and
  can deny it, append context, replace the system prompt or replace the text
  of user text blocks and tool results; the changes apply to that request only, pass the existing
  secret check and are recorded as `otto.hook.provider_request`.
  `after_provider_call` receives the outcome and usage and can only show a
  notice. See [provider call events](docs/manual/extensions.md#provider-call-events).

- The local and attached TUIs can show `Otto` as a temporary Rex terminal
  title, restoring the previous title on exit or suspend without renaming the tab.

- `otto-core` can be used as a git dependency by other Rust projects: its
  dependencies use version ranges instead of exact pins, and the crate has
  package metadata, a README and an offline `scripted_agent` example. It is
  still not published to crates.io and has no API stability guarantee; see
  [its README](crates/otto-core/README.md).

- Local and attached TUIs report fixed, privacy-preserving program status using
  OSC 7501, enabling Rex to display work, permission waits and turn outcomes.
  Enabled by default for interactive terminals, without a Rex dependency or
  new approval channel; restart the rebuilt terminal client after upgrading.

- The local TUI and REPL report `otto --resume <session file>` and the
  workspace directory to a terminal that supports the Program Resume Protocol
  (OSC 7577), so Rex can start the session again after the terminal server
  restarts. The report is sent when a session file exists or changes and after
  a suspend, and is withdrawn when you exit with `/exit` or the TUI exit
  keys. Otto removes `OSC7577_TOKEN` from the environment of every program it
  starts. Rex resumes the command only when a `resume.trust` rule in the user's
  Rex `init.lua` names it. See
  [Rex session resume](docs/manual/interactive-use.md#rex-session-resume).

- Built-in context limits recognize OpenAI `gpt-6.2-sol` and `gpt-6.2-astra`
  (1,050,000 context, 922,000 hard input, 128,000 output tokens), retaining
  the conservative 272,000-token working window. The provider guide shows
  how to add them to the model picker and explains the Responses requirement
  for tool calling; existing defaults and account access are unchanged.

- Default system-prompt guidance keeps credential values out of chat and model
  context: prefer runtime credential reads, code-based sanity checks and
  sanitized diagnostics; guide local authentication setup instead of requesting
  secrets, and avoid credential-bearing output or debug logs. This is model
  guidance, not a guarantee of compliance or complete redaction.

- Built-in memory evidence binds exact same-scope revisions or reported immutable
  observation events, with provenance and applicability. Changed/retired evidence
  marks dependent conclusions `needs_review` transitively; recovery requires
  explicit rebinding, not upstream restoration. Model writes retain shared
  approval; `/memory show`, `/memory bind` and `/memory condition-changed` provide
  human inspection and recovery. Human keyed updates retain omitted evidence
  and review markers; inactive retirement retains forgotten-source anchors, with
  retirement validation before replacement publication. Arbitrary observations
  are not monitored.

- `otto acp --attach` serves memory review (`_otto/memory/pending` and
  `_otto/memory/review`) for the sessions it opened, through serve's session
  memory routes. A chat connector attached to `otto serve` shows memory review
  cards and accepts `/memory accept|reject`.

### Changed

- In a Herdr TUI pane, Otto reports the model identifier and the approval mode
  as sidebar tokens through `pane.report_metadata` and labels the `blocked`
  state `needs approval`. The tokens are re-sent after a model switch or an
  approval mode change; they contain no prompt, tool argument or path.

- The no-progress guard now stops a turn when a cycle of 2 to 8 read-only calls
  repeats with unchanged results, whether the results succeed or fail; before,
  only cycles of 2 to 4 calls that contained a failed result were stopped. The
  error text is unchanged (`no progress: a tool-call cycle repeated <n> times
  without progress`), and `[agent].no_progress_repeats` governs it. Each stop
  writes a `turn_stalled` record (`session_id`, `task_id`, `kind`, `tool`,
  `count`) to the diagnostic log, and `otto serve` counts it in
  `otto_turn_stops_total{reason}`. See
  [Limits and deadlines](docs/manual/limits.md#stopping-a-turn-that-makes-no-progress).
- `otto eval` is no longer in the default `otto` binary. The command moved to
  the `otto-eval` crate and is linked only with the `eval` feature of
  `otto-cli`: build it with `cargo build -p otto-cli --features eval`, or run
  `cargo run -p otto-cli --features eval -- eval memory-retraction --dry-run`.
  A default build prints
  `otto: the eval command is not compiled into this binary; build with: cargo build -p otto-cli --features eval`
  and exits with code 2. See
  [Memory retraction evaluation](docs/development/testing.md#memory-retraction-evaluation).
- Opening a lease-managed session that will wait 7/6 of `lease_seconds` for a
  holder that stopped without releasing the lease now writes
  `waiting up to <N> s for the session lease held by host <host> pid <pid>`
  first: to standard error at startup, and to the process log of `otto acp`
  and `otto serve` for a session opened later. A session opened later in the
  TUI or REPL still waits without a notice. See
  [Continuing a session on another host](docs/manual/sessions.md#continuing-a-session-on-another-host).
- Session failover is on by default: `[failover] enabled` now defaults to
  `true`, so each session gets a `<session-id>.lease/` directory on its next
  write or open. `[failover] enabled = false` keeps sessions without a lease
  directory as they are. With a lease, `SIGTERM` to the REPL, the TUI or
  `--prompt` runs the session migration instead of ending the process at
  once. See
  [Continuing a session on another host](docs/manual/sessions.md#continuing-a-session-on-another-host).
- A process that has exited but has not been waited for by its parent (a
  zombie) counts as not running in process liveness checks: the same-host
  lease takeover, approval claim recovery, delivery receipt recovery. Before,
  its pid still answered `kill(pid, 0)`, so the check returned "unknown".
- A process that holds a session lease and was stopped for longer than 5/6 of
  `lease_seconds` (`SIGSTOP`, a terminal suspend, a debugger) no longer exits
  on resume when no other host took the session over. It checks for a
  successor epoch and renews the heartbeat; it exits when a successor epoch
  exists, or when renewal has not succeeded 3 seconds after the stop was
  noticed. A renewal blocked in file I/O while the process runs still ends
  the process at 5/6 of `lease_seconds`. See
  [Continuing a session on another host](docs/manual/sessions.md#continuing-a-session-on-another-host).
- Opening a lease-managed session whose holder stopped without releasing the
  lease no longer waits 7/6 of `lease_seconds` (35 s by default) when the
  holder was a process of the same host that no longer exists. Heartbeats and
  epoch markers now record the machine id, and heartbeats the process start
  time; a holder with no machine id (written by an earlier build), on another
  host, or whose process state cannot be determined keeps the wait. See
  [Continuing a session on another host](docs/manual/sessions.md#continuing-a-session-on-another-host).
- A lease-managed session on Linux no longer runs `syncfs(2)` after a call
  of a tool that declares `RetrySafety::ReadOnly`; calls of every other tool
  are synced as before.
- `scripts/otto-tcp.sh` is now `scripts/otto-serve-connect.sh` and supervises
  `otto serve` on its Unix socket with `otto-connect` configured as
  `[agent] command = ["otto", "acp", "--attach"]`; it no longer starts serve
  with `--acp-listen` or uses `OTTO_ACP_TOKEN`. Settings renamed:
  `OTTO_TCP_*` to `OTTO_SERVE_CONNECT_*` (including `OTTO_TCP_HOME` to
  `OTTO_SERVE_CONNECT_HOME`), default state directory
  `~/.local/state/otto-tcp` to `~/.local/state/otto-serve-connect`;
  `OTTO_ACP_LISTEN` is removed and `OTTO_SERVE_CONNECT_SOCKET` selects a
  non-default socket.

- `otto serve` authorizes every API operation, over HTTP and the Unix socket,
  before its handler runs. Every authenticated caller is the owner,
  so no request that succeeded before is refused; `http_request` log lines
  gain `principal=owner`, and the API documents `403 forbidden` for clients
  with fewer permissions. The OpenAPI document now lists the approval-mode,
  approval-policy, approval-events, local-command and task-observer routes and
  no longer lists the removed reflection and notices routes.

- Source and Docker builds now use Rust 1.100.0, managed by the repository's
  pinned toolchain and build image.

### Removed

- The `otto::embed` in-process API (`Otto`, `OttoBuilder`, `Session`,
  `Component`) is removed, with the `embed_parity` test. There is no
  replacement; no program embeds Otto.
- `otto-core` is no longer built or tested for `wasm32-unknown-unknown`: the
  wasm32 toolchain target, `make rust-wasm-check`, `make rust-wasm-test`, the
  `wasm-bindgen-test` dev-dependency and the wasm32 `cfg` variants (non-`Send`
  sinks and futures, `async_trait(?Send)`) are removed. `otto-core` stays
  I/O-free; `tests/io_boundary.rs` enforces that.
- `otto serve --acp-listen` and `OTTO_ACP_TOKEN`. The loopback ACP TCP
  transport sent its token to whatever process held the port. Reach a running
  `otto serve` with `otto acp --attach` over its Unix socket, for example
  `[agent] command = ["otto", "acp", "--attach"]` in `connect.toml`, and unset
  `OTTO_ACP_TOKEN`.

- The chat connector no longer connects to `otto serve` over ACP TCP. The
  `[agent].address` and `[agent].token_env` keys in `connect.toml` are
  refused at load; use `command = ["otto", "acp", "--attach"]` to reach a
  running `otto serve`.

- Configuration keys `[profiles.<name>]`, `default_profile`,
  `approval.reviewer_profile` and `[experimental]`, the `--profile` option and
  `OTTO_PROFILE`. A file that holds one of these keys fails to
  load with an unknown-field error; use `[providers.<name>.models]`,
  `default_model`, `approval.reviewer_model` and `[skills].typesafe_skill_check`.
  `otto serve` no longer returns `409 legacy_profiles_config`.

- Workspace identity no longer adopts the path-derived session key. A directory
  without `.otto/workspace.json` gets a new random session key, so sessions
  stored under the old path-derived key are not listed.

- Usage databases created before the cache-breakdown columns are no longer
  upgraded; recording usage in such a database fails.

- Schedule databases at schema version 1 are no longer upgraded. A scheduled
  delivery client must declare `scheduleDeliveryChats`; a client that declares
  only `scheduleDelivery` platforms receives no deliveries.

- Terminal UI: tool frames without an operation ID are ignored, and a
  persisted task notification without `context_metadata.task_id` no longer
  recovers the task ID from its header text.

### Fixed

- The temporary `Otto` title in a Rex terminal no longer requires
  `REX_SESSION`. Rex sets only `REX_BLOCK` in a terminal, so the title was never
  set there; Otto now reads the previous title using the pane ID alone.

- A released session lease is no longer fenced by a watchdog decision that raced
  the release, which exited the process with status 75. The lost-lease error
  always names its reason.

- Resuming a local TUI session no longer prints a recovery notice for every
  delivered input. Unconfirmed deliveries are summarized, and `/inputs` still
  lists the full session history of input statuses.

- ChatGPT remote compaction sends a `compaction_trigger` instead of an empty
  checkpoint, fixing a malformed request that could return HTTP 400.

- ChatGPT remote compaction reports recognized error codes and parameter names
  on HTTP 400 without exposing the raw response or retrying the request.

- Informational notices, including input delivery status, no longer split an
  active terminal reply into separate messages. Interrupted steps and completed
  turns still close their streamed output.

- The local terminal UI no longer overflows the default test-thread stack when
  running saved queued prompts; turn execution keeps large controller futures
  off the enclosing TUI futures' stack.

- Chat connector approval dialogue now uses the saved session for background
  approvals and drains admitted dialogue replies before closing the agent.

- Normal exit from the attached terminal UI now waits for deferred turn
  cancellation generated when a pending prompt send completes.

- Closing or evicting an HTTP session now rejects new work through retained
  session handles, including after canceled turns or compactions finish.

- Dropping an unused background wake reservation no longer lets shutdown
  mistake a later active operation for an unstarted wake. Controller shutdown
  retains the active operation's ownership until it releases admission.

- Local and attached terminal rendering no longer redraws for timer ticks or
  unchanged local status. Streamed text/reasoning updates share frames, and ready wheel, resize and
  drag-extension bursts are safely coalesced without delaying input, approvals,
  interruption, errors or lifecycle changes. Local status refreshes remain
  independent of scrolling during idle and active turns.

### Added

- `otto --attach` accepts `/sandbox allow|network|exclude` and
  `/approve <id> always`. `otto serve` adds
  `POST /v1/sessions/{id}/sandbox/changes`, and the approval decision route
  accepts `{"decision":"allow","always":true}`. The change is written to the
  serve process's configuration file and applied to every loaded workspace.

- `otto --attach` accepts `/task`, `/tasks`, `/timers`, `/mcp` (status),
  `/archive` and `/delete`, using the existing `otto serve` session routes.
  The MCP server record is now defined once in `otto-core` for both sides.
  Retiring the current session opens a new session in the workspace.

- `otto --attach` accepts `/model` and `/thinking`. `otto serve` adds
  `POST /v1/sessions/{id}/thinking`; under attach both commands change the
  current session only and never write the configuration file, so
  `/thinking <level> --save` reports that nothing was saved.

- `otto serve` archives an idle session with `POST /v1/sessions/{id}/archive`,
  the HTTP counterpart of TUI `/archive`, so HTTP clients such as Otto Desktop
  can archive from their session lists. `openapi.yaml` now also documents
  `DELETE /v1/sessions/{id}/permanent`.

- Local TUI Enter persists a recoverable, sanitized submission before clearing the
  editor, carries a stable input ID through direct/queued/active-turn guidance,
  and displays admission/delivery/failure evidence. `/inputs` and `/recover <id>`
  expose session/workspace-scoped draft recovery without automatically replaying
  uncertain inputs after restart; `--no-session` remains memory-only. User rows
  show persisted source/delivery/ID, with legacy origins unknown. HTTP/ACP
  restricted control/approval dialogues also retain actual ingress IDs and
  provenance in backward-compatible receipts, separate from generated context.

- The user manual now has a unified session JSONL reference covering record
  types, custom metadata, model-context behavior and recovery distinctions.

- New inputs carry per-message source, transport and delivery metadata through
  queues, history and resume. Models can distinguish local TUI, REPL/one-shot,
  HTTP and ACP ingress without rewriting user text. Attached TUI and connector
  application claims remain explicitly unverified; legacy history stays unknown.
  Provenance labels stay adjacent to human input when memory is recalled or
  retracted; attached ACP `/queue` preserves connector claims and input IDs,
  including queued delivery on idle admission and after queue recovery.

- The F6 sub-agent observer keeps queued/running task panes expanded by default and
  compacts succeeded, failed, canceled and interrupted panes; Enter or clicking a
  title toggles a pane, with the manual choice retained during snapshot refreshes.

- `/session` offers Copy Session ID (the default) and Copy all displayed details.
  Up/Down selects, Enter copies and Esc closes; the popup remains open with copy
  feedback. Attached sessions copy on the terminal client, not the server.

- The read-only `session_info {}` tool returns only the executing runner's own
  session ID, including isolated child identities and in-memory runs. Persisted
  children retain their transcript ID on resume. Rebuild/reinstall and restart
  Otto to use the new built-in in an existing installation.

- `/memory` and `/remember` retain independent LOCAL COMMAND receipts in the
  conversation timeline, including errors, query output and replay after reopen.
  Local and attached terminals show compact `›_` entries with expandable details;
  session HTTP and ACP transports expose receipts separately from model messages.
  Receipts never enter model context, compaction or automatic memory learning.

### Breaking changes

- `otto storage migrate`, `otto storage init`, `otto storage transfer` and
  `otto storage abort` are removed, as are external storage backends: the
  `[storage]` backend instances and routes in `config.toml` (a config file
  that still has a `[storage]` table fails to load as an unknown field) and
  repository factories registered by embedders (`BackendRegistry`,
  `RepositoryFactory`, `otto_cli::run::run_with_backends`). Otto uses local
  SQLite and POSIX storage only. `~/.otto/storage/authority.json` and
  `~/.otto/storage/writer-admission.lock` are no longer read and can be
  deleted. Only `otto storage window-peaks` remains.

### Removed

- `otto eval view-tree` and the summary-tree evaluation are removed.

### Fixed

- `otto-connect` refuses to start while another `otto-connect` of the same
  user runs, instead of both polling the same Telegram bot and overwriting
  `~/.otto/connect/state.json`. See
  [Building and running](docs/manual/chat-connector.md#building-and-running).

- Several Otto processes can run at the same time on one `~/.otto`, each on
  its own sessions. MCP OAuth refresh now takes a cross-process lock and adopts
  a token another process refreshed; `otto serve` no longer claims scheduled
  prompts of workspaces it does not admit; startup recovery of Git deliveries
  skips records owned by a live process; `serve-workspaces.json` updates are
  locked; a workflow lock held by another process is retried on the next call;
  concurrent `tasks.db` schema upgrades and busy task writes no longer disable
  task recording. See
  [Several Otto processes on one data home](docs/manual/sessions.md#several-otto-processes-on-one-data-home).

- The HTTP OpenAPI description (`GET /v1/openapi.yaml`) documents input
  provenance: optional `client_source` on turn, input, steer, control and
  approval-dialogue requests, `queued_input` on turns, `input_id` on the two
  dialogue requests, and `input_id`/`input_provenance` on `user_message` events.
- Attached ACP and chat connector approval dialogues no longer fail with HTTP 400
  when the client has an application-source claim. Approval-dialogue and
  task-control requests accept the optional, unverified `client_source` claim
  and `input_id`, like input admission requests. Rebuild/reinstall and restart
  Otto to use the fix.
- Local acceptance checks support `CARGO_TARGET_DIR` for connector end-to-end
  tests, and core asynchronous tests run under both native and WASM test runners.

- Reopening a saved parent reconstructs child-task snapshots even when its own
  turn finished normally. Lost-owner children become interrupted, never live;
  explicit resume preserves task/transcript identity and atomically admits one
  attempt. Bounded scan failures and admission-only tasks stay diagnostic rather
  than appearing as an empty registry. Durable task/attempt keys deduplicate
  recovery notices; unrelated custom receipts do not erase terminal results.
  FIFO discovery cannot block startup; locked identity/evidence checks reject
  replacement before repair. A clean rejected attempt append permits same-process
  retry without changing logical/child identity; uncertain changed writes fail closed.
  Rebuild/reinstall and restart Otto to use this behavior. Recovery does not
  restore processes or automatically replay uncertain external effects.

- Models receive explicit partial/withheld redaction notices and guidance to avoid
  placeholder searches, edits and encoding workarounds. Operational tools reject
  placeholder-bearing arguments before execution; genuine zero-match grep results
  are explicit. Source-only credential expressions and public API-key environment
  references remain readable, while real registered values and credential literals
  remain protected. Notices affect provider copies, preserving live tool JSON and
  append-only history. Restart the Otto process to use the updated behavior.

- Otto starts when the selected Claude or OpenAI-compatible provider has no
  API key in the environment, so you can switch to another configured model
  with `/model`. Requests to the keyless provider fail before anything is sent,
  naming the variable to set; `GET /v1/config/models` still answers
  `400 api_key_unavailable` for such a provider.

## 0.5.0 - 2026-11-07

### Added

- `otto serve` exposes memory management over HTTP under
  `/v1/sessions/{id}/memory/` for web and desktop clients: list and filter
  records by lifecycle state, remember, retract, supersede, flag for review,
  verify, forget, history, diff, restore, model proposals, and accepting or
  rejecting pending candidates. Writes accept `expected_revision` for
  optimistic concurrency. See
  [Memory management](docs/manual/http-api.md#memory-management).

### Fixed

- Claude prompt caching is enabled by default with explicit breakpoints on the
  system text (covering tools), the previous turns' history and the last message
  block, using five-minute cache entries. Cache reads and writes
  now count correctly in total input; optional write/lifetime breakdowns survive
  sessions, compaction, usage storage and API queries. Legacy breakdowns remain
  unknown. Restart Otto to use the new requests; actual savings depend on the
  endpoint and cache hits. Rust callers constructing `Usage` literals must supply
  the new optional fields or use `..Default::default()`.

- Claude tool calls use model-aware output budgets instead of a universal 4,096
  limit. Confirmed token-truncated JSON retries with a larger budget within the
  model ceiling, shared attempt limit and deadline. Other malformed inputs fail
  with content-free parse/stop/budget details and never execute. The current
  Fable 5.1, Opus 5.5, Sonnet 5.5 and Haiku 5.5 model limits are recognized.
- Claude streams accept repeated message-level updates and late or missing block
  stops, finalizing content at `message_stop` with strict tool-argument validation.
  Truncated/invalid arguments and streams without a message stop still fail;
  initial and streamed tool arguments preserve numeric literals. Sequence errors
  identify the violated rule without response content. Restart Otto after updating.

- Unix terminal users can suspend the TUI with `Ctrl+Z` and resume with `fg`:
  Otto restores the shell terminal before suspending, then redraws the same
  session and draft on resume. Attached clients leave the server session running.

### Development

- Restore `make check` coverage after endpoint-trust and memory-lifecycle changes:
  offline fixtures grant only their test origins, fault transports keep redirect
  protection, and tool-schema snapshots match the active memory-search contract.
- Recalled memory content without a record reference no longer triggers an invalid
  lifecycle lookup or a spurious warning; its content still reaches the model.

### Security

- Custom provider endpoints now fail closed until their exact origin is explicitly
  trusted in user or managed configuration; existing custom endpoints require this
  review after upgrading. Plain HTTP needs a separate acknowledgement. Provider
  requests reject redirects and metadata/link-local destinations, validate DNS
  answers, and ignore environment/system proxies. Restart all Otto processes after
  upgrading. Trust grants are not a certification that a service is benign; review
  the [endpoint trust and recovery guidance](docs/manual/getting-started.md).
  Embedders must use validated endpoint capabilities for custom origins; injected
  HTTP clients are no longer accepted.
- SQLite operations reject stacked statements before touching the live connection,
  while values remain parameter-bound. Legacy storage imports and approval backups
  reconstruct recognized canonical schemas rather than executing source schema SQL.
  Noncanonical legacy databases are rejected without publishing an imported
  destination; see [storage migration](docs/manual/memory-and-extensions.md).

### Server

- `otto serve` can start before a model is configured so first-run clients can
  use the authenticated provider/model configuration API. Session creation
  returns actionable `503 configuration_required` until setup is saved and
  the server is restarted. Other frontends still require a model at startup.

### Extensions

- Installed plugin hooks and custom tools can use built-in Lua 5.4 handlers with
  no external interpreter. Lua is restricted to pure computation with fresh VMs,
  bounded resources and cooperative cancellation/revocation; package trust and
  tool approvals remain required. Command handlers keep their existing behavior.
  Remove Lua packages before downgrading to older Otto binaries. See
  [Lua handlers](docs/manual/extensions.md#lua-handlers).

### Memory

- Sessions now record which memory records each turn and each compaction
  checkpoint saw, by ID and revision only. Each turn writes an
  `otto.memory_recall` entry, and checkpoints carry `memoryRecords` and
  `memoryCoverage`. Recalled record text is still not persisted. Turns and
  checkpoints written before this change read as unknown coverage. Older Otto
  binaries read sessions with the new entries unchanged (#591).
- The file store keeps a revision history of each record in
  `history/<id>/<revision>.md`. Inspect and restore it with
  `otto memory history|diff|restore` and `/memory history|diff|restore`; a
  restore writes a new revision and never lowers the revision number. Forget now
  also removes the history and the text of pending candidates that target the
  record, and prints each remaining copy as removed, suppressed, present or
  unverified, including the advice audit log and session files. A record file
  deleted by hand while its history exists is tombstoned the next time the store
  opens, and its history is removed (#591).
- Memory records now have a lifecycle state (`active`, `needs_review`,
  `superseded`, `retracted`) and the times `verified_at` and `review_at`. Only
  active records whose review deadline has not passed are recalled. Set them with
  `otto memory state|verify` and `/memory state|verify`, set a deadline with
  `/remember --review-in AGE`, and filter `list` by state, kind, label, update
  and verification time, `--unverified` and `--review-due`. Record files without
  the new fields read as active (#591).
- Before every provider request, Otto re-checks the state of the memory records
  the conversation refers to: records recalled at the start of the turn that
  were since forgotten or retired leave the request, and a fixed-template
  `<memory_retraction .../>` notice (id, revisions and reason only, never text)
  tells the model which earlier records are superseded, retracted, under review,
  expired, updated or forgotten. Notices come from the references recorded in
  the session and its checkpoints, so they survive a resume; turns without
  references and plugin stores that no longer return a record produce none. See
  [retraction notices](docs/manual/memory-and-extensions.md#retraction-notices)
  (#591).
- A compaction summary written from turns that used a since-retired memory
  record is marked in every request (`<memory_summary_affected .../>`) with a
  one-time warning per turn; a checkpoint without references or a
  provider-managed compaction is marked as unknown coverage. `/compact` and
  automatic compaction rebuild the summary with the retracted records listed
  for the summarizer and record them in the checkpoint's `memoryRetracted`, so
  the mark stops. The rebuild uses the previous summary and the messages since
  the checkpoint; `/new` is the complete recovery path (#591).
- Memory candidates can now carry the actions `retract`, `supersede`, `correct`
  and `needs_review` besides `create`, `update` and `forget`; accepting one sets
  the target record's state or creates the replacement record. `/memory propose`
  with an id and evidence text asks the model for a validated, evidence-backed
  candidate for one record and queues it for `/memory review`; the exchange is
  stored in the advice audit log. See
  [local memory use](docs/manual/memory-and-extensions.md#local-memory-use)
  (#591).
- A labeled offline dataset for memory proposals
  (`testdata/memory-eval/proposals/labeled.jsonl`) and a deterministic scorer
  measure action choice, evidence support, unsupported inversion, erroneous
  retirement, scope violations, preserved claims, abstention and leakage of a
  generated proposal, separately from the layer-1 checks. No default test or
  command calls a model over it. See
  [the dataset](docs/development/testing.md#memory-proposal-evaluation-dataset)
  (#591).
- `otto eval memory-retraction` is an opt-in development evaluation of memory
  retraction: it runs the agent loop over synthetic transcripts under four
  context conditions (obsolete record active; filtered without notice; filtered
  with the retraction notice and replacement; plus a rebuilt summary) and five
  kinds of copies of the obsolete claim, runs the proposal generator over the
  labeled dataset, and reports counts per metric with sample sizes next to LLM
  judge verdicts. `--dry-run` prints the call estimate without credentials. See
  [the evaluation](docs/development/testing.md#memory-retraction-evaluation)
  (#591).

### Sessions

- Permanently delete sessions through the TUI, `/delete`, `otto delete <SESSION>`,
  or the separately confirmed HTTP endpoint; the CLI accepts an ID or unique
  exact name, with IDs taking precedence and `--force` limited to IDs. Unlike
  archive, deletion is irreversible. After upgrading, restart Otto processes
  before using the new session operations. See [session lifecycle](docs/manual/sessions.md#session-lifecycle)
  and [the HTTP API](docs/manual/http-api.md#http-api).

- New session content and pending-input mailbox files receive local credential
  detection by default, covering common cloud keys, OAuth secrets, connection
  credentials and selected wallet formats. Tool execution keeps its original
  arguments; masked arguments are not automatically replayed after a crash.
  Existing logs and the approval-content exception are preserved. See
  [session credential redaction](docs/manual/sessions.md#session-credential-redaction)
  for coverage and limits.

### Agents

- Observe sub-agent progress in a read-only TUI page with stacked task panes;
  `F6` toggles it and `Esc` returns by default; `[ui.observer]` customizes the
  toggle/open/back bindings without occupying macOS Control-arrow shortcuts.
  While children are queued/running, one main-footer hint advertises the configured
  entry key (`Press F6 to view sub-agent observer` by default); status notices stay
  first. The main draft is preserved. Local and attached sessions share bounded live
  snapshots, with stored child history after restart. Upgrade and restart both
  Otto and `otto serve` before using the attached observer. See
  [the observer guide](docs/manual/interactive-use.md#sub-agent-observer).

- Delegate tasks to installed Codex, Claude and Pi ACP adapters using the
  existing agent task controls. External agents use their own sandbox and
  permissions.

### Sandbox

- A `bash` approval request whose command starts with `cd <dir>` and has static
  `NAME=value` prefixes on later commands (`cd sub && CARGO_TARGET_DIR=/x cargo
  test`) now goes to the review model instead of always to a person. A prefix
  on `cd` itself, a standalone assignment, `export`, a subscripted name or a
  non-static value still requires a person.
- A sandboxed `bash` command reads every host path except a denylist, instead of
  only an allowlist of system directories, `PATH` directories and `read_paths`.
  The built-in denylist covers credential, shell-history and personal-data
  locations under the home directory and the private sandbox state roots
  `~/Library/Caches/otto-sandbox-*`. Paths not on the list are readable, so a
  credential at an unlisted path can be read and, with `network = "allow"`, sent
  off the host. Writes are unchanged. See
  [the read denylist](docs/manual/shell-sandbox.md#a-sandboxed-command-reads-every-path-except-the-read-denylist).
- `[sandbox] deny_read_paths` adds absolute or `~/...` paths to the denylist and
  takes effect on `/sandbox reload`. An entry that equals or contains a writable
  root is rejected and the sandbox does not start.
- `[sandbox] read_paths` now lists exceptions inside the denylist. An entry that
  is not at or below a denied path is inert. `/sandbox` prints `Sandbox
  read_paths <path>: not below any denied path; remove it from read_paths` for
  it, and `Sandbox deny_read_paths <path>: contains a writable root; not
  applied` for a built-in entry that contains a writable root. Existing
  configurations load unchanged; review `read_paths` entries that `/sandbox`
  reports.
- The sandboxed command's `HOME` is your real home directory and the private
  per-session `home` directory is removed. `ZDOTDIR` points to the private
  `tmp` directory, so `zsh -c` does not source `~/.zshenv`, `~/.zprofile` or
  `~/.zshrc`. `CARGO_HOME` points to a private per-session cache directory and
  `RUSTUP_HOME` is not set. The cargo, go, npm, pip and uv caches download again
  in every session, and cargo does not read `~/.cargo/config.toml`. A write
  under `~` outside the writable set fails; use `TMPDIR` for scratch files.
- `sandbox_read_path` and `/sandbox allow` accept only a path the denylist
  covers; for another path the `bash` tool returns `path is already readable;
  run the command without sandbox_read_path` and `/sandbox allow` reports `path
  is already readable; no read_paths entry is needed`. A `sandbox_denied:`
  section with a `file-read` denial ends with a hint to request an exception
  with `sandbox_read_path` or an elevated run with `sandbox_permissions`. The
  `bash` and `sandbox_read_path` descriptions describe the denylist.
- The HTTP `Sandbox` object returned by `POST /v1/sandbox/reload` gains the optional
  string arrays `inert_read_paths` and `skipped_deny_paths`, present only when
  non-empty.
- `otto sandbox setup`: the GitHub CLI recipe adds the `gh` configuration
  directory to `read_paths` as an exception to the denylist. It no longer adds
  `GH_CONFIG_DIR` to `allow_env` and no longer prints a launch command.

### Configuration

- LLM access is configured as providers and models instead of
  `[profiles.<name>]`. `[providers.<name>]` holds `type`, `base_url`,
  `api_key_env`, `api_version` and `workspace_id_env`, and one line per model,
  `models."<model_id>" = { thinking = ..., context_window = ..., compaction_window = ... }`
  (the table form `[providers.<name>.models."<model_id>"]` is also accepted).
  `claude`, `openai-compatible` and `chatgpt` are built-in providers, so a
  ChatGPT model needs only `models."<model_id>" = {}` under
  `[providers.chatgpt]`. See
  [provider and model configuration](docs/manual/getting-started.md#providers-and-models).
- `otto setup`, `otto config set` and `POST /v1/config/changes` write a new
  model as a `models."<model_id>"` line inside `[providers.<name>]`, creating
  that table when the file does not hold it, and edit or remove an existing
  model in either form in place; a provider whose models are all written as
  `[providers.<name>.models."<model_id>"]` tables receives a new model in that
  form. `otto config set` accepts a quoted model ID in the key
  (`providers.chatgpt.models."gpt-5.6-luna".thinking`). The legacy-profile
  diagnostic prints the one-line form.
- [examples/config.example.toml](examples/config.example.toml) is a commented
  sample user configuration in the new format; an otto-core test parses it and
  resolves each of its models.
- A model is selected as `<provider>/<model_id>` by `default_model`, `--model`,
  `OTTO_MODEL`, `/model` and `approval.reviewer_model`. `--model` requires this
  form; a bare model ID is an error unless `--provider` is also given.
  Projects may set `default_model` and the `thinking`, `context_window` and
  `compaction_window` of model entries, not providers.
- HTTP: `GET /v1/config/providers`, `GET /v1/config/providers/{name}` and
  `GET /v1/config/models?provider=<name>` replace `/v1/config/profiles[/{name}]`.
  Configuration writes go through `POST /v1/config/changes` with the kinds
  `set_default_model`, `set_provider`, `set_provider_field`, `remove_provider`,
  `set_model`, `set_model_field` and `remove_model`. `POST /v1/sessions/{id}/model`
  with `{"model":"<selector>"}` replaces `POST /v1/sessions/{id}/profile`. The
  old routes are removed and return `404`, without aliases. Response objects
  drop `profile`, add `provider_type`, and `provider` is
  the provider name; `profiles` in `GET /v1/info` is now `models`, a list of
  selectors.
- Existing `[profiles.*]`, `default_profile`, `approval.reviewer_profile`,
  `--profile`, `OTTO_PROFILE` and `--provider` with a bare `--model` still
  work. Each legacy file produces a diagnostic with the equivalent new TOML;
  Otto does not rewrite it. A managed policy that forces `default_profile` or
  `profiles.*` fails to load and names the new keys. Existing sessions, usage
  records and workflows load unchanged.

### Plugins

- Hook protocol v1 payloads carry `session.history_path` (the session file
  path, empty while a new session has no file yet) and a top-level `headless`
  flag (true for `otto --prompt` runs), and every event accepts a `notice`
  response field that Otto shows to the user as a notification and never to
  the model. Package hook and custom-tool commands receive `PLUGIN_ROOT` and
  `PLUGIN_DATA` in their environment. See
  [hook protocol v1](docs/manual/extensions.md#hook-protocol-v1).
- [examples/plugins/tokeneconomizer](examples/plugins/tokeneconomizer/README.md)
  runs TokenEconomizer's `te-hook --host pi` from Otto's hooks: micro-skill
  injection at session start, the loop guard after each tool call and the
  learning fold at session end. Its state root defaults to
  `<workspace>/.otto/tokeneconomizer`; the TokenEconomizer checkout and
  `~/.otto/sessions` must be listed in `[sandbox] read_paths`.
- Packages with a `.claude-plugin/plugin.json` run the `command` hooks of
  their `hooks/hooks.json` and manifest `hooks` field natively, with Claude
  Code event names, stdin payloads, exit-code and JSON response handling,
  matchers and `${CLAUDE_PLUGIN_ROOT}` substitution, under Otto's trust,
  sandbox and size limits. `otto plugin inspect` lists them under
  `claude_hooks`. A `claude` package trusted before this change runs its hooks
  after the upgrade without a new trust step. Hooks in Claude settings files
  and in `codex` packages are not read. See
  [Claude Code hook format](docs/manual/extensions.md#claude-code-hook-format).

### Fixes

- A model or reasoning-effort switch no longer cancels the session's
  running sub-agents, overwrites its pending notifications, restarts its stdio
  MCP servers or stops `otto serve` from waking the session on sub-agent
  notifications. The sub-agent registry, inbox, timers, MCP servers and
  workflow delivery worker belong to the session and are stopped by `/new`,
  `/load`, session close and process exit. Sub-agent bash tools now use the
  owning session id as the approval key instead of one key shared by every
  session of a workspace. `[agents].max_parallel` caps the running sub-agents
  of the session, including those started before the switch.

### Changes

- TLS uses rustls with the `ring` crypto provider instead of `aws-lc-rs`, for
  provider and OAuth requests, `web_fetch`, HTTP MCP servers and the
  `otto serve --listen` TLS listener. TLS 1.3 key exchange is X25519 or P-256;
  the hybrid post-quantum exchange that `aws-lc-rs` offered is no longer
  negotiated. Cipher suites, certificate verification (platform verifier) and
  certificate formats are unchanged.
- Bash overflow logs, research scratch files and sub-agent reports are written
  under `.otto/tool-output/<session-id>/` and `.otto/reports/<session-id>/`
  instead of directly under `.otto/tool-output/` and `.otto/reports/`.

### Providers

- Added a first-party Claude Messages API provider with environment-only API-key
  authentication, streaming text and local tool calls, model discovery, typed
  context-overflow recovery, bounded retries and diagnostic redaction. Claude
  providers work in terminal, server, ACP and `otto-connect` sessions; the key
  remains in the Otto runtime and is never stored by the connector.

### Development

- The Cargo workspace has five crates instead of two: `otto-core`, `otto`,
  `otto-server` (the former `otto::server`), `otto-acp` (the former
  `otto::acp`) and `otto-cli` (the former `main.rs` and `otto::cli` command
  modules, which now owns the `otto` binary). `otto` stays the library with
  the `embed` API; `cli::{login, repl, repl_commands}` stay in it because the
  TUI uses them. Dependencies are one-way, `otto-core` <- `otto` <-
  `otto-server` <- `otto-acp` <- `otto-cli`, so a change in a frontend crate
  no longer rebuilds the `otto` library test binary. The process integration
  tests moved to `crates/otto-cli/tests/`. `otto::fixtures` gained
  `embed_harness`, `plugin_package` and `subagent_doubles`, and test-only
  items that dependent crates use are public under
  `cfg(any(test, feature = "test-support"))`. Build with
  `cargo build -p otto-cli` and run moved tests with
  `cargo test -p otto-cli --test <name>`; `cargo test -p otto --test tui_pty`
  is no longer valid.
- The test scaffolding shared by the crate's tests is `otto::fixtures`, compiled
  under `cfg(test)` or the new `test-support` feature (which implies
  `fault-injection`); it holds the former `cli::fixture_tests` and the scripted
  provider server from the integration-test harness, so the tests of dependent
  crates can use both through a dev-dependency. First step of the crate split.
- `otto eval view-tree` evaluates a summary-tree context view on an existing
  session: it builds the tree with the compressor model, generates and
  validates recall probes, answers them with zoom over the view and with the
  current context, and reports correctness and a computed cache cost. See
  [testing](docs/development/testing.md#summary-tree-view-evaluation).

### Observability

- `GET /metrics` now reports the Otto server process's resident and virtual
  memory, cumulative CPU time, thread count and open file-descriptor count on
  macOS and Linux. An unavailable operating-system sample is omitted without
  failing the metrics scrape.

### Security

- Updated `rustls-webpki` to 0.103.16 to reject certificate paths through the
  distrusted emSign intermediate public keys described by CVE-2026-111943.
  Source installations must rebuild Otto to receive the fix.
- ChatGPT login, logout and token refresh now serialize credential changes and
  conditionally commit refreshed tokens, so an in-flight refresh cannot restore
  a signed-out account or overwrite a newer login. A request whose current token
  is rejected refreshes it and retries once; policy-restricted capacity failures
  remain distinct from retryable server overloads.
- Every provider request now receives always-on, local PII filtering in addition
  to credential filtering. High-confidence email addresses, international phone
  numbers, checksum-valid payment cards and Chinese resident identity cards are
  replaced with stable typed placeholders in free text and JSON values; PII in
  structural or opaque fields refuses the request. There is no PII configuration
  or remote classification.
- The Seatbelt sandbox no longer admits a directory as a writable worktree
  only because `git worktree list` names it. A sandboxed command could write
  `.git/worktrees/<id>/gitdir` with any path, and the next `/sandbox reload`,
  approval reload or restart made that path writable. Otto now admits a listed
  path only when its own `.git` entry links back to the workspace's common Git
  directory, and skips `bare` and `prunable` records.
- Below `.git/modules` (submodule Git directories) the files `config`,
  `config.worktree` and `commondir` and every `hooks` directory are now
  read-only in the sandbox, as is `config.worktree` below `.git/worktrees`.
  `git submodule update` fails in the sandbox when it has to clone a submodule
  into `.git/modules`; run it outside the sandbox. The `write` and `edit`
  tools additionally refuse, at any depth, a `.git` entry and, below any
  `.git` component, the files `config`, `config.worktree`, `commondir` and
  `gitdir` and every `hooks` directory. See
  [git metadata is read-only](docs/manual/shell-sandbox.md#git-metadata-is-read-only-in-the-seatbelt-sandbox).

### Development

- Clean dev builds are shorter. Measured with `cargo build --timings` on macOS
  arm64 (Rust 1.99.1, 10 cores, 2026-11-01): a clean `cargo build` went from
  65.0 s to 52.2 s, and a rebuild after a one-line edit in `crates/otto` from
  8.8 s to 6.1 s. Two changes: the `ring` crypto provider replaces
  `aws-lc-rs`, whose build script compiled C for 16.7 s on the critical path
  (ring's takes 2.8 s), and the dev profile sets `debug = "line-tables-only"`.
  Backtraces and panic messages keep file and line; a debugger no longer shows
  local variables or types in dev and test builds. A developer who needs them
  sets `[profile.dev] debug = 2` in `~/.cargo/config.toml`, which overrides
  the manifest. Every reqwest client is created through
  `otto::tls_provider::http_client_builder()` or `http_client()`, which
  install the provider; a `reqwest::Client::builder()` call elsewhere panics
  at `build()` with "No rustls crypto provider is configured".
- `make install` now includes a repository-aware `rust-best-practices` skill,
  adapted from BeautifulRust with source attribution. It applies idiomatic Rust
  guidance while keeping Otto's scoped `AGENTS.md`, architecture, exact
  dependency pins and focused local verification authoritative.
- Release builds of `otto` now abort on panic. A panic in any task, including
  one inside `otto serve`, ends the whole process with SIGABRT (exit status
  134) instead of ending only that task; before exiting, Otto kills the
  sandboxed bash and MCP stdio process groups it started and restores the
  terminal. Run `otto serve` under a supervisor that restarts it, such as
  `scripts/otto-tcp.sh run`. Debug and test builds still unwind.
- The release profile now builds `otto` with fat LTO, one codegen unit,
  `opt-level = "s"` and `panic = "abort"`, and strips symbols. On macOS arm64
  with Rust 1.99.0 the `make build` binary shrinks from 65,633,504 to
  25,443,120 bytes, and a clean release build takes about 90 s longer (170 s
  to about 260 s on an Apple M4). Debug and test builds are unchanged.
  `RUST_BACKTRACE` output no longer shows function names; panic messages still
  include file and line. Rerun `make install` to pick up the smaller binary.

### Performance

- Local memory automatically moves accepted/rejected proposals into
  `candidates/archive/`, including existing decided files on startup, so normal
  memory reads no longer scan that history. Receipts remain available for
  exact-ID lookup and explicit history lists; older Otto versions cannot find
  archived receipts. Files are retained, not deleted.

- The terminal UI now keeps the rendered rows of every transcript entry
  between frames and re-renders only the entries that changed, instead of
  rendering the whole transcript again on every tick. At 180x50 with a
  300-turn session loaded, idle CPU drops from 15.3% to 2.1% (2.76 s to
  0.37 s over 18 s) and resident memory rises from 63 MB to 65 MB; an empty
  transcript stays at 1.6%.
- Scanning each provider request for secrets before it leaves the process
  now uses one prebuilt substring finder per secret value and a heuristic scan
  that stops at the first finding, instead of one `str::replace` per secret
  value and text field and PEM boundary strings rebuilt on every call.
  Redaction output is unchanged. With a loopback mock provider and 1000 tool
  steps over a context growing to 2002 messages, the pause between a model
  response and the next request drops from a median of 25.9 ms (47.7 ms over
  the last ten steps) to 2.1 ms (3.6 ms), and the turn's wall time from
  26.4 s to 2.6 s.

### Features

- `otto serve` can now listen on a non-loopback TCP address for a client on
  another machine. This needs `[server].tls_cert` and `[server].tls_key` (PEM
  files; the listener terminates TLS and the startup line uses `https://`)
  and `OTTO_SERVER_TOKEN` (32 to 4000 printable ASCII bytes), which replaces
  the random per-process token and is never printed; without both, a
  non-loopback `--listen` host still fails at startup. On such a listener
  every path except `GET /healthz` needs the token, `/metrics` included, and
  `http_request` log lines carry the client address as `peer`. Loopback
  listeners behave as before, and `OTTO_SERVER_TOKEN` alone makes a loopback
  token stable across restarts. See
  [Listener](docs/manual/servers-and-connectors.md#listener).
- In the terminal, `Esc` while guidance is queued for the running turn now
  delivers it at once instead of cancelling the turn: the running model or tool
  call is stopped, the guidance is appended, and the same turn continues. `Esc`
  with nothing queued and `Ctrl+C` still cancel the turn. `otto serve` exposes
  it as `POST /v1/sessions/{id}/tasks/steer/interrupt` and streams a
  `step_interrupted` event; see
  [Interactive use](docs/manual/interactive-use.md) and the
  [HTTP API](docs/manual/http-api.md#http-api). Reinstall Otto
  and restart terminal sessions.

### Fixes

- With at least one plugin installed, a new session no longer creates its
  session file before the first prompt. The `otto.plugins` record is now
  written together with the first real entry. Previously every new session
  was written to disk at start with only this record, so it appeared in the
  `/archive` panel, `/resume` and `--continue`; archiving the current session
  then produced another such session each time, and the list never emptied.

- Local and attached TUI approval notices now show labeled states, reasons,
  feedback and literal request details. Serialized JSON detail values display
  readable newlines/indentation without decoding literal command backslashes or
  allowing terminal control sequences. Updates replace one notice per approval;
  same-session refreshes retain live notices. Stored history and approval behavior
  are unchanged; structured notices are not reconstructed after restart/resume.
  Reinstall Otto and restart the terminal TUI to use the fix; no configuration
  changes are needed.

### Breaking changes

- Approvals, schedules, workflows, tasks, usage, skill checks and memory advice
  are stored through SQLite (bundled by `rusqlite` 0.41.0) instead of the
  turso 0.8.3 engine. Existing databases under `~/.otto/` open without
  conversion. **Stop every Otto process, including `otto serve` and connectors,
  before starting the new binary:** turso processes coordinate through a
  `<database>-tshm` file and SQLite processes through `<database>-shm`, so an
  old and a new process must not use one database at the same time. The memory
  database of 0.4.8 (`~/.otto/memory/memory.db`) is no longer imported into the
  file store, because SQLite cannot read its turso full-text index; to keep
  those records, run a build of commit 96646600 once with all other Otto
  processes stopped, then upgrade. `[memory.turso].path` is accepted and
  ignored. On an Apple M4, a clean release build takes 139.8 s instead of
  248.4 s and the release binary shrinks from 25,459,648 to 16,604,928 bytes.

- Remove the terminal `/steer` command, including in attached sessions.
  Ordinary text typed while a turn runs still steers that turn; when no turn is
  active, such text starts a new turn. Chat, ACP and HTTP steering are
  unchanged. Reinstall Otto and restart terminal sessions.

- Remove the terminal `/plan` command, including in attached sessions. The
  status line still shows `Plan n/m · <step in progress>`; the `update_plan`
  tool, ACP plan updates and HTTP plan output are unchanged. Reinstall Otto and
  restart terminal sessions.

- Remove the terminal `/image` and `/trace` commands, pending terminal image
  attachments and the trace timeline panel, including in attached sessions.
  Terminal prompts are text-only; image messages through supported APIs and
  stored tracing, logs and trace APIs remain available. Reinstall Otto and
  restart terminal sessions.

- Remove reflection completely: `/reflect`, the model-callable tool, automatic
  triggers, configuration, run reports and generated-skill management are no
  longer available. No compatibility or data migration is provided. Remove
  `[reflection]` from existing configuration, reinstall Otto and restart Otto
  and connector processes. Reflection data is disposable, not retained by the
  feature; remove old `~/.otto/reflection/` and `~/.otto/reflection.db*` artifacts
  when upgrading. Ordinary memory, hand-written skills and compaction remain.

### Usage and compatibility

- Slash commands are listed in workflow-stage groups: help, setup, during a
  task, approvals and sandbox, memory, tasks, sessions, exit. TUI `/help`
  prints a heading per group; TUI completion, REPL `/help`, ACP
  `available_commands` and the chat command menu use the same group order.
  Command names, arguments and behavior are unchanged.

- `/permissions` is the single approval command. `/permissions
  manual|auto|yolo` applies the presets that `/auto` applied, and
  `/permissions` without arguments also shows the approval mode. `/auto`
  remains an unlisted alias with the same arguments, including `on`/`off`; it
  is removed from `/help`, TUI completion, ACP `available_commands` and the
  chat command menu. Chat clients reject `/permissions yolo`. HTTP and ACP
  approval APIs are unchanged. See
  [approval modes](docs/manual/safety-and-tools.md).

- A plugin package can be the memory source. A package declares a `memory`
  command in `extensions.dev.otto`, and `[memory] backend = "plugin:<package>"`
  in user or managed config selects it. Recall, `memory_search`, `remember`,
  `forget`, `/remember` and turn observation then go to the plugin, and Otto
  opens no file store. `[memory] enabled = false` now turns off memory for
  either source. Downgrade warning: after a package with a `memory` component
  is installed, older Otto binaries reject the plugin registry with "invalid
  plugin registry"; run `otto plugin remove <package>` with the new binary
  before downgrading. See
  [plugin memory source](docs/manual/memory-and-extensions.md#plugin-memory-source).
- `[memory] backend = "remote"` and `[memory.remote]` now fail startup with an
  error naming the otto-mem plugin. Builds from `main` after
  [#493](https://github.com/baiyuqing/otto/pull/493) must move to the
  [otto-mem plugin](https://github.com/baiyuqing/otto-mem) and
  `[plugins.bindings.otto-mem]`. Rust embedders:
  `otto_core::memory::RecallItem` no longer has a `remote` field,
  `RemoteProjection` and `MemoryView` are removed, so a `MemoryService`
  implementation must drop `remote: None`. The memory tools no longer accept
  `organization_id`.
- Plugin hooks receive turn content and package credentials:
  - `turn_end` hook data includes `turn.messages` with the user, assistant,
    tool-call and tool-result blocks appended during the run. When the input
    would exceed 1 MiB it includes `turn_omitted: "size"` instead.
  - A `[plugins.bindings.<package>]` key binds `env` for that package's hook
    and tool commands only. Bash and other packages do not receive these
    variables, and their values are redacted.

  Existing hooks and `plugin:server` MCP bindings are unchanged. See
  [hooks and custom tools](docs/manual/extensions.md#hooks-and-custom-tools).

- Parent conversations can discover, inspect, start and check durable workflows
  through four native tools, with conditional execution-selection guidance and
  six prompt examples. Shared workspace ownership, receipt-backed starts and
  saved-session lifecycle feedback preserve conservative recovery and human
  gates. Rebuild with `make install` and restart Otto/connector processes;
  existing workflow definitions are reused and a fresh setup example is in
  the [automation guide](docs/manual/automation.md#choosing-workflows-from-conversation).
  Internal child/workflow recursion is denied; authenticated external API
  callers retain their existing authority. Structured workflow scheduling is
  not added.

- The TUI footer's token totals and cached share now count sub-agent tasks. A
  finished task's tokens travel in its completion notification, which the
  session history stores in an Otto record detail, so the totals also survive
  resume, `--attach`, forks and `GET /v1/session`; older sessions still decode
  unchanged. The cached share stays hidden while any report, including a
  sub-agent's, lacked the cache breakdown. Rebuild and restart; no configuration
  or history migration is needed.

- Compact TUI tool records show live/final locally observed execution time and
  distinguish cancellation, while preserving expandable raw details and full
  operation/provider IDs. Thinking and total-turn durations are no longer shown.
  Unknown history/attach timing is omitted rather than estimated. Enabled by
  default after rebuild/restart; no configuration or migration is required.

- Workflow runs reach a durable outcome instead of staying `running`: a failed
  step settles its run as `failed`, recovery settles every unfinished run, and
  `otto workflow resume --retry` accepts `failed` steps and re-admits the steps
  that failure canceled. Rejecting a gate stops the run's in-flight attempts.
  `GET /v1/workflows` is paginated (`limit`, `before`, `next_before`) and reports
  `400`, `404`, `409`, or `503` by cause instead of `409` for every failure.
  ([#521](https://github.com/baiyuqing/otto/pull/521))

- Delivered queued input remains a visible user message in server/attached TUI
  streams after the queued banner clears. Rebuild and restart `otto serve`, then
  reconnect clients; no configuration or history migration is needed.
  ([#519](https://github.com/baiyuqing/otto/pull/519))

- Memory now defaults to editable files in `~/.otto/memory/`, not a Turso
  database. Recall injects standing preferences and bounded in-scope records;
  search uses case-insensitive substrings. Invalid files are reported by
  `otto memory status`. Memory databases of earlier releases are not imported
  (see the SQLite entry under Breaking changes).
  ([#491](https://github.com/baiyuqing/otto/pull/491))
- Approval content is no longer secret-scanned. It may be displayed and
  persisted: **do not include actual secrets**. Policy, permissions, human
  checkpoints, model redaction and non-approval protections are unchanged.
  Rebuild/upgrade and restart normally; no configuration change is needed.
- Shell approval rules inspect every command in a list or pipeline. Confined
  execution and permission to change external state are separate decisions;
  sandbox exclusions do not bypass approval policy.
- Sub-agent model selection discovers the active provider's catalog on demand,
  falling back to the session model when discovery fails or suitability is
  unknown. Explicit choices and named-agent defaults take precedence;
  `subagent_models` remains an optional deprecated override.
- Newly initialized workspaces use readable path-derived memory scope IDs.
  Existing identity markers retain their adopted IDs; preserve the marker
  when moving a workspace to keep its identity.
- Session resume preserves the current profile/model/reasoning. Slash commands
  require `/` as the first character; `/clear` starts a fresh session.
  `/task` manages current-session child tasks; `/inputs` is removed. Use ordinary
  text for current-turn guidance and `Ctrl+U` to recall undelivered guidance.

### Features and reliability

- OpenAI-compatible requests whose stream fails with a transient transport
  error or a model output idle timeout after partial output are now retried
  within the same four-attempt and deadline budget, as ChatGPT requests
  already are. The partial output is discarded and never runs tools; the
  `provider_retry` event carries `interrupted_output: true`. The repeated
  generation is billed again by the endpoint. Stream codec errors and HTTP
  statuses after output still end the turn.

- OpenAI-compatible requests now send `prompt_cache_key` set to the session id
  (a sub-agent uses its own transcript id), as ChatGPT requests already do.
  An endpoint that answers HTTP 400 or 422 naming `prompt_cache_key` gets the
  request resent once without the field, and later requests from the same
  provider client omit it.

- OpenAI-compatible requests that receive HTTP 429 or 503 before any output
  are retried within the existing four-attempt and deadline budget, waiting
  1/2/4 seconds or a numeric `Retry-After` capped at 30 seconds. HTTP 500, 502,
  504 and other statuses still end the turn after one request. Retries appear
  as `retry A/M after HTTP 429` (or `HTTP 503`) and as `provider_retry` events.

- Keep queued guidance visible in local and attached terminals, including text
  admitted by other clients, and retain its body through delivery. Sending text
  resumes follow-bottom; external messages preserve historical reading position
  with a `Ctrl+End` jump-to-bottom hint above the composer. Rebuild or reinstall
  Otto and restart terminal sessions to use the updated display.

- Show all pending TUI inputs in the main conversation, not only the newest
  composer banner. Pending rows remain transient, become a single delivered
  message, and disappear on withdrawal. Reload active guidance on session
  switches and attached reconnects; reject stale queue reads from earlier
  sessions or turns. Visible-buffer and reconnect tests cover this lifecycle.
- Keep TUI loading animation on its frame cadence while sub-agents run even
  when the main turn is idle, and skip overdue animation ticks instead of
  replaying them in a burst. Approval polling retains its existing cadence.

- The TUI adds compact tool summaries (`Ctrl+O` for details), inline edit diffs
  and searchable skill management. Queue banners keep pending guidance visible
  without replacing the conversation.
- HTTP session creation and fork accept `request_id` for retries after a lost
  response, including after restart. Conflicting fork arguments return
  `409 request_id_conflict`.
- Interrupted tool recovery automatically replays only genuinely read-only
  calls. Effectful or uncertain calls require inspection before a new invocation;
  custom/MCP tools do not gain retry safety from a built-in's name.
- Provider egress checks guard secrets; private rotating execution diagnostics
  exclude request/response bodies. Provider no-output timeouts and repeated
  failed-cycle detection stop stalled turns with actionable failures.
- ChatGPT model catalogs use a compatible Codex version and a private three-day
  cache scoped to endpoint/account/version; rejected model requests invalidate
  it. ChatGPT compaction handles opaque provider context without exposing it as
  model-visible text or undercounting it.
- ChatGPT token refresh is serialized across runners and Otto processes by a
  lock on `~/.otto/auth/chatgpt.json.lock`. Under the lock the credential file
  is re-read: a valid token another runner saved is reused, and an expired one
  is refreshed with the file's latest refresh token. A refresh that completed
  is saved even when the call was cancelled afterwards, and a file holding
  another account's login is not overwritten.
- A stdio MCP call whose request is blocked writing to a server that stopped
  reading stdin now times out at `call_timeout` and stops the server. Before,
  the call and the server shutdown waited indefinitely.
- Concurrency fixes:
  - A workflow attempt that stops early cancels its sub-agent, and a
    sub-agent that finishes while being cancelled keeps its result.
  - A parent `agent_send` message that arrives during a sub-agent's last
    provider call is delivered before the sub-agent finishes.
  - The idle session sweeper no longer closes a session that started a turn
    or was pinned after the sweep selected it.
  - A client that disconnects during `/compact` or `/reflect` no longer leaves
    the session refusing turns with `409`.
  - A repeated ACP `session/load` no longer runs a restored queued prompt twice,
    and a `session/cancel` sent right after `session/prompt` cancels it.
  - Closing or failing to open a session releases its lease, so the next open
    no longer waits 35 s for a takeover.
  - A temporary file left by a crashed fork no longer makes retries of that
    fork fail.
  - Edits of `Foo.rs` and `foo.rs` on a case-insensitive file system are
    serialized.
  - chat-connector starts a new agent process when the ACP connection closes
    while the old process is still running, and no longer blocks other
    requests during the restart delay.
- Sub-agents can fork from an earlier prompt, yield while dependencies run,
  report verification outcomes and return persistent research reports. Delivery
  recovery distinguishes a still-running target from a completed result.
- Usage reporting distinguishes logical provider calls, transport attempts and
  token reports instead of inferring one from another.
- A long-running `otto serve` no longer retains memory or file descriptors per
  workspace load, delivery task, runner build, sub-agent task or written file.
  A workspace (one directory descriptor) is freed when its last runner closes;
  write locks, delivery approval state, stopped workflow bindings, session
  reviewers, dead writer handles and sub-agent report directory descriptors
  are released when no longer used. chat-connector deletes a session's prompt
  lock when no prompt holds or waits for it and splits an agent stderr line at
  64 KiB.

### Build and verification

- Code files have at most 800 lines and lines at most 200 characters, and
  files are not named `utils`, `types`, `config` or another generic name.
  Oversized files were split into domain-named modules, longer lines were
  wrapped, and local bindings in production code named `data`, `tmp`,
  `temp`, `obj`, `v4` or `bar` were renamed after their content, without
  behavior changes. `make code-limits`, `make check`, `make check-linux`,
  `make check-fast` and the pre-commit hook enforce the limits. To update an
  installed hook, delete `$(git rev-parse --git-path hooks)/pre-commit` and
  run `make setup-git-hooks`. See [code limits](docs/development/workflow.md#code-limits).
- A Rust source file is compiled only under `cfg(test)` exactly when its path
  has a directory or file named `tests` or `<domain>_tests`; the code limits
  check both directions. Nine test-only files were renamed:
  `cli::fixture_tests`, `subagent::doubles_tests`, `sandbox::conformance_tests`
  (with its five child files) and `seatbelt::driver::contract_tests`.
- `cargo test --workspace` no longer aborts with a stack overflow. In a debug
  build, the `embed` tests that run a turn needed up to 2.2 MB of thread stack,
  more than the 2 MiB default of a test thread or Tokio worker thread; they now
  need at most 1.03 MB.
- Rust is pinned to 1.99.1. Provider TLS and connector WebSocket dependencies
  receive security updates. `otto --version` includes the checkout commit.
- Rust dependencies are upgraded to their latest releases, including tokio
  1.54, sha2 0.11, jsonschema 0.59 and reqwest 0.13; base64 stays at 0.22.1. With reqwest 0.13, HTTPS
  certificates are verified by rustls-platform-verifier (the macOS trust
  evaluation; the system root store on Linux) over the aws-lc-rs provider,
  instead of rustls-native-certs roots over ring. `license-check` allows
  CDLA-Permissive-2.0 for webpki-root-certs, a wasm32-only dependency of the
  verifier. Rebuild with `make install`; no configuration change is needed.
- The repository has no CI. Run focused checks locally; full `make` gates are
  opt-in. The macOS gate includes PTY and core WASM tests; browser UI development
  remains in the separate [otto-plus](https://github.com/baiyuqing/otto-plus) repository.

## 0.4.8 - 2026-10-08

- Research tool bodies are bounded to 4 KiB; `read` provides a character cursor,
  and `grep` defaults to 30 matches. Child reports and status snapshots are
  bounded. ([#442](https://github.com/baiyuqing/otto/pull/442))
- Bash returns bounded previews with full redacted overflow logs for inspection.
  Logs and private child research directories are temporary: transcript paths
  may cease to exist after the turn and its children finish.
  ([#440](https://github.com/baiyuqing/otto/pull/440))
- `Ctrl+U` recalls queued guidance only after confirmed withdrawal, preserving
  newer drafts. Feature panels keep the conversation visible; approvals share
  one queue. ([#443](https://github.com/baiyuqing/otto/pull/443))
- ChatGPT requests use a session prompt-cache key. Automatic compaction also
  handles long-idle, sufficiently large contexts when enabled.
  ([#438](https://github.com/baiyuqing/otto/pull/438), [#441](https://github.com/baiyuqing/otto/pull/441))

## 0.4.5 - 2026-10-07

- AUTO reviews eligible requests against the original user task; explicit
  checkpoints and security permission changes still require a person.
  `/permissions` separates policy and reviewer settings; `never` rejects
  additional authority without prompting.
- Approval storage upgrades to version 4 after a backup. Use MANUAL to disable
  smart review; restore the backup before running an older binary.
- The TUI keeps queued next-turn input and current-turn guidance above the composer.

## 0.4.4 - 2026-10-07

- Sub-agent waiting becomes runtime-owned so dependency waits do not require
  repeated model polling. See [sub-agents](docs/manual/safety-and-tools.md#sub-agents).

## Earlier compatibility

- Session history remains append-only Pi v3 JSONL. Custom metadata must not be
  rewritten into older transcripts or exposed as ordinary model messages.
- Only `openai-compatible` and `chatgpt` are supported providers. ChatGPT
  credentials come from `otto login`; API keys and connector secrets remain
  environment-only. macOS Seatbelt is the supported sandbox; Linux runs without it.
