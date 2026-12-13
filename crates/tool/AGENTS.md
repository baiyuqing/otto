# The otto-tool crate

The [repository rules](../../AGENTS.md) apply. This crate holds the `Tool`
trait, the tool registry and the built-in tools. Changes to a tool's name,
schema or description follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: `Tool`, `Registry`, the file tools, bash, web fetch and search,
  model listing, plan, goal, approval request, session information and the
  project trust guard. Feature tools (MCP, skill, memory, scheduling,
  delivery, task control, sub-agents, approval controls) stay with their
  features.
- Dependencies: `otto-core`, `otto-transcript`, `otto-config`, `otto-config-store`,
  `otto-approval`, `otto-sandbox`, `otto-session`, `otto-workspace`, `otto-provider`, `otto-fs`,
  `otto-http-transport`, `otto-redact` and external crates. Never depend on `otto-application`,
  `otto-mcp`, `otto-extension` or a frontend crate. When a tool needs
  something from a feature, move the needed type or constant down into this
  crate instead of importing up (for example `registry::MCP_NAME_PREFIX`).
- Callers import `otto_tool::<item>`. Neither this crate nor its callers
  re-export it.
- Every filesystem tool resolves paths through the confined `Workspace`.
  Bash runs through `otto_sandbox`. Tools cap their output and report
  failures in band as an error `ToolResult`.
- Every `impl Tool` declares `retry_safety` explicitly. The scan in
  `otto-application/src/runtime/retry_safety.rs` checks this for all native tools.
- An optional list argument deserializes with `empty_as_none`;
  `otto-application/tests/tool_argument_contract.rs` checks it.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-tool`.
