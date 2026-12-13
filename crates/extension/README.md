# `otto-extension`

`otto-extension` holds the extension adapters: plugins (installable packages of skills and MCP servers), skills (instruction documents the model loads on demand) and the memory service client. It also holds the `Tool` adapters that present skills and memory to the model.

## Scope and entry points

- [`src/plugin.rs`](src/plugin.rs) and `src/plugin/`: the plugin `Service` (install from a local path or a pinned git commit, trust by content digest, disable, revoke, remove), the package manifest and validation in `package.rs`, the plugin MCP server wrapper in `runtime.rs` (`Snapshot`, `GuardedServer`, which refuse calls after trust is revoked) and hooks in `hooks.rs` (`Runtime`, `SessionBinding`, the plugin-backed memory source).
- [`src/skill.rs`](src/skill.rs) and `src/skill/`: the skill `Catalog`, directory loading with pinned filesystem access, frontmatter parsing and the prompt section that lists skills.
- [`src/memory.rs`](src/memory.rs) and `src/memory/`: the memory service wire contracts, `client::Client` (a child process speaking JSON over stdio), the content guards that screen outgoing memory content and the workspace scope rule.
- [`src/tool/skill.rs`](src/tool/skill.rs) and [`src/tool/memory_service.rs`](src/tool/memory_service.rs): `SkillTool` and the memory tools (`memory_search`, `remember`, `forget`).
- [`src/plugin_package.rs`](src/plugin_package.rs): `Fixture`, a temporary plugin home with source packages. It is compiled only for tests and under the `test-support` feature.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait), `otto-file-tools` (`MAX_READ_FILE_BYTES` for the `skill` tool), `otto-mcp` (plugin MCP servers), `otto-config-store`, `otto-config`, `otto-core`, `otto-agent`, `otto-fs`, `otto-log`, `otto-redact`, `otto-sandbox`, `otto-session`, `otto-workspace` and external crates. It never imports `otto-application`.
- Dependents: `otto-application`, `otto-cli`, `otto-http-server`.
- The runtime composition that connects plugin MCP servers (`Builder::connect_mcp`), binds the memory service to a session and builds the tool set per session is in `otto-application` (`runtime::wiring`, `runtime::builder`). Tests that need that composition are there, for example `runtime/wiring/plugin_runtime_tests.rs`.
- Memory and skill files are untrusted input. Skill and plugin paths are read through the pinned filesystem operations of `otto-fs`.

## Verification

Run `cargo test -p otto-extension`. The memory service conformance test is `cargo test -p otto-application --test memory_service_conformance`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
