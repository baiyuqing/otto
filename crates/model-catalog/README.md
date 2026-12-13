# `otto-model-catalog`

`otto-model-catalog` holds the context-window sizes of known models. It performs no I/O and has no dependency.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `ModelLimits` (context window, hard input window, working window, maximum output tokens, source URL) and `resolve_model_limits`, which maps a model ID to its limits. A model ID that is not in the catalog, has an ambiguous namespace prefix or has a malformed `:batch` suffix resolves to zeroed limits with `known: false`.

## Boundaries

- Dependencies: none. The crate imports no workspace crate and no external crate.
- Dependents: `otto-config` (compaction thresholds) and `otto-provider` (Claude output budget).
- It does not list the models a provider serves. That is the provider's network listing in `otto-provider`.

## Trace a change

For a new or corrected model, edit the family table in `src/lib.rs` and the case table in its tests. The sources are the two model documentation URLs named at the top of the file.

## Verification

Run `cargo test -p otto-model-catalog`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
