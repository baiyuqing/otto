# `otto-random`

`otto-random` returns random bytes from the operating system's random source and lowercase hex identifiers built from them. It depends on `getrandom` and `hex` only (no workspace crate).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `random_bytes::<N>()` (`N` raw bytes), `random_hex::<N>()` (`N` bytes as `2 * N` lowercase hex characters) and `random_id()` (`random_hex::<16>()`, 32 characters). All three return `io::Result`. A `getrandom` failure becomes `io::Error::other("getrandom: ...")`.
- Callers: `otto-provider` (OAuth state, PKCE, credential file names), `otto-tool` (temporary file names), `otto-session` (lease and staging file names, journal ids), `otto-subagent` (report and scratch ids), `otto-config-store`, `otto-log`, `otto-application` and `otto-cli`.

## Boundaries

- No dependency on another Otto crate. The crate knows no identifier format of a caller: callers choose the byte count and the prefix or suffix around it.
- It does not seed or implement a generator. Key and nonce buffers in `otto-session` (`encrypted*.rs`) and the schedule id in `otto-acp` call `getrandom::fill` directly because they map the error to their own error type or discard it.

## Verification

Run `cargo test -p otto-random`. Follow [local verification](../../../docs/development/workflow.md#local-verification) for the wider checks.
