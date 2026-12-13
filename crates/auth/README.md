# `otto-auth`

`otto-auth` implements the ChatGPT sign-in flow and the storage of its credentials. It owns the credential file written by `otto login`, the OAuth PKCE login, the token refresh and the JWT claim reader.

## Scope and entry points

| Item | Contents |
| --- | --- |
| [`src/lib.rs`](src/lib.rs) | `Credentials`, `AuthError`, the credential file (`~/.otto/auth/chatgpt.json`, mode 0600), `lock_credentials`, `write_secret_file`, `path_for_home`, `load`, `capture_auth_credentials` |
| [`src/service.rs`](src/service.rs) | `Service`: `login`, `logout` and `status` over one credential file |
| [`src/token.rs`](src/token.rs) | `TokenSource`: returns valid credentials and refreshes an expired access token under the file lock |
| [`src/login.rs`](src/login.rs) | The browser PKCE login: loopback callback listener, state check, code exchange (`login`, `serve_callback`, `Opener`, `LoginError`) |
| [`src/oauth.rs`](src/oauth.rs) | OAuth constants, PKCE helpers, `Endpoint`, token exchange and refresh requests, `LOOPBACK_PORTS` |
| [`src/claims.rs`](src/claims.rs) | Reads the account id from the ID token payload |

## Boundaries

- Dependencies: `otto-http-transport` (TLS client builder), `otto-random` (OAuth state, verifier and file names), `otto-redact` (secret detection in the credential writer) and external crates (`reqwest`, `tokio`, `nix`, `chrono`, `serde`, `serde_json`, `sha2`, `base64`, `thiserror`). It does not depend on `otto-provider`.
- Dependents: `otto-provider` (`TokenSource`, `AuthError` and `write_secret_file` in the ChatGPT client and its catalog cache), `otto-assembly`, `otto-tui` (the login flows), `otto-cli`, `otto-mcp` (PKCE helpers, the loopback listener and the credential writer for MCP OAuth). `otto-model-tools` and `otto-subagent` use it in tests only (dev-dependencies).
- The credential file bytes (field order, two-space indent, RFC 3339 nanosecond expiry), the file mode, the lock file next to it, the loopback ports and the error texts are compatibility contracts with existing files and user-visible output. Keep them stable unless the change is intended and documented.
- Every error is a fieldless `AuthError` or `LoginError` variant. Credentials, paths and upstream messages never reach an error text or a log.
- The `test-support` feature exposes `Service::with_flow`, `TokenSource::with_endpoint` and `expiry` to dependent crates' tests. It is off in shipped builds.

## Trace a change

For a login problem, start at `service.rs` and `login.rs`. For a refresh problem, start at `token.rs` and `oauth.rs`. For a credential file problem, start at `lib.rs` (`load`, `save`, `write_secret_file`). Tests use loopback servers from `otto-faults`, so they are offline and use fictitious tokens.

## Verification

Run `cargo test -p otto-auth`. A change to the credential reader or writer also needs `cargo test -p otto-provider -p otto-mcp` and the login tests of `otto-tui` (`cargo test -p otto-tui --lib login`). Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
