# `otto-application` — application layer

`otto-application` is Otto's application layer: it assembles one runnable agent from resolved configuration (`runtime`) and owns the session lifecycle controller shared by the frontends (`app`). It is a library, not the executable or terminal interface: `otto-cli` composes commands and owns the TUI. The crate connects the I/O-free contracts in [`otto-core`](../core/otto-core/README.md) to the native provider, sandbox and session crates, tools, persistence, scheduling and sub-agents. It composes them into one runnable agent and the session lifecycle.

## Boundaries

- Keep pure contracts and formats in [`otto-core`](../core/otto-core/README.md), the agent loop in [`otto-agent`](../core/otto-agent/README.md), the configuration schema and resolution in [`otto-config`](../otto-config/README.md), configuration file loading, trust and edits in [`otto-config-store`](../otto-config-store/README.md), the approval service in [`otto-approval`](../services/otto-approval/README.md), the `Tool` trait, the registry and the built-in tools in [`otto-tool`](../adapters/otto-tool/README.md), the MCP client in [`otto-mcp`](../adapters/otto-mcp/README.md), plugins, skills and the memory client in [`otto-extension`](../adapters/otto-extension/README.md), delivery and scheduling in [`otto-delivery`](../services/otto-delivery/README.md), sub-agents in [`otto-subagent`](../services/otto-subagent/README.md), usage collection and the usage store in [`otto-usage`](../storage/otto-usage/README.md), deadlines in [`otto-deadline`](../otto-deadline/README.md) and the `otto serve` wire format in [`otto-serve-protocol`](../http/otto-serve-protocol/README.md); process-wide primitives belong to [`otto-fs`](../os/otto-fs/README.md), [`otto-process`](../os/otto-process/README.md), [`otto-http-transport`](../http/otto-http-transport/README.md), [`otto-log`](../otto-log/README.md) and [`otto-herdr`](../otto-herdr/README.md), SQL/SQLite to `otto-storage`, session files, workspace identity and the failover commit guard to [`otto-session`](../storage/otto-session/README.md), the sandbox and the confined `Workspace` to [`otto-sandbox`](../os/otto-sandbox/README.md), and provider clients, wire codecs and ChatGPT login to [`otto-provider`](../adapters/otto-provider/README.md).
- This crate owns the runtime assembly, the shared application lifecycle and the wiring of services to a session (memory, skills, plugins, sub-agents, scheduled delivery, usage), and the task control tools. Frontends depend on it; it must not import frontend crates or become their home.
- Keep the dependency direction enforced by [`crate_dependencies.rs`](../frontend/otto-cli/tests/crate_dependencies.rs). Startup assembly lives in [`src/runtime/startup.rs`](src/runtime/startup.rs); application lifecycle is in `app`, runtime agent assembly in `runtime`.
- Use the workspace confinement of `otto-sandbox` and the pinned filesystem APIs; preserve append-only, compatible session history. See [`AGENTS.md`](AGENTS.md) for detailed security and ownership constraints.

## Useful entry points

- [`src/lib.rs`](src/lib.rs): public module surface and crate-level conventions.
- [`src/runtime/startup.rs`](src/runtime/startup.rs): startup phases and service composition.
- [`tests/faults_boundary.rs`](tests/faults_boundary.rs): keeps `fixtures` and `faults` out of production code.
- [`Cargo.toml`](Cargo.toml): direct dependencies and test-only `fault-injection` / `test-support` features; these are not enabled in shipped builds.

## Reading and changing a flow

For an agent startup change, begin at `runtime/startup.rs`, trace the called runtime and app services, then follow the relevant domain module to its contract in `otto-core` and platform/storage/session dependency. For a capability change, locate its implementation and adjacent behavioral tests, then inspect the capability's public description and schema as applicable. Keep frontend-specific interaction in the owning frontend crate. Update this guide in the same PR whenever a change alters the responsibilities, paths, or workflows described here.

## Focused verification

Run the narrow relevant library test first, for example `cargo test -p otto-application --lib <test_filter>`, then architecture guards such as `cargo test -p otto-application --test faults_boundary --test storage_boundary`. For changes to public behavior, schemas, or cross-crate contracts, run affected integration tests too. Linux does not validate macOS Seatbelt acceptance; consult [`AGENTS.md`](AGENTS.md) and the development workflow for platform-specific limits.