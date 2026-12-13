# `otto-session-tools`

`otto-session-tools` holds the small tools that read or update the session record: `update_plan`, `manage_goal` and `session_info`, and the scratch directory helper the sub-agent crate shares.

## Scope and entry points

- [`src/plan.rs`](src/plan.rs): `UpdatePlan`. [`src/goal.rs`](src/goal.rs): `ManageGoal`.
- [`src/session_info.rs`](src/session_info.rs): `SessionInfo`, the runner's own session id.
- [`src/session_directory.rs`](src/session_directory.rs): `create_session_directory` and `session_directory_name`.

## Boundaries

- Dependencies: `otto-tool`, `otto-core`, `otto-transcript` (plan and goal records), `otto-redact`, `otto-fs` and external crates (`nix`).
- Dependents: `otto-assembly`, `otto-controller`, `otto-subagent` and, in tests, `otto-http-server`.
- Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Trace a change

For the plan or goal a model sets, start at the tool's definition and follow the record type into `otto_transcript`.

## Verification

Run `cargo test -p otto-session-tools`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
