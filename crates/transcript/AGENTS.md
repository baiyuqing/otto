# The otto-transcript crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the transcript record model, its Pi v3 JSONL encoding and the
  `Session` port that stores it, with the in-memory `MemorySession`. No I/O
  (`tests/io_boundary.rs` fails on filesystem, process, network, environment,
  stdio and clock access outside `#[cfg(test)]`).
- Dependencies: `otto-core` and external crates. Never import `otto-session`,
  `otto-agent` or a crate above them, and never `otto-redact`. `otto-core`
  never imports this crate: `SessionError`, `OperationFactError`,
  `RemoteCompaction` and the `RecallRedaction` trait are core contracts in
  `otto_core::session_error`, `otto_core::remote_compaction` and
  `otto_core::redaction`. Add an item here only if no core contract names it.
- Append-only history: the Pi v3 format, every validation rule and every error
  string are persisted or shown contracts. A change needs a fixture or codec
  test and, for a new record, a version field. Keep session history
  compatible.
- The `conformance` feature (default on) holds the `Session` port checks. A
  contract change to `Session` updates `src/conformance.rs` and every
  implementation in the same change.
- Callers import `otto_transcript::...`. Neither this crate nor its callers
  re-export it.
- Unit tests sit next to the code. Run them with
  `cargo test -p otto-transcript`.
