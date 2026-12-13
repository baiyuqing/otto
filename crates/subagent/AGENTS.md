# The otto-subagent crate

The [repository rules](../../AGENTS.md) apply. This crate holds the `agent`
tools (`agent`, `agent_status`, `agent_send`, `agent_yield`, `agent_cancel`,
`agent_report`). Changes to them follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions)
and must keep `crates/application/tests/testdata/tool_definitions.jsonl`
byte-identical unless the change is meant to alter what the model sees.

- Scope: sub-agent definitions, the runner, the task registry, the tools, the
  task ledger and crash recovery. Assembling a `Config` for a session
  (provider, parent tools, session and mailbox builders) stays in
  `otto-application`.
- Dependencies: `otto-tool`, `otto-session-tools`, `otto-skill`, `otto-plugin`, `otto-usage`, `otto-deadline` and
  the lower crates. Never depend on `otto-application` or a frontend crate. A need
  that only the runtime can satisfy becomes a field of `Config` (a closure or a
  trait object), not an import.
- Callers import `otto_subagent::<module>::<item>`. Neither this crate nor its
  callers re-export it.
- An `AGENT.md` definition is untrusted text. Keep it from widening the child's
  tool set or reaching memory tools.
- SQL stays in `sqlite.rs`.
- A test that needs the runtime composition belongs in `otto-application`, not here.
  A test-only item that a dependent crate needs is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`. Shared doubles are in
  `doubles.rs`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-subagent`.
