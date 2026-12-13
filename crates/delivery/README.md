# `otto-delivery`

`otto-delivery` holds cross-workspace delivery: a bounded handoff of work into a new worktree of another repository.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the delivery primitives. `Target`, `WorktreePlan`, `branch`, `delivery_id`, `plan`, `handoff` and `render_handoff_prompt` validate the immutable facts of a delivery, `WorktreeExecutor` creates the worktree, and `Service`, `Preflight`, `SandboxPreflight`, `AdmissionPolicy` and `SandboxTargetInspector` admit a request.
- [`src/receipt.rs`](src/receipt.rs): `Receipt`, `ReceiptStore` and the receipt state machine, with the owner process identity that detects a dead owner.
- [`src/tool.rs`](src/tool.rs): the `start_delivery_task` tool (`StartDeliveryTask`; the name constant `TOOL_NAME` is in `lib.rs`).

## Boundaries

- Dependencies: `otto-tool` (the `Tool` trait), `otto-sandbox`, `otto-workspace`, `otto-storage`, `otto-core`, `otto-process` and external crates. It never imports `otto-assembly` or a frontend crate.
- Dependents: `otto-assembly`, `otto-controller` (builds the tool set), `otto-cli` (the `otto serve` delivery manager and broker).
- A test-only item that a dependent crate needs (`ReceiptStore::set_owner_for_test`) is `pub` and gated `#[cfg(any(test, feature = "test-support"))]`. `otto-assembly`'s `test-support` feature enables the crate's `test-support` feature.

## Verification

Run `cargo test -p otto-delivery`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
