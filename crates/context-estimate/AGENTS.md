# The otto-context-estimate crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: token size estimates of messages and provider requests. The crate is
  I/O-free; `tests/io_boundary.rs` fails on `std::fs`, `std::process`,
  `std::net`, `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- Dependencies: `otto-core` and `otto-transcript` only. Never depend on
  `otto-agent` or `otto-compaction`.
- Callers import `otto_context_estimate::<item>`. Neither this crate nor its
  callers re-export it.
- The estimates are a compatibility surface for the compaction triggers and the
  context report. Do not change a constant as a side effect.
- Unit tests sit next to the code. Run them with
  `cargo test -p otto-context-estimate`.
