# `otto-memory`

`otto-memory` is the host side of the memory service: the client that admits a service under a learning grant, the content guard for outgoing text, and the memory tools (`memory_search`, `remember`, `forget`) that call the client.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs) and [`src/contracts.rs`](src/contracts.rs): `Scope`, `NAMESPACE_WORKSPACE`, `new_id`, the guard input and the error kinds. The service trait `MemoryService` and the request and response types are in `otto-core`.
- [`src/client.rs`](src/client.rs) and `src/client/`: `Client`, host admission for a `MemoryService`: every call is checked against the `LearningGrant` the host built, and a service description never grants authority.
- [`src/guard.rs`](src/guard.rs): the content guards that screen outgoing memory content (`DefaultGuard`, `ExactGuard`, `CompositeGuard`, `content_guard`).
- [`src/scope.rs`](src/scope.rs): the workspace scope rule (`new_workspace_scope`).
- [`src/tool.rs`](src/tool.rs): `tools`, `service_definition` and the retry safety constants of the three memory tools.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait and `result` helpers), `otto-core`, `otto-redact`, `otto-workspace` and external crates (`serde`, `serde_json`, `sha2`, `regex`, `tokio`, `tokio-util`, `async-trait`). It never imports `otto-plugin`, `otto-skill` or `otto-assembly`.
- Dependents: `otto-assembly`, `otto-controller` (binds the service to a session and builds the tools) and `otto-cli` (the neutral client). `otto-plugin` uses it only in tests.
- Memory service output is untrusted. Outgoing content passes the guard before it is sent.
- The tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs`. The wire format is pinned by `otto-controller/tests/memory_service_conformance.rs`.

## Trace a change

For a request on the wire, start at `Client` in `src/client.rs` and the types in `src/contracts.rs`. For what the model may call, start at `service_definition` in `src/tool.rs`.

## Verification

Run `cargo test -p otto-memory`, then `cargo test -p otto-controller --test memory_service_conformance --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
