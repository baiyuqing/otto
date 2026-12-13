# The otto-platform crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: process-wide primitives with no domain knowledge: `fsops` (pinned POSIX file driver and the `FileDriver` contract),
  `log`, `tls_provider`, `sse` (the Server-Sent Events parser
  used by the MCP HTTP transport and by `otto-http-client`),
  `herdr`, `child_fence` and `process_identity`. A module that
  exactly one crate calls lives in that crate: `clock` and `retry` in
  `otto-runtime`, `urlprivacy` and its parser `gourl` in `otto-runtime`,
  `deadline` in `otto-runtime` (`otto-app` calls it as `otto_runtime::deadline`),
  and the OSC 7501 and OSC 7577 encoders in `otto-app`.
- Dependencies: `otto-core` only. This crate never imports `otto-runtime` or a crate
  above it. A new module here must not name a domain concept of `otto-runtime`
  (session, workspace, tool, memory); such code stays in `otto-runtime`.
- `otto-runtime` and the frontend crates import these modules as
  `otto_platform::<module>`. `otto-runtime` does not re-export them.
- Add a module here only when two or more crates call it. Keep the surface to
  what a dependent crate calls. A test-only item that a dependent crate's tests
  need is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code (`fsops/`, `#[cfg(test)]`
  modules). Run them with `cargo test -p otto-platform`.
