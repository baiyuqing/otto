# The otto-transcript-view crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: folding stored history and live turn events into display items
  (`Item`, `from_history`, `reduce`, phase text) and the argument formatting
  those items use. The crate is I/O-free; `tests/io_boundary.rs` fails on
  `std::fs`, `std::process`, `std::net`, `std::env`, stdio and `now()` calls
  outside `#[cfg(test)]`.
- Dependencies: `otto-core`, `otto-events`, `serde` and `serde_json`. Never
  depend on `otto-session`, `otto-http-server`, `otto-http-client`,
  `otto-application` or a crate above them. Do not define event types here:
  they belong in `otto-events`.
- Callers import `otto_transcript_view::<item>`. Neither this crate nor its
  callers re-export it.
- `Item` serialization is read by the browser view component. Do not change
  names or field order as a side effect.
- Unit tests sit next to the code (`src/tests.rs`). Run them with
  `cargo test -p otto-transcript-view`.
