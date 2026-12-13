# Configuration file store

The [repository rules](../../AGENTS.md) apply. This crate reads and writes
Otto's configuration files. The schema and parsing are in
[otto-config](../config/AGENTS.md), which performs no I/O.

- Scope: default path, loading, layered sources and managed policy, executable
  trust and authorization digests, the backed-up compare-and-swap writer,
  `[sandbox]` table edits, and model change preview and commit.
- Dependencies: `otto-config`, `otto-fs`, `otto-random`, `otto-workspace` (the confined
  `Workspace` that reads project files) and external crates. Never depend on
  `otto-application` or a crate above it.
- Callers import `otto_config_store::<item>`. Neither this crate nor its
  callers re-export it.
- Every write goes through `write_bytes`: lock file, backup of the replaced
  bytes and a check that the file still holds the bytes the caller read. Do
  not add another write path.
- Project preference sources never supply provider identity, credentials or
  security grants. Authorization is rechecked by the callers at effects.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Tests sit next to the code. A test that re-runs the test binary as a child
  names the test by its path inside this crate (for example
  `tests::config_lock_child_entry`). Run them with
  `cargo test -p otto-config-store`.
