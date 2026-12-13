# `otto-platform`

`otto-platform` provides process-wide primitives with no Otto domain knowledge. It is a lower-layer library: it depends on `otto-core`, while `otto-runtime` and frontend crates consume its public APIs as `otto_platform::<module>` without re-exporting them.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs) defines the crate's public module surface.
- [`src/fsops/`](src/fsops/) provides pinned POSIX filesystem operations and the `FileDriver` contract.
- [`src/deadline.rs`](src/deadline.rs) and [`src/log.rs`](src/log.rs) provide timing and logging primitives.
- Other shared facilities include [`src/sse.rs`](src/sse.rs), TLS selection, process identity and child fencing, randomness, hex encoding and `herdr`. Consult `lib.rs` for the authoritative export list.

Keep domain concepts such as sessions, workspaces, tools and memory in `otto-runtime`; this crate must not depend on it or on crates above it. A module that exactly one crate calls belongs in that crate, not here. The monotonic clock, retry arithmetic and URL privacy (with its parser) are in `otto-runtime`, and the OSC 7501 and OSC 7577 encoders are in `otto-app`. Detailed ownership constraints are in [`AGENTS.md`](AGENTS.md).

## Trace a change

For filesystem behavior, begin at `fsops.rs`, inspect the driver contract and implementation under `fsops/`, then follow callers in `otto-runtime` or `otto-session`. For timing behavior, inspect `deadline.rs` and its adjacent tests, then verify the caller's expected semantics. URL privacy and retry arithmetic are in `otto-runtime` (`sandbox/urlprivacy.rs`, `provider/retry.rs`). Update this guide in the same PR whenever a change alters the described responsibilities, paths, or workflows.

## Verification

Run `cargo test -p otto-platform`; focus iteration with `cargo test -p otto-platform <filter>`. Unit tests are colocated or in module-specific test files. The manifest enables Tokio's test utilities for deterministic deadline tests.
