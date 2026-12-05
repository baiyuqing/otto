# `otto-session`

`otto-session` owns session-file persistence and workspace identity for the native runtime. Its scope is deliberately narrower than `otto::workspace`: this crate owns the identity marker/admission and move history, while confined workspace operations stay in `otto`.

## Boundaries and layout

- [`src/lib.rs`](src/lib.rs) exposes the JSONL session store, repository abstractions, event log, and workspace identity API.
- [`src/store.rs`](src/store.rs), [`src/prepared.rs`](src/prepared.rs), [`src/list.rs`](src/list.rs), [`src/fork.rs`](src/fork.rs), and [`src/permanent_delete.rs`](src/permanent_delete.rs) cover store operations and session lifecycle.
- [`src/repository.rs`](src/repository.rs) defines the repository contract; [`src/posix_repository.rs`](src/posix_repository.rs) provides its POSIX implementation.
- [`src/lease.rs`](src/lease.rs) and [`src/event_log.rs`](src/event_log.rs) implement writer leasing and per-turn event logging; supporting modules are in `src/lease/` and `src/event_log/`.
- [`src/workspace.rs`](src/workspace.rs) and `src/workspace/` manage workspace identity admission and move history.

Dependencies are `otto-core` and `otto-platform`; `otto` imports this crate as `otto_session::...` without re-exporting it. Do not add provider, runtime, SQL, or `otto` dependencies here. Filesystem access uses `otto_platform::fsops`. Session history is append-only and compatible; the disk layout and lease files are shared across Otto processes. Read [`AGENTS.md`](AGENTS.md) before changing these contracts.

## Trace a change

For transcript persistence, start at `store.rs`, follow its repository and filesystem operations, then inspect the adjacent tests and the `Session` contract in `otto-core`. For concurrency or takeover behavior, trace `lease.rs` together with `event_log.rs` and `lease/event_segment.rs`. For workspace admission, trace `workspace.rs` and its submodules. Update this guide in the same PR whenever a change alters the responsibilities, paths, or workflows documented here.

## Verification

Run `cargo test -p otto-session` for the crate suite. For a focused iteration, use `cargo test -p otto-session <filter>`. The suite includes fault-double coverage and storage-boundary checks; see [`Cargo.toml`](Cargo.toml) for the `test-support` feature, which exposes test-only accessors and is off in shipped builds.
