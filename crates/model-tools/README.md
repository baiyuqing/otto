# `otto-model-tools`

`otto-model-tools` holds the `list_models` tool, which reads the on-demand model catalog of the session's native provider. It changes with provider catalog APIs, not with the session record.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `ListModelsTool` (constructors for the OpenAI-compatible, Claude and ChatGPT clients), `list_models_definition` and `LIST_MODELS_RETRY`.

## Boundaries

- Dependencies: `otto-tool`, `otto-core`, `otto-provider` and external crates (`serde`, `serde_json`, `tokio-util`). Tests also use `otto-auth`, `otto-config`, `otto-faults` and `url`.
- Dependents: `otto-assembly`, `otto-controller`.
- Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Trace a change

For a catalog problem, start at the client constructor in `otto-provider` and follow the response into `src/lib.rs`.

## Verification

Run `cargo test -p otto-model-tools`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
