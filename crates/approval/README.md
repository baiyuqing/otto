# `otto-approval`

`otto-approval` is the approval service: the durable record of requests that need a decision (a tool call, a sandbox change, a model change, a plugin execution), who decides them, and the persisted events. The request and decision types are in `otto-core` (`otto_core::approval`).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the module list and the `Service::open` and `Service::in_memory` constructors.
- [`src/service.rs`](src/service.rs) and `src/service/`: `Service`, the state transitions (create, decide, cancel, wait, expire) and `digest`.
- [`src/coordinator.rs`](src/coordinator.rs) and [`src/policy.rs`](src/policy.rs): review of a request by a registered reviewer, and the rule that a review cannot replace an explicit human gate.
- [`src/reviewer.rs`](src/reviewer.rs): the `ReviewProvider` trait and the review context. The provider implementation that calls a model is in `otto-assembly`.
- [`src/shell.rs`](src/shell.rs) and `src/shell/`: static shell analysis with tree-sitter, used by approval rules and review facts.
- [`src/repository.rs`](src/repository.rs), [`src/codec.rs`](src/codec.rs), [`src/sqlite.rs`](src/sqlite.rs) and `src/sqlite/`: the `ApprovalStore` port, the persisted envelope format and its SQLite repository.
- [`src/model_change.rs`](src/model_change.rs): the adapter that applies a confirmed model change through `otto-config-store`.
- [`src/user_wait.rs`](src/user_wait.rs): marks a run that waits for a user decision so the wait does not count against the run budget.

## Boundaries

- Dependencies: `otto-core`, `otto-turn-limits` (the run budget that a user wait does not count against), `otto-config`, `otto-config-store`, `otto-process`, `otto-session`, `otto-storage` and external crates (`tree-sitter`, `tree-sitter-bash`, `sha2`, `serde`, `tokio`). It never imports `otto-assembly` or a frontend crate.
- Dependents: `otto-tool` (the registry that creates requests), `otto-shell-tool` (bash approvals), `otto-schedule`, `otto-subagent`, `otto-mcp`, `otto-assembly`, `otto-controller`, `otto-http-client`, `otto-http-server`, `otto-acp`, `otto-tui`, `otto-cli`.
- SQL and the SQLite driver are confined to `sqlite.rs` and `sqlite/`. `otto-controller/tests/storage_boundary.rs` checks this for this crate.

## Verification

Run `cargo test -p otto-approval`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
