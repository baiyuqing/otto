# The otto-deadline crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map).

- Scope: `Deadline` and `Control`. A deadline is absolute and immutable.
  Cloning or waiting on it never restarts the duration. The first stop request
  on a `Control` wins.
- Dependencies: `otto-core`, `tokio` (the `time` feature) and `tokio-util`.
  Never depend on `otto-application` or a crate above `otto-core`.
- Callers import `otto_deadline::<item>`. Neither this crate nor its callers
  re-export it.
- Unit tests use `start_paused` and sit next to the code. Run them with
  `cargo test -p otto-deadline`.
