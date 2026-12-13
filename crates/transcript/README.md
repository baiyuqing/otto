# `otto-transcript`

`otto-transcript` holds the transcript record model, its Pi v3 JSONL encoding, and the `Session` port that stores it. It performs no I/O. The file-backed and encrypted stores that implement the port are in [`otto-session`](../session/README.md), and the sub-agent and TUI code that reads transcripts calls it.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the `Session` port (append, the compaction checkpoint, operation facts, custom records, input deduplication, the interrupted turn, the plan, memory references), `PiError` with `PiErrorKind`, and the re-exports of the record types below. The in-memory implementation is `MemorySession` in [`src/memory_session.rs`](src/memory_session.rs).
- [`src/pi.rs`](src/pi.rs), [`src/codec.rs`](src/codec.rs) and [`src/codec/`](src/codec): the Pi v3 wire types and the JSONL decoder and encoder. Every validation rule, field path and error string is fixed here, and the fixtures in `testdata/session/pi-v3` pin them.
- [`src/context.rs`](src/context.rs) and [`src/context/`](src/context): resolution of an entry tree into the message list (`build_context`) and the model-to-entry direction used when appending.
- [`src/session_types.rs`](src/session_types.rs): `Header`, `SessionInfo`, `Snapshot`, `CompactionMetadata`, `CompactionDetails` and the other domain types.
- Versioned `otto.*` records: [`turn`](src/turn.rs), [`plan`](src/plan.rs), [`operation`](src/operation.rs) (facts and the ledger), [`memory_recall`](src/memory_recall.rs), [`provider_call`](src/provider_call.rs), [`remote_compaction`](src/remote_compaction.rs) (validation and encoding), [`fork`](src/fork.rs), [`local_command`](src/local_command.rs) and [`compaction`](src/compaction.rs).
- [`src/recall.rs`](src/recall.rs): local session evidence (`SourceRef`, `Claim`, `CitationSources`).
- [`src/trace.rs`](src/trace.rs): the timeline of turns, provider requests, tool calls and compactions built from entries.
- [`src/conformance.rs`](src/conformance.rs): behavioural checks of the `Session` port (feature `conformance`).

## Boundaries

- Dependencies: `otto-core` and external crates (`async-trait`, `chrono`, `regex`, `serde`, `serde_json`, `sha2`, `thiserror`). It never imports `otto-session`, `otto-agent` or a crate above them.
- `otto-core` does not import this crate. The items that core contracts reference stay in `otto-core`: `session_error::SessionError` and `OperationFactError` (carried by `AgentError`), `remote_compaction::RemoteCompaction` (carried by the provider request and response) and `redaction::RecallRedaction` (the trait `Session::citation_sources` takes, implemented by `otto-redact`).
- `Session::citation_sources` takes `&dyn otto_core::redaction::RecallRedaction`, so this crate does not depend on `otto-redact`.
- Dependents: `otto-agent`, `otto-compaction`, `otto-context-estimate`, `otto-session`, `otto-assembly`, `otto-controller`, `otto-schedule`, `otto-subagent`, `otto-session-tools`, `otto-events`, `otto-http-server`, `otto-http-client`, `otto-acp`, `otto-tui`, `otto-cli`.

## The `conformance` feature

The feature is enabled by default. It compiles `otto_transcript::conformance::session`, which checks the behavioural rules of the `Session` port against instances you supply: message ordering, exactly-once input delivery, the interrupted turn, the operation ledger, compaction and memory references. A failure is an `otto_core::conformance::Failure` that names a stable check such as `session.input_id`. The `Mailbox` checks are in `otto_core::conformance`. Run these checks in the tests of your own `Session` implementation.

## Trace a change

For a rejected or mis-ordered append, start at `MemorySession` and the `Session` default methods in `src/lib.rs`. For a record that does not decode, start at `src/codec/entries.rs` and the record's own module. For a message list that differs after a reopen, start at `src/context.rs`. A change to a persisted record needs a fixture or a codec test, because the Pi v3 format, the validation rules and the error strings must not change.

## Verification

Run `cargo test -p otto-transcript`. A change to the `Session` port also needs the implementations' tests: `cargo test -p otto-session` and `cargo test -p otto-assembly --test session_conformance`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
