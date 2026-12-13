# `otto-http-transport`

`otto-http-transport` is Otto's outbound HTTP infrastructure: the process-wide rustls crypto provider, the `reqwest` client constructors that need it, and the Server-Sent Events parser for streamed responses. Outbound HTTP means the calls Otto makes to model providers, to the ChatGPT login endpoints and to MCP servers over HTTP. This crate is unrelated to `otto serve`: the `otto serve` routes and wire format are in [`otto-http-server`](../otto-http-server/README.md), and its client is [`otto-http-client`](../otto-http-client/README.md).

## Scope and entry points

- [`src/tls_provider.rs`](src/tls_provider.rs): `install` (installs `ring` as the process default provider and returns it), `http_client_builder` and `http_client`. `reqwest` is built with `rustls-no-provider` and panics in `ClientBuilder::build` when no provider is installed, so every `reqwest` client in the workspace is built through these functions.
- [`src/sse.rs`](src/sse.rs): `SseParser` and `SseEvent`, the WHATWG Server-Sent Events parser. `otto-application` uses it for MCP HTTP responses (`mcp/http.rs`) and `otto-http-client` uses it to read `otto serve` event streams.
- [`src/lib.rs`](src/lib.rs): the two `pub mod` declarations. Callers import `otto_http_transport::tls_provider::...` and `otto_http_transport::sse::...`.

## Boundaries

- Dependencies are `reqwest` and `tokio-rustls` only, no workspace crate. The crate holds no provider, MCP or `otto serve` concept.
- `otto-http-server` calls `tls_provider::install` to take the same crypto provider for its TLS listener (`src/tls.rs`). That is its only use of this crate. The listener, certificates and routes stay in `otto-http-server`.
- The `otto serve` frame format (`otto_serve_protocol::sse`) is a separate encoder and parser and does not live here.

## Trace a change

For a TLS failure or a client built without a provider, start at `tls_provider.rs` and then at the caller's `http_client_builder` call (`otto-provider`: `endpoint_dns.rs`, `auth/oauth.rs`; `otto-application`: `mcp/http.rs`, `tool/web/client.rs`). For a streaming parse fault, start at `sse.rs`, then the stream reader in the caller.

## Verification

Run `cargo test -p otto-http-transport`. Unit tests sit next to the code. Follow [local verification](../../../docs/development/workflow.md#local-verification) for the wider checks.
