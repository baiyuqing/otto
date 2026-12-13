# `otto-file-tools`

`otto-file-tools` holds the workspace file tools the model calls: `read`, `write` and `edit`. Each resolves paths through `otto_workspace::confined::Workspace`, so a path cannot leave the selected workspace.

## Scope and entry points

- [`src/read.rs`](src/read.rs): `ReadTool`, `read_definition`, `MAX_READ_FILE_BYTES` and `read_validated_text_file`.
- [`src/write.rs`](src/write.rs): `WriteTool`, `write_definition` and `write_file_atomic`.
- [`src/edit.rs`](src/edit.rs) and `src/edit/`: `EditTool`, `edit_definition`, matching, line endings and diff output. It uses `read_validated_text_file` and `write_file_atomic`.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait and `result` helpers), `otto-core`, `otto-workspace`, `otto-fs`, `otto-random` and external crates (`nix`, `tokio`, `serde`). Tests also use `otto-faults`.
- Dependents: `otto-assembly`, `otto-controller` (builds the tools), `otto-skill` (`MAX_READ_FILE_BYTES` for the `skill` tool) and, in tests, `otto-subagent`.
- Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Trace a change

For what a file tool may touch, start at the tool's `*_definition` function and follow the path into `otto_workspace::confined`. Writes go through `write_file_atomic`.

## Verification

Run `cargo test -p otto-file-tools`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
