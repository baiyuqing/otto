# `otto-process`

`otto-process` holds two process-level primitives with no Otto domain knowledge: the registry of child processes that is killed together, and the identity of a process as a pid plus start time. It depends on `chrono`, `libc` and `nix` only (no workspace crate).

## Scope and entry points

- [`src/child_fence.rs`](src/child_fence.rs): `Children` (one process-wide registry from `Children::global`), `Children::register` returning a `Registration`, and `kill_all` / `kill_all_without_blocking`. `otto-session` kills the registered children when a lease watchdog fences the process, and `otto_cli::panic_cleanup` kills them under `panic = "abort"`. `otto-sandbox` (`process.rs`) and `otto-mcp` (`stdio.rs`) register their children.
- [`src/process_identity.rs`](src/process_identity.rs): `current_process`, `process_matches` and `os_process_start_time`, used for ownership claims and for task records of an interrupted process.
- [`src/lib.rs`](src/lib.rs): the two `pub mod` declarations. Callers import `otto_process::child_fence::...` and `otto_process::process_identity::...`.

## Boundaries

- No dependency on another Otto crate. This crate does not know sessions, leases, tasks or sandboxes: callers decide what to register and what a recorded identity means.
- It does not start processes. Starting and sandboxing child processes is in `otto-sandbox` (`process.rs`).

## Trace a change

For a child that survives a lease loss or panic, check that its spawn site registers it (`rg "Children::register"`) and that the caller keeps the `Registration` alive. For an ownership claim, follow `process_matches` from `otto-session` (`lease/acquire.rs`), `otto-delivery` (`receipt.rs`) and `otto-approval`, and `os_process_start_time` from `otto-subagent` (`record.rs`).

## Verification

Run `cargo test -p otto-process`. Unit tests sit next to the code. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
