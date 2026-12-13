# The otto-log crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the process log (`Logger`, `request_id`) and the content-free
  diagnostics file (`diagnostics`).
- Dependencies: `otto-core`, `otto-fs`, `otto-random` and `otto-redact` only. This crate never imports
  `otto-application`, `otto-session` or a crate above them. All file access under
  the diagnostics directory goes through `otto_fs` (pinned, no-follow).
- Diagnostics records carry no transcript content. A new field passes through
  the `Redactor` or holds only counts, durations, names and identifiers.
- Callers import `otto_log::Logger` and `otto_log::request_id`. Neither this
  crate nor its callers re-export them.
- Unit tests sit next to the code. Run them with `cargo test -p otto-log`.
