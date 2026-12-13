# `otto-controller` — session controller

`otto-controller` is the session controller shared by the REPL, the TUI, `otto serve` and ACP. One `Controller` owns the current session, the runner built for it and the admission rule that lets exactly one operation touch them at a time. The crate also holds the capability contracts that every frontend calls: approvals, management commands, task control, scheduled prompts and the durable turn queue. It is a library. The agent construction it drives is in [`otto-assembly`](../assembly/README.md).

## Modules

| Module | Contents |
| --- | --- |
| `Controller` (`lib.rs`) | The controller, `Admission`, the errors and the constants frontends compare against |
| `approval` | The Bash elevation and persistent-read approval loop that `otto acp` and `otto serve` share |
| `approval_control`, `otto_tool` | The approval-only conversation and its session-scoped control tools (`approval_pending`, `approval_revoke`, `approval_queue`) |
| `management` | Command parsing and management operations (`/mcp`, `/skills`, `/plugin`, ...) |
| `task_control`, `task_observer`, `tasks`, `steering`, `wake` | Task view, steering, wake turns and the read-only child observer |
| `turn_queue`, `notices`, `channel`, `scheduled` | The durable prompt queue, queued frontend notices, chat channel metadata and scheduled prompt runs |
| `session_ops`, `session_delete`, `replacement`, `lifecycle`, `encrypted_transcripts` | Session rename, resume, fork, archive, deletion, runner replacement and encrypted transcripts |
| `turn_scheduler` | `TurnScheduler`, the per-session scheduler of queued inputs and wake turns that `otto serve` and local ACP sessions share: admission, limit, duplicate input ids, journal, restore after a restart, wake triggers, retries and cancellation (`cancel_all`, and `cancel_all_or_nothing`, which changes nothing when the journal cannot be cleared). A frontend plugs in through `TurnHost`. Source layout: `turn_scheduler.rs` (types, public operations, `Claim`), `turn_scheduler/driver.rs` (the driver task and the wake check) and `turn_scheduler/tests/` (a recording test host) |
| `prompt`, `input_submissions`, `local_commands`, `inspection`, `model_selection`, `runtime_control`, `sandbox_approval`, `reporting`, `trace` | `impl Controller` parts: prompt turns and follow-ups, recoverable local submission intent, command receipts, read-only views, model listing and switching, runner replacement and permission commands, sandbox reload and tool approvals, Herdr reporting and the session trace |
| `retry_safety` | The base retry safety of the built-in tools (`is_replayable`) |
| `fixtures` | Test-only controller fixtures and `runtime_session` (feature `test-support`) |

## Boundaries

- Keep agent construction, startup, sandbox opening and the wiring of services in [`otto-assembly`](../assembly/README.md). This crate imports it as `otto_assembly::...` and does not re-export it. The pure contracts are in [`otto-core`](../core/README.md), and the domain crates are imported under their own names.
- The crate must not import a frontend crate (`otto-http-server`, `otto-http-client`, `otto-acp`, `otto-tui`, `otto-cli`). [`crate_dependencies.rs`](../cli/tests/crate_dependencies.rs) enforces the direction.
- Direct dependencies: `otto-assembly`, `otto-agent`, `otto-approval`, `otto-config`, `otto-config-store`, `otto-core`, `otto-delivery`, `otto-file-tools`, `otto-fs`, `otto-herdr`, `otto-log`, `otto-mcp`, `otto-memory`, `otto-model-tools`, `otto-random`, `otto-redact`, `otto-sandbox`, `otto-schedule`, `otto-session`, `otto-session-tools`, `otto-shell-tool`, `otto-skill`, `otto-subagent`, `otto-tool`, `otto-transcript`, `otto-turn-limits`, `otto-usage` and `otto-web-tools`.
- Dependents: `otto-http-client`, `otto-http-server`, `otto-acp`, `otto-tui` and `otto-cli`. `otto-http-server`, `otto-acp` and `otto-tui` also use `fixtures` as a dev-dependency.
- Items that a frontend calls are `pub`. Widen an item from `pub(crate)` to `pub` when a frontend needs it, and put new frontend code into the frontend crates.
- A test-only item that a dependent crate's tests need is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`, not `#[cfg(test)]`.
- Errors are already-redacted text. A caller that must tell a cause apart compares against the constants in `lib.rs` and `otto_assembly::SESSION_OPERATION_UNAVAILABLE`.

## Features

`test-support` compiles `fixtures` and `controller_with_approvals`. It enables `otto-assembly/test-support`, which holds the other fixtures and the test accessors of the crates below. It is off in every shipped build.

## Useful entry points

- [`src/lib.rs`](src/lib.rs): `Controller`, its admission rule and the module list.
- [`src/turn_scheduler.rs`](src/turn_scheduler.rs): `TurnScheduler`, `TurnHost`, `Claim`. The rules are in the [turn scheduling contract](../../docs/development/contracts.md#turn-scheduling-contract), and the design decisions are in [`docs/specs/2026-12-13-turn-scheduler.md`](../../docs/specs/2026-12-13-turn-scheduler.md).
- [`src/approval.rs`](src/approval.rs): the approval loop of a turn and `Controller::resolve_shared_approval`, the shared-record check that `otto serve` and ACP run before they ask a human.
- [`src/management.rs`](src/management.rs): management commands.
- [`src/otto_tool.rs`](src/otto_tool.rs): the session-scoped approval control tools.
- [`tests/definition_parity.rs`](tests/definition_parity.rs): compares the model-visible tool definitions with [`tests/testdata/tool_definitions.jsonl`](tests/testdata/tool_definitions.jsonl).
- [`tests/faults_boundary.rs`](tests/faults_boundary.rs), [`tests/storage_boundary.rs`](tests/storage_boundary.rs), [`tests/mailbox_boundary.rs`](tests/mailbox_boundary.rs), [`tests/tool_argument_contract.rs`](tests/tool_argument_contract.rs): source guards that scan this crate, `otto-assembly` and the tool crates.

## Reading and changing a flow

For a turn, follow `Controller` in `lib.rs` to `approval.rs` and `prompt.rs`, then into `otto-assembly` (`builder::Runner`) and the agent loop. For a management command, start at `management.rs` and `management/management_dispatch.rs`. Update this guide in the same change when a path or responsibility described here changes.

## Verification

Run `cargo test -p otto-controller --lib <filter>` first, then `cargo test -p otto-controller --tests`. The source guards and `definition_parity` run with the integration tests. A change to `Controller` also needs the tests of `otto-http-server`, `otto-acp`, `otto-tui` and `otto-cli`. Linux does not validate macOS Seatbelt acceptance: see the development workflow.
