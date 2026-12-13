# Plugin memory: protocol and compatibility decisions

Status: implemented. Approved 2026-10-20. This note retains the wire-compatibility
and authority rationale, not the old implementation plan. Current configuration,
commands, failure recovery and observation limits live in the
[plugin memory manual](../manual/memory-and-extensions.md#plugin-memory-source).
The Rust service contract is described in the
[Open Memory note](2026-10-07-open-memory-contract.md).

## One source, not an extra hook-based memory

Memory has one source, the plugin selected by `plugin:<package>`, since Otto
has no built-in memory store (see the
[decision record](2026-12-12-remove-builtin-memory-store.md)). `enabled = false`
disables the source, and an empty `backend` means no memory. Installing or
trusting a package alone never selects it. The package declares a memory
component; Otto must not infer that role from its name. External service wire
protocols, tenant membership and learning algorithms belong to the plugin, not
an Otto-defined backend.

General hooks and custom tools can still coexist with a memory plugin. They are
not implicitly routed through the selected memory source.

## Version-one command contract

Each operation runs the declared package command once under the existing
sandbox, digest-bound trust, package credential bindings and redaction rules.
Input is one JSON object with `version: 1`, an `operation`, and (except for
`describe`) a `request`. Output is `{"result": ...}` or
`{"error": {"kind": ...}}`.

`request` and `result` use the serde forms of
`otto_core::memory::memory_types`; `describe` returns `ServiceDescription`.
These types are therefore also a plugin wire contract: preserve their JSON
compatibility or change the protocol version. Fixed error kinds cross the
boundary, not arbitrary plugin error text. Receipt, scope and content checks
still apply. Timeout/cancellation after an effectful command starts is an
unknown outcome, not proof that nothing happened.

`lifecycle` is an optional operation added to version 1 without changing the
version number. It is read-only: its capability must declare no effects. Otto
calls it once per model step with 1 to 256 distinct record ids and receives, for
each, one of the states `active`, `needs_review`, `superseded`, `retracted`,
`expired`, `forgotten` or `unknown`, a revision and, for `superseded`, a
replacement id. It feeds retraction notices and compaction summary marks. A
package that does not declare it is never called, and Otto treats every
recalled record as `unknown`, which produces no notices. The request and result
types are in `otto_core::memory`.

The operations of version 1 are `describe`, `recall`, `observe`, `remember`,
`forget`, `inspect` and `lifecycle`. The operations `prepare`, `apply`,
`operation_status` and `feedback` were removed on 2026-12-13 without a version
change, because Otto never sent them. A description that declares one of them,
or a `capabilities` list with more than 6 entries, fails validation. The
capability fields `supports_reviewed_changes` and `tracks_completion` and the
receipt field `operation_ref` were removed with them. A plugin that still
sends these three fields keeps working, because Otto ignores unknown fields in
these objects.

Later on 2026-12-13 the owner removed the organization scope. Otto no longer
sends `organization_id` in `MemoryContext` or `MemoryRef`, and a plugin that
returns it in a memory reference has it ignored. The capability effect
`store_evidence` and the `mode` field of `observe` requests are removed too: a
description that declares `store_evidence` fails validation, and `observe`
requests are always for delegated learning and carry no `mode`. The
scope-filter value `organization` of `recall` is no longer accepted from the
model.

## Authority and downgrade boundary

Selecting the source in user/managed configuration grants delegated learning
for the supported user/workspace scopes and input classes. Package execution
trust remains separately required. The service owns resulting changes; Otto
must not fabricate a local review queue or silently fall back to another source. Missing
optional memory yields a warning and no memory; required memory fails runner
construction. The manual owns the exact supported consumer matrix.

The parsed registry uses strict component fields. A package installed with a
`memory` component is not readable by a binary predating that component.
Before such a downgrade, remove that package with the newer binary. No session
history migration is needed. Configuration without an explicit backend has no
memory.
