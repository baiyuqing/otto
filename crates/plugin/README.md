# `otto-plugin`

`otto-plugin` holds the plugin package lifecycle: install, trust, disable, remove, the package manifest, the guarded MCP server wrapper and the hooks runtime.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the plugin `Service` (install from a local path or a pinned git commit, trust by content digest, disable, revoke, remove) and `Installed`.
- [`src/package.rs`](src/package.rs): the package manifest and its validation (`PLUGIN_SCHEMA`, `valid_name`).
- [`src/runtime.rs`](src/runtime.rs): `Snapshot` (immutable snapshots of installed plugins), `GuardedServer` (refuses calls after trust is revoked) and `internal_name` (`runtime_name`). Package skills are added to an `otto_skill::Catalog` here.
- [`src/hooks.rs`](src/hooks.rs) and `src/hooks/`: `Runtime`, `SessionBinding`, `SessionGuard` and the plugin-backed memory source. `hooks/memory_source.rs` runs the `memory` command with the one extra writable directory `~/.otto/memory`, and `hooks/memory_storage.rs` creates that directory and `<workspace>/.otto/memory` with pinned, no-follow operations.
- [`src/plugin_package.rs`](src/plugin_package.rs): `Fixture`, a temporary plugin home with source packages. It is compiled only for tests and under the `test-support` feature.

## Boundaries

- Dependencies: `otto-skill` (package skills), `otto-mcp` (plugin MCP servers), `otto-tool`, `otto-config-store`, `otto-config`, `otto-core`, `otto-agent`, `otto-fs`, `otto-log`, `otto-redact`, `otto-sandbox`, `otto-session`, `otto-workspace` and external crates. `otto-memory` is a dev-dependency only. It never imports `otto-assembly`.
- Dependents: `otto-assembly`, `otto-subagent` and `otto-cli`.
- The runtime composition that connects plugin MCP servers (`Builder::connect_mcp`), binds the memory service to a session and builds the tool set per session is in `otto-assembly` (`otto_assembly::wiring`, `otto_assembly::builder`). Tests that need that composition are there, for example `otto-assembly/src/wiring/plugin_runtime_tests.rs`.
- Package content is untrusted input. Package paths are read through the pinned filesystem operations of `otto-fs`. Installation never executes package code.

## Verification

Run `cargo test -p otto-plugin`, then `cargo test -p otto-cli --test plugin_cli`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
