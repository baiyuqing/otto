# otto-core

`otto-core` holds Otto's I/O-free contracts and formats. It
uses no filesystem, network, process, environment or wall-clock API: the caller
supplies the clock, the identifier generator, the provider transport, the tool
executor and the session store. The implementations of these contracts for
native use (HTTP providers, file-backed sessions, built-in tools, sandbox) live
in [`crates/otto-runtime`](../../otto-runtime) and the crates above it.

## Use as a git dependency

The crate is not published to crates.io (`publish = false`). Depend on a tag:

```toml
[dependencies]
otto-core = { git = "https://github.com/baiyuqing/otto", tag = "v0.5.0" }
```

Cargo finds the crate in the workspace by its package name, so no `package`
key or path is needed. `otto-core` declares dependency version ranges (for
example `regex = "1.13.1"` accepts any 1.x release from 1.13.1), so your
lockfile resolves the versions; the
workspace `Cargo.lock` pins only the `otto` binary. The minimum Rust version is
1.100.

## Modules

| Module | Contents |
| --- | --- |
| `agent_error` | `AgentError`, the error a turn returns |
| `approval` | Frontend-neutral approval requests, choices and lifecycle values |
| `budget` | Turn budget policy, limits and holders |
| `claude` | I/O-free Claude Messages wire codec |
| `config` | Configuration schema, parsing and resolution without filesystem or environment access |
| `conformance` | Behavioural checks of the `Session` and `Mailbox` ports (feature `conformance`) |
| `diagnostics` | Content-free execution observations |
| `inbox` | The in-memory notification queue and notification types |
| `mailbox` | The FIFO mailbox contract for agent notifications |
| `memory` | Service-neutral long-term memory contracts |
| `model` | Transcript data model: roles, content blocks, messages, tool definitions, token usage |
| `openaicompat` | OpenAI-compatible Chat Completions wire codec |
| `openairesponses` | ChatGPT backend Responses API wire codec |
| `operation` | Operation-wide cancellation and deadline state |
| `progress` | No-progress detection policy for a turn |
| `provider` | The neutral `Provider` contract |
| `redactor` | Secret redaction and the egress guard on provider requests |
| `safetext` | Deterministic text canonicalization for security boundaries |
| `session` | The transcript store contract (`Session`) and an in-memory implementation (`MemorySession`) |
| `tool` | The `ToolExecutor` contract |

## The `conformance` feature

The feature is enabled by default. It compiles `otto_core::conformance`, which
checks the behavioural rules of the `Session` and `Mailbox` ports against
instances you supply: message ordering, exactly-once input delivery, the
interrupted turn, the operation ledger, and mailbox FIFO, acknowledgement and
deduplication. Each failure names a stable check such as `session.input_id`.
Run these checks in the tests of your own `Session` or `Mailbox`
implementation. Disable default features to leave the module out.

## Reading and changing a flow

For a port change, start at `src/provider.rs`, `src/tool.rs` or `src/session/mod.rs`, check how the loop in [`../otto-agent/`](../otto-agent/README.md) calls it, and then check the native implementations in [`../../otto-runtime/README.md`](../../otto-runtime/README.md). For configuration behavior, trace the `config` modules from raw parse through layered resolution; keep I/O and source trust in the native caller. A contract change must update its implementation in `otto-runtime` in the same change. Update this README in the same PR whenever a change alters the responsibilities, paths, dependency guidance, or workflows described here.

## Focused verification

Run `cargo test -p otto-core`; narrow iterations can use `cargo test -p otto-core <filter>`. The default `conformance` feature exports checks for downstream `Session` and `Mailbox` implementations. For changes to a port contract, run its conformance checks against the implementation as well as core tests. See [`Cargo.toml`](Cargo.toml) for dependencies and feature defaults.

## Stability

There is no API stability guarantee: any release of the repository, including
a patch release, may change the public API of `otto-core`. The crate version
follows the workspace version. Pin a tag and read the
[changelog](../../../CHANGELOG.md) before moving to another one.
