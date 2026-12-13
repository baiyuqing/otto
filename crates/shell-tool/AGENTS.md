# The otto-shell-tool crate

The [repository rules](../../AGENTS.md) apply. Changes to a tool's name,
schema or description follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: the `bash` tool, its command review, its approvals and its output capping.
- Dependencies: `otto-tool`, `otto-core`, `otto-sandbox`, `otto-approval`, `otto-config`, `otto-config-store`, `otto-redact`, `otto-workspace` and external crates. Never depend on `otto-application`, another tool
  implementation crate, `otto-mcp`, `otto-skill`, `otto-memory`, `otto-plugin` or a frontend crate. When a
  tool needs something from another tool or a feature, move the needed type
  down into `otto-tool` instead of importing up.
- Callers import `otto_shell_tool::<item>`. Neither this crate nor its callers
  re-export it.
- Every `impl Tool` declares `retry_safety` explicitly. The scan in
  `otto-application/src/runtime/retry_safety.rs` checks this.
- An optional list argument deserializes with `otto_tool::empty_as_none`;
  `otto-application/tests/tool_argument_contract.rs` checks it.
- Bash runs through `otto_sandbox`. Only an explicit `off` is unsandboxed. Follow
  [implementation contracts](../../docs/development/contracts.md#agent-implementation-contracts).
- The sandbox acceptance target in the `Makefile` runs `cargo test -p otto-shell-tool --lib bash::`.
- The `test-support` feature exposes `BashTool::new` to dependent crates' tests.
- Unit tests sit next to the code. Run them with `cargo test -p otto-shell-tool`.
