# `otto-usage`

`otto-usage` collects token-usage reports from agent events and persists them in a SQLite store, and answers aggregate queries over the stored records (session summary, daily analysis, recorded usage per session).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `Context` (runtime metadata attached to each record, with no prompt, tool argument or output text), `UsageRecord`, `ApiOperationRecord`, the `Sink` trait, `Collector` (turns `otto_agent::Event` values into records), `Summary`, `Analysis`, `RecordedUsage` and the `disposition_name`, `effect_certainty_name` and `stop_reason_name` mappings used by operation records.
- [`src/repository.rs`](src/repository.rs): the `UsageRepository` trait (`Sink` plus summary, recorded and daily queries) that callers hold as `Arc<dyn UsageRepository>`.
- [`src/sqlite.rs`](src/sqlite.rs) and `src/sqlite/`: `Store`, the SQLite implementation. It holds the SQL and the schema, and opens its connection through `otto-storage`.

## Boundaries

- Dependencies: `otto-core`, `otto-agent`, `otto-storage`, `chrono`, `serde`. It never imports `otto-assembly`, a frontend or another service crate.
- Dependents: `otto-assembly`, `otto-controller` (creates the store and the `Collector`), `otto-subagent` (sub-agent runs report through a `Collector`), `otto-http-server`, `otto-http-client` and `otto-cli` (display and serve the aggregates).
- A storage failure is the unit type `Error`. It carries no database text, path or row value.
- Only `src/sqlite.rs` and `src/sqlite/` hold SQL. `crates/controller/tests/storage_boundary.rs` checks this.

## Verification

Run `cargo test -p otto-usage`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
