# The otto-process crate

The [repository rules](../../../AGENTS.md) apply. Use the
[ownership map](../../../docs/code-organization.md#repository-map) and
[package contracts](../../../docs/development/architecture.md#package-boundaries).

- Scope: the process-wide registry of child processes (`child_fence`) and the
  pid-with-start-time identity (`process_identity`).
- Dependencies: external crates only (`chrono`, `libc`, `nix`). This crate never
  imports another Otto crate and names no domain concept (session, lease, task,
  sandbox).
- Callers import `otto_process::<module>::<item>`. Neither this crate nor its
  callers re-export them.
- `unsafe` code is confined to `process_identity.rs`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-process`.
