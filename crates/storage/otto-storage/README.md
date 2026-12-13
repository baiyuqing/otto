# `otto-storage` — SQL and SQLite abstraction

`otto-storage` provides Otto's low-level SQL API and SQLite driver boundary: connections, statements, rows, transactions and a bounded asynchronous worker adapter. It isolates `rusqlite` behind driver traits so higher-level code does not depend directly on that implementation.

**Non-goals:** domain schemas, SQL text, migrations and repositories belong to their domain modules (`otto-approval`, `otto-usage`, `otto-delivery`, `otto-subagent` and `otto-application`; as `sqlite.rs` or `sqlite/` files). This crate must not depend on `otto-application` or encode domain concepts. Fault-injection SQL drivers belong to `otto-faults`.

## Modules

- [`src/lib.rs`](src/lib.rs) — public facade: connection/statement/row/transaction wrappers, `OptionalExtension`, and `params!` macro.
- [`src/sql.rs`](src/sql.rs) — SQL values/errors and the `SqlDriver`, `SqlConnection`, `SqlStatement` and `SqlRows` contracts.
- [`src/drivers/sqlite.rs`](src/drivers/sqlite.rs), [`src/drivers/sqlite/row_stream.rs`](src/drivers/sqlite/row_stream.rs), [`src/drivers/sqlite/statement_boundary.rs`](src/drivers/sqlite/statement_boundary.rs) — `rusqlite` implementation and statement/row boundaries.
- [`src/worker.rs`](src/worker.rs) — bounded async adapter worker.
- [`src/schema_objects.rs`](src/schema_objects.rs) — schema-object comparison utilities.
- Nearby unit tests: [`src/drivers/sqlite/row_stream_tests.rs`](src/drivers/sqlite/row_stream_tests.rs) and [`src/drivers/sqlite/statement_boundary_tests.rs`](src/drivers/sqlite/statement_boundary_tests.rs), alongside module-local tests.

## Read and trace the flow

1. Read [`Cargo.toml`](Cargo.toml) for the deliberately small dependency boundary, then [`src/sql.rs`](src/sql.rs) for the driver-neutral vocabulary and contracts.
2. Follow the public wrappers in [`src/lib.rs`](src/lib.rs) to see how callers use connections and statements without knowing the driver implementation.
3. For SQLite behavior, trace from [`src/drivers/sqlite.rs`](src/drivers/sqlite.rs) into the row-stream and statement-boundary modules. For asynchronous callers, inspect [`src/worker.rs`](src/worker.rs).
4. To locate domain persistence, look in the relevant domain crate or module; keep its SQL and schema there rather than moving it into this crate. `crates/otto-application/tests/storage_boundary.rs` checks the boundary.
5. Dependents import `otto_storage::<item>` and invoke `otto_storage::params!`; `otto-application` does not re-export this API. Keep consumer-facing items public and implementation-only items crate-private.

## Verification and upkeep

Run `cargo test -p otto-storage`. For changes to the domain-SQL boundary, also review/run the `otto-application` storage-boundary test; add driver-specific tests beside the implementation. Update this README in the same PR whenever the abstraction, driver ownership, module responsibilities or verification path changes.
