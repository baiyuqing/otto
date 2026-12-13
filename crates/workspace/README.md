# `otto-workspace`

`otto-workspace` holds the identity of a workspace directory and its file-access boundary. It knows no session, sandbox, model or configuration-file logic.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `workspace_key(path)` (the stable session directory key of a workspace: the marker's session key, or a new marker's key when none exists) and the `Error` type.
- [`src/confined.rs`](src/confined.rs): `Workspace`, the root that every file tool resolves paths through (root pinned as a directory handle, no-follow resolution, `path escapes workspace` rejection, per-file mutation locks).
- [`src/git_read_only.rs`](src/git_read_only.rs): `refuse_git_read_only` (write refusal for `.git` metadata at any depth and for the identity marker) and the `GIT_READ_ONLY` path list that the Seatbelt profile also enforces.
- [`src/identity.rs`](src/identity.rs): the persistent ownership marker `.otto/workspace.json` (`MARKER`, `READ_ONLY_PATHS`, `Identity`, `initialize`, `read`, `fork`, `owns_session`, `session_key`, `workspace_id`, `valid_opaque_id`).
- [`src/admission.rs`](src/admission.rs): `admit_workspace` and `canonicalize_workspace_roots`, which admit a requested directory for `otto serve` and delivery.
- [`src/path.rs`](src/path.rs): `canonical_workspace` (absolute, symlink-resolved path text) and `lock_directory` (the exclusive lock on a `.otto` directory).

## Boundaries

- Dependencies: `otto-fs`, `otto-random` and external crates (`nix`, `libc`, `tokio`, `serde`, `serde_json`, `sha2`, `hex`, `thiserror`). It never imports `otto-core`, `otto-session`, `otto-sandbox` or `otto-config`.
- Failures are `std::io::Error` in `Workspace` and `refuse_git_read_only`, and `otto_workspace::Error` in the identity and path functions. `otto-session` converts the second type to its `PiError` with the same text and kind.
- Listing the projects trusted through `otto trust` reads the configuration file and is in `otto-cli` (`serve/workspaces.rs`).
- Dependents: `otto-session`, `otto-sandbox`, `otto-config-store`, `otto-tool`, `otto-file-tools`, `otto-shell-tool`, `otto-skill`, `otto-memory`, `otto-plugin`, `otto-delivery`, `otto-subagent`, `otto-application`, `otto-cli`.

## Trace a change

For a file tool that escapes the workspace, start at `confined.rs`. For a path that must stay read-only, start at `git_read_only.rs` and `identity::READ_ONLY_PATHS`. For a session that does not follow a moved or copied workspace, start at `identity.rs` (`owns_session`).

## Verification

Run `cargo test -p otto-workspace`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
