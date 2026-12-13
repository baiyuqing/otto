# Remove the built-in memory store

Status: implemented. Decided by the owner on 2026-12-12, with follow-up removals decided on 2026-12-13. This note records the incompatible changes the owner approved. Current behavior is in the [memory manual](../manual/memory-and-extensions.md).

## Decision

Otto's built-in memory recording and recall are removed because their quality was insufficient. Memory is provided only by plugin memory sources (`[memory] backend = "plugin:<package>"`). With no backend configured there is no memory.

Retraction notices and compaction summary invalidation stay. They need to know whether a record the model saw earlier is still valid, which the built-in store used to answer from its own files. Plugin sources answer it through an optional read-only `lifecycle` operation of the memory command protocol (version 1, no version change). See the [plugin protocol note](2026-10-20-memory-provider-plugin.md) and the manual's [record lifecycle](../manual/memory-and-extensions.md#record-lifecycle).

## Intentional incompatible change

The owner decided that this change is incompatible and provides no compatibility layer:

- Old memory data is not migrated. Otto no longer reads the file store under `~/.otto/memory/` or the advice audit database, and does not delete them.
- Old `[memory]` keys are unknown fields and fail configuration parsing. A `backend` other than empty or `plugin:<package>` is a configuration error. The accepted keys are listed in the manual.
- Compatibility of session history that holds data written only by the removed features (for example approval records of memory candidates and receipts of removed `/memory` subcommands) was not preserved and not tested. This is an owner-approved exception to the session-compatibility rule in [AGENTS.md](../../AGENTS.md). Session history written by other features stays append-only and compatible.
- The removed commands (`otto memory`, `/memory` and its subcommands), HTTP routes `/v1/sessions/{id}/memory/*`, ACP methods `_otto/memory/pending` and `_otto/memory/review`, the `memoryReview` capability and the chat connector `/memory` commands fail as unknown. They have no replacement in Otto itself. `/remember` and the `memory_search`, `remember` and `forget` tools stay and forward to the plugin.

## Consequences

- A user who relied on the built-in store must install a memory plugin and configure `backend`. Otto does not import the old records.
- A plugin that does not declare `lifecycle` produces no retraction notices and no summary marks, with no warning.
- Plugin records that the service forgets can be reported as `forgotten`, which the built-in design could not do for plugin sources.

## Follow-up removals (2026-12-13)

The owner decided on 2026-12-13 to remove the parts of the memory contract that no production caller used after the built-in store was gone. This change has no compatibility layer either, and the plugin protocol version stays 1.

- Protocol operations `prepare`, `apply`, `operation_status` and `feedback`, and the input class `feedback` of a learning grant. A description that declares one fails validation.
- The capability fields `supports_reviewed_changes` and `tracks_completion`, the receipt field `operation_ref`, and the reviewed-changes authorization mode. The client always carries a `LearningGrant`.
- The embedding API for injecting a memory service (`MemoryExtension` and its parameters). Tests inject a service through `otto_assembly::fixtures::memory_injection`, which exists only under `cfg(test)` or the `test-support` feature.
- The organization scope: `organization_id` of `MemoryContext` and `MemoryRef`, `/remember --scope organization` (now a usage error) and the value `organization` in tool schemas and the system prompt.
- The archive-only observe mode: `ObserveMode`, the `mode` field of `observe` requests and the effect `store_evidence`. `observe` always requires the learning grant.
- The optional provider shutdown of the client (`Client::with_provider_shutdown`).

Kept, with the reason: `Capability.idempotent` and `Capability.conditional_updates` are declared guarantees that the contract keeps, although no Otto code reads them yet. `Receipt`, `Completion`, `Visibility`, `Admission` and `ItemState` stay because receipts of `observe`, `remember` and `forget` still carry them.
