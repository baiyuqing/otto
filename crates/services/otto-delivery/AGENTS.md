# The otto-delivery crate

The [repository rules](../../../AGENTS.md) apply. This crate holds the
`start_delivery_task` tool and the scheduling tools (`schedule`,
`schedule_list`, `schedule_cancel`, the timer tools). Changes to them follow
[capability descriptions](../../../docs/development/contracts.md#capability-descriptions).

- Scope: cross-workspace delivery (`lib.rs`, `receipt.rs`, `tool.rs`) and the
  `schedule` module (time rules, the SQLite store, the tools, the timers and
  the worker). Session wiring, running a scheduled prompt through the agent and
  arming timers per session stay in `otto-application`.
- Dependencies: `otto-tool`, `otto-approval` and the lower crates. Never depend
  on `otto-application` or a frontend crate.
- Callers import `otto_delivery::<item>` and `otto_delivery::schedule::<item>`.
  Neither this crate nor its callers re-export them.
- SQL stays in `schedule/sqlite.rs` and `schedule/sqlite/`.
- A test that needs the runtime composition belongs in `otto-application`, not here.
  A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-delivery`.
