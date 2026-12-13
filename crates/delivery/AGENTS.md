# The otto-delivery crate

The [repository rules](../../AGENTS.md) apply. This crate holds the
`start_delivery_task` tool. Changes to it follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: cross-workspace delivery (`lib.rs`, `receipt.rs`, `sqlite.rs`, `tool.rs`).
  Scheduled delivery is in [otto-schedule](../schedule/AGENTS.md).
- SQL stays in `sqlite.rs`; `crates/controller/tests/storage_boundary.rs` checks it.
- Dependencies: `otto-tool`, `otto-sandbox` and the lower crates. Never depend
  on `otto-assembly` or a frontend crate.
- Callers import `otto_delivery::<item>`. Neither this crate nor its callers
  re-export it.
- A test that needs the runtime composition belongs in `otto-assembly`, not here.
  A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-delivery`.
