# `otto-tool`

`otto-tool` is the tool port. It holds the `Tool` trait, the `Registry` that implements `otto_core::tool::ToolExecutor`, the result and argument helpers every tool shares, the approval request tools and the project trust guard. The tools themselves live in other crates (see Boundaries).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the `Tool` trait, `ApprovalSpec`, the helpers (`definition`, `error_result`, `text_result`, `preflight_error`), `empty_as_none`, `CONTEXT_CANCELED` and the `testutil` helpers behind the `test-support` feature.
- [`src/registry.rs`](src/registry.rs) and `src/registry/`: `Registry` (dispatch, approval binding, write-scope narrowing, `CallGuard` hook) and `MCP_NAME_PREFIX`. It does not construct any concrete tool. The application builds `Registry::new(tools)`.
- [`src/result.rs`](src/result.rs): output caps, redaction and strict argument decoding.
- [`src/approval.rs`](src/approval.rs): the `request_approval`, `approval_pending` and `approval_revoke` tools, and `RevocableApprovals`, the trait through which `approval_revoke` withdraws a pending bash approval.
- [`src/project_guard.rs`](src/project_guard.rs): `Guard`, which rechecks project executable trust at every effect.

## Boundaries

- Tool implementations are in `otto-file-tools` (`read`, `write`, `edit`), `otto-shell-tool` (`bash`), `otto-web-tools` (`web_fetch`, `web_search`), `otto-session-tools` (`update_plan`, `manage_goal`, `session_info`) and `otto-model-tools` (`list_models`). Feature tools stay in their feature: the MCP tool adapter in `otto-mcp`, the `skill` tool in `otto-skill`, the memory tools in `otto-memory`, the scheduling tools in `otto-schedule`, the delivery tool in `otto-delivery`, the sub-agent tools in `otto-subagent`, and the approval control and task control tools in `otto-assembly`.
- Dependencies: `otto-core`, `otto-config`, `otto-config-store`, `otto-approval`, `otto-sandbox`, `otto-session`, `otto-workspace`, `otto-redact` and external crates. It depends on no tool implementation crate and never imports `otto-assembly`.
- Dependents: every tool crate above, plus `otto-mcp`, `otto-delivery`, `otto-schedule`, `otto-skill`, `otto-memory`, `otto-plugin`, `otto-subagent`, `otto-assembly`, `otto-controller`, `otto-cli` and, in tests, `otto-http-server`.
- The `test-support` feature exposes `testutil`. It is off in shipped builds.

## Trace a change

A change to what the model sees starts at the tool's `*_definition` function in its crate and updates `testdata/tool_definitions.jsonl` in the same change. A change to dispatch, approval binding or write-scope narrowing starts at `src/registry.rs`.

## Verification

Run `cargo test -p otto-tool`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
