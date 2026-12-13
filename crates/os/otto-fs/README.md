# `otto-fs`

`otto-fs` provides pinned, no-follow POSIX filesystem operations and atomic file publishing. It has no Otto domain knowledge and depends only on `libc` and `nix` (no workspace crate). `otto-session`, `otto-log`, `otto-application` and the frontend crates call it as `otto_fs::<item>`.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `clean_go_path`, `open_parent`, and atomic publication (`publish_file`, `Publish`, `PublishMode`, `PublishOps`, `PosixPublish`, `PublishStep`). It also re-exports the items of `posix` and `canonical` at the crate root.
- [`src/posix.rs`](src/posix.rs): the pinned directory handle `Dir`, `openat`-based primitives, exclusive rename, advisory locks and `PosixDriver`.
- [`src/files.rs`](src/files.rs): the `FileDriver`, `FileRoot` and `JournalFile` contracts that `PosixDriver` implements and `otto-faults` wraps.
- [`src/root.rs`](src/root.rs): `Root`, a directory handle that confines every operation to one directory tree.
- [`src/gopath.rs`](src/gopath.rs): lexical path helpers with Go `path/filepath` semantics.
- [`src/canonical.rs`](src/canonical.rs): `canonical_directory` and `canonical_executable_file`.

The submodule names (`posix`, `files`, `root`, `gopath`, `canonical`) are the former `fsops` submodule names, so a caller path changed only by its crate prefix.

## Boundaries

- No dependency on another Otto crate. A new item here must not name a session, workspace, tool or memory concept.
- The confined `Workspace` of tools and the sandbox is in `otto-sandbox` (`src/workspace`): its read-only path check reads `otto_session::workspace::READ_ONLY_PATHS`, and `otto-session` depends on this crate, so moving it here would create a dependency cycle.

## Trace a change

Start at `posix.rs` for a primitive and at `files.rs` for the driver contract, then follow callers in `otto-session` (session files, leases, workspace identity), `otto-log`, `otto-extension` (`plugin`, `skill`), `otto-delivery` (`schedule`) and `otto-config-store`. Fault doubles for the contracts are in `otto-faults` (`files`, `publish`).

## Verification

Run `cargo test -p otto-fs`. Unit tests sit next to the code in `#[cfg(test)]` modules. Follow [local verification](../../../docs/development/workflow.md#local-verification) for the wider checks.
