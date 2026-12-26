# `otto-http-transport`

`otto-http-transport` is Otto's HTTP infrastructure: the process-wide rustls crypto provider, the `reqwest` client constructors that need it, and Server-Sent Events (SSE): the parser for streamed responses and the framing of the `otto serve` event stream. Outbound HTTP means the calls Otto makes to model providers, to the ChatGPT login endpoints and to MCP servers over HTTP. The `otto serve` routes are in [`otto-http-server`](../http-server/README.md), its client is [`otto-http-client`](../http-client/README.md), and the event JSON the frames carry is in [`otto-events`](../events/README.md).

## Scope and entry points

- [`src/destination.rs`](src/destination.rs): public unicast checks and administrator-enrolled HTTPS resolution for synthetic TUN answers. Web tools and the filtered proxy authorize requests independently before using this module.
- [`src/tls_provider.rs`](src/tls_provider.rs): `install` (installs `ring` as the process default provider and returns it), `http_client_builder` and `http_client`. `reqwest` is built with `rustls-no-provider` and panics in `ClientBuilder::build` when no provider is installed, so every `reqwest` client in the workspace is built through these functions.
- [`src/sse/parser.rs`](src/sse/parser.rs): `SseParser` and `SseEvent`, the WHATWG Server-Sent Events parser. `otto-mcp` uses it for MCP HTTP responses (`http.rs`) and `otto-http-client` uses it to read `otto serve` event streams.
- [`src/sse/frame.rs`](src/sse/frame.rs): `format_frame`, `parse_frames`, `Frame` and `ParsedFrames`, the `id:`/`event:`/`data:` frame of the `otto serve` event stream. `otto-http-server` writes frames with `format_frame`. The parser and the framing are separate submodules because they read different formats: the parser follows the WHATWG rules for any server, the framing is the exact form otto serve writes.
- [`src/sse.rs`](src/sse.rs) and [`src/lib.rs`](src/lib.rs): the `pub mod` declarations. Callers import `otto_http_transport::tls_provider::...`, `otto_http_transport::sse::parser::...` and `otto_http_transport::sse::frame::...`.

## Boundaries

- Dependencies are `reqwest`, `tokio-rustls`, `tokio`, `url`, `serde` and `serde_json`, no workspace crate. The crate holds no provider, MCP or event concept: the frame carries `data` as an opaque string.
- `otto-http-server` calls `tls_provider::install` to take the same crypto provider for its TLS listener (`src/tls.rs`). That is its only use of this crate. The listener, certificates and routes stay in `otto-http-server`.
- A frame change is a wire-format change for the HTTP client and every other reader of the `otto serve` event stream. Keep the bytes of `format_frame` stable unless the change is intended and documented.

## Trace a change

For a TLS failure or a client built without a provider, start at `tls_provider.rs` and then at the caller's `http_client_builder` call (`otto-provider`: `endpoint_dns.rs`; `otto-auth`: `oauth.rs`; `otto-mcp`: `http.rs`; `otto-web-tools`: `client.rs`). For a streaming parse fault, start at `sse/parser.rs`, then the stream reader in the caller.

## Verification

Run `cargo test -p otto-http-transport`. Unit tests sit next to the code. The two integration tests in `tests/` check that `http_client_builder` and `http_client` install the provider. The process default provider is set once per process and the tests of one test binary share a process, so each file holds exactly one test and starts with no provider installed. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
