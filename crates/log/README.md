# `otto-log`

`otto-log` writes the process log and the content-free diagnostics file of an Otto process. It depends on `otto-core` (the `Diagnostics` observer contract), `otto-redact` (the `Redactor`) and `otto-fs` (pinned file operations for the diagnostics directory).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `Logger` (`stderr`, `discard`, `new`, `info`, `warn`, `error`, `enable_diagnostics`, `diagnostic_scope`, `memory_timing`) and `request_id`, which reduces a client-supplied request id to at most 64 printable ASCII bytes. Log lines have the form `time=<RFC 3339> level=<LEVEL> msg=<event> key=value ...`.
- [`src/diagnostics.rs`](src/diagnostics.rs): the diagnostics file under `<home>/.otto/logs`: the owner lock, retention cleanup, the size budget, the per-scope `Observer` that writes records, and stall and stop records. Tests of those parts are in `src/diagnostics/`.
- The random suffix of a diagnostics file name comes from `otto_random::random_id` (`src/diagnostics.rs`).

## Boundaries

- Callers import `otto_log::Logger` and `otto_log::request_id`. Only those two items are public.
- The crate holds no session, tool or provider concept. It records what `otto_core::diagnostics::Diagnostics` reports and nothing from transcripts: the `Redactor` removes content before a record is written.
- It does not choose a log destination. The frontend decides between `Logger::stderr` and `Logger::discard` and whether to call `enable_diagnostics`.

## Trace a change

For a log line field, start at the call site's `Logger::info`/`warn`/`error`. For a diagnostics record, start at the `Observer` implementation in `diagnostics.rs`, then the event definitions in `otto-core` (`diagnostics`).

## Verification

Run `cargo test -p otto-log`. Unit tests sit next to the code. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
