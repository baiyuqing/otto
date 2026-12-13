# The otto-provider crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: provider wire codecs (`codec/`), provider HTTP clients (`claude`,
  `openaicompat`, `chatgpt`), model catalogs, retry arithmetic. The ChatGPT
  credential storage and login are in `otto-auth`. Supported providers are only
  `claude`, `openai-compatible` and `chatgpt`.
- Dependencies: `otto-auth`, `otto-core`, `otto-config`, `otto-http-transport`, `otto-model-catalog` and `otto-redact`. This crate
  never imports `otto-application`, a session crate or a frontend crate. The
  `Provider` trait and `RequestSizer` stay in `otto-core`.
- `codec/` is I/O-free: no network, no clock, no filesystem. HTTP, retry and
  authentication belong to the clients.
- Callers import `otto_provider::<module>::<item>`. Neither this crate nor its
  callers re-export them.
- API keys and tokens are never logged or placed in error text. ChatGPT
  credentials come from `otto login`; `otto-auth` stores them 0600 under a file lock.
- Tests are offline: loopback origins from `otto-faults`, no live provider and
  no real credential. `origin_tests.rs` is test-only (its name keeps it out of
  the production source scan of `otto-application/tests/faults_boundary.rs`).
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. Run them with `cargo test -p otto-provider`.
