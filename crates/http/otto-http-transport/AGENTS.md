# The otto-http-transport crate

The [repository rules](../../../AGENTS.md) apply. Use the
[ownership map](../../../docs/code-organization.md#repository-map) and
[package contracts](../../../docs/development/architecture.md#package-boundaries).

- Scope: Otto's outbound HTTP infrastructure, meaning calls to model providers,
  the ChatGPT login and MCP over HTTP. It holds `tls_provider` (the process-wide
  rustls crypto provider and the `reqwest` client constructors) and `sse` (the
  Server-Sent Events parser). It is not part of `otto serve`: routes and wire
  format belong to `otto-http-server`, and the client of `otto serve` to
  `otto-http-client`.
- Dependencies: `reqwest` and `tokio-rustls`, no workspace crate. Never add a
  provider, MCP, session or `otto serve` concept here.
- Every `reqwest` client in the workspace is created through
  `tls_provider::http_client` or `http_client_builder`, never
  `reqwest::Client::new` or `Client::builder`.
- Callers import `otto_http_transport::<module>::<item>`. Neither this crate nor
  its callers re-export them.
- Unit tests sit next to the code. Run them with `cargo test -p otto-http-transport`.
