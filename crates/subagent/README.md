# `otto-subagent`

`otto-subagent` runs sub-agents: child agent loops that the parent starts with the `agent` tool, each with its own transcript, tracked in a per-session task registry and recorded for recovery after a crash or restart. Delegation depth is one: a child cannot start children.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): module list and the crate-root names `Catalog`, `Definition`, `Task`, `TaskStatus`, `Tasks`.
- [`src/definition.rs`](src/definition.rs) and `src/definition/`: `AGENT.md` definitions (untrusted text), the `Catalog` of definitions found on disk and from skills, and the write policy of a child. [`src/prompt.rs`](src/prompt.rs) renders the catalog into the parent's system prompt.
- [`src/runner.rs`](src/runner.rs) and `src/runner/`: `Runner`, `Config` and `StartRequest`. A runner starts, resumes and cancels children, builds the child tool set (the parent's tools minus the agent-control and memory tools, plus the child-only `agent_report` tool in `src/runner/child_tools.rs`), runs the child loop under a `Control` from `otto-deadline`, and writes the final report.
- [`src/tasks.rs`](src/tasks.rs) and `src/tasks/`: `Tasks`, the session's task registry (records, cancellation, history hook, the parent's notification inbox, child mailbox migration) and the observer projection.
- [`src/tools.rs`](src/tools.rs) and `src/tools/`: the model tools `agent`, `agent_status`, `agent_send`, `agent_yield` and `agent_cancel`, and `tool_definitions`.
- [`src/record.rs`](src/record.rs) and [`src/sqlite.rs`](src/sqlite.rs): the `Recorder` and `TaskRepository` ports and the SQLite task ledger (`Store`, the only file group that holds SQL).
- [`src/interrupted.rs`](src/interrupted.rs), [`src/recovery.rs`](src/recovery.rs) and [`src/session_recovery.rs`](src/session_recovery.rs): finding children that a crash left running, marking them interrupted, and notifying the parent on resume.
- [`src/doubles.rs`](src/doubles.rs): test doubles (scripted provider, stub tool, a test `Config`, child transcript stores). It is compiled only for tests and under the `test-support` feature.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait and registry), `otto-session-tools` (`session_info` and the scratch directory helper), `otto-skill` (skills, prompt helpers), `otto-plugin` (hooks runtime), `otto-approval`, `otto-sandbox`, `otto-session`, `otto-workspace`, `otto-usage` (the `Collector` that records child usage), `otto-deadline`, `otto-transcript-view` (`format_args_compact` renders the arguments of a child's tool calls), `otto-agent`, `otto-core`, `otto-transcript`, `otto-turn-limits` (the shared session budget), `otto-random`, `otto-redact` and the lower crates. It never imports `otto-assembly` or a frontend crate.
- Dependents: `otto-assembly`, `otto-controller` (assembles the `Runner`, the registry and the tools for a session), `otto-http-server`, `otto-http-client`, `otto-acp`, `otto-tui`, `otto-cli`.
- The runtime composition is in `otto-assembly` (`otto_assembly::wiring`, `otto_assembly::session_resources`). This crate takes everything it needs from `Config`: the provider, the parent tools, the session and mailbox builders as closures (`ChildSession`, `ChildMailbox`, `ParentFork`, `PromptFor`) and the shared `SessionBudgetCell`. The sidecar-backed child mailbox, `otto_assembly::wiring::child_mailbox`, is built by `otto-assembly` and has its tests there.
- An `AGENT.md` body is untrusted. It is appended to the child's system prompt under a fixed heading and can never widen the child's tool set beyond the parent's or reach the memory tools.
- SQL is confined to `src/sqlite.rs`. `otto-controller/tests/storage_boundary.rs` checks this.
- A test-only item that a dependent crate needs is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`. `otto-assembly`'s `test-support` feature enables this crate's.

## Verification

Run `cargo test -p otto-subagent`. The crash-recovery test `recovery::tests::crash_process` re-runs the test binary as a subprocess, so run it through `cargo test` and not by invoking the binary with a different filter. `sqlite::multi_process_tests::concurrent_opens_of_a_new_database_all_succeed` is flaky (about half of the runs on `main` fail). Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
