# `otto-tool`

`otto-tool` holds the `Tool` trait, the tool `Registry` that implements `otto_core::tool::ToolExecutor`, and the built-in tools the model calls: file read, write and edit, bash, web fetch and search, model listing, plan and goal updates, approval requests and session information. Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-application/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the `Tool` trait, `ApprovalSpec`, the result helpers (`definition`, `error_result`, `text_result`, `preflight_error`), `empty_as_none` and the `testutil` helpers behind the `test-support` feature.
- [`src/registry.rs`](src/registry.rs) and `src/registry/`: `Registry` (dispatch, approval binding, write-scope narrowing, `CallGuard` hook) and `MCP_NAME_PREFIX`.
- [`src/bash.rs`](src/bash.rs) and `src/bash/`: the bash tool (sandboxed execution through `otto_sandbox`, review facts, read-access grants, `BashApprovals`).
- [`src/read.rs`](src/read.rs), [`src/write.rs`](src/write.rs), [`src/edit.rs`](src/edit.rs) and `src/edit/`: the workspace-confined file tools. They resolve paths through `otto_workspace::confined::Workspace`.
- [`src/web/`](src/web/mod.rs): `web_fetch` and `web_search`.
- [`src/models.rs`](src/models.rs), [`src/plan.rs`](src/plan.rs), [`src/goal.rs`](src/goal.rs), [`src/approval.rs`](src/approval.rs), [`src/session_info.rs`](src/session_info.rs): the remaining built-in tools.
- [`src/project_guard.rs`](src/project_guard.rs): `Guard`, which rechecks project executable trust at every effect.
- [`src/result.rs`](src/result.rs): output caps, redaction and strict argument decoding.

## Boundaries

- Tools that belong to a feature stay in that feature: the MCP tool adapter in `otto-mcp`, the `skill` tool and the memory tools in `otto-extension` (`tool::skill`, `tool::memory_service`), the approval control tools in `otto-application` (`runtime::otto_tool`), the scheduling and delivery tools in `otto-delivery`, the sub-agent tools in `otto-subagent`, and the task control tools in `otto-application`.
- Dependencies: `otto-core`, `otto-transcript`, `otto-config`, `otto-config-store`, `otto-approval`, `otto-sandbox`, `otto-session`, `otto-workspace`, `otto-provider`, `otto-fs`, `otto-http-transport`, `otto-random`, `otto-redact` and external crates (`reqwest`, `htmd`, `encoding_rs`, `url`, `regex`, `nix`). It never imports `otto-application`.
- Dependents: `otto-application`, `otto-cli` and, in tests, `otto-http-server`.
- The `test-support` feature exposes `testutil` and the test-only `BashTool::new`. It is off in shipped builds.

## Trace a change

For a change to what the model sees, start at the tool's `*_definition` function and update `testdata/tool_definitions.jsonl` in the same change. For a change to what a tool may touch, start at `bash/`, `read.rs`, `write.rs` or `edit.rs` and follow the path into `otto_sandbox`.

## Verification

Run `cargo test -p otto-tool`, then `cargo test -p otto-application --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
