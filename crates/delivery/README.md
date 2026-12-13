# `otto-delivery`

`otto-delivery` holds cross-workspace delivery (a bounded handoff of work into a new worktree of another repository) and scheduled delivery (text or prompt items and timers that are delivered to the origin that created them).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the delivery primitives. `Target`, `WorktreePlan`, `branch`, `delivery_id`, `plan`, `handoff` and `render_handoff_prompt` validate the immutable facts of a delivery, `WorktreeExecutor` creates the worktree, and `Service`, `Preflight`, `SandboxPreflight`, `AdmissionPolicy` and `SandboxTargetInspector` admit a request.
- [`src/receipt.rs`](src/receipt.rs): `Receipt`, `ReceiptStore` and the receipt state machine, with the owner process identity that detects a dead owner.
- [`src/tool.rs`](src/tool.rs): the `start_delivery_task` tool (`TOOL_NAME`, `StartDeliveryTask`).
- [`src/schedule/`](src/schedule/mod.rs): scheduled deliveries. `time.rs` has the time rules, `store.rs` and `sqlite.rs` the cross-process store (`Store`, the only file group that holds SQL), `tools.rs` the three model tools (`schedule`, `schedule_list`, `schedule_cancel`), `remind.rs` the timer tools and `Reminders`, and `worker.rs` the `Worker` that runs prompts through a `PromptRunner` and delivers results through a `Sink`.

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait), `otto-approval`, `otto-sandbox`, `otto-session`, `otto-workspace`, `otto-storage`, `otto-core`, `otto-transcript`, `otto-fs`, `otto-log`, `otto-process` and external crates. It never imports `otto-application` or a frontend crate.
- Dependents: `otto-application` (builds the tool set, the `Worker` host and the session sidecar mailbox), `otto-http-server`, `otto-http-client`, `otto-acp`, `otto-cli`.
- The composition that arms `Reminders` for a session, runs scheduled prompts through the agent and wires the tools into a runner is in `otto-application` (`runtime::builder`, `runtime::session_resources`, `app::scheduled`). This crate has no reference to it: the worker takes a `PromptRunner` and a `Sink` from the caller.
- SQL is confined to `schedule/sqlite.rs` and `schedule/sqlite/`. `otto-application/tests/storage_boundary.rs` checks this.
- A test-only item that a dependent crate needs is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`. `otto-application`'s `test-support` feature enables the crate's `test-support` feature.

## Verification

Run `cargo test -p otto-delivery`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
