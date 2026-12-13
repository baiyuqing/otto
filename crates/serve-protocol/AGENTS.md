# The otto-serve-protocol crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the `otto serve` wire format (`events`, `mcp`, `sse`) and the
  reducers that read it (`transcript`). The crate is I/O-free;
  `tests/io_boundary.rs` fails on `std::fs`, `std::process`, `std::net`,
  `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- Dependencies: `otto-core`, `otto-transcript`, `serde` and `serde_json`. Never depend on
  `otto-http-server`, `otto-http-client`, `otto-application` or a crate above them.
  The server and the client share only this crate.
- Callers import `otto_serve_protocol::<module>::<item>`. Neither this crate
  nor its callers re-export it.
- Serialized names and field order are a compatibility contract with session
  event logs and the browser reducers. Do not change them as a side effect.
- Unit tests sit next to the code. Run them with
  `cargo test -p otto-serve-protocol`.
