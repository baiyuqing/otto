# The otto-assembly crate

The [repository rules](../../AGENTS.md) apply. Start with the
[ownership map](../../docs/code-organization.md#repository-map)
and [package contracts](../../docs/development/architecture.md#package-boundaries).

- This crate is a library and the composition root: it builds one runnable
  agent from resolved configuration (`builder`, `wiring`, `startup`,
  `sandbox_runtime`, `sandbox_switch`, `session_resources`, `task_control`)
  and holds the test-only `fixtures` and `faults`. The session controller is
  in [otto-controller](../controller/AGENTS.md). The sandbox and the confined
  `Workspace` are in [otto-sandbox](../sandbox/AGENTS.md), the provider
  clients and wire codecs in [otto-provider](../provider/AGENTS.md), the
  ChatGPT login in [otto-auth](../auth/AGENTS.md), and the failover commit
  guard in `otto_session::failover`. This crate imports them as
  `otto_sandbox::...`, `otto_provider::...`, `otto_auth::...` and
  `otto_session::failover::...` and does not re-export them.
- Process-wide primitives live in [otto-fs](../fs/AGENTS.md),
  [otto-process](../process/AGENTS.md),
  [otto-http-transport](../http-transport/AGENTS.md),
  [otto-log](../log/AGENTS.md) and [otto-herdr](../herdr/AGENTS.md). The SQL
  layer and its SQLite driver live in [otto-storage](../storage/AGENTS.md).
  Domain schemas and repositories stay in each domain's `sqlite.rs`. Session
  files, the writer lease and the workspace identity live in
  [otto-session](../session/AGENTS.md).
- The fault vocabulary and the doubles that need no `otto-assembly` module
  live in [otto-faults](../faults/AGENTS.md). Only `faults/mcp.rs` and
  `faults/sandbox.rs` stay here.
- The agent loop, the configuration schema and the turn event schema live in
  [otto-agent](../agent/AGENTS.md), [otto-config](../config/AGENTS.md) and
  [otto-events](../events/AGENTS.md). Configuration file loading, layered
  sources, trust and `[sandbox]` edits are in
  [otto-config-store](../config-store/AGENTS.md). The approval service is in
  [otto-approval](../approval/AGENTS.md). The `Tool` trait and the registry
  are in [otto-tool](../tool/AGENTS.md), and the built-in tools in
  [otto-file-tools](../file-tools/AGENTS.md),
  [otto-shell-tool](../shell-tool/AGENTS.md),
  [otto-web-tools](../web-tools/AGENTS.md),
  [otto-session-tools](../session-tools/AGENTS.md) and
  [otto-model-tools](../model-tools/AGENTS.md). The MCP client is in
  [otto-mcp](../mcp/AGENTS.md), plugins in [otto-plugin](../plugin/AGENTS.md),
  skills in [otto-skill](../skill/AGENTS.md), the memory client and tools in
  [otto-memory](../memory/AGENTS.md), cross-workspace delivery in
  [otto-delivery](../delivery/AGENTS.md), scheduled delivery in
  [otto-schedule](../schedule/AGENTS.md), sub-agents in
  [otto-subagent](../subagent/AGENTS.md), usage in
  [otto-usage](../usage/AGENTS.md) and deadlines in
  [otto-deadline](../deadline/AGENTS.md). All are imported under their own
  names and not re-exported.
- The crate never imports [otto-controller](../controller/AGENTS.md) or a
  frontend crate ([otto-http-client](../http-client/AGENTS.md),
  [otto-http-server](../http-server/AGENTS.md), [otto-acp](../acp/AGENTS.md),
  [otto-tui](../tui/AGENTS.md), [otto-cli](../cli/AGENTS.md)). Dependencies
  run one way, and `crate_dependencies.rs` in `otto-cli` enforces it.
- `startup.rs` is the startup composition root: `otto_cli::run` and
  `otto serve` call its phases. Modules inside the crate are described in
  [Modules inside `otto-assembly` and `otto-controller`](../../docs/development/architecture.md#modules-inside-otto-assembly-and-otto-controller).
- `VERSION` and `build.rs` live here. `build.rs` runs git in the crate
  directory and exports `OTTO_BUILD_METADATA`. Keep the value format
  `X.Y.Z+<12 hex>[.dirty]`, because `otto --version` prints it.
- The public API is what `otto-controller` and the frontend crates need:
  widen an item from `pub(crate)` to `pub` when one calls it, and put new
  frontend code into the frontend crates, not here.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`. Shared
  scaffolding lives in `otto_assembly::fixtures`. Fixtures that need a
  `Controller` live in `otto_controller::fixtures`.
- `otto-config-store` owns source discovery, executable trust and the
  backed-up compare-and-swap writer. `otto-tool` `project_guard.rs` rechecks
  authorization at effects. Provider identity/credentials and security grants
  never come from project preference sources: each workspace resolves its own
  overlay.
- Use `otto_fs` and workspace directory handles for confined/atomic
  operations. The confined `Workspace` and the `.git` read-only list are in
  `otto_workspace`. Keep native session storage append-only and Pi-compatible.
- Memory callers use `otto_memory::client::Client` for the neutral service.
  Otto has no built-in memory store: memory comes only from a plugin. Tests
  inject a fake service through `fixtures::memory_injection`.
- Bash uses `otto_sandbox`. macOS Seatbelt is the supported confined driver.
  Linux has no confined driver and bash stays unavailable unless the user
  explicitly selects `--sandbox off`. Keep platform code behind `cfg`, and
  limit claims to the platform actually tested.
- Sub-agent, scheduling and usage code is in its own crate and never imports
  this one. What it needs from the runtime comes in as a field of its `Config`
  (a closure or a trait object), not an import.
- Add or update adjacent behavioral tests and architecture guards. The guards
  that scan this crate's sources (`faults_boundary`, `storage_boundary`,
  `mailbox_boundary`) are in `otto-controller/tests`. macOS-only acceptance
  cannot be validated by a Linux run that discovers zero tests.

Detailed memory, ACP, task and storage contracts live in the linked
development guide. Keep one canonical contract rather than copying inventories
into agent instructions.
