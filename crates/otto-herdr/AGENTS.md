# The otto-herdr crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the Herdr integration, meaning the report protocol, the debounce of
  `idle` and the pane metadata. Callers: `otto-app` starts the `Reporter`,
  `otto-application` feeds it.
- Dependencies: `otto-agent`, `otto-core`, `serde_json` and `tokio`. This crate never imports
  `otto-application` or a crate above it.
- Everything is inert unless Herdr started the process, and reporting is
  best-effort: an unreachable socket never surfaces an error to the caller.
- Reports carry no prompt, tool argument or approval text.
- Callers import `otto_herdr::<item>`. Neither this crate nor its callers
  re-export it.
- Unit tests sit next to the code. Run them with `cargo test -p otto-herdr`.
