# Core

The [repository rules](../../AGENTS.md) apply. This crate holds I/O-free
contracts. The agent loop is in [otto-agent](../agent/AGENTS.md),
the turn event schema in [otto-events](../events/AGENTS.md). `crates/assembly` composes their implementations; the
[architecture](../../docs/development/architecture.md#layers-and-the-dependency-rule) lists the crates
of each layer.

- Code belongs here when it performs no I/O and is a contract (trait or type)
  that a core contract or several crates name. The provider wire formats are in
  [otto-provider](../provider/AGENTS.md) and the configuration schema in
  [otto-config](../config/AGENTS.md). A type that a
  core contract needs, such as `AgentError` or the `Exceeded` and `Stall`
  outcomes it carries, lives here, so core never imports `otto-agent`. A domain service that implements a contract stays
  in the implementing crate, for example `crates/assembly`, even where a part of it performs no I/O, for example
  approval policy and memory validation.
- The policies that decide when a turn must stop (budget accounting, the
  no-progress guard) are in [otto-turn-limits](../turn-limits/AGENTS.md), which
  depends on this crate. Core names them only through `Exceeded`, `Stall` and
  the `HolderControl` trait. The context-window catalog is in
  [otto-model-catalog](../model-catalog/AGENTS.md).
- The transcript record model, its Pi v3 encoding and the `Session` port are in
  [otto-transcript](../transcript/AGENTS.md), which depends on this crate. Core
  names them only through `session_error::SessionError`,
  `remote_compaction::RemoteCompaction` and `redaction::RecallRedaction`.
- Redaction of secrets and personal data is in [otto-redact](../redact/AGENTS.md), which depends on this crate. Core names it only through the `RecallRedaction` trait.
- Filesystem, process, environment, network, stdio and clock access,
  credentials and SQLite stay in the crates that use them (`crates/assembly`), sandbox integration in
  [otto-sandbox](../sandbox/AGENTS.md), provider transports in otto-provider.
  `tests/io_boundary.rs` fails on `std::fs`, `std::process`, `std::net`,
  `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- `crates/assembly` and `crates/controller` import these items as `otto_core::...` and does not
  re-export them, so each item has one path;
  `crates/controller/tests/storage_boundary.rs` enforces it.
- A contract change updates its implementations in the same
  change.

See [package boundaries](../../docs/development/architecture.md#package-boundaries)
for module ownership and current compatibility contracts.
