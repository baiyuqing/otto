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
`otto_core::memory` (`crates/core/src/memory/memory_types.rs`); `describe` returns `ServiceDescription`.
These types are therefore also a plugin wire contract: preserve their JSON
compatibility or change the protocol version. Fixed error kinds cross the
boundary, not arbitrary plugin error text. Receipt, scope and content checks
still apply. Timeout/cancellation after an effectful command starts is an
unknown outcome, not proof that nothing happened.

`lifecycle` is an optional, read-only operation added to version 1 without
changing the version number, so that retraction notices and compaction summary
marks can learn whether a recalled record is still valid (see the manual's
[record lifecycle](../manual/memory-and-extensions.md#record-lifecycle)). A
package that does not declare it is never called, and Otto treats every
recalled record as `unknown`, which produces no notices.

The operations of version 1, the capability limits and the fields that the
protocol no longer carries are listed in the manual's
[memory command protocol](../manual/memory-and-extensions.md#memory-command-protocol).
Operations and fields were removed in version 1 without a version change,
because Otto never sent them or no production caller used them (see the
[follow-up removals](2026-12-12-remove-builtin-memory-store.md#follow-up-removals-2026-12-13)).
A description that declares a removed operation or effect fails validation. A
plugin that still sends a removed field keeps working, because Otto ignores
unknown fields in result objects.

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
