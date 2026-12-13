# The otto-schedule crate

The [repository rules](../../AGENTS.md) apply. This crate holds the scheduling
tools (`schedule`, `schedule_list`, `schedule_cancel`, the timer tools).
Changes to them follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: time rules, the SQLite store, the tools, the timers and the worker.
  Session wiring, running a scheduled prompt through the agent and arming timers
  per session stay in `otto-application`.
- Dependencies: `otto-tool`, `otto-approval`, `otto-session` and the lower
  crates. Never depend on `otto-application`, `otto-delivery` or a frontend
  crate.
- Callers import `otto_schedule::<item>` and `otto_schedule::<module>::<item>`.
  Neither this crate nor its callers re-export them.
- SQL stays in `sqlite.rs` and `sqlite/`.
- A test that needs the runtime composition belongs in `otto-application`, not here.
  A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-schedule`.
