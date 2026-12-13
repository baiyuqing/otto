# Code organization

This page is a map for contributors: where a behavior lives, which layer owns
it, and which entry point to start from. It complements the detailed contracts
in the [development guide](development.md); that guide is the canonical source
for invariants and implementation constraints. Before broad searches or edits,
route work through the [contributor quickstart](development/quickstart.md) and
use this map for the owning crate, entry point and dependency direction.

## Crate routing

| Change | Owner and starting point |
| --- | --- |
| I/O-free contracts and formats | [`otto-core`](../crates/core/AGENTS.md) |
| Agent loop | [`otto-agent`](../crates/agent/AGENTS.md), `src/lib.rs` |
| Choosing which history to compact, building and validating the summary request, the checkpoint block format | [`otto-compaction`](../crates/compaction/AGENTS.md), `src/lib.rs` |
| Token size estimates of messages and provider requests | [`otto-context-estimate`](../crates/context-estimate/AGENTS.md), `src/lib.rs` |
| Configuration schema, parsing, layered merge, resolution | [`otto-config`](../crates/config/AGENTS.md), `src/lib.rs` |
| Turn event JSON schema (event log and SSE) | [`otto-events`](../crates/events/AGENTS.md), `src/lib.rs` |
| Folding history and turn events into the displayed transcript | [`otto-transcript-view`](../crates/transcript-view/AGENTS.md), `src/lib.rs` |
| Pinned file operations, `FileDriver`, atomic publish | [`otto-fs`](../crates/fs/AGENTS.md), `src/lib.rs` |
| Child process registry, process identity | [`otto-process`](../crates/process/AGENTS.md), `src/lib.rs` |
| Random bytes and hex identifiers from the operating system | [`otto-random`](../crates/random/AGENTS.md), `src/lib.rs` |
| HTTP infrastructure: TLS provider, `reqwest` clients, SSE parser and `otto serve` frame | [`otto-http-transport`](../crates/http-transport/AGENTS.md), `src/lib.rs` |
| Process log and diagnostics file | [`otto-log`](../crates/log/AGENTS.md), `src/lib.rs` |
| Herdr pane reporting | [`otto-herdr`](../crates/herdr/AGENTS.md), `src/lib.rs` |
| SQL layer and SQLite driver | [`otto-storage`](../crates/storage/AGENTS.md), `src/lib.rs` |
| Fault-injection doubles for tests | [`otto-faults`](../crates/faults/AGENTS.md), `src/lib.rs` |
| Workspace identity marker, confined `Workspace`, `.git` read-only guard, workspace admission | [`otto-workspace`](../crates/workspace/AGENTS.md), `src/lib.rs` |
| The transcript record model, its Pi v3 encoding, the `Session` port, `MemorySession` and the `Session` conformance checks | [`otto-transcript`](../crates/transcript/AGENTS.md), `src/lib.rs` |
| The token, step and active-time budget of a turn, the no-progress guard | [`otto-turn-limits`](../crates/turn-limits/AGENTS.md), `src/lib.rs` |
| Context-window sizes of known models | [`otto-model-catalog`](../crates/model-catalog/AGENTS.md), `src/lib.rs` |
| Detecting and removing secrets and personal data (`Redactor`, URL userinfo, tool-argument placeholders) | [`otto-redact`](../crates/redact/AGENTS.md), `src/lib.rs` |
| Session files, writer lease | [`otto-session`](../crates/session/AGENTS.md), `src/lib.rs` |
| Agent assembly from configuration, startup composition | [`otto-assembly`](../crates/assembly/AGENTS.md), `src/startup.rs` |
| Session lifecycle controller, approvals, management commands | [`otto-controller`](../crates/controller/AGENTS.md), `src/lib.rs` |
| HTTP client of `otto serve` | [`otto-http-client`](../crates/http-client/AGENTS.md), `src/lib.rs` |
| HTTP routes and `otto serve` | [`otto-http-server`](../crates/http-server/AGENTS.md), `src/lib.rs` |
| ACP stdio and attach | [`otto-acp`](../crates/acp/AGENTS.md), `src/lib.rs` |
| Binary, commands, composition root | [`otto-cli`](../crates/cli/AGENTS.md), `src/run.rs` |
| Terminal UI, REPL, login commands | [`otto-tui`](../crates/tui/AGENTS.md), `src/tui/mod.rs` |
| User/contributor documentation | [`docs`](../docs/AGENTS.md) |

Crates import only dependencies lower in the Rust layers below. A crate using
a lower crate's module imports that crate directly; crates do not re-export
one another. The full dependency list is reflected by the layer map below.
`chat-connector/` is an independent Go ACP client. Supported providers: `claude`,
`openai-compatible`, `chatgpt`.

## Contributor and release rules

Each Cargo crate README documents its responsibility, boundaries, entry points,
source layout and verification. Add one with a crate; update guides made
inaccurate by a change, and for ownership transfers update both affected guides
and this map. Internal edits leaving guidance accurate need no README-only
churn.

For release boundaries, feature defaults and publication requirements, see
[root repository rules](../AGENTS.md) and the [workflow guide](development/workflow.md).

---

Root `AGENTS.md` carries cross-repository rules. The Rust crates and `docs/`
have scoped `AGENTS.md` files; read the ones on the path being edited.
Detailed inventories and contracts stay on this page and in the development
guide rather than being copied into those instruction files.

Crate dependency edges (production dependencies between workspace crates):

| Crate | Depends on |
| --- | --- |
| `otto-core`, `otto-fs`, `otto-http-transport`, `otto-model-catalog`, `otto-process`, `otto-random`, `otto-storage` | no workspace crate |
| `otto-deadline`, `otto-redact`, `otto-transcript`, `otto-turn-limits` | `otto-core` |
| `otto-config` | `otto-core`, `otto-model-catalog`, `otto-turn-limits` |
| `otto-workspace` | `otto-fs`, `otto-random` |
| `otto-context-estimate` | `otto-core`, `otto-transcript` |
| `otto-compaction` | `otto-context-estimate`, `otto-core`, `otto-redact`, `otto-transcript` |
| `otto-agent` | `otto-compaction`, `otto-context-estimate`, `otto-core`, `otto-redact`, `otto-transcript`, `otto-turn-limits` |
| `otto-config-store` | `otto-config`, `otto-fs`, `otto-random`, `otto-workspace` |
| `otto-log` | `otto-core`, `otto-fs`, `otto-random`, `otto-redact` |
| `otto-auth` | `otto-http-transport`, `otto-random`, `otto-redact` |
| `otto-provider` | `otto-auth`, `otto-config`, `otto-core`, `otto-http-transport`, `otto-model-catalog`, `otto-redact` |
| `otto-sandbox` | `otto-fs`, `otto-process`, `otto-redact`, `otto-workspace` |
| `otto-herdr` | `otto-agent`, `otto-core` |
| `otto-events` | `otto-agent`, `otto-core`, `otto-transcript` |
| `otto-transcript-view` | `otto-core`, `otto-events` |
| `otto-usage` | `otto-agent`, `otto-core`, `otto-storage` |
| `otto-session` | `otto-core`, `otto-events`, `otto-fs`, `otto-process`, `otto-random`, `otto-redact`, `otto-transcript`, `otto-workspace` |
| `otto-approval` | `otto-config-store`, `otto-config`, `otto-core`, `otto-process`, `otto-session`, `otto-storage`, `otto-turn-limits` |
| `otto-tool` | `otto-approval`, `otto-config`, `otto-config-store`, `otto-core`, `otto-redact`, `otto-sandbox`, `otto-session`, `otto-workspace` |
| `otto-file-tools` | `otto-core`, `otto-fs`, `otto-random`, `otto-tool`, `otto-workspace` |
| `otto-shell-tool` | `otto-approval`, `otto-config`, `otto-config-store`, `otto-core`, `otto-redact`, `otto-sandbox`, `otto-tool`, `otto-workspace` |
| `otto-web-tools` | `otto-core`, `otto-http-transport`, `otto-tool` |
| `otto-session-tools` | `otto-core`, `otto-fs`, `otto-redact`, `otto-tool`, `otto-transcript` |
| `otto-model-tools` | `otto-core`, `otto-provider`, `otto-tool` |
| `otto-delivery` | `otto-core`, `otto-process`, `otto-sandbox`, `otto-storage`, `otto-tool`, `otto-workspace` |
| `otto-schedule` | `otto-approval`, `otto-core`, `otto-fs`, `otto-log`, `otto-session`, `otto-storage`, `otto-tool`, `otto-transcript` |
| `otto-mcp` | `otto-approval`, `otto-auth`, `otto-core`, `otto-http-transport`, `otto-process`, `otto-redact`, `otto-tool` |
| `otto-skill` | `otto-core`, `otto-file-tools`, `otto-fs`, `otto-tool`, `otto-workspace` |
| `otto-memory` | `otto-core`, `otto-redact`, `otto-tool`, `otto-workspace` |
| `otto-plugin` | `otto-agent`, `otto-config`, `otto-config-store`, `otto-core`, `otto-fs`, `otto-log`, `otto-mcp`, `otto-redact`, `otto-sandbox`, `otto-session`, `otto-skill`, `otto-tool`, `otto-workspace` |
| `otto-subagent` | `otto-agent`, `otto-approval`, `otto-core`, `otto-deadline`, `otto-fs`, `otto-plugin`, `otto-process`, `otto-random`, `otto-redact`, `otto-sandbox`, `otto-session`, `otto-session-tools`, `otto-skill`, `otto-storage`, `otto-tool`, `otto-transcript`, `otto-transcript-view`, `otto-turn-limits`, `otto-usage`, `otto-workspace` |
| `otto-assembly` | `otto-agent`, `otto-approval`, `otto-auth`, `otto-config`, `otto-config-store`, `otto-core`, `otto-deadline`, `otto-delivery`, `otto-faults`, `otto-file-tools`, `otto-fs`, `otto-log`, `otto-mcp`, `otto-memory`, `otto-model-tools`, `otto-plugin`, `otto-process`, `otto-provider`, `otto-random`, `otto-redact`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-session-tools`, `otto-shell-tool`, `otto-skill`, `otto-storage`, `otto-subagent`, `otto-tool`, `otto-transcript`, `otto-turn-limits`, `otto-usage`, `otto-web-tools`, `otto-workspace` |
| `otto-controller` | `otto-agent`, `otto-approval`, `otto-assembly`, `otto-config`, `otto-config-store`, `otto-core`, `otto-delivery`, `otto-file-tools`, `otto-fs`, `otto-herdr`, `otto-log`, `otto-mcp`, `otto-memory`, `otto-model-tools`, `otto-random`, `otto-redact`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-session-tools`, `otto-shell-tool`, `otto-skill`, `otto-subagent`, `otto-tool`, `otto-transcript`, `otto-turn-limits`, `otto-usage`, `otto-web-tools` |
| `otto-http-client` | `otto-agent`, `otto-approval`, `otto-controller`, `otto-core`, `otto-events`, `otto-http-transport`, `otto-mcp`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-subagent`, `otto-transcript`, `otto-usage` |
| `otto-http-server` | `otto-agent`, `otto-approval`, `otto-assembly`, `otto-config`, `otto-config-store`, `otto-controller`, `otto-core`, `otto-events`, `otto-fs`, `otto-http-transport`, `otto-log`, `otto-mcp`, `otto-process`, `otto-provider`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-skill`, `otto-subagent`, `otto-transcript`, `otto-usage` |
| `otto-acp` | `otto-agent`, `otto-approval`, `otto-assembly`, `otto-config`, `otto-controller`, `otto-core`, `otto-events`, `otto-fs`, `otto-http-client`, `otto-http-server`, `otto-log`, `otto-random`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-subagent`, `otto-transcript`, `otto-transcript-view` |
| `otto-tui` | `otto-agent`, `otto-approval`, `otto-assembly`, `otto-auth`, `otto-config`, `otto-config-store`, `otto-controller`, `otto-core`, `otto-events`, `otto-fs`, `otto-http-client`, `otto-log`, `otto-mcp`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-shell-tool`, `otto-subagent`, `otto-transcript`, `otto-transcript-view` |
| `otto-cli` | `otto-acp`, `otto-approval`, `otto-assembly`, `otto-auth`, `otto-config`, `otto-config-store`, `otto-controller`, `otto-core`, `otto-delivery`, `otto-fs`, `otto-herdr`, `otto-http-server`, `otto-log`, `otto-mcp`, `otto-memory`, `otto-plugin`, `otto-process`, `otto-random`, `otto-redact`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-storage`, `otto-subagent`, `otto-tool`, `otto-transcript`, `otto-tui`, `otto-usage`, `otto-workspace` |

`otto-faults` is test support, depending on `otto-fs` and `otto-storage` (and
`otto-http-transport` in its own tests). It is linked only in tests or through
`otto-assembly`'s `fault-injection` feature, never a shipped build.

## Repository map

| Path | Owns | Start here |
| --- | --- | --- |
| [`crates/core/`](../crates/core/README.md) | I/O-free contracts: the `Provider`, `ToolExecutor` and `Mailbox` ports, the message and tool-definition model, approval, memory and goal contracts, the `CallGuard` hook of the tool executor, the loop-facing types `agent_error` (with `session_error::SessionError`), `inbox` and `remote_compaction::RemoteCompaction`, the `redaction::RecallRedaction` trait that the `Session` port takes, the outcomes `budget::Exceeded` and `progress::Stall`, and the `budget::HolderControl` pause contract | `src/lib.rs` |
| [`crates/transcript/`](../crates/transcript/README.md) | The transcript record model, its Pi v3 JSONL encoding and the `Session` port that stores it: `Session`, `MemorySession`, the Pi v3 codec (`pi`, `codec`, `context`), compaction and fork planning, the `otto.*` records, trace building (`trace`) and the `Session` conformance checks (feature `conformance`); depends on `otto-core` | `src/lib.rs`, `src/codec.rs`, `src/context.rs` |
| [`crates/agent/`](../crates/agent/README.md) | The agent loop: turns, the compaction orchestration (hooks, turn budget, provider calls, session writes), memory recall, steering and events; I/O-free | `src/lib.rs`, `src/turn_run.rs` |
| [`crates/compaction/`](../crates/compaction/README.md) | Choosing which history to compact, building and validating the summary request and its checkpoint block format: `compaction_select`, `summary`, `summary_details`, `summary_validate`, `citations`, `memory_references`, `response` and `budget` (with `CompactionRequestSettings`); I/O-free; depends on `otto-context-estimate`, `otto-core`, `otto-redact` and `otto-transcript` | `src/lib.rs`, `src/compaction_select.rs`, `src/summary.rs` |
| [`crates/context-estimate/`](../crates/context-estimate/README.md) | Estimating the token size of messages and provider requests; I/O-free; depends on `otto-core` and `otto-transcript` | `src/lib.rs` |
| [`crates/config/`](../crates/config/README.md) | Configuration schema, TOML parsing, layered merge, in-place edit and resolution; I/O-free | `src/lib.rs`, `src/layered.rs`, `src/resolve.rs` |
| [`crates/events/`](../crates/events/README.md) | The JSON schema of turn events (`WireEvent`, the event-name constants and the conversion from the agent `Event`), persisted in the session event log and sent over SSE; I/O-free; depends on `otto-agent`, `otto-core` and `otto-transcript` | `src/lib.rs` |
| [`crates/transcript-view/`](../crates/transcript-view/README.md) | Folding stored history and live turn events into the transcript a frontend displays (`Item`, `from_history`, `reduce`, phase text, `format_args_compact`); I/O-free; depends on `otto-core` and `otto-events` | `src/lib.rs` |
| [`crates/fs/`](../crates/fs/README.md) | Pinned POSIX file operations: `Dir` and `openat` primitives, the `FileDriver` contract, the confined directory `Root`, Go-style path helpers, canonical directory and executable-file resolution, atomic publish | `src/lib.rs`, `src/posix.rs`, `src/files.rs` |
| [`crates/process/`](../crates/process/README.md) | `child_fence` (process-wide registry of child processes killed when a session lease is lost or a panic aborts) and `process_identity` (process id with start time, and the check that a recorded identity still names a live process) | `Children::global`, `Children::register`, `current_process`, `process_matches` |
| [`crates/random/`](../crates/random/README.md) | Random bytes from the operating system and lowercase hex identifiers built from them; the one shared implementation for file-name suffixes, OAuth state, PKCE and request identifiers | `random_bytes`, `random_hex`, `random_id` |
| [`crates/http-transport/`](../crates/http-transport/README.md) | Otto's HTTP infrastructure: the rustls crypto provider and `reqwest` constructors (`tls_provider`), and Server-Sent Events (`sse::parser` for provider and MCP streams, `sse::frame` for the `otto serve` event stream); no workspace dependency | `src/lib.rs` |
| [`crates/workspace/`](../crates/workspace/README.md) | The identity of a workspace directory and its file-access boundary: the confined `Workspace` and the `.git` read-only guard (`confined`, `git_read_only`), the identity marker, its move history (`identity`), admission of a requested directory (`admission`), and path normalization and the identity lock (`path`); depends on `otto-fs` and `otto-random` | `src/lib.rs` (`workspace_key`), `src/confined.rs`, `src/identity.rs` |
| [`crates/model-catalog/`](../crates/model-catalog/README.md) | The context-window sizes of known models (`ModelLimits`, `resolve_model_limits`); no workspace dependency | `src/lib.rs` |
| [`crates/turn-limits/`](../crates/turn-limits/README.md) | The policies that decide when a turn must stop: the token, provider-step and active-time budget (`budget`) and the no-progress guard (`progress`); depends on `otto-core` | `src/budget.rs`, `src/progress.rs` |
| [`crates/redact/`](../crates/redact/README.md) | Detecting and removing secrets and personal data from text at process and provider boundaries: the `Redactor` (`redactor`), text canonicalization (`safetext`), the tool-argument placeholder contract (`tool_arguments`) and URL userinfo extraction (`urlprivacy`, with its private parser `gourl`); depends on `otto-core` | `src/lib.rs`, `src/redactor.rs` |
| [`crates/sandbox/`](../crates/sandbox/README.md) | Restricting what tools and child processes can access: the Seatbelt driver and the unconfined driver, process-group control, environment filtering, the read denylist and write scopes, and the sandbox status and reload contracts; depends on `otto-fs`, `otto-process`, `otto-redact` and `otto-workspace` | `src/lib.rs` (`Executor`, `Driver`) |
| [`crates/auth/`](../crates/auth/README.md) | The ChatGPT sign-in flow and the storage of its credentials: the credential file, the OAuth PKCE login, token refresh and the loopback callback listener that MCP OAuth reuses; depends on `otto-http-transport`, `otto-random` and `otto-redact` | `src/lib.rs`, `src/service.rs`, `src/token.rs` |
| [`crates/provider/`](../crates/provider/README.md) | Model providers: the Claude, OpenAI-compatible and OpenAI Responses wire codecs (`codec`), the HTTP clients, model catalog and retry; implements the `Provider` port; the ChatGPT client takes its tokens from `otto-auth` | `src/lib.rs`, `src/claude.rs`, `src/chatgpt.rs` |
| [`crates/log/`](../crates/log/README.md) | The process log (`Logger`) and the content-free diagnostics file; depends on `otto-core` and `otto-fs` | `src/lib.rs`, `src/diagnostics.rs` |
| [`crates/herdr/`](../crates/herdr/README.md) | Reports session state and metadata to a Herdr pane | `src/lib.rs` |
| [`crates/deadline/`](../crates/deadline/README.md) | `Deadline` (absolute monotonic deadline) and `Control` (the `OperationControl` of one invocation: deadline, cancellation token, first stop reason). The Go-style spelling of elapsed times is `otto_core::duration_text` | `src/lib.rs` |
| [`crates/usage/`](../crates/usage/README.md) | Usage collection (`Collector`, `Sink`, records) and the SQLite usage store with its aggregate queries (`UsageRepository`) | `src/lib.rs`, `src/sqlite.rs` |
| [`crates/storage/`](../crates/storage/README.md) | The SQL layer over SQLite: connection, statement and transaction types, the `SqlDriver` trait and the SQLite driver (`drivers/sqlite`); no domain schema | `src/lib.rs` |
| [`crates/faults/`](../crates/faults/README.md) | Test support: the fault vocabulary, file, publish, SQL and crash doubles and the scripted loopback HTTP server; never linked by a shipped build | `src/lib.rs` |
| [`crates/session/`](../crates/session/README.md) | Session files: the JSONL session store, its writer lease, the turn event log (`event_log`), prepared sessions, listing, fork, delete and archive, the POSIX `SessionRepository`, the `origin` of a turn, and `failover` (the commit guard that enforces the lease at tool calls, and the process-wide writer registry); depends on `otto-core`, `otto-transcript`, `otto-fs`, `otto-process`, `otto-random`, `otto-events` and `otto-workspace` | `src/lib.rs`, `src/store.rs` |
| [`crates/config-store/`](../crates/config-store/README.md) | Configuration file loading and writing: the layered source discovery and content-bound executable trust (`layered`), the compare-and-swap writer, the `[sandbox]` table edits, the model change and model listing helpers | `src/lib.rs`, `src/layered.rs` |
| [`crates/approval/`](../crates/approval/README.md) | The durable approval authority: `Service`, policy, the Bash command parser for approval rules (`shell`), the isolated review contract, the repository port and its SQLite store | `src/lib.rs`, `src/service.rs`, `src/sqlite.rs` |
| [`crates/tool/`](../crates/tool/README.md) | The tool port: the `Tool` trait, the `Registry` (implements `ToolExecutor`), result and argument helpers, the approval request tools and the project trust `Guard` | `src/lib.rs`, `src/registry.rs` |
| [`crates/file-tools/`](../crates/file-tools/README.md) | The workspace file tools `read`, `write` and `edit` | `src/read.rs`, `src/write.rs`, `src/edit.rs` |
| [`crates/shell-tool/`](../crates/shell-tool/README.md) | The `bash` tool: sandboxed execution, command review, approvals | `src/bash.rs`, `src/bash/` |
| [`crates/web-tools/`](../crates/web-tools/README.md) | The `web_fetch` and `web_search` tools and their destination policy | `src/lib.rs`, `src/policy.rs` |
| [`crates/session-tools/`](../crates/session-tools/README.md) | The `update_plan`, `manage_goal` and `session_info` tools and the session scratch directory helper | `src/plan.rs`, `src/goal.rs`, `src/session_info.rs` |
| [`crates/model-tools/`](../crates/model-tools/README.md) | The `list_models` tool over the native provider catalogs | `src/lib.rs` |
| [`crates/mcp/`](../crates/mcp/README.md) | The MCP client: JSON-RPC codec, stdio and HTTP transports, OAuth, the per-server `Client`, `Servers` and the `McpTool` adapter | `src/lib.rs`, `src/client.rs`, `src/tool.rs` |
| [`crates/skill/`](../crates/skill/README.md) | Skills: the catalog, loader, frontmatter parser, prompt section and the `skill` tool | `src/lib.rs`, `src/prompt.rs`, `src/tool.rs` |
| [`crates/memory/`](../crates/memory/README.md) | The host side of the memory service: the admission client, content guard, scope rule and the memory tools | `src/client.rs`, `src/guard.rs`, `src/tool.rs` |
| [`crates/plugin/`](../crates/plugin/README.md) | Plugins: install, trust, disable and remove, the package manifest, the guarded MCP server wrapper and hooks | `src/lib.rs`, `src/package.rs`, `src/runtime.rs`, `src/hooks.rs` |
| [`crates/delivery/`](../crates/delivery/README.md) | Cross-workspace delivery: receipts, worktree plan, the `start_delivery_task` tool | `src/lib.rs`, `src/receipt.rs`, `src/tool.rs` |
| [`crates/schedule/`](../crates/schedule/README.md) | Scheduled delivery: time rules, the SQLite store, the `schedule` and timer tools, the worker | `src/lib.rs`, `src/store.rs`, `src/tools.rs`, `src/worker.rs` |
| [`crates/subagent/`](../crates/subagent/README.md) | Sub-agents: definitions and catalog, the runner, the task registry, the `agent` tools, the SQLite task ledger, crash recovery, and the test doubles `doubles` | `src/lib.rs`, `src/runner.rs`, `src/tasks.rs`, `src/tools.rs` |
| [`crates/assembly/`](../crates/assembly/README.md) | Composition root: builds one runnable agent from resolved configuration (`builder`, `wiring`, `prompt`, `session_resources`), the startup phases (`startup`), the sandbox opening and switch, `task_control` and the `VERSION` constant. Test support (`fixtures`, `faults`) | `src/lib.rs`, `src/startup.rs`, `src/builder.rs` |
| [`crates/controller/`](../crates/controller/README.md) | The session controller shared by the REPL, the TUI, `otto serve` and ACP: `Controller`, the approval loop, management commands, task control, the turn queue, scheduled prompts, the session approval control tools (`otto_tool`) and `retry_safety`. Controller fixtures (`fixtures`) | `src/lib.rs`, `src/approval.rs`, `src/management.rs` |
| [`crates/http-client/`](../crates/http-client/README.md) | HTTP client of a running `otto serve`, used by the TUI `--attach` mode and by `otto-acp` | `src/lib.rs` (`otto_http_client::Client`) |
| [`crates/http-server/`](../crates/http-server/README.md) | `otto serve` HTTP frontend: routes, listeners, TLS, workspaces, tasks, timers | `src/lib.rs` (`otto_http_server::Server`) |
| [`crates/acp/`](../crates/acp/README.md) | ACP stdio and attach frontends | `src/lib.rs` |
| [`crates/tui/`](../crates/tui/README.md) | The terminal user interface for an Otto session: the full-screen TUI, local and `--attach` (`tui/`), the line REPL, its slash commands and the login flows (`cli/`), and the OSC 7501 and 7577 terminal report encoders; depends on `otto-assembly`, `otto-controller` and `otto-http-client`, never on `otto-cli` | `src/tui/mod.rs`, `src/cli/repl.rs` |
| [`crates/cli/`](../crates/cli/README.md) | The `otto` executable: command parsing, process lifecycle, subcommands, `otto serve` wiring and the composition root; calls `otto-tui` for the terminal interface | `src/main.rs`, then `otto_cli::run` in `src/run.rs` |
| `chat-connector/` | Independent Go Telegram connector that communicates with Otto through ACP | `chat-connector/cmd/otto-connect/` and `chat-connector/internal/` |
| `crates/workspace/src/identity.rs` | Persistent workspace identity, move history and state ownership; `admission.rs` admits a workspace path for `otto serve`, and delivery | `initialize`, `read`, `fork`, `admission::admit_workspace` |
| `docs/` | User manual, contributor contracts, and retained design decisions | `user-manual.md`, `development.md`, and `specs/` |
| `testdata/` | Shared test fixtures and wire-contract inputs | The adjacent test that consumes a fixture |
| `scripts/` | Build and development helpers invoked by the Makefile; `release.mjs` implements `make bump` and `make release-tag`, `license-check.mjs` implements `make license-check`, `otto.sh` is the `make run` launcher that turns `otto.env` into command-line options, and `otto-serve-connect.sh` supervises `otto serve` and an `otto-connect` that reaches it through `otto acp --attach` | `Makefile` |

The root Cargo workspace contains `otto-core`, `otto-agent`, `otto-config`, `otto-events`, `otto-transcript-view`, `otto-fs`, `otto-process`, `otto-random`, `otto-workspace`, `otto-redact`, `otto-model-catalog`, `otto-turn-limits`, `otto-transcript`, `otto-sandbox`, `otto-auth`, `otto-provider`, `otto-http-transport`, `otto-storage`, `otto-usage`, `otto-deadline`, `otto-herdr`, `otto-log`, `otto-faults`, `otto-session`, `otto-config-store`, `otto-approval`, `otto-tool`, `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`, `otto-model-tools`, `otto-mcp`, `otto-skill`, `otto-memory`, `otto-plugin`, `otto-delivery`, `otto-schedule`, `otto-subagent`, `otto-assembly`, `otto-controller`, `otto-http-client`,
`otto-http-server`, `otto-acp`, `otto-tui` and `otto-cli`.
`chat-connector/` has its own build definition and is not a root workspace crate.

### Crate directories

- Every crate is a direct child of `crates/`, and its directory name is the
  package name without the `otto-` prefix, for example `crates/fs` for
  `otto-fs`. There are no category directories.
- A module that exactly one crate calls lives in that crate, not in a shared
  crate.
- Crates import each other directly and do not re-export one another.

## Rust layers

```text
otto-cli: `otto` binary, composition root                            (layer 17)
        │
        ▼
otto-acp: ACP frontends, otto-tui: terminal interface                 (layer 16)
     │
     ▼
otto-http-server    otto-http-client                                  (layer 15)
HTTP serve               client of `otto serve`
     │                        │
     ▼                        ▼
otto-controller: session lifecycle controller                         (layer 14)
     │
     ▼
otto-assembly: agent assembly and startup phases                       (layer 13)
     │
     ▼
otto-subagent: sub-agents                                             (layer 12)
     │
     ▼
otto-plugin: plugin packages                                          (layer 11)
     │
     ▼
otto-skill: skills                                                    (layer 10)
     │
     ▼
otto-mcp, otto-memory, otto-delivery, otto-schedule, otto-file-tools,
otto-shell-tool, otto-web-tools, otto-session-tools,
otto-model-tools                                                      (layer 9)
     │
     ▼
otto-tool: Tool trait, Registry, tool helpers (the tool port)         (layer 8)
     │
     ▼
otto-approval: approval authority                                     (layer 7)
     │
     ▼
otto-session: session files, otto-transcript-view: display transcript (layer 6)
     │
     ▼
otto-events, otto-herdr, otto-usage                                   (layer 5)
     │
     ▼
otto-agent: the agent loop                                            (layer 4)
     │
     ▼
otto-compaction, otto-config-store, otto-provider                     (layer 3)
     │
     ▼
otto-auth, otto-config, otto-context-estimate, otto-log,
otto-sandbox                                                          (layer 2)
     │
     ▼
otto-deadline, otto-redact, otto-transcript, otto-turn-limits,
otto-workspace                                                       (layer 1)
     │
     ▼
otto-core, otto-fs, otto-http-transport, otto-model-catalog,
otto-process, otto-random, otto-storage                               (layer 0)
```

The diagram shows layer numbers, not every edge, and is a partial order, not one chain.
A crate's layer is 0 when it depends on no workspace crate, otherwise 1 plus
the highest layer among its dependencies. `otto-core`, `otto-fs`,
`otto-process`, `otto-random`, `otto-http-transport`, `otto-model-catalog` and
`otto-storage` depend on no workspace crate, and every crate above may import
them directly. `otto-deadline`, `otto-redact`, `otto-transcript` and `otto-turn-limits` depend on
`otto-core`. `otto-transcript` holds the transcript record model, its Pi v3 encoding and the
`Session` port, and `otto-core` does not import it: `SessionError`, `RemoteCompaction`
and `RecallRedaction` are core contracts. `otto-turn-limits` holds the budget and no-progress policies, and
`otto-core` does not import it: the outcomes (`Exceeded`, `Stall`) and the pause
handle are core contracts. `otto-config` depends on `otto-core`,
`otto-model-catalog` and `otto-turn-limits`.
`otto-redact` also holds the `Redactor` implementation of
`otto_core::redaction::RecallRedaction`, and `otto-core` does not import
it. `otto-context-estimate` depends on `otto-core` and `otto-transcript`, `otto-compaction` on `otto-context-estimate`, `otto-core`, `otto-redact` and `otto-transcript`, and `otto-agent` on `otto-compaction`, `otto-context-estimate`, `otto-core`, `otto-redact`, `otto-transcript` and `otto-turn-limits`. The agent loop keeps the compaction orchestration (hooks, turn budget, provider calls, session writes) and calls the functions of the two lower crates, which never import `otto-agent`. `otto-herdr` depends on `otto-agent` and `otto-core`. `otto-events` depends on `otto-agent`, `otto-core` and `otto-transcript`, and `otto-transcript-view` on `otto-core` and `otto-events`. `otto-log` depends on
`otto-core`, `otto-fs`, `otto-random` and `otto-redact`. `otto-auth` depends on
`otto-http-transport`, `otto-random` and `otto-redact`. `otto-provider` depends on
`otto-auth`, `otto-config`, `otto-core`, `otto-http-transport`, `otto-model-catalog` and `otto-redact`.
`otto-workspace` depends on `otto-fs` and `otto-random`. `otto-session` depends on
`otto-core`, `otto-events`, `otto-fs`, `otto-process`, `otto-random`, `otto-redact`,
`otto-transcript` and `otto-workspace`. `otto-sandbox` depends on `otto-fs`,
`otto-process`, `otto-redact` and `otto-workspace` (the Seatbelt profile reads
`otto_workspace::identity::READ_ONLY_PATHS`). `otto-session` and `otto-sandbox`
do not depend on each other.
The edges of the crates from `otto-approval` to `otto-subagent` are in the
table above. `otto-delivery`, `otto-schedule` and `otto-subagent` hold the sub-agent,
delivery and scheduling services below `otto-assembly`: they take what the runtime composition supplies
as fields of their `Config` and as closures and trait objects, and never import
`otto-assembly` or `otto-controller`. `otto-subagent` sits above `otto-skill` and `otto-plugin` because a
sub-agent catalog includes skills and a child run binds the plugin hooks. `otto-tool` sits below `otto-mcp`,
`otto-skill`, `otto-memory` and the tool implementation crates
(`otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`,
`otto-model-tools`) because they implement the `Tool` trait, and it depends on none of
them. `otto-mcp` sits below `otto-plugin` because a plugin runs MCP servers, `otto-skill`
sits below `otto-plugin` because a plugin package adds skills to the catalog, and
`otto-file-tools` sits below `otto-skill` because the `skill` tool reads files up to
`MAX_READ_FILE_BYTES`. `otto-memory` does not depend on `otto-skill` or `otto-plugin`, and
`otto-plugin` imports it only in tests.
`otto-controller` depends on `otto-assembly`.
`otto-http-client` and `otto-http-server` each depend on `otto-controller`,
`otto-sandbox`, `otto-core`, `otto-events` and `otto-mcp` (the `McpServer` row).
`otto-http-server` also depends on `otto-assembly`, and `otto-http-client` does not.
`otto-acp` depends on `otto-assembly`, `otto-controller`,
`otto-http-server` and `otto-http-client`; `otto-tui` depends on `otto-assembly`, `otto-controller` and
`otto-http-client`; `otto-cli` depends on all of them. `otto-http-client` does
not depend on `otto-http-server`, `otto-acp`, `otto-tui` or `otto-cli`, and
`otto-http-server` does not depend on `otto-acp`, `otto-tui` or `otto-cli`. `otto-tui` does not depend on `otto-cli`.

`otto-core` holds I/O-free contracts (traits and types).
`otto-transcript` holds the transcript record model, its Pi v3 encoding and the
`Session` port. `otto-agent` holds the agent loop,
`otto-config` the configuration schema and layered merge, and
`otto-events` the turn event schema. All three import
`otto-core`, and `otto-core` imports none of them. `otto-assembly` holds the implementations that
compose a runnable agent: filesystem, process, network and clock access, persistence and the
startup composition. `otto-controller` holds the session lifecycle controller. Provider transports and wire codecs are in `otto-provider`,
the sandbox in `otto-sandbox`. Both crates import core items as
`otto_core::...` and do not re-export them. The
[otto-core rules](../crates/core/AGENTS.md) state the rule and the source
guards that check it.

### `crates/core`: I/O-free contracts and formats

`crates/core` contains no native runtime integration; its
[README](../crates/core/README.md) describes use as a git dependency. Its
principal modules are:

- `approval`: frontend-neutral approval requests, choices and lifecycle values.
- `model`: provider-neutral messages, blocks, validation, and usage types.
- `provider`: the provider-neutral completion contract (`Provider`, `RequestSizer`). The wire codecs are in `otto-provider`.
- `tool`: model-visible tool definitions and schema assembly, the `ToolExecutor` trait and the `CallGuard` hook.
- `session_error`: `SessionError` and `OperationFactError`, which `agent_error::AgentError` carries. The `Session` port that returns them is in [`otto-transcript`](../crates/transcript/README.md).
- `remote_compaction`: the `RemoteCompaction` value that a provider request and response carry. Its validation and session-record encoding are in `otto-transcript`.
- `agent_error`, `inbox`, and the outcomes in `budget` (`Exceeded`,
  `BudgetKind`) and `progress` (`Stall`, `StallKind`): values that the
  session, mailbox and diagnostics contracts need and that the loop in
  `otto-agent` also uses. `budget` also holds the pause handle `HolderHandle`,
  `UserPause` and the `HolderControl` trait that `otto-turn-limits` implements.
  The budget and no-progress policies that produce them are in
  [`otto-turn-limits`](../crates/turn-limits/README.md).
- `mailbox`: I/O-free FIFO notification contract, delivery acknowledgement semantics, and the default in-memory adapter. Native runtime code composes persistence or external implementations.
- `memory`: service-neutral capabilities, scoped requests, context projections,
  and receipts; `otto_memory::client::Client` admits calls to a plugin
  memory source. Otto keeps no memory store of its own.
- `redaction::RecallRedaction`: the trait through which the `Session`
  port asks for redaction of local recall text. `otto-redact` implements it
  for its `Redactor`.

The crates `otto-agent` ([README](../crates/agent/README.md)), `otto-config`
([README](../crates/config/README.md)) and `otto-events`
([README](../crates/events/README.md)) own the loop, the configuration schema
and the turn event schema.

`otto-config/src/layered.rs` owns presence-preserving merge, field authority,
provenance and managed constraints. Built-in model presets are read-only defaults
in core configuration; setup, model selection and HTTP discovery consume the same
resolved catalog. Catalog visibility does not select a model, authenticate, or
change the provider transport. `otto-config-store/src/layered.rs` discovers
workspace sources and content-bound executable trust; `otto-cli/src/config_command.rs`
composes offline inspection/scoped editing, and `otto-tool/src/project_guard.rs`
rechecks authorization at tool effects and requests cancellation on revocation.

Six module names exist in a lower crate (`otto-core`, `otto-transcript` for
`session` or `otto-config` for `config`) and in a crate above it. In each pair the lower crate holds the
contract or format and the upper crate holds the implementation:

| Module | Lower crate | Implementation crates |
| --- | --- | --- |
| `session` | `otto-transcript`: `Session` trait, `MemorySession`, Pi v3 codec, context, compaction and fork planning, trace building (`trace`) | `SessionHandle`; the JSONL `Store`, `PosixSessionRepository` and the writer lease live in the `otto-session` crate (`src/store.rs`, `src/posix_repository.rs`, `src/lease.rs`) |
| `config` | `otto-config`: configuration schema, layered merge, provenance, managed constraints, resolution, `config::edit` | `otto-config-store`: source discovery, executable trust, the compare-and-swap writer |
| `memory` | `MemoryService` open contract, scoped requests, context projections | `otto-memory`: content guard, `client::Client` (admission to a plugin memory source), scope helpers |
| `approval` | approval requests, choices, modes and lifecycle values | `otto-approval`: durable approval authority `Service`, policy, repository port; SQLite store in `src/sqlite.rs` |
| `provider` | `Provider` trait, `RequestSizer` | the `otto-provider` crate: wire codecs (`codec/`), HTTP clients (`claude.rs`, `openaicompat.rs`, `chatgpt.rs`) |
| `tool` | tool definitions, schema assembly, `ToolExecutor` trait | `otto-tool`: `Tool` trait, `Registry` (implements `ToolExecutor`). `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools` and `otto-model-tools` hold the native tools. `otto-mcp` holds the MCP tool adapter, `otto-skill` the `skill` tool and `otto-memory` the memory tools |

Keep provider transport and credential behavior out of this crate: it belongs to
[`otto-provider`](../crates/provider/README.md).

### `crates/assembly` and `crates/controller`

`crates/assembly` and `crates/controller` are libraries. Their dependencies are one-way:
`otto-core` <- `otto-redact`, `otto-transcript`, `otto-turn-limits` <- `otto-config` <- `otto-agent`; `otto-model-catalog` <- `otto-config`, `otto-provider`; `otto-auth` <- `otto-provider`, `otto-mcp`; `otto-fs` <- `otto-workspace` <- `otto-session`, `otto-sandbox`, `otto-config-store` <- `otto-approval` <- `otto-tool` <- `otto-mcp`, `otto-delivery`, `otto-schedule`, `otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`, `otto-model-tools`, `otto-memory` <- `otto-skill` <- `otto-plugin` <- `otto-subagent` <- `otto-assembly` <- `otto-controller` <- {`otto-http-client`, `otto-http-server`};
`otto-acp` imports `otto-assembly`, `otto-controller`, `otto-http-server` and `otto-http-client`;
`otto-cli` imports all of them.

`otto-assembly` assembles one runnable agent from
resolved configuration (`builder.rs` holds `Builder` and `Runner`,
`wiring.rs` connects memory, MCP and sub-agents (it builds the `otto_subagent::runner::Config` that the sub-agent runner takes, including the sidecar-backed `child_mailbox`), `prompt.rs` builds the system
prompt, `session_resources.rs` holds what a session owns across runner
replacement: sub-agent registry, inbox, timers, MCP servers). A `Runner` borrows these resources and never
stops them. `SharedSession::close` and `close_resources` do. `startup.rs` holds the startup composition, from environment
capture to the memory service, as phase functions. `otto_cli::run` and `otto serve`
(`load_workspace`) call it. `otto_workspace::admission`
admits a workspace path for `otto serve` and delivery. The crate also holds `VERSION` and `build.rs`.

`otto-controller` exposes the shared session lifecycle used by frontends: `Controller`,
the approval loop (`approval.rs`), management commands (`management.rs`), task control, the turn queue,
scheduled prompts and the session approval control tools (`otto_tool.rs`). Its public items include
`management`, `task_control`, `turn_queue`, `scheduled` and `notices`.

Items that `otto-controller`, `otto-http-client`, `otto-http-server`, `otto-acp` and `otto-cli` call are `pub`
in `otto-assembly` (for example `startup`, `builder`, `task_control`) and in `otto-controller`;
widening visibility is the mechanism, and new frontend code goes into the frontend crates, not into either crate.

Neither crate depends on the frontend crates, and `otto-assembly` does not depend on `otto-controller`.
The approval control tools (`otto_tool.rs`) and `retry_safety.rs` are in `otto-controller`: the first needs
`Controller`, and the table in the second includes the `approval_queue` tool of the first. See
[modules inside `otto-assembly` and `otto-controller`](development/architecture.md#modules-inside-otto-assembly-and-otto-controller).
`crates/controller/tests/storage_boundary.rs` checks storage
ownership, dependency direction, and that no `otto-assembly` or `otto-controller` source re-exports an
`otto-core` item. `crates/session/tests/storage_boundary.rs` checks the
same for `otto-session` (no SQL, no storage import, no `otto-core`
re-export, a constructor-only `legacy.rs`). `crates/controller/tests/faults_boundary.rs` keeps `faults` out
of production code, and scans the `src` of every workspace member except `otto-faults` for `otto_faults`. See [package boundaries](development/architecture.md#package-boundaries).

Integration tests are split by the API they use. `crates/assembly/tests/` holds
`claude_cache_usage`, `context_not_in_request`, `fault_*`, `herdr_report`,
`mcp_stdio`, `memory_record_references`, `memory_retraction_notices`,
`memory_summary_invalidation`, `session_conformance`, `smart_approval` and `sqlite_storage`
(with `fake_memory/` and `mcp_stdio/`). `crates/controller/tests/` holds `definition_parity`,
`memory_plugin_source`, `memory_service_conformance`, and the source guards that scan
both crates: `faults_boundary`, `mailbox_boundary`, `storage_boundary` and
`tool_argument_contract` (with `source_scan/` and `testdata/`).

### Crate dependency direction test

`crates/cli/tests/crate_dependencies.rs` reads `[workspace] members` from
the root `Cargo.toml`, parses each member's `Cargo.toml`, and checks every
production dependency (`[dependencies]`, `[build-dependencies]` and their
`[target.*]` forms, not `[dev-dependencies]`) between workspace crates against
a layer table. The table is the `LAYERS` constant in that file, computed as the
longest production-dependency path: `otto-core`, `otto-fs`, `otto-http-transport`,
`otto-model-catalog`, `otto-process`, `otto-random` and `otto-storage` 0,
`otto-deadline`, `otto-redact`, `otto-transcript`, `otto-turn-limits` and `otto-workspace` 1,
`otto-auth`, `otto-config`, `otto-context-estimate`, `otto-log` and `otto-sandbox` 2,
`otto-compaction`, `otto-config-store` and `otto-provider` 3, `otto-agent` 4,
`otto-events`, `otto-herdr` and `otto-usage` 5, `otto-session` and `otto-transcript-view` 6,
`otto-approval` 7, `otto-tool` 8, `otto-delivery`,
`otto-file-tools`, `otto-mcp`, `otto-memory`, `otto-model-tools`, `otto-schedule`, `otto-session-tools`, `otto-shell-tool` and
`otto-web-tools` 9, `otto-skill` 10, `otto-plugin` 11, `otto-subagent` 12,
`otto-assembly` 13, `otto-controller` 14, `otto-http-client` and `otto-http-server` 15,
`otto-acp` and `otto-tui` 16, `otto-cli` 17. A
dependency must point to a strictly lower layer. The test fails when a member is
missing from the table, when a table entry is not a member, or when an edge
does not point down, and the message names the crate, the dependency and both
layers.

`otto-faults` is test support and has no layer. A production dependency on it
must be `optional = true` and enabled only by a feature listed in
`FAULTS_FEATURES` (currently `fault-injection` of `otto-assembly`). Its own
dependencies must be in layer 1 or lower.

The test replaces the former `layer_boundary.rs`, which ordered the modules inside
the runtime crate and was deleted in phase 6 of the crate architecture plan. The test
and `faults_boundary.rs` take crate directories from the workspace members, so
they do not depend on the directory depth of a crate. `scripts/code-limits.mjs`
and `scripts/check-changed.mjs` match crate paths below `crates/`.

### `crates/http-client`: client of `otto serve`

`src/lib.rs` defines `otto_http_client::Client`, `Error`, `TurnStream` and
`StatusStream`; one module per route family (`sessions.rs`, `approvals.rs`,
`tasks.rs`, `timers.rs`, `mcp.rs`, `sandbox.rs`,
`session_operations.rs`). It depends on `otto-controller` and the domain crates listed in the edge table, not on `otto-assembly`. Its tests are
in the crate (`src/tests.rs`, `src/tests/`). Run them with
`cargo test -p otto-http-client`.

### `crates/http-server`: HTTP serve frontend

`src/lib.rs` defines `otto_http_server::Server` and its `Options`; the modules
beside it hold routes (`session_routes.rs`, `turn_routes.rs`,
`session_stream.rs`, `config_routes.rs`), `listen.rs`, `tls.rs`, `workspaces.rs`, `tasks.rs`,
`timers.rs`, `schedule.rs` and middleware. It depends on `otto-assembly`,
`otto-controller` and the other crates listed in the edge table. The turn lifecycle of a served session is
in the server (`turn_runner.rs`), and the part shared with the other frontends is in `Controller`. HTTP/SSE DTOs stay here, separate from internal types.
Its tests are in the crate (`src/tests/`).

### `crates/acp`: ACP frontends

`src/lib.rs` implements ACP over stdio and TCP (`serve`); `attach.rs` is the
attach client mode, `dispatcher.rs` and `command.rs` route requests, and
`schedule/` handles `_otto/schedule/deliver`. It depends on `otto-assembly`, `otto-controller`,
`otto-http-server`, `otto-http-client` and `otto-core`. Its tests are in the crate (`channel_tests.rs`).

### `crates/cli`: the `otto` executable

`src/main.rs` starts the process and calls `otto_cli::run` (`src/run.rs`),
the composition root. Command modules: `acp`, `config_command`,
`flags/`, `mcp/`,
`panic_cleanup`, `plugin`, `run/`, `sandbox_setup`, `serve/`, `setup`, `storage`,
`terminate`, `trust` and `workspace_command`. The terminal frontend is in
`otto-tui` (next section). `main` and `run` call
`otto_tui::tui::{run_with_observer_bindings, attach}` and
`otto_tui::cli::{login, repl}`.
The crate depends on `otto-core`, `otto-assembly`, `otto-controller`, `otto-tui`, `otto-http-server` and `otto-acp`. It owns the `[[bin]] name = "otto"` target.

Its integration tests in `crates/cli/tests/` drive the built binary or
`otto_cli::run`: `acp_attach`, `acp_stdio`, `binary_e2e`,
`binary_e2e_unconfined`, `serve_listen`, `sigkill`, `sigterm`,
`tui_attach_pty`, `tui_pty`, `tui_observer_pty`, `tui_queued_input_pty`,
`tui_tool_rows`, `program_resume_pty`, `version`, `plugin_cli`, with
support code in `binary_harness/`. Run one with
`cargo test -p otto-cli --test <name>`.

### `crates/tui`: the terminal interface

`otto_tui::tui` is the full-screen TUI (see below) and `otto_tui::cli` holds
`login`, `repl` and `repl_commands`, because `tui` uses them. `cli/mod.rs`
also re-exports `otto_controller` as `controller` and `otto_assembly::sandbox_switch`.
`tui/attach` uses `otto-http-client`. `osc7501` and `osc7577` encode the
program status and program resume reports, and `program_resume` is the
frontend's use of the latter. The crate depends on `otto-assembly`, `otto-controller` and
`otto-http-client` and never on `otto-cli`. Its unit tests are beside the
modules (`cargo test -p otto-tui --lib`), and `tests/tui_boundary.rs` guards
the dependency directions inside `tui/`. The PTY tests that drive the `otto`
binary are in `crates/cli/tests/`.

The other modules group native responsibilities:

- **User entry points:** the terminal frontend (`tui/`, `cli/{login,repl,repl_commands}`) is in `otto-tui` and the binary is in `otto-cli`. The HTTP server, ACP frontends and the `otto serve` client are in `otto-http-server`, `otto-acp` and `otto-http-client`.
- **Remote and external integrations:** the `otto-mcp` crate (MCP client), the `otto-plugin`, `otto-skill` and `otto-memory` crates (plugins, skills and the client of a memory plugin), the `otto-provider` crate (provider clients and wire codecs), the `otto-auth` crate (ChatGPT sign-in and credential storage), and
  the `otto-http-client` crate (the client for a running `otto serve`).
- **Local state and reliability:** the `otto-approval` crate (shared authority), the `otto-session` crate (session files, writer lease), the `otto-workspace` crate (workspace identity marker), the `otto-config-store` crate (configuration files),
  the `otto-usage` crate (usage collection and the usage store), `otto_session::failover` (commit guard and writer registry), and `otto-schedule` (typed store port, tools, worker).
- **Plugin packages:** `otto-plugin/src/lib.rs` owns snapshot installation, the user registry,
  package validation and Skills/MCP adaptation with content-bound trust.
  `hooks.rs` in `otto-plugin` adapts authorized `dev.otto` hooks/tools through the native
  sandbox; `otto-agent/src/hooks.rs` is the neutral lifecycle port.
  Claude Code `hooks.json` is not read: `package.rs` in `otto-plugin` reports one
  diagnostic per package, and a `lua` handler in a `dev.otto` manifest fails
  the package load.
  `otto-cli/src/plugin.rs` exposes management commands; shared runner construction loads
  packages for every native frontend.
- **Agent capabilities:** the `otto-tool` port and its implementation crates (`otto-file-tools`, `otto-shell-tool`, `otto-web-tools`, `otto-session-tools`, `otto-model-tools`), the `otto-sandbox` crate, the `otto-workspace` crate (confined `Workspace`), skills in `otto-skill`, sub-agents in `otto-subagent`, delivery in `otto-delivery` and scheduling in `otto-schedule`.
  `otto-sandbox/src/info.rs` holds `SandboxInfo`, `control.rs` the
  `SandboxControl` contract that `otto_controller::Controller` accepts, and `git.rs` the
  bounded `git` runner. `sandbox_edit.rs` in `otto-config-store` holds the
  `[sandbox]` configuration edits behind `/sandbox allow`, because it uses the
  configuration file writer. `otto-sandbox/src/read_denylist.rs` owns the
  built-in read denylist constants and `ReadDenylist`, which decides whether a
  path is covered; the Seatbelt profile module renders the read denylist and
  the `read_paths` exceptions (`seatbelt/profile/deny_roots.rs` builds the deny
  set and filters the exceptions) instead of discovering read roots.
  `otto-assembly/src/sandbox_runtime/child_environment.rs` resolves the host and child
  environment of a sandboxed command (real `HOME`, `ZDOTDIR`, `CARGO_HOME`).
  `otto-subagent/src/tools.rs` owns the nonblocking `agent_yield` capability;
  `otto-agent/src/lib.rs` settles batches and yields safely, while
  `otto-turn-limits/src/progress.rs` owns the bounded per-turn edit-batching advisory.
- **Runtime assembly:** `otto-assembly/src/`. **Session controller:** `otto-controller/src/`.
- **Test-only fault injection:** `faults/` (compiled under `cfg(test)` or the
  `fault-injection` feature) holds the decorators over `otto-assembly` traits
  (`otto-assembly/src/faults/mcp.rs`, `otto-assembly/src/faults/sandbox.rs`); the fault vocabulary, the file,
  publish, SQL and crash doubles and the scripted loopback HTTP server
  (`http.rs`) are in `crates/faults/src/`; see
  [Fault injection](development/testing.md#fault-injection).
- **Test support:** `otto-assembly/src/fixtures.rs` (compiled under `cfg(test)` or the
  `test-support` feature, which implies `fault-injection`): the offline
  two-provider configuration, `Builder` and `Shared` on temporary directories and
  `fixtures/scripted_provider.rs`, the scripted OpenAI-compatible origin
  server on `otto-faults/src/http.rs` that the binary, `runtime_session` and controller tests
  talk to. `otto-controller/src/fixtures.rs` (feature `test-support`, which enables `otto-assembly/test-support`)
  adds the fixtures that need a `Controller`: controllers on temporary directories and
  `fixtures/runtime_session.rs`, which starts the `otto_assembly::startup` composition for a test.
  Dependent crates enable `test-support` through a dev-dependency on the crate whose fixtures they use.
  `otto-assembly` also holds `memory_injection` (injects a fake memory service in place of a plugin source) and exposes test-only constructors the dependent crates use (`Runner::scripted`,
  `Controller::push_notice`, `otto_tool::testutil`, `otto_subagent::doubles` and in-memory SQLite store constructors). Such items are public and gated
  `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`.
- **Single-caller helpers:** `clock.rs` in `otto-assembly` (the
  process monotonic clock), `retry.rs` in `otto-provider` (retry budget and backoff
  arithmetic for the provider clients), and `urlprivacy.rs` with its
  private parser `gourl.rs` in `otto-redact` (URL userinfo extraction for redaction and
  environment filtering).
- **Terminal protocol encoders in `otto-tui`:** `osc7501.rs` (program
  status reports) and `osc7577.rs` (program resume reports).
- **Cross-cutting native helpers:** `otto-http-transport` (`sse/`, and
  `tls_provider.rs`, which installs `ring` as the process-wide rustls crypto
  provider; every reqwest client is built through its `http_client_builder()`
  or `http_client()`, and `otto-http-server/src/tls.rs` takes its provider from
  `install()`), and `otto-log` (the process logger: one instance built at the
  composition root and passed to its consumers). `otto-log/src/diagnostics.rs` owns the
  private rotating execution files; `otto-core/src/diagnostics.rs` supplies the
  content-free observation boundary used by provider and agent operations. Event names and fields are in
  [diagnostics guide](manual/observability.md#logs-metrics-and-request-correlation).

### Persistent state and storage ownership

Domain directories own typed repository ports and state semantics. Concrete
schema, physical row mappings and SQL live in the domain module as `sqlite.rs`
or `sqlite/` files; the session store lives in the `otto-session` crate. The `otto-storage`
crate holds the SQLite driver, the SQL layer (`sql.rs`, `worker.rs`) and the
generic schema validation helper `schema_objects.rs`, and depends on no
workspace crate. The POSIX file driver and the `FileDriver` contract
are in `otto-fs` (`src/posix.rs`, `src/files.rs`). `otto-assembly/src/storage.rs`
opens concrete repositories at their local paths and injects domain ports into
consumers. Backend packages retain their physical mappings and I/O.

| State | Domain owner | Current adapter |
| --- | --- | --- |
| Approval authority and isolated smart review | `otto-approval/src/{contracts,repository,service,reviewer}.rs`, `otto-assembly/src/approval_review.rs`, `otto-core/src/approval/` | `otto-approval/src/sqlite.rs`; `otto-approval/src/model_change.rs` (model and provider changes) |
| Session transcripts | `otto-transcript/src/`, `otto-session/src/repository.rs` | `otto-session/src/{store,prepared,list,fork,lease}.rs` |
| Schedules | `otto-schedule/src/store.rs` | `otto-schedule/src/sqlite.rs` |
| Tasks | Their domain repository modules | `otto-subagent/src/sqlite.rs` |
| Usage | `otto-usage/src/{lib,repository}.rs` | `otto-usage/src/sqlite.rs` |

`otto_assembly::storage::Storage` uses the local SQLite driver for SQL-backed
state and the confined POSIX file driver for sessions. `otto-storage/src/worker.rs` owns
optional async adapter I/O. See the
[storage contract](development/architecture.md#native-storage-contracts) for
capability and compatibility boundaries.

`otto-subagent/src/reports.rs` owns persistent workspace research reports and automatic
final-answer overflow capture; `otto-subagent/src/scratch.rs` owns temporary downloads
that are removed when the child exits. Both use pinned workspace handles.

Place native tool execution in the implementation crate that owns the tool:
`read`, `write` and `edit` in `otto-file-tools`, `bash` in `otto-shell-tool` (it
goes through `otto-sandbox`), `web_fetch` and `web_search` in `otto-web-tools`,
`update_plan`, `manage_goal` and `session_info` in `otto-session-tools`, and
`list_models` in `otto-model-tools`. `otto-tool` holds the `Tool` trait, the
`Registry` and the helpers, and depends on no implementation crate. A new tool does
not change `otto-tool`: `otto-assembly` registers it. The MCP tool adapter is in `otto-mcp`, the `skill` tool is in `otto-skill`, the memory tools are in `otto-memory`, and the session approval control tools (`otto-controller/src/otto_tool.rs`) are in `otto-controller` because they need `Controller`. A tool that belongs
to a feature lives in that feature's module and `otto-assembly` registers it:
`otto-schedule/src/tools.rs` (`schedule`, `schedule_list`, `schedule_cancel`),
`otto-schedule/src/remind.rs` (`remind`, `remind_status`, `remind_cancel`),
`otto-subagent/src/tools.rs`, `otto-delivery/src/tool.rs`,
`otto-assembly/src/task_control/tools.rs` (`task_queue`, `task_steer`, `task_reply`).
Workspace path enforcement
is `otto-sandbox/src/workspace/confined.rs` (`Workspace`; the `.git` read-only list is `workspace/git_read_only.rs`) over the pinned directory handles in
`otto-fs/src/root.rs` and the Go-style path helpers in
`otto-fs/src/gopath.rs`. The
declared retry safety of every built-in tool is aggregated in
`otto-controller/src/retry_safety.rs`. Keep session persistence append-only.

The TUI (`crates/tui/src/tui/`) separates terminal interaction from feature behavior. `tui/features/`
contains injected presenters and the command catalog; `tui/interaction.rs`
and its composer submodule hold shared terminal-independent controls;
`tui/backend.rs` owns asynchronous requests and scope tickets;
`tui/widgets.rs` and `tui/render.rs` draw views and application snapshots.
Add an interactive feature by implementing a presenter and registering it in
the catalog. Keep local and `--attach` input on the same composer, and return
scoped replies through the backend contract. `crates/tui/tests/tui_boundary.rs`
guards these dependency directions.

Local TUI status projections (including input recovery, command receipts and
task/skill lists) use the backend's blocking worker, with at most one status
request in flight and a 500 ms polling interval in idle and active turns.
Drawing and terminal input use the current UI snapshot without session-history
queries. Status replies retain session/generation scope; turn transitions and
command receipts invalidate older replies, and streamed usage stays authoritative
while a turn is active.

`tui/frame_gate.rs` owns redraw pacing shared by local idle, local active-turn
and `--attach` loops. Timer ticks and unchanged local status do not draw;
background request completions draw when they update their visible projection.
Consecutive streamed text/reasoning events are applied in order but share
terminal frames; input, approvals, interruption, errors and lifecycle boundaries
draw immediately. The terminal reader batches ready wheel steps in one direction,
collapses ready resize redraws and keeps only the latest consecutive drag-extend
coordinate. Direction changes, keys, paste, and drag start/end retain exact order.

### Chat connector

`chat-connector/` starts `otto acp` over stdio, either a local agent or
`otto acp --attach` to reach `otto serve` through its Unix socket. Both use
ACP v1. See the [ACP guide](manual/acp.md#acp-agent-server).

## Common change paths

| If you are changing… | Start with… | Then check… |
| --- | --- | --- |
| A CLI command, flag, REPL command, or process lifecycle behavior | `crates/cli/src/` | `otto-controller/src/` and the relevant frontend tests |
| Shared agent turn behavior, messages, tool schemas, or session encoding | `crates/agent/src/`, `crates/core/src/model.rs`, `tool.rs`, or `crates/transcript/src/` | Native callers |
| Provider HTTP behavior | `crates/provider/src/` | The matching `codec` module in the same crate |
| Shared approvals and model-initiated consent | `otto-approval/src/`, `otto-core/src/approval.rs`, `otto-tool/src/approval.rs` | Domain adapters, TUI, HTTP, ACP and chat connector |
| Agent self-help and pending approval dialogue | `otto-controller/src/otto_tool.rs`, `otto-controller/src/approval_control.rs` | `otto-assembly/src/builder.rs`, ACP, HTTP, chat and TUI input paths |
| Active-task guidance and model follow-ups | `otto-agent/src/steering.rs`, `otto-controller/src/task_control.rs`, `otto-assembly/src/task_control.rs`, `otto-assembly/src/task_control/tools.rs` | runtime tool/prompt wiring, HTTP/ACP and connector routing |
| Per-turn chat channel context | `otto-controller/src/channel.rs`, then ACP prompt parsing | Core per-run system context, HTTP turn queue, `crates/http-client/`, and `chat-connector/` |
| Web fetch and search tools, destination policy | `otto-web-tools/src/` (`policy.rs` is the SSRF boundary) | `otto-assembly/src/builder/runner_tools.rs` (`web_tools`) |
| Native tool execution or sandbox behavior | `crates/file-tools/src/`, `crates/shell-tool/src/`, `crates/web-tools/src/`, `crates/session-tools/src/`, `crates/model-tools/src/` or `crates/sandbox/src/` | Workspace and sandbox contract tests |
| Bash command parsing for approval rules, review facts and effect classification | `crates/approval/src/shell.rs` | `otto-shell-tool/src/bash.rs`, `otto-approval/src/policy.rs`, `otto-core/src/approval/rules.rs` |
| HTTP API behavior | `crates/http-server/src/` | `crates/events/` for the event schema, `crates/http-transport/src/sse/frame.rs` for the SSE frame, `crates/mcp/src/wire_status.rs` for the mcp row |
| ACP integrations | `crates/acp/src/` | `crates/http-client/` for attach mode; `chat-connector/` for chat connector behavior |
| Wake-turn replies sent outside a prompt | `otto-controller/src/approval.rs` (`run_with_channel`), `crates/acp/src/lib.rs` wake loop | the `wake-replies` HTTP route, `crates/http-client/`, `chat-connector/internal/bridge` |
| Scheduled deliveries (`schedule` tools, due runs, delivery and write-back) | `crates/schedule/src/`, `crates/controller/src/scheduled.rs` | turn origin in `otto-controller/src/approval.rs`, the worker spawn in `otto-cli/src/run/process.rs` and `serve.rs`, HTTP schedule routes, ACP `_otto/schedule/deliver`, `chat-connector/internal/bridge` |
| Memory recall, observation, `/remember` and retraction notices | `crates/core/src/memory`, `crates/memory/src/client.rs`, `otto-assembly/src/wiring/plugin_memory.rs`, `crates/agent/src/memory*.rs` | The plugin command protocol in the [manual](manual/memory-and-extensions.md#memory-command-protocol), `crates/assembly/tests/memory_*` and `crates/controller/tests/memory_*`, the [decision record](specs/2026-12-12-remove-builtin-memory-store.md) |
| Persistent sessions or token aggregates | The matching native state module | Its store and lifecycle tests |
| Cross-workspace delivery tasks (target admission, approval, worktree setup, handoff) | `crates/delivery/src/lib.rs`, then `crates/cli/src/serve/delivery.rs` (`DeliveryManager`, `DeliveryBroker`, `DeliveryToolFactory`) | [user manual](manual/servers-and-connectors.md#cross-workspace-deliveries), `otto_workspace::admission`, `ParentToolSlot` in `otto-assembly/src/builder.rs`, the receipt/task ledger tests |

## Dependency and documentation rules

- Keep dependencies pointed toward shared contracts: frontends and native
  integrations depend on `otto-core`; `otto-core` does not depend on native
  services or frontends.
- Keep HTTP/SSE DTOs in `crates/http-server/src` separate from internal types;
  share only the wire types that genuinely cross frontend boundaries.
- `docs/specs/` retains only still-useful contracts, rationale and decision gates;
  each note states its status. Current use and contributor workflows belong in
  the manual and development guide, not historical implementation plans.
- When moving a module or changing ownership, update this map, `AGENTS.md`,
  and the relevant detailed contract together.

## Verification

For documentation-only changes, check links and review the rendered Markdown.
For code organization changes, the canonical repository gates are described
in the [development guide](development/workflow.md#local-verification).
