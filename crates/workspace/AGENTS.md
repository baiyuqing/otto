# The otto-workspace crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the identity of a workspace directory (the marker
  `.otto/workspace.json`, its move history, admission of requested
  directories) and its file-access boundary (the confined `Workspace` and the
  `.git` read-only guard).
- Dependencies: `otto-fs` and `otto-random` only. This crate never imports
  `otto-core`, `otto-session`, `otto-sandbox` or `otto-config`. Code that reads
  the configuration file does not belong here.
- Marker format, marker path and `READ_ONLY_PATHS` are shared with other Otto
  processes and with the Seatbelt profile. Do not change them without a
  compatibility review.
- `Workspace` resolution rules and the `path escapes workspace` text are a
  security contract. Keep `refuse_git_read_only` free of filesystem access.
- Error text of the identity functions is shown to users through
  `otto-session` and `otto-cli`. Keep it unchanged.
- Callers import `otto_workspace::<module>`. Neither this crate nor its callers
  re-export them.
- Unit tests sit next to the code. Run them with `cargo test -p otto-workspace`.
  `otto-faults` is a dev-dependency only.
