# The otto-model-catalog crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the context-window sizes of known models (`ModelLimits`,
  `resolve_model_limits`). No I/O and no workspace dependency.
- Dependencies: none. Never import another workspace crate. A provider's
  network model listing is not in this crate.
- A catalog change updates the case table in the unit tests in the same
  change, and `docs/manual/troubleshooting.md` when the Claude output budget
  changes.
- Callers import `otto_model_catalog::...`. Neither this crate nor its callers
  re-export it.
- Unit tests sit next to the code. Run them with
  `cargo test -p otto-model-catalog`.
