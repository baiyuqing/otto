# `otto-config-store`

`otto-config-store` reads and writes Otto's persisted configuration files. The pure schema, parsing, merge and resolution logic is in [`otto-config`](../config/README.md), which performs no I/O. This crate adds the filesystem and environment access around it.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the default path, loading (`load`, `load_required`), the backed-up compare-and-swap writer (`write_bytes`, with a lock file and the newest backups kept), creation of the initial file, skill enablement edits and the `NativeConfigError` type.
- [`src/layered.rs`](src/layered.rs): layered sources (managed policy, user file, project file), executable trust and authorization digests (`set_trust_for`, `authorized_digest`), catalog roots, instruction files and `for_workspace`. It reads project files through `otto_workspace::confined::Workspace`.
- [`src/sandbox_edit.rs`](src/sandbox_edit.rs): edits of the `[sandbox]` table (`SandboxChange`, `amend_sandbox_config_checked`, `revert_sandbox_config`) behind `/sandbox allow`. The sandbox itself is in `otto-sandbox`.
- [`src/model_change.rs`](src/model_change.rs) and [`src/model_listing.rs`](src/model_listing.rs): previewing and committing model, provider and thinking changes, and listing configured model selectors.
- The random suffix of temporary configuration file names comes from `otto_random::random_id` (`src/lib.rs`).

## Boundaries

- Dependencies: `otto-config`, `otto-fs`, `otto-random`, `otto-workspace` and external crates (`chrono`, `nix`, `libc`, `toml`, `serde`, `serde_json`, `sha2`, `thiserror`, `hex`). It never imports `otto-assembly` or a crate above it.
- Dependents: `otto-approval` (model change commit and preview), `otto-tool`, `otto-shell-tool`, `otto-assembly`, `otto-controller` (including the plugin module that moves out in a later phase), `otto-http-server`, `otto-tui` and `otto-cli`.
- The `test-support` feature exposes `layered::set_trust` to the tests of dependent crates. It is off in shipped builds.

## Verification

Run `cargo test -p otto-config-store`. The lock tests start the test binary as a child process. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
