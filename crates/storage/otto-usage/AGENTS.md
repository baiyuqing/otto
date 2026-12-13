# The otto-usage crate

The [repository rules](../../../AGENTS.md) apply. Use the
[ownership map](../../../docs/code-organization.md#repository-map).

- Scope: usage collection (`Collector`, `Sink`, `Context`, records), the
  `UsageRepository` trait and the SQLite `Store` with its aggregate queries.
- Dependencies: `otto-core`, `otto-agent`, `otto-storage` and external crates.
  Never depend on `otto-application`, `otto-session` or a frontend crate.
- Callers import `otto_usage::<item>`. Neither this crate nor its callers
  re-export it.
- SQL and the schema stay in `sqlite.rs` and `sqlite/`.
  `crates/otto-application/tests/storage_boundary.rs` checks that no other file
  holds SQL or imports the driver.
- A record never contains prompt, tool argument, tool output or response text.
- A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-usage`.
