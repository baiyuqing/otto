# The otto-memory crate

The [repository rules](../../AGENTS.md) apply. Changes to a memory tool's name,
schema or description follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: the memory service wire contracts, `Client`, the content guards, the
  workspace scope rule and the memory tools. Binding a service to a session and
  building the per-session tool set stay in `otto-application`.
- Dependencies: `otto-tool` and the lower crates. Never depend on `otto-plugin`,
  `otto-skill`, `otto-mcp`, `otto-application` or a frontend crate.
- Callers import `otto_memory::<item>` and `otto_memory::tool::<item>`. Neither
  this crate nor its callers re-export it.
- The wire format is a contract with external services. A change to
  `contracts.rs` updates `otto-application/tests/memory_service_conformance.rs`
  in the same change.
- Memory service output is untrusted. Keep the guard in front of every
  outgoing request.
- Every `impl Tool` declares `retry_safety` explicitly, and an optional list
  argument deserializes with `otto_tool::empty_as_none`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-memory`.
