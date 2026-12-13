# The otto-events crate

The [repository rules](../../AGENTS.md) apply. Use the
[ownership map](../../docs/code-organization.md#repository-map) and
[package contracts](../../docs/development/architecture.md#package-boundaries).

- Scope: the JSON schema of one turn event (`WireEvent` and its parts) and the
  conversion from the agent `Event`. The crate is I/O-free;
  `tests/io_boundary.rs` fails on `std::fs`, `std::process`, `std::net`,
  `std::env`, stdio and `now()` calls outside `#[cfg(test)]`.
- Dependencies: `otto-agent`, `otto-core`, `otto-transcript`, `serde` and
  `serde_json`. Never depend on `otto-session`, `otto-http-server`,
  `otto-http-client`, `otto-assembly` or a crate above them.
- Callers import `otto_events::<item>`. Neither this crate nor its callers
  re-export it.
- Serialized names and field order are a compatibility contract with session
  event logs and the readers of the `otto serve` event stream. Do not change them as a side effect.
- Unit tests sit next to the code. Run them with `cargo test -p otto-events`.
