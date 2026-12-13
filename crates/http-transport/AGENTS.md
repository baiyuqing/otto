# The otto-http-transport crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: Otto's HTTP infrastructure. It holds `tls_provider` (the process-wide
  rustls crypto provider and the `reqwest` client constructors) and `sse`:
  `sse::parser` (the WHATWG Server-Sent Events parser for provider and MCP
  streams) and `sse::frame` (the framing of the `otto serve` event stream).
  Routes and the event schema belong to `otto-http-server` and `otto-events`.
- Dependencies: `reqwest`, `tokio-rustls` and `serde`, no workspace crate.
  Never add a provider, MCP, session or event concept here. A frame carries
  `data` as an opaque string. Keep the bytes of `format_frame` stable.
- Every `reqwest` client in the workspace is created through
  `tls_provider::http_client` or `http_client_builder`, never
  `reqwest::Client::new` or `Client::builder`.
- Callers import `otto_http_transport::<module>::<item>`. Neither this crate nor
  its callers re-export them.
- Unit tests sit next to the code. Run them with `cargo test -p otto-http-transport`.
