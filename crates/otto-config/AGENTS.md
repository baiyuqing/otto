# Configuration

The [repository rules](../../AGENTS.md) apply. This crate holds the
configuration schema, parsing, layered merge and resolution. The native
filesystem and environment layer is [`crates/otto-config-store`](../otto-config-store/AGENTS.md).

- The crate performs no I/O. `tests/io_boundary.rs` fails on `std::fs`,
  `std::process`, `std::net`, `std::env`, stdio and `now()` calls outside
  `#[cfg(test)]`.
- Dependencies: `otto-core` and external crates only. Never depend on
  `otto-agent`, `otto-application` or a crate above them. A type that both this
  crate and core need lives in `otto-core`, for example `budget`, `progress`
  and `model_limits`.
- `layered.rs` owns raw presence-preserving merge, source authority,
  provenance and managed constraints. Native callers supply I/O and trust.
  Never serialize merged/defaulted configuration back over an owning source.
- In-place config edits use `edit` and must reject changes beyond the intended
  key/table while preserving supported comments and layout.
- Callers import `otto_config::...`. Neither this crate nor its callers
  re-export it.
- Every `[table]` has a module with its schema, defaults and `resolve_*`
  function, and the CLI prints `ConfigError` messages verbatim, so tests assert
  on the wording. Run the tests with `cargo test -p otto-config`.
