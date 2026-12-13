# The otto-mcp crate

The [repository rules](../../AGENTS.md) apply. This crate is the MCP client:
transports, OAuth, the per-server client and the `Tool` adapter. Changes to
the tools it presents follow
[capability descriptions](../../docs/development/contracts.md#capability-descriptions).

- Scope: JSON-RPC codec, stdio and HTTP transports, OAuth 2.1 and token
  storage, era negotiation, `Servers` and the `McpTool` adapter. Building
  transports from configuration and connecting them stay in `otto-application`.
- Dependencies: `otto-core`, `otto-tool`, `otto-approval`, `otto-provider`,
  `otto-process`, `otto-http-transport`, `otto-redact` and external
  crates. Never depend on `otto-application` or a frontend crate. `otto-tool` must
  not depend on this crate: the registry knows the tool name prefix as
  `otto_tool::registry::MCP_NAME_PREFIX`. `wire_status::McpServer` is the
  serialized row of `GET /v1/sessions/{id}/mcp`: keep its field names stable.
- Callers import `otto_mcp::<item>`. Neither this crate nor its callers
  re-export it.
- Server data is untrusted. Cap and redact tool names, descriptions, schemas
  and results in `tool.rs`, and keep tokens out of errors and logs.
- A stdio server runs in its own process group, registered with
  `otto_process`, and is closed once. Keep that property when changing
  `stdio.rs`.
- A test-only item that a dependent crate's tests need is `pub` and gated
  `#[cfg(any(test, feature = "test-support"))]`.
- Unit tests sit next to the code. `otto-application/tests/mcp_stdio.rs` is the
  stdio integration test. Run them with `cargo test -p otto-mcp` and
  `cargo test -p otto-application --test mcp_stdio`.
