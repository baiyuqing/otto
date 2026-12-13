# `otto-faults` contributor guide

`otto-faults` is test-only support for injecting deterministic failures into the lower-level file/publish and SQL contracts, plus a scripted loopback HTTP origin. It lets tests exercise retries, partial failure, and crash/restart behavior without substituting production behavior into shipped builds.

## Boundaries

This crate depends on `otto-fs` and `otto-storage` (and on `otto-http-transport` in its tests), never on `otto-application`. Its doubles wrap those crates' seams. No shipped build links it: `otto-application` uses it through the `fault-injection` feature and dev-dependency, while other consumers use it as a dev-dependency. Production source must not name `otto_faults`; [`crates/otto-application/tests/faults_boundary.rs`](../otto-application/tests/faults_boundary.rs) enforces this. Doubles requiring `otto-application` domain modules such as MCP or sandbox belong in `otto_application::faults`, not here.

Callers use `otto_faults::<item>` for fault vocabulary and `otto_faults::files::...`, `otto_faults::sql::...`, etc. for modules. `otto-application` does not re-export this crate.

## Source map and reading path

- [`src/lib.rs`](src/lib.rs) exposes modules and re-exports the common fault vocabulary.
- [`src/plan.rs`](src/plan.rs) defines `FaultPlan`, `Fault`, `Rule`, `Trigger`, `Filter`, and related SQL fault types.
- [`src/files.rs`](src/files.rs) and [`src/publish.rs`](src/publish.rs) decorate filesystem and publish operations.
- [`src/sql.rs`](src/sql.rs) wraps the SQL driver; [`src/crash.rs`](src/crash.rs) terminates a process at a named operation.
- [`src/http.rs`](src/http.rs) implements the scripted local HTTP origin used by tests.
- Unit tests live beside the implementation under `#[cfg(test)]`.

When adding a failure mode, start with the vocabulary and trigger semantics in `plan.rs`, then follow the relevant decorated contract (file, publish, or SQL) or HTTP script into the consuming test. Preserve the production interface and ensure injection remains opt-in and confined to test/fault-injection builds.

## Verification

Run `cargo test -p otto-faults` for this crate. When changing the boundary or a consumer, run the focused consumer test as well; for the production-source prohibition, the `otto-application` test suite includes `faults_boundary.rs` (`cargo test -p otto-application --test faults_boundary`).

When changing fault vocabulary, wrappers, or consumer contracts, update this guide and affected tests and canonical documentation in the same PR. Keep opt-in feature wiring and the production-source boundary synchronized across consumers.
