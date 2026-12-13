# Architecture

[Development guide](../development.md) · [Code ownership map](../code-organization.md)

## Package boundaries

- `otto-core` owns portable contracts: the `Provider`, `ToolExecutor` and
  `Mailbox` ports, the message and tool-definition model, approval, memory and
  goal contracts, and the types a contract needs from the loop (`AgentError`
  with `SessionError`, the `Exceeded` and `Stall` outcomes of `budget` and
  `progress`, the `HolderControl` pause contract, `inbox`, the `RemoteCompaction`
  value) and the `RecallRedaction` trait that the `Session` port takes. It must
  remain I/O-free: no filesystem, network, process, environment,
  stdio or wall-clock access. Provider-specific wire types are in `otto-provider`
  (`codec`), behind the neutral provider contract. The
  [crate architecture plan](../specs/2026-12-13-crate-architecture.md) describes
  the split.
- `otto-agent` owns the agent loop (turns, the compaction orchestration, memory recall, steering,
  events). It depends on `otto-compaction`, `otto-context-estimate`, `otto-core`, `otto-redact`, `otto-transcript` and `otto-turn-limits` and is I/O-free.
  `otto-compaction` chooses which history to compact and builds and validates the summary request and its checkpoint block format, and `otto-context-estimate` estimates token sizes. Both are I/O-free, and neither imports `otto-agent`. The hooks, turn budget, provider calls and session writes of a compaction stay in `otto-agent`. `otto-config` owns the
  configuration schema, parsing, layered merge and resolution, and depends on
  `otto-core`, `otto-model-catalog` and `otto-turn-limits`. `otto-events` owns the JSON schema of turn events
  (`WireEvent`), which `otto-session` persists in the event log and
  `otto-http-server` sends over SSE. `otto-transcript-view` folds history and
  those events into the transcript a frontend displays. The SSE frame is in
  `otto-http-transport` and the `McpServer` row of `GET /v1/sessions/{id}/mcp`
  in `otto-mcp`. `otto-http-server`, `otto-http-client`, `otto-acp` and
  `otto-tui` import them, and the server and the client do not import each
  other. Callers import `otto_agent::...`, `otto_config::...`, `otto_events::...`
  and `otto_transcript_view::...`; no crate re-exports them.
- `otto-fs` holds the pinned POSIX file driver (with its `FileDriver`
  contract), the confined directory `Root`, Go-style path helpers and atomic
  publication. `otto-process` holds the registry of child processes to kill
  when a session lease is lost (`child_fence`) and the process id with its
  start time (`process_identity`). `otto-random` holds random bytes and
  lowercase hex identifiers from the operating system (`random_bytes`,
  `random_hex`, `random_id`). `otto-http-transport` holds Otto's HTTP
  infrastructure: TLS provider selection with the `reqwest` client
  constructors, the SSE parser for provider and MCP streams (`sse::parser`)
  and the framing of the `otto serve` event stream (`sse::frame`). `otto-log` holds the process log and
  the diagnostics file. `otto-herdr` holds the Herdr pane reporting. They have
  no domain knowledge. `otto-fs`, `otto-process`, `otto-random` and `otto-http-transport`
  depend on no workspace crate, `otto-herdr` on `otto-agent` and `otto-core`, and `otto-log` on
  `otto-core`, `otto-fs`, `otto-random` and `otto-redact`. `otto-assembly` and the crates above it import them
  as `otto_fs::...`, `otto_process::...`, `otto_random::...`, `otto_http_transport::...`,
  `otto_log::...` and `otto_herdr::...`; `otto-assembly` does not re-export them.
  A module that exactly one crate calls lives in that crate.
- `otto-storage` holds the SQL layer over SQLite: `Connection`, `Statement`,
  `Rows` and `Transaction`, value conversion (`IntoValue`, `Params`), the
  `SqlDriver`, `SqlConnection`, `SqlStatement` and `SqlRows` traits, the
  bounded `worker::Worker` and the SQLite driver (`drivers::sqlite`). It
  depends on no workspace crate. Domain schemas and repositories stay in the
  domain modules of `otto-assembly`. `otto-assembly` and the crates above it import it as
  `otto_storage::...`; `otto-assembly` does not re-export it.
- `otto-workspace` holds the identity of a workspace directory and its
  file-access boundary: the confined `Workspace` and the `.git` read-only guard
  (`confined`, `git_read_only`), the versioned identity marker with its move
  history (`identity`), admission of a requested directory (`admission`) and
  workspace path normalization and the identity lock (`path`). It depends on
  `otto-fs` and `otto-random` only. Callers import `otto_workspace::...`; no
  crate re-exports it.
- `otto-turn-limits` holds the policies that decide when a turn must stop: the
  token, provider-step and active-time budget (`budget`: `BudgetPolicy`,
  `RootBudget`, `TurnBudget`, `BudgetScope`, the clock and `Holder`,
  `SessionBudgetCell`) and the no-progress guard (`progress`: `ProgressPolicy`,
  `ProgressGuard`). It depends on `otto-core` and `serde_json`. The outcomes
  that core contracts carry (`Exceeded`, `Stall`) and the pause handle
  (`HolderHandle`, `UserPause`, the `HolderControl` trait that `Holder`
  implements) stay in `otto_core::budget` and `otto_core::progress`, so core
  does not import this crate. Callers import `otto_turn_limits::...`; no crate
  re-exports it.
- `otto-transcript` holds the transcript record model, its Pi v3 JSONL
  encoding and the `Session` port that stores it: `Session`, `MemorySession`,
  the codec (`pi`, `codec`, `context`), compaction and fork planning, the
  versioned `otto.*` records (`turn`, `plan`, `operation`, `memory_recall`,
  `provider_call`, `remote_compaction`), trace building (`trace`) and the
  `Session` conformance checks (feature `conformance`). It depends on
  `otto-core` and external crates. The items that core contracts name stay in
  `otto-core`: `session_error::SessionError`, `remote_compaction::RemoteCompaction`
  and `redaction::RecallRedaction`, so core does not import this crate.
  Callers import `otto_transcript::...`; no crate re-exports it.
- `otto-model-catalog` holds the context-window sizes of known models
  (`ModelLimits`, `resolve_model_limits`). It depends on no workspace crate.
  `otto-config` and `otto-provider` import it as `otto_model_catalog::...`; no
  crate re-exports it.
- `otto-redact` detects and removes secrets and personal data from text at
  process and provider boundaries: the `Redactor` (`redactor`), deterministic
  text canonicalization (`safetext`), the reserved-placeholder contract for tool
  arguments (`tool_arguments`) and URL userinfo extraction (`urlprivacy`). It
  depends on `otto-core` and implements `otto_core::redaction::RecallRedaction`
  for the `Redactor`, so core does not import it. Callers import
  `otto_redact::...`; no crate re-exports it.
- `otto-session` holds session files: the JSONL session
  `Store`, its writer lease, prepared sessions, listing, fork, archive and
  delete, the `SessionRepository` contract with the POSIX implementation, the
  `Origin` of a turn and `failover` (the commit guard that enforces the lease at tool
  calls, and the process-wide writer registry). It depends on `otto-core`, `otto-transcript`, `otto-fs`, `otto-process`,
  `otto-random`, `otto-redact`, `otto-events` and `otto-workspace` (tests also on `otto-faults`) and never on `otto-assembly`; its `test-support`
  feature adds test accessors. `otto-assembly` and the crates above it import it as
  `otto_session::...`; `otto-assembly` does not re-export it.
- `otto-sandbox` restricts what tools and child processes can access: the
  Seatbelt driver, the unconfined driver, process-group control, environment
  filtering, the read denylist and write scopes. It depends on
  `otto-fs`, `otto-process`, `otto-redact` and `otto-workspace` (the Seatbelt profile reads
  `otto_workspace::identity::READ_ONLY_PATHS`) and never on `otto-session` or
  `otto-assembly`.
  Editing the `[sandbox]` table of the configuration file is in `otto-config-store`
  (`sandbox_edit`). `otto-assembly` and the crates above it import it
  as `otto_sandbox::...`; `otto-assembly` does not re-export it.
- `otto-config-store` loads and writes configuration files: layered source
  discovery with content-bound executable trust (`layered`), the
  compare-and-swap writer, the `[sandbox]` table edits (`sandbox_edit`) and the
  model change and model listing helpers. It depends on `otto-config`,
  `otto-fs`, `otto-random` and `otto-workspace`, and never on `otto-assembly`. Callers import
  `otto_config_store::...`; no crate re-exports it. Its `test-support` feature
  exposes `layered::set_trust`.
- `otto-approval` holds the durable approval authority: `Service`, policy, the
  Bash command parser for approval rules (`shell`), the `ReviewProvider`
  contract, the repository port and its SQLite store. It depends on
  `otto-config`, `otto-config-store`, `otto-core`, `otto-process`,
  `otto-session` and `otto-storage`. Callers import `otto_approval::...`.
- `otto-tool` is the tool port: the `Tool` trait, the `Registry`, the result and
  argument helpers, the project trust `Guard` and the approval request tools. It
  depends on `otto-approval`, `otto-config-store`, `otto-sandbox`,
  `otto-session`, `otto-workspace` and the lower crates, and on no tool
  implementation crate. Callers import `otto_tool::...`. Its `test-support`
  feature exposes `testutil`. The `approval_revoke` tool withdraws a pending bash
  approval through `approval::RevocableApprovals`, which `otto-shell-tool`
  implements.
- `otto-file-tools` holds the `read`, `write` and `edit` tools,
  `otto-shell-tool` the `bash` tool (its `test-support` feature exposes the
  test constructor `BashTool::new`), `otto-web-tools` the `web_fetch` and
  `web_search` tools, `otto-session-tools` the `update_plan`, `manage_goal` and
  `session_info` tools and the session directory helper, and `otto-model-tools`
  the `list_models` tool. Each depends on `otto-tool` and the lower crates it
  uses. Callers import `otto_file_tools::...` and so on.
- `otto-mcp` holds the MCP client: the JSON-RPC codec, the stdio and HTTP
  transports, OAuth, the per-server `Client`, `Servers` and `McpTool`. It
  depends on `otto-tool` and never on `otto-plugin`: the registry knows the
  tool name prefix as `otto_tool::registry::MCP_NAME_PREFIX`. Callers import
  `otto_mcp::...`. The composition `otto_assembly::wiring::mcp_connect` stays in
  `otto-assembly`.
- `otto-skill` holds the skill catalog and loader and the `skill` tool. It
  depends on `otto-tool`, `otto-file-tools` and the lower crates. Callers import
  `otto_skill::...` and `otto_skill::tool::...`.
- `otto-memory` holds the memory service client, the content guard, the scope
  rule and the memory tools. It depends on `otto-tool` and the lower crates.
  Callers import `otto_memory::...` and `otto_memory::tool::...`.
- `otto-plugin` holds plugin install, trust, revocation, the package manifest,
  the guarded MCP server wrapper and the hooks runtime. It depends on
  `otto-skill`, `otto-tool`, `otto-mcp`, `otto-config-store` and the lower
  crates, and on `otto-memory` only in tests. Callers import
  `otto_plugin::...`. Its `test-support` feature exposes
  `plugin_package::Fixture`. Tests that need the runtime composition stay in
  `otto-assembly` or `otto-controller`.
- `otto-provider` connects Otto to model providers: the Claude, OpenAI-compatible
  and OpenAI Responses wire codecs (`codec`), the HTTP clients, the model
  catalog and retry arithmetic. The ChatGPT client takes its tokens from
  `otto-auth`. It depends on `otto-auth`, `otto-config`, `otto-core`, `otto-http-transport`, `otto-model-catalog` and `otto-redact` and never
  on `otto-assembly`. `otto-assembly` and the crates above it import it as
  `otto_provider::...`; `otto-assembly` does not re-export it.
- `otto-auth` holds the ChatGPT sign-in flow and the storage of its credentials:
  the credential file (`Credentials`, `load`, `write_secret_file`), the OAuth
  PKCE login (`login`, `oauth`), token refresh (`TokenSource`) and the login
  `Service`. `otto-mcp` reuses its PKCE helpers, loopback listener and file
  writer for MCP OAuth. It depends on `otto-http-transport`, `otto-random` and
  `otto-redact` and never on `otto-provider`. Callers import `otto_auth::...`.
  Its `test-support` feature exposes `Service::with_flow`,
  `TokenSource::with_endpoint` and `expiry`.
- `otto-usage` holds usage collection (`Collector`, `Sink`, the usage records)
  and the SQLite usage store with its aggregate queries (`UsageRepository`). It
  depends on `otto-core`, `otto-agent` and `otto-storage`. Callers import
  `otto_usage::...`. Its `test-support` feature exposes `Store::open_in_memory`.
- `otto-deadline` holds `Deadline` and `Control` (the `OperationControl` of one
  invocation). It depends on `otto-core` and `tokio` (time driver). It is a
  crate of its own because `otto-core` and `otto-agent` take no `tokio` runtime
  dependency and both `otto-assembly` and `otto-subagent` need it. The Go-style
  spelling of elapsed times, `round_to_seconds`, is `otto_core::duration_text`.
- `otto-delivery` holds cross-workspace delivery (receipts, worktree plan, the
  `start_delivery_task` tool). It depends on `otto-tool`, `otto-sandbox`,
  `otto-workspace`, `otto-process` and the lower crates, and never on
  `otto-assembly`. Callers import `otto_delivery::...`. Its `test-support`
  feature exposes a test-only helper of the receipt store.
- `otto-schedule` holds scheduled delivery (time rules, the SQLite store, the
  `schedule` and timer tools, the worker). It depends on `otto-tool`,
  `otto-approval`, `otto-session` and the lower crates, and never on
  `otto-assembly`: the worker takes a `PromptRunner` and a `Sink`, and
  `Reminders` takes the session mailbox, from the caller. Callers import
  `otto_schedule::...`. Its `test-support` feature exposes a test-only helper of
  `Reminders`.
- `otto-subagent` holds sub-agents: definitions and the catalog, the runner, the
  task registry, the `agent` tools, the SQLite task ledger and crash recovery.
  It depends on `otto-tool`, `otto-skill`, `otto-plugin`, `otto-usage`, `otto-deadline` and
  the lower crates, and never on `otto-assembly`: the session, mailbox and
  parent-fork builders, the provider, the parent tools and the shared budget
  cell are fields of `runner::Config`, which `otto_assembly::wiring` fills. Callers
  import `otto_subagent::...`. Its `test-support` feature exposes `doubles`
  (the scripted provider, stub tools, a test `Config`).
- `otto-faults` is test support: the fault vocabulary (`FaultPlan`, `Fault`,
  `Rule`), the file, publish, SQL and crash doubles over `otto-fs` and
  `otto-storage`, and the scripted HTTP origin server. It depends on
  `otto-fs` and `otto-storage` (and on `otto-http-transport` in its tests) and never on `otto-assembly`. `otto-assembly` links it only
  through its `fault-injection` feature and as a dev-dependency, `otto-controller` and the frontend
  crates as dev-dependencies, so no shipped build contains it. `otto-assembly` does not
  re-export it.
- `otto-assembly` is the composition root, a library. It builds one runnable agent
  from resolved configuration, runs the startup phases and connects
  `otto-delivery`, `otto-schedule`, `otto-subagent` and `otto-usage` to a session.
  `otto-controller` is the session lifecycle controller, a library that imports
  `otto-assembly`. It owns the use cases shared by the frontends. Frontends adapt
  presentation and transport rather than reimplementing domain behavior.
- `otto-http-client` (the HTTP client of `otto serve`), `otto-http-server` (HTTP
  serve frontend), `otto-acp` (ACP stdio and attach frontends), `otto-tui`
  (the terminal user interface: the full-screen TUI and the line REPL) and
  `otto-cli` (the `otto` binary and composition root) are separate packages. Dependencies are one-way:
  `otto-core` <- `otto-transcript`, `otto-turn-limits` <- `otto-agent`, `otto-config`, `otto-approval`, `otto-subagent`, `otto-assembly`,
  `otto-model-catalog` <- `otto-config`, `otto-provider`,
  `otto-http-transport`, `otto-random` and `otto-redact` <- `otto-auth` <- `otto-provider`, `otto-mcp`,
  `otto-core` and `otto-transcript` <- `otto-context-estimate`,
  `otto-context-estimate`, `otto-core`, `otto-redact` and `otto-transcript` <- `otto-compaction` <- `otto-agent`,
  `otto-core` <- `otto-config`,
  `otto-agent` and `otto-transcript` <- `otto-events` <- `otto-transcript-view`, `otto-session`,
  `otto-transcript-view` <- `otto-subagent`, `otto-acp`, `otto-tui`,
  `otto-fs` and `otto-random` <- `otto-workspace`,
  `otto-events` and `otto-core` and `otto-fs` and `otto-process` and `otto-workspace` <- `otto-session`,
  `otto-core` and `otto-fs` and `otto-process` and `otto-workspace` <- `otto-sandbox`,
  `otto-config` and `otto-fs` and `otto-workspace` <- `otto-config-store` <- `otto-approval` <- `otto-tool` <- `otto-mcp`, `otto-delivery`, `otto-schedule`, `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`, `otto-model-tools`, `otto-memory` <- `otto-skill` <- `otto-plugin` <- `otto-subagent` <- `otto-assembly`,
  `otto-agent` and `otto-core` and `otto-storage` <- `otto-usage` <- `otto-subagent`, `otto-assembly`,
  `otto-core` <- `otto-deadline` <- `otto-subagent`, `otto-assembly`,
  `otto-core` and `otto-fs` and `otto-random` <- `otto-log` <- `otto-assembly`,
  `otto-agent` and `otto-core` <- `otto-herdr` <- `otto-assembly`, `otto-controller`,
  `otto-http-transport` and `otto-process` and `otto-random` and `otto-storage` <- `otto-assembly`,
  `otto-fs` and `otto-storage` <- `otto-faults` <- `otto-assembly` (feature and tests only), and
  `otto-assembly` <- `otto-controller` <- {`otto-http-client`, `otto-http-server`};
  `otto-assembly`, `otto-controller`, `otto-http-server` and `otto-http-client` <- `otto-acp`;
  `otto-assembly`, `otto-controller` and `otto-http-client` <- `otto-tui`;
  every crate <- `otto-cli`. A crate never imports one that
  depends on it. `otto-http-client` does not import `otto-http-server`,
  `otto-acp`, `otto-tui` or `otto-cli`, `otto-http-server` does not import `otto-acp`,
  `otto-tui` or `otto-cli`, and `otto-tui` does not import `otto-cli`. A one-line
  change in a frontend crate rebuilds and retests only that crate and the
  crates that import it, not the `otto-assembly` or `otto-controller` library test binaries.
- External Rust projects can depend directly on the foundation crates without
  linking the CLI or starting a server. Use a Cargo `path` dependency on a
  checkout, or a `git` dependency pinned to a revision; these packages are
  not configured for registry publication. The [downstream example](../../examples/foundation-consumer/Cargo.toml)
  has its own workspace and exercises `otto-fs`, `otto-storage`
  and `otto-workspace`. Run `make test-foundation-consumer`
  from the repository root. This checks source-level reuse at this revision,
  not API stability across revisions.
- The public API of `otto-assembly` and `otto-controller` is what the crates above them need. Widening an item
  from `pub(crate)` to `pub` is how a frontend crate reaches it; new frontend
  code goes into the frontend crates, not into either crate.
- Test-only items that a dependent crate's tests need are public and gated
  `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`. Dependent
  crates enable `otto/test-support` in `[dev-dependencies]` and take
  scaffolding from `otto_assembly::fixtures` and, for fixtures that need a `Controller`, `otto_controller::fixtures`.
- `otto-assembly/src/startup.rs` is the shared composition root for the CLI and serve.
  Inject domain ports there. CLI-only flag/frontend steps stay in
  `otto_cli::run`.
- `chat-connector/` is an independent Go ACP client; it links no Otto runtime
  code.

### Modules inside `otto-assembly` and `otto-controller`

`crates/assembly/src` holds these modules:

| Module | Owns |
| --- | --- |
| `builder`, `wiring`, `prompt`, `session_resources`, `task_control`, `approval_review`, `sandbox_runtime`, `sandbox_switch`, `workspace_context` | Building one runnable agent from resolved configuration and what a session owns across runner replacement |
| `startup`, `boundary`, `storage` | The startup phases, the secret-redaction boundary and the opening of local storage |
| `mailbox_updates`, `sidecar_mailbox` | The mailbox change signal and the durable mailbox adapter |
| `fixtures`, `faults` | Compiled only for tests or the `fault-injection` feature; production code never imports them. `faults` holds the doubles that need `otto-assembly` modules (`mcp`, `sandbox`: the fault decorators over `otto_mcp::Transport` and the sandbox driver); the rest is the `otto-faults` crate |

`crates/controller/src` holds `Controller` (`lib.rs`) and the modules of the session lifecycle: `approval`, `approval_control`, `otto_tool`, `management`, `task_control`, `task_observer`, `tasks`, `steering`, `wake`, `turn_queue`, `scheduled`, `notices`, `channel`, `session_ops`, `session_delete`, `replacement`, `lifecycle`, `retry_safety`, `fixtures` and others listed in the [crate README](../../crates/controller/README.md).

`otto-controller` imports `otto-assembly` and `otto-assembly` does not import `otto-controller`. `crates/cli/tests/crate_dependencies.rs` enforces the direction and `crates/controller/tests/faults_boundary.rs` keeps `fixtures` and `faults` out of production code. `otto_tool.rs` and `retry_safety.rs` are in `otto-controller` because `otto_tool` needs `Controller` and `retry_safety` lists the `approval_queue` tool of `otto_tool`.

Rules:

- When a lower crate needs an item from a higher one, move the type or contract
  down to the lowest crate that uses it, or define a trait in the lower crate
  and pass the implementation in from the higher one. Do not import upward.
- The `Tool` trait and the `Registry` are in `otto-tool`. The built-in tools are
  in `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`,
  `otto-session-tools` and `otto-model-tools`, and `otto-assembly` registers them. A
  tool that belongs to a feature lives in that feature's crate or module and
  is registered by `otto-assembly`: scheduling in `otto-schedule`, delivery in `otto-delivery`,
  sub-agents in `otto-subagent`, task control in `otto-assembly`.
  `otto-tool` imports no tool crate, neither `otto-mcp`, `otto-skill`, `otto-memory` nor `otto-plugin`. The MCP tool
  adapter (`otto_mcp::tool`), the `skill` tool (`otto_skill::tool`) and the memory tools
  (`otto_memory::tool`) implement the trait from above it.
- A domain's repository implementation (SQLite or file) lives in the domain
  crate. `otto-storage` provides the SQL layer and the SQLite driver.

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
  stay in the session layer. Update ownership tests for new fields.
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
  before any output.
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

`otto-acp/src/prompt_slot.rs` owns connection-local prompt admission. Its activity
is `Idle`, `Prompt(token)` or `Wake(token)`; the occupied states carry the token
that cancellation signals. Admission, wake handoff and release transition under
the same slot mutex. Cancellation clears queued prompts and signals active,
waiting and follow-up tokens, but only the active owner's completion releases
the slot. Queue draining and ordered follow-up admission remain separate from
activity; saved inputs retain their deduplication and recovery ordering.

`otto-http-server/src/session_activity.rs` owns HTTP session arbitration. Activity is
`Idle`, `Turn(handle)` or `Compacting(token)`; admission is `Open` or `Closing`.
Closing retains active cancellation ownership until completion, and completion
never reopens admission. The latest turn is retained separately for status and
SSE replay; it does not authorize new execution. Start, completion and close
transitions run under the session mutex. Pending/restored queues, approval waits
and input receipts keep their own ordering and identity contracts; recovery
wakes still run before restored prompts.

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
