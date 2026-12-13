# `otto-assembly` — composition root

`otto-assembly` is the composition root of Otto: it builds one runnable agent from resolved configuration. It connects the I/O-free contracts in [`otto-core`](../core/README.md) to the native provider, sandbox and session crates, the tools, persistence, scheduling and sub-agents, and it runs the startup sequence that the frontends share. It is a library. The session lifecycle controller that the frontends drive is in [`otto-controller`](../controller/README.md), and `otto-cli` composes commands.

## Modules

| Module | Contents |
| --- | --- |
| `builder` | `Builder`, `Shared`, `Runner` and `SharedSession`, and a re-export of `otto_session::SessionHandle`: the construction of a runner (provider client, tool registry, hooks, prompt) from a resolved `Runtime` |
| `startup` | The startup phases: environment capture, layered configuration, the redaction boundary, storage, workspace, sandbox and memory service. `otto_cli::run` and `otto serve` call them in order |
| `wiring` | Memory, skills, plugins and sub-agents wired into one runner build |
| `sandbox_runtime`, `sandbox_switch` | Opening the process sandbox, the `[sandbox]` reloader and the switch the bash tool captures |
| `session_resources` | Resources that live as long as one session: sub-agent task registry, MCP servers, the sidecar mailbox |
| `task_control` | The follow-up queue and steering state of a runner, and the model-callable `task_queue`, `task_steer` and `task_reply` tools (`tools`) |
| `approval_review` | The isolated, tool-less review provider for smart approval |
| `boundary` | The secret-redaction boundary the whole process is gated on |
| `storage` | The composition boundary for local storage: domain ports over the SQLite driver |
| `prompt`, `workspace_context` | The static system prompt and the dynamic `<environment>` section |
| `mailbox_updates`, `sidecar_mailbox` | The change signal over a mailbox and the durable mailbox adapter |
| `faults` | Test-only decorators over `otto_mcp::Transport` and the sandbox `Driver` (feature `fault-injection`) |
| `fixtures` | Test-only configuration, `Builder`, `Shared` and scripted provider fixtures (feature `test-support`) |

`VERSION` is the build version `X.Y.Z+<12 hex>[.dirty]`. `build.rs` computes the build metadata from git and exports it as `OTTO_BUILD_METADATA`.

## Boundaries

- Keep pure contracts in [`otto-core`](../core/README.md), the transcript model in [`otto-transcript`](../transcript/README.md), the agent loop in [`otto-agent`](../agent/README.md), configuration in [`otto-config`](../config/README.md) and [`otto-config-store`](../config-store/README.md), tools in [`otto-tool`](../tool/README.md) and the tool crates, the MCP client in [`otto-mcp`](../mcp/README.md), plugins, skills and memory in [`otto-plugin`](../plugin/README.md), [`otto-skill`](../skill/README.md) and [`otto-memory`](../memory/README.md), delivery, scheduling, sub-agents and usage in [`otto-delivery`](../delivery/README.md), [`otto-schedule`](../schedule/README.md), [`otto-subagent`](../subagent/README.md) and [`otto-usage`](../usage/README.md), the sandbox in [`otto-sandbox`](../sandbox/README.md), provider clients in [`otto-provider`](../provider/README.md), and session files in [`otto-session`](../session/README.md). This crate composes them and imports them under their own names.
- The crate must not import `otto-controller` or a frontend crate. [`crate_dependencies.rs`](../cli/tests/crate_dependencies.rs) enforces the direction.
- Direct dependencies: `otto-agent`, `otto-approval`, `otto-auth`, `otto-config`, `otto-config-store`, `otto-core`, `otto-deadline`, `otto-delivery`, `otto-file-tools`, `otto-fs`, `otto-log`, `otto-mcp`, `otto-memory`, `otto-model-tools`, `otto-plugin`, `otto-process`, `otto-provider`, `otto-random`, `otto-redact`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-session-tools`, `otto-shell-tool`, `otto-skill`, `otto-storage`, `otto-subagent`, `otto-tool`, `otto-transcript`, `otto-turn-limits`, `otto-usage`, `otto-web-tools`, `otto-workspace`, and `otto-faults` through the `fault-injection` feature.
- Dependents: `otto-controller`, `otto-http-server`, `otto-acp`, `otto-tui` and `otto-cli`. `otto-controller`, `otto-http-server`, `otto-acp`, `otto-tui` and `otto-cli` also use `fixtures` as a dev-dependency.
- Items that a dependent calls are `pub`. Widen an item from `pub(crate)` to `pub` when `otto-controller` or a frontend needs it. New frontend code goes into the frontend crates.
- A test-only item that a dependent crate's tests need is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`.
- Use `otto_sandbox` for confinement and the pinned filesystem APIs of `otto_fs`. Keep session history append-only and compatible.

## Features

- `fault-injection` links `otto-faults` and compiles `faults`. It is off in every shipped build.
- `test-support` compiles `fixtures`. It implies `fault-injection` because the scripted provider runs on `otto_faults::http`, and it enables the `test-support` features of `otto-session`, `otto-sandbox`, `otto-provider`, `otto-config-store`, `otto-tool`, `otto-shell-tool`, `otto-mcp`, `otto-plugin`, `otto-usage`, `otto-delivery`, `otto-schedule` and `otto-subagent`. It is off in every shipped build.

## Useful entry points

- [`src/lib.rs`](src/lib.rs): the module list, `VERSION` and `SESSION_OPERATION_UNAVAILABLE`.
- [`src/startup.rs`](src/startup.rs): the startup phases and the service composition.
- [`src/builder.rs`](src/builder.rs): `Builder` and `Runner`.
- [`tests/mcp_stdio.rs`](tests/mcp_stdio.rs): the MCP stdio transport against a fake server (custom test harness).
- [`Cargo.toml`](Cargo.toml): dependencies and the `fault-injection` and `test-support` features.

## Reading and changing a flow

For an agent startup change, begin at `startup.rs`, follow the phase functions into `builder` and `wiring`, then the domain crate and its contract in `otto-core`. For a tool change, locate the tool crate and the registration in `builder/runner_tools.rs` and `builder/runner_assembly.rs`. The session controller (`Controller`) is in `otto-controller`. Update this guide in the same change when a path or responsibility described here changes.

## Verification

Run the narrow test first, for example `cargo test -p otto-assembly --lib <filter>`, then the integration tests `cargo test -p otto-assembly --tests`. A change to `fixtures` or `faults` also needs the dependent crates' tests (`otto-controller`, `otto-http-server`, `otto-acp`, `otto-tui`, `otto-cli`). The source guards `faults_boundary`, `storage_boundary` and `mailbox_boundary` are in [`otto-controller`](../controller/README.md) because they scan the sources of both crates. Linux does not validate macOS Seatbelt acceptance: see the development workflow.
