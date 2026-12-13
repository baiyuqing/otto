# `otto-deadline`

`otto-deadline` provides monotonic deadlines for native asynchronous operations and the `OperationControl` that one invocation holds.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `Deadline` (an absolute `tokio::time::Instant`, or no limit; `after`, `child`, `earlier`, `remaining`, `expired`) and `Control` (a `Deadline`, a cancellation token and the first typed stop reason; it implements `otto_core::operation::OperationControl`).

## Boundaries

- Dependencies: `otto-core` (the `OperationControl` trait and `OperationStopReason`), `tokio` (time driver only) and `tokio-util`. It never imports `otto-application`.
- Dependents: `otto-application` (turn deadline, approval review), `otto-subagent` (child run budgets).
- It is a separate crate because `otto-core` and `otto-agent` take no `tokio` runtime dependency, and both `otto-application` and `otto-subagent` need `Control` and `Deadline`.
- The Go-style spelling of elapsed times (`round_to_seconds`) is in `otto_core::duration_text`, not here.

## Verification

Run `cargo test -p otto-deadline`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
