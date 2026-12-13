# The otto-model-tools crate

The [repository rules](../../AGENTS.md) apply. Changes to a tool's name,
schema or description follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: the `list_models` tool.
- Dependencies: `otto-tool`, `otto-core`, `otto-provider` and external crates. Never depend on `otto-application`, another tool
  implementation crate, `otto-mcp`, `otto-skill`, `otto-memory`, `otto-plugin` or a frontend crate. When a
  tool needs something from another tool or a feature, move the needed type
  down into `otto-tool` instead of importing up.
- Callers import `otto_model_tools::<item>`. Neither this crate nor its callers
  re-export it.
- Every `impl Tool` declares `retry_safety` explicitly. The scan in
  `otto-application/src/runtime/retry_safety.rs` checks this.
- An optional list argument deserializes with `otto_tool::empty_as_none`;
  `otto-application/tests/tool_argument_contract.rs` checks it.
- Provider metadata is untrusted data. Output never cuts a model id. Tests are
  offline: loopback servers from `otto-faults`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-model-tools`.
