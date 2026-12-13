# The otto-http-client crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the HTTP client of `otto serve` over its Unix socket
  (`otto_http_client::Client`, `Error`, `TurnStream`, `StatusStream`). One module
  per route family. The contract is in the `src/lib.rs` module comment.
- Dependencies: `otto-application`, `otto-core`, `otto-transcript`, `otto-agent` and `otto-serve-protocol` only. The wire types it shares with the server come from `otto-serve-protocol`. This crate never imports
  `otto-http-server`, `otto-acp` or `otto-cli`. `otto-cli`
  (TUI `--attach`) and `otto-acp` (`--attach` relay) import it.
- A new `otto serve` route that a frontend calls gets its client call here;
  the route itself belongs to [otto-http-server](../http-server/AGENTS.md).
- Unit tests sit in `src/tests.rs` and `src/tests/` and call an in-process
  router. Run them with `cargo test -p otto-http-client`. Scaffolding comes from
  `otto_application::fixtures` through the `test-support` dev-dependency.
