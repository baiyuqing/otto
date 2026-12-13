# `otto-provider`

`otto-provider` connects Otto to model providers: it encodes requests and decodes streams for Claude Messages, OpenAI-compatible chat completions and OpenAI Responses, sends them over HTTPS with the retry policy, lists provider model catalogs, and stores the ChatGPT credential obtained by `otto login`. It implements the `Provider` port of `otto-core`.

## Scope and entry points

- [`src/codec.rs`](src/codec.rs) and `src/codec/`: I/O-free wire codecs. `codec::claude`, `codec::openaicompat` and `codec::openairesponses` each hold `protocol` (request encoding) and `stream` (response decoding). `codec::claude` also holds the cache usage reader, the output budget and the overflow classifier.
- [`src/claude.rs`](src/claude.rs), [`src/openaicompat.rs`](src/openaicompat.rs), [`src/chatgpt.rs`](src/chatgpt.rs): the `Client` of each provider (authenticated HTTP request, stream read, retry, redaction, `Provider` implementation). `attempt.rs` in each directory is one request attempt.
- [`src/catalog.rs`](src/catalog.rs) and [`src/catalog_cache.rs`](src/catalog_cache.rs): bounded model catalog requests and the ChatGPT catalog cache.
- [`src/retry.rs`](src/retry.rs): retry delay arithmetic. [`src/endpoint_dns.rs`](src/endpoint_dns.rs): the connect-time endpoint address policy.
- [`src/auth/`](src/auth/mod.rs): ChatGPT credential file (`~/.otto/auth/chatgpt.json`, 0600, locked), token refresh (`service.rs`, `token.rs`), OAuth PKCE login (`login.rs`, `oauth.rs`) and JWT claims.
- The `Provider` trait, `Request`, `Response`, `StreamEvent` and `RequestSizer` stay in [`otto-core`](../core/README.md).

## Boundaries

- Dependencies: `otto-core`, `otto-config` (`TrustedEndpoint`, endpoint rules), `otto-http-transport` (TLS provider, SSE parser), `otto-model-catalog` (the Claude output budget), `otto-random`, `otto-redact` (the exact-value `Redactor` of the ChatGPT client and credential capture) and external crates (`reqwest`, `tokio`, `nix`, `serde_json`, `sha2`, `base64`, `regex`, `chrono`, `hex`). Dependents: `otto-application`, `otto-http-server`, `otto-cli`. `otto-agent` uses it in a test only (dev-dependency).
- It does not know sessions, tools, approval or usage accounting. A test that needs the usage store sits in `otto-application` (`tests/claude_cache_usage.rs`).
- The OAuth flow takes random bytes and hex strings from `otto-random` (`random_bytes`, `random_hex`).
- Credentials are never logged or placed in error text. Keep that property when adding an error path.
- The `test-support` feature exposes `Client` test constructors (`with_model_idle_timeout`, `with_test_read_timeout`) to dependent crates' tests. It is off in shipped builds.

## Trace a change

For a request-shape change, start at the `codec` module of the provider and its `protocol.rs`. For a retry or timeout change, start at the `Client` and `retry.rs`. For a login or refresh problem, start at `auth/service.rs`. Tests use loopback origin servers from `otto-faults`, so they are offline.

## Verification

Run `cargo test -p otto-provider`. The cache usage test and the provider fault tests run in `otto-application` (`cargo test -p otto-application --test claude_cache_usage --test fault_provider`). Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
