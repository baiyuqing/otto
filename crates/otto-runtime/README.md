# `otto-runtime` — native runtime library

`otto-runtime` implements Otto's native runtime and domain services. It is a library, not the executable or terminal interface: `otto-app` composes commands and owns the TUI. The crate connects the I/O-free contracts in [`otto-core`](../core/otto-core/README.md) to native providers, tools, persistence, scheduling and sandboxing.

## Boundaries

- Keep pure contracts and formats in [`otto-core`](../core/otto-core/README.md), the agent loop in [`otto-agent`](../core/otto-agent/README.md), the configuration schema and resolution in [`otto-config`](../otto-config/README.md) and the `otto serve` wire format in [`otto-serve-protocol`](../http/otto-serve-protocol/README.md); process-wide primitives belong to [`otto-fs`](../os/otto-fs/README.md), [`otto-process`](../os/otto-process/README.md), [`otto-http-transport`](../http/otto-http-transport/README.md), [`otto-log`](../otto-log/README.md) and [`otto-herdr`](../otto-herdr/README.md), SQL/SQLite to `otto-storage`, and session files and workspace identity to [`otto-session`](../storage/otto-session/README.md).
- This crate owns domain implementations and native integrations (including provider transports, MCP, memory, tools and sandbox). Frontends depend on it; it must not import frontend crates or become their home.
- Follow the layer boundaries enforced by [`tests/layer_boundary.rs`](tests/layer_boundary.rs). Startup assembly lives in [`src/runtime/startup.rs`](src/runtime/startup.rs); application lifecycle is in `app`, runtime agent assembly in `runtime`.
- Use the native workspace confinement and pinned filesystem APIs; preserve append-only, compatible session history. See [`AGENTS.md`](AGENTS.md) for detailed security and ownership constraints.

## Useful entry points

- [`src/lib.rs`](src/lib.rs): public module surface and crate-level conventions.
- [`src/runtime/startup.rs`](src/runtime/startup.rs): startup phases and service composition.
- [`src/workspace.rs`](src/workspace.rs): workspace-facing API; confinement implementation is in [`src/workspace/`](src/workspace/).
- [`tests/layer_boundary.rs`](tests/layer_boundary.rs): architecture guard.
- [`Cargo.toml`](Cargo.toml): direct dependencies and test-only `fault-injection` / `test-support` features; these are not enabled in shipped builds.

## Reading and changing a flow

For an agent startup change, begin at `runtime/startup.rs`, trace the called runtime and app services, then follow the relevant domain module to its contract in `otto-core` and platform/storage/session dependency. For a capability change, locate its implementation and adjacent behavioral tests, then inspect the capability's public description and schema as applicable. Keep frontend-specific interaction in the owning frontend crate. Update this guide in the same PR whenever a change alters the responsibilities, paths, or workflows described here.

## Focused verification

Run the narrow relevant library test first, for example `cargo test -p otto-runtime --lib <test_filter>`, then architecture guards such as `cargo test -p otto-runtime --test layer_boundary`. For changes to public behavior, schemas, or cross-crate contracts, run affected integration tests too. Linux does not validate macOS Seatbelt acceptance; consult [`AGENTS.md`](AGENTS.md) and the development workflow for platform-specific limits.