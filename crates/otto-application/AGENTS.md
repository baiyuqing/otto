# Native runtime

The [repository rules](../../AGENTS.md) apply. Start with the
[ownership map](../../docs/code-organization.md#cratesotto-application-native-runtime-library)
and [package contracts](../../docs/development/architecture.md#package-boundaries).

- This crate is a library. It keeps the runtime assembly, the application
  lifecycle (`app`), the task control tools and `fixtures`. The
  sandbox and the confined `Workspace` live in
  [otto-sandbox](../os/otto-sandbox/AGENTS.md), the provider clients, wire codecs and
  ChatGPT login in [otto-provider](../adapters/otto-provider/AGENTS.md), and the
  failover commit guard in `otto_session::failover`, imported as
  `otto_sandbox::...`, `otto_provider::...` and `otto_session::failover::...`
  and not re-exported. The process-wide primitives live in
  [otto-fs](../os/otto-fs/AGENTS.md) (pinned file operations),
  [otto-process](../os/otto-process/AGENTS.md) (child process registry, process identity),
  [otto-http-transport](../http/otto-http-transport/AGENTS.md) (TLS provider, SSE parser),
  [otto-log](../otto-log/AGENTS.md) and [otto-herdr](../otto-herdr/AGENTS.md), which
  `otto-application` imports as `otto_fs::...`, `otto_process::...`,
  `otto_http_transport::...`, `otto_log::...` and `otto_herdr::...` and does not re-export. The SQL layer and its SQLite
  driver live in [otto-storage](../storage/otto-storage/AGENTS.md), imported as
  `otto_storage::...` and not re-exported; domain schemas and repositories stay
  in each domain's `sqlite.rs`. Session files, the writer lease and the workspace
  identity live in [otto-session](../storage/otto-session/AGENTS.md), imported as
  `otto_session::...` and not re-exported. The fault vocabulary and the doubles that need
  no `otto-application` module live in [otto-faults](../otto-faults/AGENTS.md), imported as
  `otto_faults::...`; only `faults/mcp.rs` and `faults/sandbox.rs` stay here. The
  `otto serve` client, the HTTP server, the ACP frontends, the terminal UI
  and the `otto` binary live in [otto-http-client](../http/otto-http-client/AGENTS.md),
  [otto-http-server](../http/otto-http-server/AGENTS.md), [otto-acp](../otto-acp/AGENTS.md)
  and [otto-app](../otto-app/AGENTS.md); dependencies run one way and none of
  them is imported by `otto-application`. The agent loop, the configuration schema
  and the `otto serve` wire format live in [otto-agent](../core/otto-agent/AGENTS.md),
  [otto-config](../otto-config/AGENTS.md) and
  [otto-serve-protocol](../http/otto-serve-protocol/AGENTS.md), imported as
  `otto_agent::...`, `otto_config::...` and `otto_serve_protocol::...` and not
  re-exported. Configuration file loading, layered sources, trust and the
  `[sandbox]` table edits live in [otto-config-store](../otto-config-store/AGENTS.md),
  imported as `otto_config_store::...` and not re-exported. The approval service
  and its SQLite repository live in [otto-approval](../services/otto-approval/AGENTS.md),
  imported as `otto_approval::...` and not re-exported. The `Tool` trait, the registry and
  the built-in tools live in [otto-tool](../adapters/otto-tool/AGENTS.md), imported as
  `otto_tool::...` and not re-exported. The MCP client lives in
  [otto-mcp](../adapters/otto-mcp/AGENTS.md), imported as `otto_mcp::...`. Plugins,
  skills, the memory client and the skill and memory tools live in
  [otto-extension](../adapters/otto-extension/AGENTS.md), imported as `otto_extension::...`.
  Cross-workspace delivery and scheduled delivery live in
  [otto-delivery](../services/otto-delivery/AGENTS.md), sub-agents in
  [otto-subagent](../services/otto-subagent/AGENTS.md), usage in
  [otto-usage](../storage/otto-usage/AGENTS.md) and deadlines in
  [otto-deadline](../otto-deadline/AGENTS.md), imported as `otto_delivery::...`,
  `otto_subagent::...`, `otto_usage::...` and `otto_deadline::...`. The session
  approval control tools are `runtime/otto_tool.rs`.
- `runtime/startup.rs` is the startup composition root; `otto_app::run`
  and `otto serve` call its phases. `runtime` assembles agents;
  `app` owns shared lifecycle.
- Top-level modules belong to the layers in
  [Layers inside `otto-application`](../../docs/development/architecture.md#layers-inside-otto-application):
  persistence (`random`), assembly (`runtime`),
  application (`app`). Import only the same or a lower layer, with
  no cycle inside a layer; move a needed item down instead of importing up.
  A new module gets a layer in the same PR. `tests/layer_boundary.rs`
  enforces this.
- The public API is what the frontend crates need: widen an item from
  `pub(crate)` to `pub` when one calls it, and put new frontend code into
  the frontend crates, not here.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`.
  Shared scaffolding lives in `otto_application::fixtures`.
- `otto-config-store` owns source discovery, executable trust and the backed-up
  compare-and-swap writer. `otto-tool` `project_guard.rs` rechecks authorization at
  effects. Provider identity/credentials and security grants never come from
  project preference sources; each workspace resolves its own overlay.
- Use `otto_fs` and workspace directory handles for confined/atomic operations;
  the confined `Workspace` and the `.git` read-only list are `otto_sandbox::workspace`.
  Keep native session storage append-only and Pi-compatible.
- Memory callers use `otto_extension::memory::client::Client` for the neutral service. Otto
  has no built-in memory store; memory comes only from a plugin. Tests inject
  a fake service through `fixtures::memory_injection`.
- Bash uses `otto_sandbox`. macOS Seatbelt is the supported confined driver;
  Linux has no confined driver and bash stays unavailable unless the user
  explicitly selects `--sandbox off`. Keep platform code behind `cfg`, and
  limit claims to the platform actually tested.
- Sub-agent, scheduling and usage code is in its own crate and never imports
  this one. What it needs from the runtime comes in as a field of its `Config`
  (a closure or a trait object), not an import.
- Add or update adjacent behavioral tests and architecture guards. macOS-only
  acceptance cannot be validated by a Linux run that discovers zero tests.

Detailed memory, ACP, task and storage contracts live in the linked development
guide; keep one canonical contract rather than copying inventories into agent
instructions.
