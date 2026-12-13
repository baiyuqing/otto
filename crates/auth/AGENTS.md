# The otto-auth crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the ChatGPT sign-in flow (`login`, `oauth`, `claims`), token refresh
  (`token`), the login service (`service`) and the credential file (`lib.rs`).
  The same file writer and loopback listener serve MCP OAuth in `otto-mcp`.
- Dependencies: `otto-http-transport`, `otto-random` and `otto-redact`. Never
  depend on `otto-provider`, `otto-application` or a crate above them.
- Callers import `otto_auth::<module>::<item>`. Neither this crate nor its
  callers re-export it.
- Credentials are never logged or placed in error text. Errors are fieldless
  variants that drop the cause. Credentials are stored 0600 under a file lock.
- The credential file bytes, the file path, `LOOPBACK_PORTS` and the error
  texts are compatibility contracts. Do not change them as a side effect.
- Tests are offline: loopback servers from `otto-faults`, fictitious tokens, no
  live provider and no real credential. A test-only item that a dependent
  crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-auth`.
