# `otto-web-tools`

`otto-web-tools` holds the `web_fetch` and `web_search` tools. They run inside the Otto process, so the bash sandbox does not confine them. The destination policy in `policy.rs` is their boundary.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `Runtime`, `tools`, `fetch_definition`, `search_definition`, `search_is_keyless`, the retry safety constants and the search key variable names.
- [`src/client.rs`](src/client.rs): the HTTP client with connect-time destination checks. [`src/policy.rs`](src/policy.rs): the web resolver, using [shared destination checks and TUN verification](../http-transport/src/destination.rs).
- [`src/extract.rs`](src/extract.rs): HTML to text conversion. [`src/search.rs`](src/search.rs): the Brave and Google search backends.

## Boundaries

- Dependencies: `otto-tool`, `otto-core`, `otto-http-transport` and external crates (`reqwest`, `htmd`, `encoding_rs`, `url`, `regex`, `base64`). Tests also use `otto-faults`.
- Dependents: `otto-assembly`, `otto-controller` and, in tests, `otto-cli`.
- Tool names, input schemas and descriptions are the contract with the model, pinned by `otto-controller/tests/definition_parity.rs` against `testdata/tool_definitions.jsonl`.

## Trace a change

For what a fetch may reach, start at `src/policy.rs` and `src/client.rs`. For the search backends, start at `src/search.rs`.

## Verification

Run `cargo test -p otto-web-tools`, then `cargo test -p otto-controller --test definition_parity --test tool_argument_contract`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
