# Open Memory service contract

Status: implemented. This note keeps the rationale of the Rust memory-service port (`otto_core::memory`), which the plugin memory source adapts. It is not a user-facing feature or a model-callable capability. Plugin configuration and the command protocol are in the [memory manual](../manual/memory-and-extensions.md), and the protocol decisions are in the [plugin protocol note](2026-10-20-memory-provider-plugin.md). Operations and fields that no production caller used were removed on 2026-12-13, see the [removal record](2026-12-12-remove-builtin-memory-store.md#follow-up-removals-2026-12-13).

## Objective and decisions

Otto expresses memory needs to a service. The service owns how it forms,
retrieves, evolves and stores memory. Replacing that implementation must not
require changing the agent, model tools or frontend use cases.

Decisions confirmed by the user on 2026-10-07:

- Design a service contract with explicit operation capabilities and declared
  guarantees; do not infer unsupported behavior from a service implementation.
- An adapter may wrap an independent external service. Do not require that
  service to implement Otto's repository schema or algorithms.
- Deliver behavior contracts and Rust interfaces first; adapters call native
  remote APIs without requiring a new standard HTTP protocol.
- Service learning is authorized by an explicit host-owned grant (delegated
  learning). There is no mode in which Otto reviews each change before the
  service applies it.

No vector database, graph representation, extractor, ranker or tokenization
algorithm is required.

## Capability surface

`MemoryService` has two required operations, `describe` and `recall`. Other
operations have default `Unsupported` results and are usable only when their
capability is declared. Capability absence is distinct from an unavailable
service and from an unverified deployment guarantee.

| Operation | Input intent | Result | Required |
| --- | --- | --- | --- |
| `describe` | Read the bound service's contract | Identity, contract version, capabilities and guarantees | Yes |
| `recall` | Obtain context for the current task | Consumable items, references, provenance and coverage | Yes |
| `observe` | Submit interaction or task evidence | Receipt; memory formation is not guaranteed | No |
| `remember` | Express information to create or correct | Receipt | No |
| `forget` | Forget identified items, sources or an authorized scope | Receipt and actual coverage | No |
| `inspect` | Get an item, list items or read service state | A bounded management projection | No |
| `lifecycle` | Read the current state of records recalled earlier | Per record: state, revision and, for a superseded record, the replacement id. Read-only, declares no effects | No |

These are service operations, not necessarily model-callable tools. Capability
declarations alone never create a user-facing or model-callable capability.

`observe`, `remember` and `lifecycle` have different meanings:

- `observe` submits evidence, including messages, tool outcomes or completed
  task events, for delegated learning. The host checks the learning grant
  before every `observe` request, and the request has no archive-only mode.
- `remember` submits an explicit content or correction intent. It is not a
  promise that only one existing item changes: an implementation may reconcile
  related items if that effect is authorized and declared.
- `lifecycle` reports whether records returned by an earlier `recall` are still
  valid. It changes nothing. Otto calls it once per model step with 1 to 256
  distinct ids to render retraction notices. An id the service does not name,
  or a service that does not declare the operation, counts as `unknown` and
  produces no notice.

History, change feeds, import/export and shared attachment management are
possible extensions, not version-one requirements. New common operations need
a real consumer and a versioned addition to the contract. Provider-specific
features stay in their adapter; there is no unrestricted model-visible
`invoke(anything)` escape hatch.

## Boundary values and Rust ownership

The neutral port, `MemoryService` and its request and result types, lives in
`otto-core` (`crates/core/src/memory`). The host client `otto_memory::client::Client`
(`crates/memory`) admits every call and is the facade used by tools and
frontends. The `MemoryRecall` trait in `otto-agent` (`crates/agent/src/memory.rs`)
is the agent's narrow read port. Otto contains no memory store of its own, so
every service is external to Otto's repositories.

The public Rust surface consists of `MemoryService`, `ServiceDescription`,
`MemoryContext`, the operation-specific requests/results and typed errors.
Operation methods are asynchronous and use the existing `OperationControl`;
the port follows the core's existing native/WASM async convention. Factories
and the startup composition build the selected plugin source for every native
entry point and resumed session.

The plugin memory source (`crates/assembly/src/wiring/plugin_memory.rs`) adapts
the version-one command protocol to the same port. The client is always built with a
`LearningGrant` that the host creates, so a service description or its returned
fields cannot create authority. The grant of a plugin source covers the user
and workspace scopes, the input classes `message`, `tool_result` and
`explicit_memory`, and background evolution. Memory disablement, a closed
content boundary and the `require_encryption` requirement apply to the plugin
source. Tests inject a fake service through
`otto_assembly::fixtures::memory_injection`, which exists only under
`cfg(test)` or the `test-support` feature.

| Value | Contract |
| --- | --- |
| Service identity | Stable logical instance identity and contract version; no credentials or transport addresses |
| Capability | Supported operation and effects; target forms, preconditions, retry and completion guarantees |
| Memory context | Host-established principal, authorized scopes, workspace/session/task identity and caller origin |
| Observation | Stable event ID, content, source reference, role/origin, occurrence time and host trust classification |
| Memory reference | Service-owned opaque ID, bound to the service instance and scope; revision is optional and opaque |
| Recall item | Consumable content plus optional item/source references, effective time and service metadata |
| Receipt | Admission, completion, visibility, per-item results and coverage |

Fields are bounded owned values. Shared content is text or a typed resource
reference; an adapter may project a file, graph fact or other representation
into that form. A resource reference is not permission to fetch or execute it.
Otto does not serialize service addresses or credentials into references.

Requests are constructed from admitted Otto callers, not model-supplied
identity or authorization fields. Scope translation to a provider's user,
project, group or namespace is an adapter responsibility. Provider namespace
filters alone do not establish authorization.

Optional scores and confidence values retain provider-specific meaning; they
are not made comparable across services and never imply factual correctness
or human approval. Missing revision, source or time information is represented
as missing, not synthesized into a stronger guarantee.

Otto validates returned scope and content bounds, admits context within the
actual prompt budget, and retains authority over user-approved instructions.
External memory is reference material by default. Authorizing an input for
learning does not approve every derived item as a standing instruction.

## Authorization and effects

The service description declares whether each operation changes semantic
memory or authorizes continuing background evolution.
Otto checks these effects before submitting a request.

### Delegated learning

An explicit user-owned grant authorizes the service to learn from admitted
inputs within named scopes. The grant specifies input classes and whether it
includes ongoing consolidation, merging or synthesis. Service learning is
governed by this grant rather than pretending each final item was reviewed.

Removing the `[memory] backend` selection stops future Otto admissions under
the grant. It does not prove a remote service stopped already accepted or
ongoing processing.

Human approval remains an Otto authority decision. A service-returned field
cannot grant rights, approve a candidate or authorize execution of recalled
procedures. Plugin memory commands run under the sandbox and package trust rules described in the manual.

## Completion, retry and lifecycle

Admission, completion and retrieval visibility are separate facts:

- Admission: acknowledged, rejected or unknown.
- Completion: pending, running, complete, partial, failed or unknown.
- Visibility: ready, pending, unknown or not applicable.
- Per-item effects: applied, no change, skipped, failed or unknown, with safe
  reason categories and references where available.

An acknowledged request can have unknown completion. Otto has no operation to
query the status of an accepted request later.
A batch job's success does not erase skipped or failed item outcomes. A service
may complete an operation before its output is searchable; it must not claim
retrieval visibility merely because submission succeeded.

Idempotency and conditional updates are individually declared guarantees. Caller-generated request/event IDs provide correlation; they do
not turn a non-idempotent provider operation into an idempotent one. A timeout
or cancellation after submission may leave an unknown outcome. Do not replay
an effectful request until its outcome or safe retry guarantee is established.

Errors distinguish invalid input, unauthorized scope, unsupported capability,
precondition conflict, rejected request, unavailability, rate limit and unknown
outcome. Public errors and receipts contain safe categories, not raw remote
payloads or secret-bearing transport errors.

Per-turn recall remains best effort: warn and continue without memory when it
fails. Effectful commands report their actual receipt/error; they never report
a pending or unknown write as completed. Closing a session releases its local
binding, not its memories. Service shutdown releases owned resources and
preserves references to accepted work whose completion is still pending or
unknown; it does not promise to cancel remote background processing.

Service idempotency claims do not silently enable retries. Closing the client
closes the service once and reports the service's actual shutdown result. The
client is the only holder of its service.

## Forgetting

`forget` names a target form (item, source or scope) and required coverage.
Coverage distinguishes retrieval suppression, semantic invalidation, active
data deletion and removal of identified derived content. Expiration, hiding,
detaching and supersession are not interchangeable with deletion.

The adapter reports actual coverage and remaining limitations. A service
unable to meet the requested guarantee returns an unsupported/precondition
result before effects when this is known, or a partial result if some effects
already occurred. Deleting a source does not automatically mean shared
summaries, graph state, profiles, backups or model parameters were erased.
Otto must not infer stronger guarantees from a successful HTTP response.
