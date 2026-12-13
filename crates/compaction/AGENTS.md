# The otto-compaction crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: choosing which history to compact, building and validating the summary
  request, and the checkpoint block format. The crate is I/O-free;
  `tests/io_boundary.rs` fails on `std::fs`, `std::process`, `std::net`,
  `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- Dependencies: `otto-context-estimate`, `otto-core`, `otto-redact`,
  `otto-transcript` and external crates only. Never depend on `otto-agent`.
  Hooks, the turn budget, provider calls and session writes belong in
  `otto-agent`. A function here takes `CompactionRequestSettings` or plain
  values, never the agent `Options`.
- Callers import `otto_compaction::<module>::<item>`. Neither this crate nor its
  callers re-export it.
- The summary prompt, the required headings and the checkpoint block format are
  compatibility contracts with persisted checkpoints. Do not change them as a
  side effect.
- Unit tests sit next to the code. Run them with `cargo test -p otto-compaction`.
