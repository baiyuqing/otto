# `otto-eval` contributor guide

`otto-eval` provides development evaluations invoked through `otto eval`; it is not part of the default executable's required runtime. Its current target is `memory-retraction`. The crate owns evaluation parsing/dispatch and shared evaluation infrastructure alongside target-specific evaluation logic.

## Boundaries

Its workspace dependencies are `otto-runtime` and `otto-core`. It must not import `otto-app`, `otto-http-server`, or `otto-acp`. `otto-app` links it only when its optional `eval` feature is enabled; keep default-binary functionality out of this package. Evaluations read and change no user session and register no product tools. Text emitted by evaluations passes through the runtime redactor.

## Source map and reading path

- [`src/lib.rs`](src/lib.rs) exports the two command modules and defines shared failure formatting.
- [`src/eval_command.rs`](src/eval_command.rs) owns command parsing, dispatch, and shared infrastructure; its submodules cover model calls, tool executors, output files, and tests.
- [`src/memory_eval_command.rs`](src/memory_eval_command.rs) is the `memory-retraction` target entry point. Its submodules divide argument parsing, items/conditions, memory binding, transcript/provider capture, judging/checks, reports, manifests, and tests.
- [`src/project_conventions.rs`](src/project_conventions.rs) holds evaluation project conventions.
- The evaluation embeds its [fixtures](../../testdata/memory-eval/) from the repository root with `include_str!`.

Trace an invocation from the CLI feature gate ([`../otto-app/src/run/eval_gate.rs`](../otto-app/src/run/eval_gate.rs)) through `eval_command` parsing/dispatch into the target, then follow target execution through fixture loading, evaluation, and report output. Keep fixtures and output handling isolated from live session state.

## Verification

Run `cargo test -p otto-eval` for the evaluation crate. Exercise the command without running a live evaluation using `cargo run -p otto-app --features eval -- eval memory-retraction --dry-run`. For CLI integration changes, also test the feature-gated CLI path with `cargo test -p otto-app --features eval`.

When changing evaluation behavior or its invocation, update this guide and affected tests, fixtures, command descriptions, and canonical documentation in the same PR. Maintain consistency between the CLI's optional feature and this crate's supported targets.
