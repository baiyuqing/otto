# Approval service

The [repository rules](../../AGENTS.md) apply. This crate holds the approval
service and its persistence. The request and decision types are
`otto_core::approval`.

- Scope: request creation and decisions, review coordination, rule and
  policy routing, static shell analysis, the SQLite repository and the
  persisted envelope format.
- Dependencies: `otto-core`, `otto-turn-limits`, `otto-config`, `otto-config-store`,
  `otto-process`, `otto-session`, `otto-storage` and external crates. Never
  depend on `otto-application` or a crate above it. The model-backed
  `ReviewProvider` lives in `otto-application`.
- Callers import `otto_approval::<item>`. Neither this crate nor its callers
  re-export it.
- A review never replaces an explicit human gate (`policy.rs`). Keep that rule
  and its tests when changing authority routing.
- SQL and the SQLite driver stay in `sqlite.rs` and `sqlite/`.
  `otto-application/tests/storage_boundary.rs` checks this.
- Persisted envelopes are additive. Do not remove or rename a field in
  `codec.rs`.
- Tests sit next to the code. Run them with `cargo test -p otto-approval`.
