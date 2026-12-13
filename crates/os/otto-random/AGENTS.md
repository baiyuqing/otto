# The otto-random crate

The [repository rules](../../../AGENTS.md) apply. Use the
[ownership map](../../../docs/code-organization.md#repository-map) and
[package contracts](../../../docs/development/architecture.md#package-boundaries).

- Scope: random bytes and lowercase hex identifiers from the operating system
  (`random_bytes`, `random_hex`, `random_id`).
- Dependencies: `getrandom` and `hex` only. This crate never imports another
  Otto crate and names no domain concept.
- Output format and length are part of the contract of every caller that stores
  the value in a file name or an identifier: `random_hex::<N>` is `2 * N`
  lowercase hex characters and `random_id` is 32.
- Callers import `otto_random::<function>`. Neither this crate nor its callers
  re-export them.
- Unit tests sit next to the code. Run them with `cargo test -p otto-random`.
