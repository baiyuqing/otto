# `otto-http-server` — HTTP and SSE frontend

`otto-http-server` implements the HTTP/JSON/SSE application surface behind `otto serve`. It maps requests to shared Otto application behavior and streams turn, session and status events to clients. `otto_http_server::Server` is its public entry point.

**Non-goals:** process startup, command-line flags and lifecycle belong to `otto-cli`; shared behavior used by multiple frontends belongs in `otto_controller`, not in routes. This crate does not own the typed client (`otto-http-client`) or ACP protocol (`otto-acp`). HTTP/SSE-specific DTOs stay here; wire types shared across frontends belong in `otto-events`, `otto-mcp` (`McpServer`) and `otto-http-transport` (SSE frames).

## Modules

- [`src/lib.rs`](src/lib.rs) — router/server composition, state, exports and concurrency overview.
- [`src/listen.rs`](src/listen.rs), [`src/tls.rs`](src/tls.rs), [`src/auth.rs`](src/auth.rs), [`src/middleware.rs`](src/middleware.rs), [`src/authorization.rs`](src/authorization.rs) — listener, TLS, authentication, request middleware and operation authorization.
- [`src/session_routes.rs`](src/session_routes.rs), [`src/session_stream.rs`](src/session_stream.rs), [`src/session_stream/sse.rs`](src/session_stream/sse.rs) — session endpoints and event replay/follow delivery.
- [`src/turn_routes.rs`](src/turn_routes.rs), [`src/turn_runner.rs`](src/turn_runner.rs), [`src/turn.rs`](src/turn.rs) — turn admission/execution and event recording. `turn_runner.rs` holds `ServeHost`, the `TurnHost` that gives each session's `otto_controller::turn_scheduler::TurnScheduler` its turn objects, events and logs; the scheduler owns the queue, the journal, wake turns and their retries, and restore after a restart. [`src/session_activity.rs`](src/session_activity.rs) holds the session's admission, latest turn and approval wait, and [`src/compact.rs`](src/compact.rs) takes the scheduler's compaction claim. [`src/turn/lifecycle.rs`](src/turn/lifecycle.rs) holds the turn phases (queued, running, finished) and their transitions. [`src/turn/event_writer.rs`](src/turn/event_writer.rs), [`src/turn/event_store.rs`](src/turn/event_store.rs), [`src/turn/event_read.rs`](src/turn/event_read.rs) separate event writing, storage and reads.
- [`src/workspaces.rs`](src/workspaces.rs), [`src/workspace_factory.rs`](src/workspace_factory.rs), [`src/fs.rs`](src/fs.rs), [`src/diff.rs`](src/diff.rs) — workspace selection, construction and filesystem-facing operations.
- [`src/approvals.rs`](src/approvals.rs), [`src/tasks.rs`](src/tasks.rs), [`src/task_control.rs`](src/task_control.rs), [`src/agents.rs`](src/agents.rs) — approval and task/agent routes.
- [`src/timers.rs`](src/timers.rs), [`src/schedule.rs`](src/schedule.rs) — timer and schedule endpoints.
- [`src/mcp.rs`](src/mcp.rs), [`src/skills.rs`](src/skills.rs), [`src/sandbox.rs`](src/sandbox.rs), [`src/config_routes.rs`](src/config_routes.rs) — supporting API route families and their DTOs.
- [`src/registry.rs`](src/registry.rs), [`src/session_retirement.rs`](src/session_retirement.rs), [`src/session_event_log.rs`](src/session_event_log.rs), [`src/local_commands.rs`](src/local_commands.rs), [`src/wake_replies.rs`](src/wake_replies.rs), [`src/delivery.rs`](src/delivery.rs), [`src/sandbox_changes.rs`](src/sandbox_changes.rs), [`src/status.rs`](src/status.rs), [`src/responses.rs`](src/responses.rs) — the open-session registry (lookup, eviction, idle sweep, resume), session deletion and archiving, the per-session event log, human command execution, cursor-based wake replies, read-only delivery task status, `[sandbox]` configuration changes, the status snapshot with health, info and usage routes, and error/JSON response helpers.
- [`src/tests.rs`](src/tests.rs), [`src/tests/`](src/tests/) and [`src/turn/tests.rs`](src/turn/tests.rs) — route, listener, event and behavior tests.

## Read and trace the flow

1. Check [`Cargo.toml`](Cargo.toml) and [`src/lib.rs`](src/lib.rs) for dependencies, public server API and shared-state/concurrency boundaries. Session-map locking is short-lived; individual session state coordinates admission and approval waits, and each session's scheduler owns the running turn, queued work and wake turns.
2. Trace router composition from `lib.rs`, through middleware/auth/authorization, into the relevant route module. A route should translate HTTP input/output and delegate shared agent-domain behavior to `otto-controller`.
3. For a turn, follow `turn_routes.rs` into `turn_runner.rs` (a direct turn holds a scheduler claim, a queued turn is enqueued and run by `ServeHost::run_queued`, a wake turn by `ServeHost::run_wake`) and `turn.rs`: controller events are recorded independently of the agent's synchronous emit callback, then session-stream code replays/follows them as SSE.
4. For a new route consumed by another frontend, identify the corresponding call in [`../http-client/README.md`](../http-client/README.md) and update the client method and wire-contract tests in the same change.
5. For listener/process behavior, follow `listen.rs`/`tls.rs` and then the `otto-cli` `serve_listen` process scenarios; flags and process startup remain in the CLI crate.

## Verification and upkeep

Run `cargo test -p otto-http-server` for the crate suite. Tests use shared `otto_assembly::fixtures`, `otto_assembly::faults` and `otto_controller::fixtures` through `test-support`; keep doubles centralized. Process-level `otto serve` cases are in `crates/cli/tests/serve_listen`. Keep this guide's route ownership, module map, request-to-stream flow and verification advice updated in the same PR whenever the server surface or responsibilities change.
