# The otto-sandbox crate

The [repository rules](../../../AGENTS.md) apply. Use the
[ownership map](../../../docs/code-organization.md#repository-map) and
[package contracts](../../../docs/development/architecture.md#package-boundaries).

- Scope: restricting what tools and child processes can access. That is the
  Seatbelt driver, the unconfined driver, process-group control, environment
  filtering, the read denylist and write scopes, and the confined `Workspace`
  with the `.git` read-only guard (`src/workspace/`).
- Dependencies: `otto-core`, `otto-fs`, `otto-process` and `otto-session`
  (`workspace::git_read_only` reads `otto_session::workspace::READ_ONLY_PATHS`).
  This crate never imports `otto-application` or a frontend crate. Configuration
  file editing is in `otto-config-store`. Executor construction from
  configuration and the reload switch stay in `otto-application`.
- Callers import `otto_sandbox::<item>` and `otto_sandbox::workspace::...`. Neither
  this crate nor its callers re-export them.
- Error values carry no host paths or environment values, so a sandbox failure
  cannot leak them into model-visible text. Keep that property when adding an
  `Error` variant.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Keep platform code behind `cfg`, and limit claims to the platform tested.
  macOS-only acceptance is not validated by a Linux run that finds zero tests.
- Unit tests sit next to the code. Run them with `cargo test -p otto-sandbox`.
