# The otto-tool crate

The [repository rules](../../AGENTS.md) apply. This crate is the tool port: the
`Tool` trait, the tool registry, the result and argument helpers, the approval
request tools and the project trust guard. Changes to a tool's name, schema or
description follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: `Tool`, `Registry`, `result`, `approval` and `project_guard`. Tool
  implementations belong to `otto-file-tools`, `otto-shell-tool`,
  `otto-web-tools`, `otto-session-tools` and `otto-model-tools`. Feature tools
  (MCP, skill, memory, scheduling, delivery, task control, sub-agents, approval
  controls) stay with their features.
- Dependencies: `otto-core`, `otto-config`, `otto-config-store`, `otto-approval`,
  `otto-sandbox`, `otto-session`, `otto-workspace`, `otto-redact` and external
  crates. Never depend on a tool implementation crate, `otto-application`,
  `otto-mcp`, `otto-skill`, `otto-memory`, `otto-plugin` or a frontend crate. When the port needs
  something from an implementation, define a trait here and implement it in the
  implementation crate (for example `approval::RevocableApprovals`). When a
  tool needs something from a feature, move the needed type or constant down
  into this crate instead of importing up (for example
  `registry::MCP_NAME_PREFIX`).
- The registry never constructs a concrete tool. The application registers the
  default tool set, so a new tool does not change this crate.
- Callers import `otto_tool::<item>`. Neither this crate nor its callers
  re-export it.
- Every `impl Tool` declares `retry_safety` explicitly. The scan in
  `otto-application/src/runtime/retry_safety.rs` checks this for all native tools.
- An optional list argument deserializes with `empty_as_none`;
  `otto-application/tests/tool_argument_contract.rs` checks it.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-tool`.
