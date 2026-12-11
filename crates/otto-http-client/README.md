# `otto-http-client` — HTTP client for `otto serve`

`otto-http-client` is the typed Rust client used by frontends to call `otto serve` over its Unix socket. It exposes session, turn/SSE, status, approval, task, timer, workflow, sandbox, MCP and memory-review operations.

**Non-goals:** it is not the server or route owner (see [`../otto-http-server/README.md`](../otto-http-server/README.md)); it does not own CLI or TUI behavior. It must not depend on `otto-http-server`, `otto-acp` or `otto-app`. The current consumers include the TUI attach mode and ACP attach relay.

## Modules

- [`src/lib.rs`](src/lib.rs) — `Client`, `Error`, shared HTTP/error handling, SSE reader and `TurnStream`/`StatusStream` contracts.
- [`src/sessions.rs`](src/sessions.rs), [`src/session_operations.rs`](src/session_operations.rs) — session listing/opening and session operations.
- [`src/tasks.rs`](src/tasks.rs), [`src/approvals.rs`](src/approvals.rs) — task and approval calls.
- [`src/timers.rs`](src/timers.rs), [`src/workflows.rs`](src/workflows.rs), [`src/workflow_observer.rs`](src/workflow_observer.rs) — timers, workflow operations and observer stream.
- [`src/sandbox.rs`](src/sandbox.rs), [`src/mcp.rs`](src/mcp.rs), [`src/memory_review.rs`](src/memory_review.rs) — corresponding route-family calls.
- [`src/tests.rs`](src/tests.rs) and [`src/tests/`](src/tests/) — in-process router tests grouped by behavior.

## Read and trace the flow

1. Read [`Cargo.toml`](Cargo.toml) and the contract at the top of [`src/lib.rs`](src/lib.rs): one client is associated with one socket path, calls do not retry or impose timeouts, and SSE stream closure has defined semantics.
2. Follow `Client` construction and request/error decoding in `lib.rs`; route-family modules build on this shared machinery rather than duplicating transport behavior.
3. For a unary operation, follow the relevant module (for example [`src/sessions.rs`](src/sessions.rs)) from public method through path, request/response types and error handling.
4. For a turn or status stream, trace the shared SSE parsing in `lib.rs`; `start_turn` returns on headers, then `TurnStream::next` yields ordered frames. A stream missing its terminal `turn_end` is interrupted, not a successful complete turn.
5. When a frontend calls a newly added server route, add the corresponding client method here and keep its contract aligned with [`../otto-http-server/README.md`](../otto-http-server/README.md) and the server route.

## Verification and upkeep

Run `cargo test -p otto-http-client`; tests exercise an in-process Axum router and use shared fixtures via `otto_runtime::fixtures`. When changing a method's wire contract, update the matching server route and tests in the same PR. Keep module ownership, transport semantics, and the focused verification command current in this README in the same PR as relevant implementation changes.
