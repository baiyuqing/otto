# The otto-controller crate

The [repository rules](../../AGENTS.md) apply. Start with the
[ownership map](../../docs/code-organization.md#repository-map)
and [package contracts](../../docs/development/architecture.md#package-boundaries).

- This crate is a library. It holds the session controller `Controller`, which
  the REPL, the TUI, `otto serve` and ACP share, and the capability contracts
  every frontend calls: approvals (`approval`, `approval_control`,
  `otto_tool`), management commands (`management`), task control
  (`task_control`, `task_observer`, `tasks`, `steering`, `wake`), the durable
  turn queue (`turn_queue`), scheduled prompts (`scheduled`) and
  `retry_safety`.
- Agent construction, startup, the sandbox switch and the wiring of services
  are in [otto-assembly](../assembly/AGENTS.md). Import them as
  `otto_assembly::...`, and do not re-export them. The domain crates (session,
  approval, schedule, subagent, usage, mcp, skill, memory and the tool crates)
  are imported under their own names.
- The crate never imports a frontend crate
  ([otto-http-client](../http-client/AGENTS.md),
  [otto-http-server](../http-server/AGENTS.md), [otto-acp](../acp/AGENTS.md),
  [otto-tui](../tui/AGENTS.md), [otto-cli](../cli/AGENTS.md)). Dependencies
  run one way, and `crate_dependencies.rs` in `otto-cli` enforces it.
- The public API is what the frontend crates need: widen an item from
  `pub(crate)` to `pub` when one calls it, and put new frontend code into the
  frontend crates, not here.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`.
  Controller fixtures live in `otto_controller::fixtures`. The other fixtures
  are in `otto_assembly::fixtures`.
- Errors that cross the controller are already-redacted text. A caller that
  must tell a cause apart compares against the constants in `lib.rs` and
  `otto_assembly::SESSION_OPERATION_UNAVAILABLE`.
- The source guards in `tests/` scan this crate, `otto-assembly` and the tool
  crates: `faults_boundary` (fault injection stays out of production code),
  `storage_boundary` (storage ownership and the `otto_core` single-path rule),
  `mailbox_boundary` (only the composition code names `Inbox`) and
  `tool_argument_contract`. `definition_parity` compares the tool definitions
  with `tests/testdata/tool_definitions.jsonl`. Update the golden file when a
  model-visible definition changes on purpose.
- Keep native session storage append-only and Pi-compatible, and use the
  pinned filesystem APIs of `otto_fs`. Sub-agent, scheduling and usage code is
  in its own crate and never imports this one.
- Add or update adjacent behavioral tests. macOS-only acceptance cannot be
  validated by a Linux run that discovers zero tests.

Detailed memory, ACP, task and storage contracts live in the linked
development guide. Keep one canonical contract rather than copying inventories
into agent instructions.
