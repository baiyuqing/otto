# The otto-fs crate

The [repository rules](../../../AGENTS.md) apply. Use the
[ownership map](../../../docs/code-organization.md#repository-map) and
[package contracts](../../../docs/development/architecture.md#package-boundaries).

- Scope: pinned POSIX file driver (`posix`), the `FileDriver` contract
  (`files`), the confined directory `Root` (`root`), Go-style lexical path
  helpers (`gopath`), canonical directory and executable resolution
  (`canonical`) and atomic publication (`publish_file` in `lib.rs`). Workspace and
  skill paths go through these operations ("shared pinned filesystem
  operations" in the repository rules).
- Dependencies: external crates only (`libc`, `nix`). This crate never imports
  another Otto crate. A new item here must not name a domain concept of
  `otto-session` or `otto-application` (session, workspace, tool, memory).
- Callers import items as `otto_fs::<item>` or `otto_fs::<module>::<item>`.
  Neither this crate nor its callers re-export them. The `pub(crate) use
  otto_fs::*` in `otto-session/src/fsops.rs` is the one existing glob import
  and stays inside that crate.
- Keep the surface to what a dependent crate calls. A test-only item that a
  dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- `unsafe` code is confined to `posix.rs`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-fs`.
