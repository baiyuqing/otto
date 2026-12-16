# `otto-workflow`

`otto-workflow` runs durable workflows defined in a subset of Argo Workflows YAML (`apiVersion: otto.dev/v1alpha1`): a DAG or ordered steps of `agent`, `tool` and `suspend` (human gate) templates, with retries, timeouts, fan-out, exit handlers and a crash-safe run store.

## Scope and entry points

- [`src/spec.rs`](src/spec.rs): the definition types and `parse`. Every struct denies unknown fields, so an Argo field Otto does not implement (`container`, `script`, `artifacts`) is an error.
- [`src/validate.rs`](src/validate.rs): `Bundle` (a definition plus the `WorkflowTemplate`s its `templateRef`s name) and `validate`, run completely before a run is stored.
- [`src/expr.rs`](src/expr.rs) and [`src/template.rs`](src/template.rs): the `depends`/`when` language and single-pass `{{...}}` substitution. `when` is lexed before substitution, so a substituted value can never add an operator; tool arguments are substituted inside JSON strings only.
- [`src/engine.rs`](src/engine.rs) and `src/engine/`: the pure engine. `init`, `advance`, `apply`, `decide` and `stop` change a `RunState` and return `Command`s; no I/O.
- [`src/store.rs`](src/store.rs) and [`src/sqlite.rs`](src/sqlite.rs): the `Store` port and its SQLite adapter for `~/.otto/workflow-runs.db` (runs with revision and lease, the attempt journal, the event log). SQL is confined to `sqlite.rs`.
- [`src/driver.rs`](src/driver.rs): `Service` (submit, get, list, decide, stop, drive, recover) and the `Executor`, `Notifier` and `Clock` ports.
- [`src/catalog.rs`](src/catalog.rs): loads `<workspace>/.otto/workflows/<name>.yaml` through a pinned `otto_fs::root::Root`.
- [`src/tools.rs`](src/tools.rs): the model tools `workflow_submit`, `workflow_list`, `workflow_get`, `workflow_decide` and `workflow_stop`.
- [`src/worker.rs`](src/worker.rs): the background `Worker` that drives runs no live process owns.

## Robustness contract

- Every state change of a run is one SQLite transaction; a run's `revision` increases with each change, and `decide`/`stop` accept `expected_revision`.
- A submit with an idempotency key returns the original run for the same request and a conflict for a different one.
- A lease with heartbeat gives each run one live driver; an expired lease is taken over, and a driver whose heartbeat fails stops at once.
- An attempt is journaled before its effect starts and gets the key `wf-<run>-<node>-<attempt>` (`{{node.idempotencyKey}}`). After a crash, an attempt that never started, or whose tool is `ReadOnly`, `Idempotent` or `IdempotentWithKey`, runs again with the same key; any other attempt with an unknown effect is `Interrupted` and the run pauses for `retry`, `skip` or `fail`.

## Boundaries

- Dependencies: `otto-core`, `otto-storage`, `otto-tool`, `otto-approval`, `otto-fs` and external crates. It never imports a session, a provider, `otto-assembly` or a frontend.
- Dependents: `otto-assembly` (opens the store, registers the tools), `otto-controller` (`workflow::ControllerExecutor` runs agent and tool steps on the session runner, `ControllerNotifier` turns gates and finished runs into session notices, and `spawn_worker` starts the worker), `otto-http-server` (`/v1/workflows*`, and `Server::start_workflow_worker`, which runs the worker in a pinned registered session so its approvals reach clients) and `otto-cli` (`otto workflow`, and the worker in the TUI, REPL and `otto serve`).

## Verification

Run `cargo test -p otto-workflow` (set `TMPDIR` to a writable directory inside a sandbox), then `cargo test -p otto-controller --test definition_parity --test storage_boundary` and `cargo test -p otto-http-server --lib workflow_cases`. `tests/examples.rs` validates every file in `examples/workflows/`.
