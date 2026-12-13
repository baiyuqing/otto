# `otto-mcp`

`otto-mcp` is the Model Context Protocol (MCP) client: it connects to external MCP servers, lists their tools, calls them, and presents each server tool to the model as an `otto_tool::Tool`.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): the `Transport`, `ToolServer` and `BearerSource` traits, the wire types (`Era`, `ToolInfo`, `CallOutcome`, `ContentBlock`, `CallError`), `Servers` (the per-session registry of connected servers and their status) and `set_client_version`.
- [`src/client.rs`](src/client.rs): `Client`, which negotiates the protocol era (`server/discover`, then the legacy `initialize` handshake), pages through `tools/list` and serves `tools/call` with a call timeout and a cancellation grace.
- [`src/jsonrpc.rs`](src/jsonrpc.rs): the JSON-RPC codec and the protocol versions.
- [`src/stdio.rs`](src/stdio.rs) and [`src/http.rs`](src/http.rs): the two transports. The stdio transport runs the server as a child process group registered with `otto_process`. The HTTP transport uses `otto_http_transport` for TLS and the SSE parser.
- [`src/oauth.rs`](src/oauth.rs) and `src/oauth/`: the OAuth 2.1 flow and the token store for HTTP servers.
- [`src/wire_status.rs`](src/wire_status.rs): `McpServer`, the `GET /v1/sessions/{id}/mcp` row, and its conversion from and to the server status. `otto-http-server` serializes it and `otto-http-client` deserializes it, so both import `otto_mcp::wire_status::McpServer`.
- [`src/tool.rs`](src/tool.rs): `McpTool` and the router tools. Names are prefixed with `registry::MCP_NAME_PREFIX` of `otto-tool`, and results are capped and redacted.
- `watch_project_trust` in `src/lib.rs` closes the servers when project executable trust is revoked.

## Boundaries

- Server tool names, descriptions, schemas and results are untrusted data. The adapter in `tool.rs` caps and redacts them.
- Building transports from configuration, the cross-server collision warning and the connect sequence are in `otto-assembly` (`otto_assembly::wiring`).
- Dependencies: `otto-core`, `otto-tool`, `otto-approval`, `otto-auth` (OAuth helpers), `otto-process`, `otto-http-transport`, `otto-redact` and external crates (`reqwest`, `serde_json`, `nix`, `tokio`). It never imports `otto-assembly`.
- Dependents: `otto-assembly`, `otto-controller`, `otto-plugin`, `otto-http-client`, `otto-http-server`, `otto-tui`, `otto-cli`.
- `set_client_version` sets the `clientInfo.version` sent to servers. `otto-assembly` calls it with its build version before it connects a server.
- The `test-support` feature exposes `test_support::connected_client` to dependent crates' tests. It is off in shipped builds.

## Verification

Run `cargo test -p otto-mcp`. The stdio transport integration test is `cargo test -p otto-assembly --test mcp_stdio`, because it uses the fault doubles of `otto-assembly`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
