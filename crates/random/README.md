# `otto-random`

`otto-random` returns random bytes from the operating system's random source and lowercase hex identifiers built from them. It depends on `getrandom` and `hex` only (no workspace crate).

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `random_bytes::<N>()` (`N` raw bytes), `random_hex::<N>()` (`N` bytes as `2 * N` lowercase hex characters) and `random_id()` (`random_hex::<16>()`, 32 characters). All three return `io::Result`. A `getrandom` failure becomes `io::Error::other("getrandom: ...")`.
- Callers: `otto-auth` (OAuth state, PKCE, credential file names), `otto-file-tools` (temporary file names), `otto-session` (lease and staging file names, journal ids), `otto-subagent` (report and scratch ids), `otto-config-store`, `otto-log`, `otto-workspace`, `otto-controller`, `otto-acp`, `otto-assembly` and `otto-cli`.

## Boundaries

- No dependency on another Otto crate. The crate knows no identifier format of a caller: callers choose the byte count and the prefix or suffix around it.
- It does not seed or implement a generator. Key, nonce and salt buffers in `otto-session` (`encrypted.rs`, `encrypted/passphrase.rs`) call `getrandom::fill` directly because they map the error to `CodecError::RandomUnavailable`.

## Verification

Run `cargo test -p otto-random`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
