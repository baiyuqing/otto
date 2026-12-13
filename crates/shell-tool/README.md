# `otto-shell-tool`

`otto-shell-tool` holds the `bash` tool the model calls to run commands. Commands run through `otto_sandbox`, and only an explicit `off` sandbox mode runs them unsandboxed.

## Scope and entry points

- [`src/bash.rs`](src/bash.rs) and `src/bash/`: `BashTool`, `bash_definition`, `BashApprovals`, `ExcludedCommands`, `parse_approval_request`, command review facts, read-access grants and sandboxed execution.
- [`src/bash_output.rs`](src/bash_output.rs): the capped, redacted output of a command.

## Boundaries

- Dependencies: `otto-tool`, `otto-core`, `otto-sandbox`, `otto-approval`, `otto-config`, `otto-config-store`, `otto-redact`, `otto-workspace` and external crates (`sha2`, `hex`, `thiserror`, `tokio`).
- Dependents: `otto-assembly`, `otto-controller`, `otto-tui` and, in tests, `otto-http-server` and `otto-subagent`.
- Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.
- `BashApprovals` implements `otto_tool::approval::RevocableApprovals`, so the `approval_revoke` tool in `otto-tool` can withdraw a pending bash approval without depending on this crate.
- The `test-support` feature exposes the test-only `BashTool::new`. It is off in shipped builds.

## Trace a change

For what a command may touch, start at `src/bash/execute.rs` and follow the policy into `otto_sandbox`. For approval prompts, start at `src/bash/review.rs` and `src/bash/approvals.rs`.

## Verification

Run `cargo test -p otto-shell-tool`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
