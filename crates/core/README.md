# otto-core

`otto-core` holds Otto's I/O-free contracts. It
uses no filesystem, network, process, environment or wall-clock API: the caller
supplies the clock, the identifier generator, the provider transport, the tool
executor and the session store (the `Session` port is in [`otto-transcript`](../transcript/README.md)). The implementations of these contracts for
native use (HTTP providers, file-backed sessions, built-in tools, sandbox) live
in [`crates/assembly`](../assembly), [`crates/controller`](../controller) and the crates above them.

## Use as a git dependency

The crate is not published to crates.io (`publish = false`). Depend on a tag:

```toml
[dependencies]
otto-core = { git = "https://github.com/baiyuqing/otto", tag = "v0.5.0" }
```

Cargo finds the crate in the workspace by its package name, so no `package`
key or path is needed. `otto-core` declares dependency version ranges (for
example `serde = "1.0.229"` accepts any 1.x release from 1.0.229), so your
lockfile resolves the versions; the
workspace `Cargo.lock` pins only the `otto` binary. The minimum Rust version is
1.100.

## Modules

| Module | Contents |
| --- | --- |
| `agent_error` | `AgentError`, the error a turn returns |
| `approval` | Frontend-neutral approval requests, choices and lifecycle values |
| `budget` | The turn-limit outcome `Exceeded` (with `BudgetKind`) and the pause handle (`HolderHandle`, `UserPause`, the `HolderControl` trait). The budget policy that counts and decides is in [`otto-turn-limits`](../turn-limits/README.md) |
| `conformance` | Behavioural checks of the `Mailbox` port and the `Failure` type that the `Session` checks of [`otto-transcript`](../transcript/README.md) also report (feature `conformance`) |
| `diagnostics` | Content-free execution observations |
| `duration_text` | The Go `time.Duration` spelling of an elapsed time (`round_to_seconds`) |
| `goal` | Durable, parent-owned goal state: phases, transitions and the persisted record |
| `inbox` | The in-memory notification queue and notification types |
| `mailbox` | The FIFO mailbox contract for agent notifications |
| `memory` | Service-neutral long-term memory contracts |
| `model` | Message data model: roles, content blocks, messages, tool definitions, token usage |
| `operation` | Operation-wide cancellation and deadline state |
| `progress` | The no-progress outcome `Stall` (with `StallKind`). The guard that detects a stall is in [`otto-turn-limits`](../turn-limits/README.md) |
| `provider` | The neutral `Provider` contract |
| `redaction` | `RecallRedaction`, the trait through which the `Session` port of [`otto-transcript`](../transcript/README.md) asks for redaction of local recall text. [`otto-redact`](../redact/README.md) implements it |
| `remote_compaction` | `RemoteCompaction`, the provider-managed compaction item that a provider request and response carry. Its validation and encoding are in `otto-transcript` |
| `session_error` | `SessionError` and `OperationFactError`, the errors of an append. `AgentError` carries `SessionError`. The `Session` port that returns them is in `otto-transcript` |
| `tool` | The `ToolExecutor` contract and the `CallGuard` hook |

## The `conformance` feature

The feature is enabled by default. It compiles `otto_core::conformance`, which
checks the behavioural rules of the `Mailbox` port against instances you
supply: FIFO order, acknowledgement and deduplication. Each failure is a
`Failure` that names a stable check such as `mailbox.fifo`. Run these checks in
the tests of your own `Mailbox` implementation. The `Session` port's checks are
in [`otto_transcript::conformance`](../transcript/README.md#the-conformance-feature)
and report the same `Failure`. Disable default features to leave the module
out.

## Reading and changing a flow

For a port change, start at `src/provider.rs`, `src/tool.rs` or `src/mailbox.rs` (for the `Session` port, `crates/transcript/src/lib.rs`), check how the loop in [`../agent/`](../agent/README.md) calls it, and then check the native implementations in [`../assembly/README.md`](../assembly/README.md). For configuration behavior, see [`../config/README.md`](../config/README.md). A contract change must update its implementation in `otto-assembly` in the same change. Update this README in the same PR whenever a change alters the responsibilities, paths, dependency guidance, or workflows described here.

## Focused verification

Run `cargo test -p otto-core`; narrow iterations can use `cargo test -p otto-core <filter>`. The default `conformance` feature exports checks for downstream `Mailbox` implementations. For changes to a port contract, run its conformance checks against the implementation as well as core tests. See [`Cargo.toml`](Cargo.toml) for dependencies and feature defaults.

## Stability

There is no API stability guarantee: any release of the repository, including
a patch release, may change the public API of `otto-core`. The crate version
follows the workspace version. Pin a tag and read the
[changelog](../../CHANGELOG.md) before moving to another one.
