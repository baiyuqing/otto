# Agent loop

The [repository rules](../../AGENTS.md) apply. This crate holds the I/O-free
agent loop. Contracts and formats it uses are in
[otto-core](../core/AGENTS.md), their implementations in
[otto-application](../application/AGENTS.md).

- The crate performs no I/O. `tests/io_boundary.rs` fails on `std::fs`,
  `std::process`, `std::net`, `std::env`, stdio and `now()` calls outside
  `#[cfg(test)]`. The caller injects the clock, the identifier generator, the
  provider, the tool executor and the session.
- Dependencies: `otto-core`, `otto-redact`, `otto-transcript`, `otto-turn-limits` and external crates only. Never depend on
  `otto-application`, `otto-session` or a crate above them. The loop does not name
  a concrete provider codec in production code. Provider-specific request
  shaping goes through the `Provider` and `RequestSizer` ports.
- A type that a core contract needs (`Session`, `Mailbox`, `Diagnostics`,
  config resolution) lives in `otto-core`, not here. Core never imports this
  crate.
- Callers import `otto_agent::...` and `otto_core::...`. Neither crate
  re-exports the other.
- Memory retraction notices are built from ids, revisions and a fixed reason
  only. `tests/memory_retraction_boundary.rs` guards `src/memory_retraction.rs`
  and `src/memory_step.rs`.
- Loop tests use scripted providers, tools and `MemorySession`. Run them with
  `cargo test -p otto-agent`.
