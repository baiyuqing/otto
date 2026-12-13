# Core

The [repository rules](../../AGENTS.md) apply. This crate holds I/O-free
contracts and formats. The agent loop is in [otto-agent](../agent/AGENTS.md),
the `otto serve` wire format in [otto-serve-protocol](../serve-protocol/AGENTS.md). `crates/application` holds their implementations; the
[layer map](../../docs/code-organization.md#rust-layers) pairs each contract
with its implementation.

- Code belongs here when it performs no I/O and is a contract (trait or type),
  a format (Pi v3 session). The provider wire formats are in
  [otto-provider](../provider/AGENTS.md) and the configuration schema in
  [otto-config](../config/AGENTS.md). A type that a
  core contract needs, such as `AgentError` or the budget policy,
  lives here, so core never imports `otto-agent`. A domain service that implements a contract stays
  in `crates/application` even where a part of it performs no I/O, for example
  approval policy and memory validation.
- Redaction of secrets and personal data is in [otto-redact](../redact/AGENTS.md), which depends on this crate. Core names it only through the `RecallRedaction` trait.
- Filesystem, process, environment, network, stdio and clock access,
  credentials and SQLite stay in `crates/application`, sandbox integration in
  [otto-sandbox](../sandbox/AGENTS.md), provider transports in otto-provider.
  `tests/io_boundary.rs` fails on `std::fs`, `std::process`, `std::net`,
  `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- `crates/application` imports these items as `otto_core::...` and does not
  re-export them, so each item has one path;
  `crates/application/tests/storage_boundary.rs` enforces it.
- A contract change updates its `crates/application` implementations in the same
  change.

See [package boundaries](../../docs/development/architecture.md#package-boundaries)
for module ownership and current compatibility contracts.
