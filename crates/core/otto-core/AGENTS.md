# Core

The [repository rules](../../../AGENTS.md) apply. This crate holds I/O-free
contracts and formats. The agent loop is in [otto-agent](../otto-agent/AGENTS.md),
the `otto serve` wire format in [otto-serve-protocol](../../http/otto-serve-protocol/AGENTS.md). `crates/otto-runtime` holds their implementations; the
[layer map](../../../docs/code-organization.md#rust-layers) pairs each contract
with its implementation.

- Code belongs here when it performs no I/O and is a contract (trait or type),
  a format (Pi v3 session, provider wire formats in `openaicompat` or
  `openairesponses`, configuration schema and layered merge). A type that a
  core contract needs, such as `AgentError`, `Redactor` or the budget policy,
  lives here, so core never imports `otto-agent`. A domain service that implements a contract stays
  in `crates/otto-runtime` even where a part of it performs no I/O, for example
  approval policy and memory validation.
- Filesystem, process, environment, network, stdio and clock access,
  credentials, SQLite and sandbox integration stay in `crates/otto-runtime`.
  `tests/io_boundary.rs` fails on `std::fs`, `std::process`, `std::net`,
  `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- `crates/otto-runtime` imports these items as `otto_core::...` and does not
  re-export them, so each item has one path;
  `crates/otto-runtime/tests/storage_boundary.rs` enforces it.
- `config/layered.rs` owns raw presence-preserving merge, source authority,
  provenance and managed constraints. Native callers supply I/O and trust.
  Never serialize merged/defaulted configuration back over an owning source.
- In-place config edits use `config::edit` and must reject changes beyond the
  intended key/table while preserving supported comments and layout.
- A contract change updates its `crates/otto-runtime` implementations in the same
  change.

See [package boundaries](../../../docs/development/architecture.md#package-boundaries)
for module ownership and current compatibility contracts.
