# Remove the built-in memory store

Status: implemented. Decided by the owner on 2026-12-12. Implementation
commits: 7e422eb2 (plugin `lifecycle` operation), a858299a (lifecycle requests
in chunks of the id limit), 4adf7a3d (removal), plus a follow-up removing the
unreachable `source == "memory"` approval branches.

## Decision

Otto's built-in memory recording and recall are removed because their quality
was insufficient. Memory is provided only by plugin memory sources
(`[memory] backend = "plugin:<package>"`). With no backend configured there is
no memory. The host-injected memory service was removed on 2026-12-13, see the
[follow-up removals](#follow-up-removals-2026-12-13).

Retraction notices and compaction summary invalidation stay. They need to know
whether a record the model saw earlier is still valid, which the built-in store
used to answer from its own files. Plugin sources now answer it through an
optional read-only `lifecycle` operation of the memory command protocol
(version 1, no version change). See the
[plugin protocol note](2026-10-20-memory-provider-plugin.md) and the
[manual](../manual/memory-and-extensions.md#record-lifecycle).

## Intentional incompatible change

The owner decided that this change is incompatible and provides no
compatibility layer:

- Old memory data is not migrated. Otto no longer reads the file store under
  `~/.otto/memory/` or the advice audit database, and does not delete them.
- Old `[memory]` keys are unknown fields and fail configuration parsing. The
  accepted keys are `enabled`, `backend`, `required`, `require_encryption`,
  `recall_tokens`, `max_results` and `workspace_ids`. A `backend` other than
  empty or `plugin:<package>` is a configuration error.
- Compatibility of session history that holds data written only by the removed
  features (for example approval records of memory candidates and receipts of
  removed `/memory` subcommands) was not preserved and not tested. This is an
  owner-approved exception to the session-compatibility rule in
  [AGENTS.md](../../AGENTS.md). Session history written by other features stays
  append-only and compatible.
- The removed commands, routes, ACP methods and eval targets listed below fail
  as unknown. They have no replacement in Otto itself.

## Removed

| Area | Removed |
| --- | --- |
| Store and recall | The file store, `[memory.turso]` and the other backends (`files`, `turso`, `sqlite`, `remote`), evidence bindings and applicability, standing preferences, project memory (`MEMORY.md`, `<project_memory>` block), `auto_learn_project`, workspace recall evidence. Module `crates/otto-runtime/src/memory/{files,adapter,history,service,evidence,repository,validate,codec,json}` and `crates/otto-core/src/agent/workspace_recall.rs`. |
| Review | Memory proposals, candidates, the review queue and approval of memory candidates, memory advice and its audit database, the typed `decision` module. Modules `crates/otto-runtime/src/memory/{proposals,proposed,approval,advice}`, `crates/otto-runtime/src/decision`, `crates/otto-runtime/src/runtime/advice.rs`, and the `source == "memory"` special cases in `crates/otto-runtime/src/approval` and the TUI approval panel. |
| Tools | The built-in `tool/memory.rs` tools. `memory_search`, `remember` and `forget` now come only from `crates/otto-runtime/src/tool/memory_service.rs` and forward to the plugin. |
| Commands | `otto memory` (`crates/otto-app/src/memory_command`), `/memory` and its subcommands, the `/memory workspace` inspector, `recall-trial`. `/remember` stays. |
| Frontends | HTTP routes `/v1/sessions/{id}/memory/*` (`crates/otto-http-server/src/memory_routes.rs`), the ACP methods `_otto/memory/pending` and `_otto/memory/review` and the `memoryReview` capability (`crates/otto-acp/src/memory.rs`), TUI memory review and workspace-memory panels, chat connector `/memory` commands. |
| Evaluation | Layer 2 of `otto eval memory-retraction` (the `--layer` flag), the `project-conventions` eval target, and the proposal dataset under `testdata/memory-eval/`. |

## Kept

| Area | Kept |
| --- | --- |
| Service contract | `MemoryService` and its types in `crates/otto-core/src/memory`, the host client `crates/otto-runtime/src/memory/client`, content guard and scope rule (`guard.rs`, `scope.rs`). |
| Plugin source | The `memory` command protocol and `crates/otto-runtime/src/runtime/wiring/plugin_memory.rs`, with the new `lifecycle` operation (`Operation::Lifecycle`, `LifecycleRequest`, `LifecycleResult`). |
| Agent | Recall before each request, turn observation, `otto.memory_recall` session entries, compaction `memoryRecords`, `memoryCoverage` and `memoryRetracted`, retraction notices and summary marks in `crates/otto-core/src/agent/memory*.rs`. |
| Surfaces | `/remember` and its local command receipts, the `memory_search`, `remember` and `forget` tools, the live recall display, `/context`, memory timing metrics. |
| Evaluation | Layer 3 of `otto eval memory-retraction`, which runs on the evaluation-only binding in `crates/otto-eval/src/memory_eval_command/memory_binding.rs`. |

## Consequences

- A user who relied on the built-in store must install a memory plugin and
  configure `backend`. Otto does not import the old records.
- A plugin that does not declare `lifecycle` produces no retraction notices and
  no summary marks, with no warning.
- Plugin records that the service forgets can now be reported as `forgotten`,
  which the built-in design could not do for plugin sources.

## Follow-up removals (2026-12-13)

The owner decided on 2026-12-13 to remove the parts of the memory contract
that no production caller used after the built-in store was gone. This change
has no compatibility layer either. The plugin protocol version stays 1.

| Area | Removed |
| --- | --- |
| Protocol operations | `prepare`, `apply`, `operation_status` and `feedback`: the `Operation` variants, the types `Feedback`, `FeedbackRequest`, `MutatingRequest`, `PrepareRequest`, `ChangeAction`, `Change`, `PreparedChanges`, `ApplyRequest` and `OperationStatusRequest`, their validation, and their entries in the plugin forwarding of `crates/otto-runtime/src/plugin/hooks/memory_source.rs`. Otto never sent them. A description that declares one fails validation. |
| Capability and receipt fields | `Capability.supports_reviewed_changes`, `Capability.tracks_completion` and `Receipt.operation_ref`, and the host-side correlation map that checked `operation_ref` against request ids. The input class `feedback` of a learning grant is no longer accepted. |
| Reviewed-changes mode | `AuthorizationMode`, the reviewed branch of the client's authorization check, and `Client::new` without a grant. `Client::new(service, grant)` always carries a `LearningGrant`, and `Client::with_learning` is removed. The grant of a plugin source is unchanged. |
| Embedding API | `MemoryExtension` (`crates/otto-runtime/src/runtime/wiring.rs`), the `memory_extension` parameter of `otto_app::run::run_process` and of the startup composition (`ComposeOptions`), and `otto_app::run::run_with_extensions`. The injection that tests need moved to `otto_runtime::fixtures::memory_injection`, which exists only under `cfg(test)` or the `test-support` feature. |
| Evaluation | The specification `2026-11-06-memory-retraction-eval.md`. The `otto-eval` crate it described was removed earlier. |
| Organization scope | `MemoryContext.organization_id`, `MemoryRef.organization_id`, `ScopeNamespace::Organization`, the organization validation in `Scope::validate`, `Client::remember_organization_human`, `MemoryInjection::with_organization`, the organization scope of the memory context built in `memory_binding.rs`, `/remember --scope organization` (now a usage error), and the value `organization` in the tool schemas, tool descriptions and system prompt memory section. Only the removed `MemoryExtension` set an organization. |
| Archive-only observe | `ObserveMode` (both variants, so the `mode` field of `ObserveRequest` is gone), `Effect::StoreEvidence` and the archive-only branch of `Client::observe`. `observe` always requires the learning grant. |
| Provider shutdown flag | `Client::with_provider_shutdown` and the `provider_shutdown` field. `Client::close` always closes the service once. The plugin memory service does not override `MemoryService::close`, so for a plugin source the call is the trait default, which does nothing, and `Client::close` is not called outside tests. |
| Help text | The line `otto eval memory-retraction` in `otto --help`. |

Kept, with the reason:

- `Capability.idempotent` and `Capability.conditional_updates`: declared
  guarantees that the contract keeps, although no Otto code reads them yet.
- `Receipt`, `Completion`, `Visibility`, `Admission` and `ItemState`: receipts
  of `observe`, `remember` and `forget` still carry them.
