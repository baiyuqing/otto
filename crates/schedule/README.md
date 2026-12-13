# `otto-schedule`

`otto-schedule` holds scheduled deliveries and reminders: text or prompt items and timers that are delivered to the origin that created them, now or repeatedly.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `Scope` (which origins a process runs or delivers), `Kind`, `Repeat`, `State` and the re-exports of the store types (`Store`, `ScheduleStore`, `Item`, `NewItem`, `Delivery`).
- [`src/time.rs`](src/time.rs): the time rules (local-time parsing, next and latest occurrence of a repeat).
- [`src/store.rs`](src/store.rs), [`src/sqlite.rs`](src/sqlite.rs) and `src/sqlite/`: the cross-process store port (`ScheduleStore`) and its SQLite adapter (`SqliteScheduleStore`, exported as `Store`). These are the only files that hold SQL.
- [`src/tools.rs`](src/tools.rs): the three model tools `schedule`, `schedule_list` and `schedule_cancel`.
- [`src/remind.rs`](src/remind.rs): the timer tools `remind`, `remind_status` and `remind_cancel`, and `Reminders`.
- [`src/worker.rs`](src/worker.rs): the `Worker` that claims due items, runs prompts through a `PromptRunner` and delivers results through a `Sink`.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait), `otto-approval`, `otto-session`, `otto-storage`, `otto-core`, `otto-transcript`, `otto-fs`, `otto-log` and external crates. Tests also use `otto-faults`. It never imports `otto-assembly` or a frontend crate.
- Dependents: `otto-assembly`, `otto-controller` (builds the tool set, the `Worker` host and the session sidecar mailbox), `otto-http-server`, `otto-http-client`, `otto-acp`, `otto-tui`, `otto-cli`.
- The composition that arms `Reminders` for a session, runs scheduled prompts through the agent and wires the tools into a runner is in `otto-assembly` (`otto_assembly::builder`, `otto_assembly::session_resources`, `otto_controller::scheduled`). This crate has no reference to it: the worker takes a `PromptRunner` and a `Sink` from the caller.
- SQL is confined to `src/sqlite.rs` and `src/sqlite/`. `otto-controller/tests/storage_boundary.rs` checks this.
- A test-only item that a dependent crate needs (`Reminders::schedule`) is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`. `otto-assembly`'s `test-support` feature enables the crate's `test-support` feature.
- Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Verification

Run `cargo test -p otto-schedule`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract --test storage_boundary`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
