# `otto-context-estimate`

`otto-context-estimate` estimates the token size of messages and provider requests. The numbers come from a byte-count heuristic (three bytes per token plus fixed framing costs), not from a tokenizer. They have to stay stable because the compaction triggers are calibrated against them. Every addition saturates at `i64::MAX`.

The crate is I/O-free: no clock, filesystem, network, process or environment access. It depends on `otto-core` (the `Message`, `Request` and `ToolDefinition` types) and `otto-transcript` (`CompactionMetadata`, the active checkpoint whose recorded usage anchors an estimate).

## Entry points

| Item | Contents |
| --- | --- |
| `estimate_request`, `estimate_unanchored_request`, `estimate_complete` | The size of a whole request, with and without the usage recorded after the active checkpoint, and whether the estimate covers the request |
| `estimate_message`, `estimate_string`, `estimate_bytes`, `estimate_tool_definition`, `saturating_add` | The parts a request is summed from |

## Boundaries

- Dependents: [`otto-agent`](../agent/README.md) (the loop, the context report and context exclusion) and [`otto-compaction`](../compaction/README.md) (message selection and the post-checkpoint estimate).
- Changing a constant changes when automatic compaction triggers and what the context report shows. Keep the numbers stable unless the change is intended and documented.

## Verification

Run `cargo test -p otto-context-estimate`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`.
