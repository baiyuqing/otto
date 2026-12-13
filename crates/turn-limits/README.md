# `otto-turn-limits`

`otto-turn-limits` holds the policies that decide when a turn must stop: the token, provider-step and active-time budget, and the no-progress guard. It performs no I/O. The caller supplies the clock.

## Scope and entry points

- [`src/budget.rs`](src/budget.rs): `BudgetPolicy` and `Limit` (three limits: `max_tokens` and `max_duration` shared by a root turn and everything it starts, `max_steps` per controller turn), `RootBudget` (the shared token count and active-time clock), `TurnBudget` (a root plus one step counter), `BudgetScope` (`Fresh` or `Shared`) and the defaults `DEFAULT_MAX_TOKENS`, `DEFAULT_MAX_STEPS`, `DEFAULT_MAX_DURATION_SECS`. A refusal is an `otto_core::budget::Exceeded`.
- [`src/budget/clock.rs`](src/budget/clock.rs): `MonotonicClock`, `SharedClock`, `untimed`, `ManualClock` (tests) and the active-time meter.
- [`src/budget/holder.rs`](src/budget/holder.rs): `Holder`, the guard that counts one run on the root's clock. It implements `otto_core::budget::HolderControl`, which `HolderHandle` and `UserPause` call.
- [`src/budget/session.rs`](src/budget/session.rs): `SessionBudgetCell`, `SessionBudget`, `WakeGate`, `Withheld` and `SkipReport`, the per-session root that wake and follow-up turns share.
- [`src/progress.rs`](src/progress.rs): `ProgressPolicy`, `ProgressGuard` (repeated call, repeated failure and cycle detection, the edit advisory) and `canonical_arguments`. A stall is an `otto_core::progress::Stall`.

## Boundaries

- Dependencies: `otto-core` (models, tool results, `Exceeded`, `Stall`, `HolderControl`) and `serde_json`. It never imports `otto-agent` or a crate above it.
- `otto-core` does not import this crate. The outcome types that core contracts carry (`Exceeded`, `BudgetKind`, `Stall`, `StallKind`) and the pause handle (`HolderHandle`, `UserPause`) stay in `otto_core::budget` and `otto_core::progress`.
- Dependents: `otto-agent`, `otto-assembly`, `otto-controller`, `otto-approval`, `otto-config`, `otto-subagent`.

## Trace a change

For a limit that stops a turn too early or too late, start at `TurnBudget::admit_step` and `RootBudget::admit_shared`. For active time that counts a user wait, start at `budget/holder.rs` and `budget/clock.rs`. For a stall that is missed or reported falsely, start at `ProgressGuard::observe_execution`. The configuration keys are `[agent.budget]` and `no_progress_repeats` and `no_progress_failures` under `[agent]`, resolved by `otto-config`.

## Verification

Run `cargo test -p otto-turn-limits`. A change to an outcome type or to `HolderControl` also needs `cargo test -p otto-core`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
