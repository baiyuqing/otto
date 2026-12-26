# Architecture

[Development guide](../development.md) · [Code ownership map](../code-organization.md)

## Layers and the dependency rule

Otto is a Cargo workspace of 48 crates under `crates/`. 47 of them belong to
one of seven layers. The eighth, `otto-faults`, is test support and has no
layer. This document describes the layers from the bottom up: each layer
section lists its crates, one sentence of responsibility for each, and the
dependencies between crates of the same layer. A crate directory is the package
name without the `otto-` prefix, for example `crates/fs` for `otto-fs`.

Read it from the top. The base layer has no Otto concepts, the domain layer
adds the contracts and data formats that the rest of Otto shares, and each
later layer builds on the layers below it. The [ownership map](../code-organization.md)
answers a different question: which crate to open for a given task.

The dependency rule: a production dependency of a crate on another workspace
crate points to a crate in the same layer or in a lower layer. A crate in a
lower layer never imports a crate in a higher layer. Inside one layer the
dependencies cannot form a cycle, because Cargo rejects cycles. Dev-dependencies
are not checked. A lower crate that needs an item from a higher one gets it by
moving the type or contract down to the lowest crate that uses it, or by
defining a trait in the lower crate and receiving the implementation from the
higher one.

`crates/cli/tests/crate_dependencies.rs` enforces the rule and reads the table
below. The table is checked: its layer names, their order and the crates in
each row must equal the `LAYERS` constant of that test, so a crate added to a
layer is listed in both places. The header row must be `| Layer | Crates |`,
the first cell of each row is the layer name in plain text, and every crate in
the second cell is written as `otto-x` in backticks.

| Layer | Crates |
| --- | --- |
| base | `otto-fs`, `otto-process`, `otto-random`, `otto-storage`, `otto-http-transport` |
| domain | `otto-core`, `otto-transcript`, `otto-redact`, `otto-turn-limits`, `otto-model-catalog`, `otto-deadline`, `otto-workspace`, `otto-config` |
| agent | `otto-context-estimate`, `otto-compaction`, `otto-agent`, `otto-events`, `otto-transcript-view` |
| infra | `otto-config-store`, `otto-session`, `otto-sandbox`, `otto-provider`, `otto-auth`, `otto-usage`, `otto-log`, `otto-herdr` |
| capabilities | `otto-approval`, `otto-tool`, `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`, `otto-model-tools`, `otto-mcp`, `otto-skill`, `otto-memory`, `otto-plugin`, `otto-delivery`, `otto-schedule`, `otto-subagent`, `otto-workflow` |
| application | `otto-assembly`, `otto-controller` |
| interfaces | `otto-http-server`, `otto-http-client`, `otto-acp`, `otto-tui`, `otto-cli` |

`otto-faults` is test support. A production dependency on it must be
`optional = true` and enabled only by a feature that the test allows (today the
`fault-injection` feature of `otto-assembly`), so no shipped build contains it.
Its own dependencies must be in the base layer. `chat-connector/` is an
independent Go ACP client outside the workspace and links no Otto Rust code.

External Rust projects can depend directly on foundation crates without
linking the CLI or starting a server. Use a Cargo `path` dependency on a
checkout, or a `git` dependency pinned to a revision. These packages are not
configured for registry publication. The
[downstream example](../../examples/foundation-consumer/Cargo.toml) has its
own workspace and exercises `otto-core`, `otto-fs`, `otto-storage` and
`otto-workspace`.
Run `make test-foundation-consumer` from the repository root. This checks
source-level reuse at this revision, not API stability across revisions.

## Package boundaries

In every layer, callers import a crate directly (`otto_fs::...`) and no crate
re-exports another. A module that exactly one crate calls lives in that crate.
A crate marked I/O-free uses no filesystem, network, process, environment,
stdio or wall-clock API, and its caller supplies the clock.

### Base: general-purpose libraries

The base layer holds libraries with no Otto domain knowledge. No crate in it
depends on another workspace crate.

- `otto-fs` provides pinned, no-follow POSIX file operations (the `FileDriver`
  contract and the POSIX driver), the confined directory `Root`, Go-style path
  helpers and atomic file publishing.
- `otto-process` holds the registry of child processes that are killed together
  when a session lease is lost (`child_fence`) and the process identity, a pid
  with its start time (`process_identity`).
- `otto-random` returns random bytes from the operating system and lowercase
  hex identifiers built from them (`random_bytes`, `random_hex`, `random_id`).
- `otto-storage` is the SQL layer over SQLite: `Connection`, `Statement`,
  `Rows`, `Transaction`, value conversion, the `SqlDriver` traits, the bounded
  `worker::Worker` and the SQLite driver (`drivers::sqlite`). Domain schemas and
  repositories stay in the crates of their domain.
- `otto-http-transport` is Otto's HTTP infrastructure: the rustls crypto
  provider, shared public address checks and managed TUN resolution (`destination`),
  the `reqwest` client constructors, the SSE parser for provider and
  MCP streams (`sse::parser`) and the framing of the `otto serve` event stream
  (`sse::frame`).

### Domain: contracts, data formats and configuration model

The domain layer holds the ports, the types that cross crate boundaries, the
stored data formats and the configuration model. Its crates are I/O-free except
`otto-workspace`.

- `otto-core` holds Otto's portable contracts: the `Provider`, `ToolExecutor`
  and `Mailbox` ports, the message and tool-definition model, and the approval,
  memory and goal contracts. It also holds the types a contract needs from the
  loop (`AgentError` with `SessionError`, the `Exceeded` and `Stall` outcomes,
  the `HolderControl` pause contract, `inbox`, `RemoteCompaction`) and the
  `RecallRedaction` trait that the `Session` port takes. It depends on no
  workspace crate and is the dependency of most other crates.
- `otto-transcript` holds the transcript record model, its Pi v3 JSONL
  encoding and the `Session` port that stores it: `Session`, `MemorySession`,
  the codec, compaction and fork planning, the versioned `otto.*` records,
  trace building and the `Session` conformance checks (feature `conformance`).
  It depends on `otto-core`.
- `otto-redact` detects and removes secrets and personal data from text at
  process and provider boundaries (`Redactor`, `safetext`, tool-argument
  placeholders, URL userinfo). It depends on `otto-core`.
- `otto-turn-limits` holds the policies that decide when a turn must stop: the
  token, provider-step and active-time budget (`budget`) and the no-progress
  guard (`progress`). It depends on `otto-core`.
- `otto-model-catalog` holds the context-window sizes of known models. It
  depends on no workspace crate.
- `otto-deadline` provides monotonic deadlines and the `Control`
  (`OperationControl`) that one invocation holds. It depends on `otto-core` and
  `tokio` for the time driver, and is a crate of its own so that `otto-core` and
  `otto-agent` take no `tokio` runtime dependency.
- `otto-workspace` holds the identity of a workspace directory and its
  file-access boundary: the confined `Workspace`, the `.git` read-only guard,
  the versioned identity marker, admission of a requested directory and
  workspace path normalization. It depends on `otto-fs` and `otto-random`.
- `otto-config` holds the configuration schema, TOML parsing, layered merge and
  resolution. The caller supplies file text, the home directory, environment
  values and source trust.

Dependencies inside the layer: `otto-transcript`, `otto-redact`,
`otto-turn-limits` and `otto-deadline` depend on `otto-core`, and `otto-config`
depends on `otto-core`, `otto-model-catalog` and `otto-turn-limits`.
`otto-core` does not import `otto-transcript`, `otto-redact` or
`otto-turn-limits`: the outcomes and traits that core contracts name stay in
`otto-core` (`SessionError`, `RemoteCompaction`, `RecallRedaction`, `Exceeded`,
`Stall`, `HolderControl`).

### Agent: the agent loop and its events

The agent layer holds the loop that runs one turn and the pure functions and
event types around it. All its crates are I/O-free.

- `otto-context-estimate` estimates the token size of messages and provider
  requests with a byte-count heuristic.
- `otto-compaction` chooses which history to compact, builds and validates the
  summary request and defines the checkpoint block format. The hooks, turn
  budget, provider calls and session writes of a compaction stay in
  `otto-agent`.
- `otto-agent` is the agent loop: one user message, then provider calls
  alternating with tool calls until the model stops asking for tools, wrapped
  in compaction, memory recall, steering and events.
- `otto-events` defines the JSON schema of one turn event (`WireEvent`), which
  `otto-session` appends to the event log and `otto-http-server` sends over SSE.
- `otto-transcript-view` folds stored history and live turn events into the
  transcript a frontend displays.

Dependencies inside the layer: `otto-compaction` depends on
`otto-context-estimate`, `otto-agent` on `otto-compaction` and
`otto-context-estimate`, `otto-events` on `otto-agent` (it converts the
in-process `Event`) and `otto-transcript-view` on `otto-events`. No crate in
the layer imports a crate above it, and `otto-compaction` never imports
`otto-agent`.

### Infra: implementations of the ports

The infra layer implements the ports of the domain layer and the services that
depend on a concrete resource: files, SQLite, the operating system sandbox, the
network and logs.

- `otto-config-store` reads and writes the configuration files: layered source
  discovery with content-bound executable trust, the compare-and-swap writer,
  the `[sandbox]` table edits and the model change and listing helpers.
- `otto-session` owns session-file persistence: the JSONL session `Store`, its
  writer lease, prepared sessions, listing, fork, archive and delete, the
  `SessionRepository` contract and `failover` (the commit guard that enforces
  the lease). It implements the `Session` port of `otto-transcript`.
- `otto-sandbox` restricts what tools and child processes can access: the
  Seatbelt driver, the unconfined driver, process-group control, environment
  filtering, the read denylist and the write scopes.
- `otto-provider` connects Otto to model providers: the Claude,
  OpenAI-compatible and OpenAI Responses codecs, the HTTP clients, the retry
  arithmetic and the model catalogs. It implements the `Provider` port.
- `otto-auth` implements the ChatGPT sign-in flow and the storage of its
  credentials: the credential file, OAuth PKCE login and token refresh.
  `otto-mcp` reuses its PKCE helpers for MCP OAuth.
- `otto-usage` collects token-usage reports from agent events, persists them in
  a SQLite store and answers aggregate queries.
- `otto-log` writes the process log and the content-free diagnostics file.
- `otto-herdr` reports a session's lifecycle to a Herdr pane.

Dependencies inside the layer: `otto-provider` depends on `otto-auth`. The
other crates depend only on lower layers. `otto-session` and `otto-sandbox` do
not depend on each other: both depend on `otto-workspace`.

### Capabilities: what the model can call, and who decides

The capabilities layer holds the approval authority, the tool port and every
capability the model calls through it.

- `otto-approval` is the approval service: the durable record of requests that
  need a decision, who decides them, the policy, the Bash command parser for
  approval rules and the persisted events (SQLite store).
- `otto-tool` is the tool port: the `Tool` trait, the `Registry` that
  implements `ToolExecutor`, the result and argument helpers, the project trust
  `Guard` and the approval request tools. It imports no tool implementation
  crate.
- `otto-file-tools` holds the `read`, `write` and `edit` tools.
- `otto-shell-tool` holds the `bash` tool, which runs commands through
  `otto-sandbox`.
- `otto-web-tools` holds the `web_fetch` and `web_search` tools.
- `otto-session-tools` holds the `update_plan`, `manage_goal` and `session_info`
  tools and the session scratch directory helper.
- `otto-model-tools` holds the `list_models` tool.
- `otto-mcp` is the MCP client: the JSON-RPC codec, the stdio and HTTP
  transports, OAuth and the per-server `Client`, and it presents each server
  tool as an `otto_tool::Tool`.
- `otto-skill` holds the skill catalog and loader and the `skill` tool.
- `otto-memory` is the host side of the memory service: the client, the content
  guard and the memory tools (`memory_search`, `remember`, `forget`).
- `otto-plugin` holds the plugin package lifecycle: install, trust, disable,
  remove, the package manifest, the guarded MCP server wrapper and the hooks
  runtime.
- `otto-delivery` holds cross-workspace delivery: a bounded handoff of work into
  a new worktree of another repository.
- `otto-schedule` holds scheduled deliveries and reminders: time rules, the
  SQLite store, the `schedule` and timer tools and the worker.
- `otto-subagent` runs sub-agents: definitions, the runner, the task registry,
  the `agent` tools, the SQLite task ledger and crash recovery.
- `otto-workflow` runs durable workflows defined in Argo-style YAML: definitions
  and validation, the engine, the SQLite run store, recovery, the `workflow_*`
  tools and the worker.

Dependencies inside the layer:

- `otto-tool` depends on `otto-approval`.
- `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`,
  `otto-model-tools`, `otto-memory`, `otto-delivery`, `otto-schedule`,
  `otto-mcp`, `otto-skill`, `otto-plugin` and `otto-subagent` depend on
  `otto-tool`.
- `otto-shell-tool`, `otto-mcp`, `otto-schedule` and `otto-subagent` also depend
  on `otto-approval`.
- `otto-skill` depends on `otto-file-tools`.
- `otto-plugin` depends on `otto-skill` and `otto-mcp` (and on `otto-memory`
  only in tests).
- `otto-subagent` depends on `otto-plugin`, `otto-skill` and
  `otto-session-tools`.
- `otto-workflow` depends on `otto-tool` and `otto-approval`.

`otto-mcp` never imports `otto-plugin`: the registry knows the MCP tool name
prefix as `otto_tool::registry::MCP_NAME_PREFIX`. A tool that belongs to a
feature lives in the crate of that feature and is registered by
`otto-assembly`. The `approval_revoke` tool withdraws a pending bash approval
through `otto_tool::approval::RevocableApprovals`, which `otto-shell-tool` implements.

### Application: assembly and session control

- `otto-assembly` is the composition root, a library. It builds one runnable
  agent from resolved configuration, runs the startup phases shared by the CLI
  and serve, and connects `otto-delivery`, `otto-schedule`, `otto-subagent` and
  `otto-usage` to a session.
- `otto-controller` is the session controller shared by the REPL, the TUI,
  `otto serve` and ACP. One `Controller` owns the current session, the runner
  built for it and the admission rule that lets one operation touch them at a
  time. It also owns the use cases the frontends share: approvals, management
  commands, task control, scheduled prompts and the durable turn queue.
  `otto serve` and ACP call `Controller::resolve_shared_approval` to look up
  and wait on the shared approval record before they ask a human.

Dependency inside the layer: `otto-controller` depends on `otto-assembly`, and
`otto-assembly` does not import `otto-controller`. The public API of both
crates is what the crates above them need. Widening an item from `pub(crate)`
to `pub` is how a frontend reaches it, and new frontend code goes into the
frontend crates.

### Interfaces: frontends and the binary

- `otto-http-server` implements the HTTP, JSON and SSE surface behind
  `otto serve`.
- `otto-http-client` is the typed Rust client of `otto serve` over its Unix
  socket.
- `otto-acp` implements the Agent Client Protocol agent server used by
  `otto acp` and an attach relay to a running `otto serve`.
- `otto-tui` is the terminal user interface: the full-screen TUI and the line
  REPL.
- `otto-cli` composes the workspace into the `otto` executable: process
  startup, command-line parsing, dispatch and shutdown.

Dependencies inside the layer: `otto-tui` depends on `otto-http-client`,
`otto-acp` on `otto-http-client` and `otto-http-server`, and `otto-cli` on
`otto-tui`, `otto-acp` and `otto-http-server`. `otto-http-server` and
`otto-http-client` do not import each other, and neither imports `otto-acp`,
`otto-tui` or `otto-cli`. Frontends adapt presentation and transport and do not
reimplement domain behavior. A one-line change in a frontend crate rebuilds and
retests only that crate and the crates that import it.

### Test support: `otto-faults`

`otto-faults` is test-only support for injecting deterministic failures into
the file, publish and SQL contracts (`FaultPlan`, `Fault`, `Rule`, the file,
publish, SQL and crash doubles over `otto-fs` and `otto-storage`) and a
scripted loopback HTTP origin. It depends on `otto-fs` and `otto-storage`.
`otto-assembly` links it only through its `fault-injection` feature and as a
dev-dependency, and other crates take it as a dev-dependency.

## Cross-layer rules

- Test-only items that a dependent crate's tests need are public and gated
  `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`. Dependent
  crates enable the `test-support` feature of `otto-assembly` or
  `otto-controller` in `[dev-dependencies]` and take
  scaffolding from `otto_assembly::fixtures` and, for fixtures that need a
  `Controller`, `otto_controller::fixtures`.
- `otto-assembly/src/startup.rs` is the shared composition root for the CLI and
  serve. Inject domain ports there. CLI-only flag and frontend steps stay in
  `otto_cli::run`.
- A domain's repository implementation (SQLite or file) lives in the domain
  crate. `otto-storage` provides the SQL layer and the SQLite driver.
- The `Tool` trait and the `Registry` are in `otto-tool`, the built-in tools are
  in their own crates, and `otto-assembly` registers them. Scheduling is in
  `otto-schedule`, delivery in `otto-delivery`, sub-agents in `otto-subagent`
  and task control in `otto-assembly`. `otto-tool` imports no tool crate, and
  not `otto-mcp`, `otto-skill`, `otto-memory` or `otto-plugin`: the MCP tool
  adapter (`otto_mcp::tool`), the `skill` tool (`otto_skill::tool`) and the
  memory tools (`otto_memory::tool`) implement the trait from above it.

Use the [ownership map](../code-organization.md) for module entry points rather
than duplicating their inventory here. Dependencies point toward shared
contracts; interfaces belong at actual consumer boundaries, not speculative ones.

File-tool confinement belongs in `otto-file-tools`; Bash delegates to `otto-sandbox`
and starts in the selected workspace. Only explicit sandbox `off` uses direct
execution. Provider HTTP/OAuth and credential persistence remain native.

Chat channel metadata uses `otto_controller::Channel`, passed through admitted HTTP/ACP
turns. Render fixed guidance for supported channels, never client-authored
system instructions. Per-run context applies to every request/retry without
mutating the configured prompt or session history; absent metadata means no
channel context.

Memory consumers use the memory client's bound accessors or the controller
facade. Otto has no built-in memory store and no memory storage domain. Memory
comes only from a plugin source, and the plugin owns review, storage and
forgetting. See the
[memory manual](../manual/memory-and-extensions.md#memory) and the
[decision record](../specs/2026-12-12-remove-builtin-memory-store.md).

## Modules inside `otto-assembly` and `otto-controller`

`crates/assembly/src` holds these modules:

| Module | Owns |
| --- | --- |
| `builder`, `wiring`, `prompt`, `session_resources`, `task_control`, `approval_review`, `sandbox_runtime`, `sandbox_switch`, `workspace_context` | Building one runnable agent from resolved configuration and what a session owns across runner replacement |
| `startup`, `boundary`, `storage` | The startup phases, the secret-redaction boundary and the opening of local storage |
| `mailbox_updates`, `sidecar_mailbox` | The mailbox change signal and the durable mailbox adapter |
| `clock` | The process monotonic clock behind the active-time limit of a turn budget (`pub(crate)`) |
| `fixtures`, `faults` | Compiled only for tests or the `fault-injection` feature; production code never imports them. `faults` holds the doubles that need `otto-assembly` modules (`mcp`, `sandbox`: the fault decorators over `otto_mcp::Transport` and the sandbox driver); the rest is the `otto-faults` crate |

`crates/controller/src` holds `Controller` (`lib.rs`) and the modules of the session lifecycle: `approval`, `approval_control`, `otto_tool`, `management`, `task_control`, `task_observer`, `tasks`, `steering`, `wake`, `turn_queue`, `turn_scheduler`, `scheduled`, `notices`, `channel`, `session_ops`, `session_delete`, `replacement`, `lifecycle`, `retry_safety`, `fixtures` and others listed in the [crate README](../../crates/controller/README.md).

`otto-controller` imports `otto-assembly` and `otto-assembly` does not import `otto-controller`. `crates/cli/tests/crate_dependencies.rs` enforces the direction and `crates/controller/tests/faults_boundary.rs` keeps `fixtures` and `faults` out of production code. `otto_tool.rs` and `retry_safety.rs` are in `otto-controller` because `otto_tool` needs `Controller` and `retry_safety` lists the `approval_queue` tool of `otto_tool`.

## Workspace ownership

`otto_workspace::identity` owns the versioned identity marker, initialized before session
lookup, including serve startup. A directory without a marker gets a new
identity with a random session key; configured memory IDs are adopted once and
conflicts fail.

Use pinned `otto_fs` descriptors, refuse symlinks, serialize changes with the
workspace lock and publish complete markers atomically. Corruption fails
closed. Historical paths record ownership, not execution authority: tool and
approval boundaries remain path-based. Session candidates still validate their
stable directory, file identity and recorded cwd. Never rewrite transcripts
when paths change. Identity UUIDs are not session IDs or process lease epochs.
Forking leaves old state untouched and requires stopped workspace processes.

## Native storage contracts

`otto-storage/src/sql.rs` and `otto-fs/src/files.rs` define
guarantees; drivers implement I/O (the SQLite driver is in
`otto-storage/src/drivers/`, the POSIX driver is `otto-fs/src/posix.rs`);
each domain's repository implementation (schema, SQL and row mappings) is in
its domain module as `sqlite.rs` or `sqlite/` (for example
`otto-approval/src/sqlite.rs`, `otto-usage/src/sqlite.rs`); `otto-storage` cannot import any `otto-assembly` module because it does not depend on `otto-assembly`.
The session store (the `otto-session` crate) is the POSIX counterpart.
`otto-assembly/src/storage.rs` opens
repositories at their local paths and injects domain-owned ports. Storage is
local SQLite (bundled through `rusqlite`) and POSIX session files.

Domain services own validation, state transitions and recovery. Repositories
own atomic mutations, revisions/claims, codecs and schemas. SQL drivers must
validate dialect, immediate serializable transactions, durability and writer
concurrency. An uncertain commit is `CommitUnknown`, not rollback. Never replay
an uncertain external effect. Async session writes preserve append-only Pi v3.

Preserve synchronous domain ports. Adapters that need async I/O may use the
bounded `otto_storage::worker::Worker`; async callers await `call`, while
`call_blocking` requires a multi-thread runtime or a separate blocking thread.
Accepted work is not withdrawn by cancellation; close/drop drain owned work.
Lost acknowledgements retain existing command/receipt and unknown-effect rules.
Run `otto_transcript::conformance::session` and `otto_core::conformance::mailbox` against every implementation
and wrapper, with reopen support for durable state.

## Core contracts

- Use neutral model validation and owned `Clone` values. Both `MemorySession`
  and native `Store` enforce validation and tool-call/result sequencing on
  append. Transient messages may lack IDs/timestamps; Pi codec restrictions
  stay in the Pi codec. Update ownership tests for new fields.
- `Response::message` owns finish reason and usage. Missing usage differs from
  explicitly reported zero; cached-input presence is separately tracked.
  Preserve both distinctions through events, persistence and aggregates.
  `Usage.input_tokens` includes cache reads and writes. Optional
  `cache_write_input_tokens` and its `cache_write_1h_input_tokens` subset retain
  missing versus zero; aggregate them only across complete reports. Claude's
  cumulative SSE counters are disjoint and replace prior counts on updates.
  Pi assistant/checkpoint details preserve optional counts that mandatory Pi
  zeroes cannot represent; any duplicate counts must agree with Pi usage.
  Old serialized usage remains readable; Rust callers constructing `Usage`
  literals must supply optional fields or use `..Default::default()`.
- Usage storage contains content-free records only, never prompts, responses,
  tool bodies or opaque context. Logical calls, transport attempts and token
  reports are distinct counts. Frontends query the shared API.
- Typed `ContextMetadata` owns associations; use `task_id`, with text parsing
  only for legacy history. Preserve append-only Pi v3 and optional namespaced
  metadata; never invent missing historical fields.
- Custom entries are not ordinary model context. `append_custom` implementors
  explicitly write or drop entries. Provider-owned compaction is returned only
  to its producer, never projected as UI/model text. Turn and provider-call
  records remain versioned and redacted; their codecs live in
  `otto-transcript/src/{turn,provider_call,memory_recall}.rs`. Memory recall
  records and checkpoint memory fields hold record IDs and revisions only.
- Interrupted calls distinguish possible execution from known nonexecution.
  Recovery uses typed operation facts and tool-owned retry safety, never tool
  names or output text. Automatically replay only genuine read-only effects;
  uncertain effectful operations require reconciliation.
- Inputs flow through the mailbox port. Keep admission, ordering, cancellation,
  steering and wake behavior shared across frontends. A definite pre-commit
  failure exposes no new entry; an uncertain commit retains the entry, and a
  failed acknowledgement or atomic drain retains the prior queue for retry.
  Durable inboxes and session wrappers must retain the same conformance
  guarantees. A step interrupt
  with queued guidance continues the same turn, not a new turn; pending approval
  refuses interruption. Failed partial provider fragments do not become history,
  and stopped tools retain their real effect certainty rather than becoming
  safe to replay.

The executable contracts and tests beside `agent`, `session`, `mailbox` and
native `operation` own detailed record shapes and state machines. Changes to
those contracts update codecs, compatibility tests and consumers together.

## Provider retry boundary

`otto-provider/src/retry.rs` owns budget/backoff arithmetic; provider adapters own transient-error
classification and retry safety. The current native adapters deliberately retry
some dispatched requests even when provider work or billing may repeat. This
is not an exactly-once guarantee and does not authorize replay of Otto tools.

- OpenAI-compatible uses at most four attempts, with jittered delays bounded by
  1/2/4 seconds and a numeric `Retry-After` capped at 30 seconds. Connection failures, selected
  transient transport interruptions and model-output idle timeouts can retry;
  transport interruptions and idle timeouts may retry after partial output.
  HTTP 429/503 retries require no visible model output.
- Claude uses the same four-attempt policy for connection failures, transport
  interruptions, model-output idle timeouts and HTTP 429/503/529 (`overloaded_error`)
  before any output. Thinking deltas restart its idle timeout even when their
  text is omitted; `ping` events do not.
- ChatGPT uses at most seven attempts with delays capped at 30 seconds. Its
  owned transient HTTP/stream/transport classes can retry after partial output.
- Failed fragments never enter assistant history or authorize tool execution.
  Retry events reset pending stream presentation. Deadlines/cancellation still
  bound the logical call, and lost transport does not prove no provider effect.

See `otto-provider/src/{openaicompat,chatgpt,claude}.rs` and their adjacent retry tests for exact
classifiers; do not generalize one adapter's policy to another endpoint.

Provider/MCP **keyed idempotency remains a separate design approval gate**.
Before implementing it, approve the concrete trusted adapter/extension schema,
receiver deduplication and retention semantics, request/key binding, and unknown
outcome reconciliation. Without a supported receiver contract, retain
`NonIdempotent` behavior rather than inventing an external capability.

## Lifecycle and frontend contracts

Lifecycle and task/authentication capabilities belong in `otto-controller`, not UI code.
`otto-controller/src/lifecycle.rs` owns Controller transitions: `Open` carries an idle,
reserved-wake or active admission; `CloseRequested` retains only an active
admission; `Disposing` gives one caller cleanup ownership; `Closed` retains
the cleanup result. Admission generations reject stale releases and replacement
commits. Reserve a wake atomically with admission, and change it to active before
executing it. Dropping a reservation releases it; requesting close revokes an
unstarted reservation and defers disposal until active work releases admission.
`request_close` only rejects admission and requests shutdown; it never disposes
resources itself. Disposal runs outside the Controller mutex, and concurrent
`close` callers wait for the same result.

`otto-session/src/lease/phase.rs` owns the phase of a writer lease: `Held`,
`Released`, `Superseded` or `Fenced { reason }`, behind one mutex that is never
held across file I/O. The transitions are `Held` to `Released`, `Superseded` or
`Fenced`, and `Superseded` to `Fenced`; `Released` and `Fenced` never change.
Each transition method returns whether it moved the phase, and the keeper stops
the process only when `Held` or `Superseded` moved to `Fenced`, so a decision
that raced a release is a no-op. `check` reads the error text from the phase.

The rules of the turn scheduler that `otto serve` and local ACP share (queue limit,
duplicate input ids, restore, wake retries, cancel, locks) are in the
[turn scheduling contract](contracts.md#turn-scheduling-contract).

A local ACP session runs its turns through one `otto_controller::TurnScheduler`
(`otto-acp/src/local_host.rs` implements its `TurnHost`). The scheduler's state
covers a whole turn, so a prompt claim, a queued prompt and a wake turn exclude
each other. `session/prompt` claims the session with `claim_when_idle` after
steering admission, `/queue` calls `enqueue`, and `session/cancel` calls
`cancel_all`, which clears the journal before the queue and cancels the running
turn even when the journal fails. A wake turn discards its events and denies
every approval because no request owns it. `otto-acp/src/prompt_slot.rs` is left
with the attached session's admission: its activity is `Idle` or `Prompt(token)`,
and cancellation signals the prompt and follow-up tokens, but only their
completion releases the slot.

`otto-http-server/src/session_activity.rs` owns HTTP session admission: `Open` or
`Closing`, the latest turn, which status and SSE replay read but which does not
authorize new execution, the waiting approval and the decided approval ids.
Closing is permanent: a close seals admission and cancels what runs, and no
completion reopens it. Which turn, compaction or wake turn runs, and which
inputs wait, belongs to the session's `otto_controller::turn_scheduler::TurnScheduler`,
one per open session, created in `Server::register`. A direct turn
(`queue: false`) and a compaction hold a `Claim` for as long as they run, and
`queue: true` calls `enqueue`. The scheduler runs queued turns and wake turns
on its own task, restores the saved queued turns when the session opens,
retries failed wake turns and checks for notifications after every turn and
compaction. `otto-http-server/src/turn_runner.rs` implements its `TurnHost` as
`ServeHost`, whose handle is the `Arc<Turn>` the routes read. The session
mutex and the scheduler's mutex are separate. Code holding the session mutex
may call `claim`, `enqueue`, `snapshot` and `changes`, because the only host
method they call is `changed`, which bumps the status version and takes no
lock. `cancel_item`, `cancel_all` and `close` call `discarded`, so they run
without the session mutex.

`otto-tui/src/tui/app/queued_input.rs` owns the TUI input queued while a
turn or a write is running. The value is `None`, `Command(text)` for a slash
command, `Prompt(text)` for a prompt without a local input record, or
`LocalPrompt { text, input_id }` for a prompt with one. Only `LocalPrompt`
holds an input id, so a withdrawal or delivery updates that record and no other
variant can reuse it. A session change clears the whole value. The delivery of a
dequeued prompt travels in the returned action (`Action::QueuedPrompt` or
`Action::LocalPrompt`) instead of being stored between calls.

The attached TUI's connection owns its status stream while connected. Its
transport request is idle, reading, sending, reconnecting or canceling; a send
owns any deferred cancellation intent. Disconnect drops replaceable reads and
retains send/cancel ownership until settlement. Session, epoch and transcript
checks fence result adoption, and reconnect publishes connected state only
after authoritative reload of the same session. Normal exit drains owned requests,
including a cancellation produced by a completed send. Following a turn and
running compaction remain independent activities.

The Go connector's per-chat queue ownership is `Idle`, `Switching`, `Working`
or `Stopping`, with transitions under the chat mutex. A worker retains ownership
through session-lock waits, prompt execution and reply delivery. `/stop` clears
the existing queue and requests cancellation without releasing that worker;
later arrivals can queue and start with fresh stop state when dequeued.
`/use` owns `Switching` through session loading and binding publication and
releases it on success or failure. Approval and task-control workers retain
their independent ownership and generations.

Connector task control has `Idle`, `Active` and `Draining` phases. A task record
binds session, generation, cancellation and queued controls; its worker handle
owns that record and a completion channel. Main-task completion drains control
replies before releasing its task. `/stop` revokes routing and cancels the task,
while captured workers retain ownership until their work and admitted replies
settle. Stale completion can close only its own worker and cannot clear a newer
task's queue or wait on its worker. Natural control remains available during
draining; `/steer` requires Active. All transitions run under the chat mutex.

Connector approval dialogue is idle when no record is attached. Each running
record binds session, generation, FIFO input, cancellation and completion, and
retains ownership through RPC and reply delivery. Routing uses the live prompt's
session, or the saved chat binding for background approvals. `/stop` or a session
replacement cancels and detaches the record; stale results and completion affect
only their captured record. Empty-queue completion detaches under the chat mutex
so the next enqueue starts a fresh worker. Shutdown rejects new input and drains
admitted dialogue workers before closing the agent. Dialogue never grants tool
permission; existing decision commands and cards remain the authority.

`otto-core/src/goal.rs` owns the goal phase. A goal is `Draft`, `Open`,
`Achieved`, `Failed` or `Cancelled`; `Open` carries an execution (`Ready`,
`AwaitingUser`, `WaitingChildren` with its non-empty child ids, `Paused`,
`Blocked`, `Interrupted`, `RetryExhausted` or `BudgetExhausted`), `Achieved`
carries one evidence entry per criterion, and `Failed` and `Cancelled` carry a
required note. The fields are private, and every writer (`manage_goal` and the
agent loop) changes the phase through the transition methods, which check the
current phase and the length and count bounds. The `otto.goal` entry and the
model-visible snapshot keep the flat record with `status`, `execution`, `note`,
`evidence` and `waiting_children`; deserialization rejects any combination the
phases cannot represent. A turn's goal correction is `NotSent`, `Queued` or
`Sent`.

Session replacement must preserve shared state and admitted work; avoid
frontend-specific execution paths. `otto-assembly/src/session_resources.rs` owns one
session's inbox, tasks, timers, output leases, MCP connections and
notification binding. Runner replacement for model/thinking changes or a
background MCP swap borrows these resources; it must not close them or cancel
existing children. Children retain their original executor, while new calls
use the replacement. The child concurrency semaphore belongs to the shared
task registry, so replacement cannot multiply the session's parallelism limit.

`SharedSession::close`/`close_resources` own teardown. Closing only a runner is
not closing its session. Keep append-only history and recoverable operation
facts separate from transient presentation.

Approval presentation is not authority: use the shared decision service and
exact request/version checks described in [contracts](contracts.md#unified-approval-contract).
Authentication captures startup credentials; changing those requires restart.
Model switches refresh backend state even when saving the default fails.
Frontends never persist credentials themselves.
