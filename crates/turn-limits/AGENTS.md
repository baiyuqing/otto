# The otto-turn-limits crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the policies that decide when a turn must stop: the token,
  provider-step and active-time budget (`budget`) and the no-progress guard
  (`progress`). No I/O. The caller supplies the clock (`SharedClock`).
- Dependencies: `otto-core` and external crates. Never import `otto-agent`,
  `otto-application` or a crate above them. `otto-core` never imports this
  crate: the outcomes (`Exceeded`, `BudgetKind`, `Stall`, `StallKind`) and the
  pause handle (`HolderHandle`, `UserPause`, `HolderControl`) are core
  contracts in `otto_core::budget` and `otto_core::progress`. Add an item here
  only if no core contract names it.
- `Exceeded` text and `Stall` text are shown verbatim by frontends and name
  the configuration key to change. A change updates the tests that assert the
  text and the canonical docs in the same change.
- Callers import `otto_turn_limits::...`. Neither this crate nor its callers
  re-export it.
- Unit tests sit next to the code. Run them with
  `cargo test -p otto-turn-limits`.
