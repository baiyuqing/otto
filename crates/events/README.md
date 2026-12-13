# `otto-events`

`otto-events` defines the JSON schema of one turn event. [`WireEvent`](src/lib.rs) is the record that `otto-session` appends to the session event log and that `otto-http-server` sends as the `data:` field of an SSE frame. The attached terminal client, the HTTP client and the ACP attach relay deserialize the same type, so the writer and every reader share one definition.

The crate is I/O-free: no clock, filesystem, network, process or environment access. It depends on `otto-agent` (the in-process `Event` that `to_wire` converts), `otto-core` (message, approval, inbox and tool-result types the events carry), `otto-transcript` (the session plan step type), `serde` and `serde_json`.

## Entry points

| Item | Contents |
| --- | --- |
| `WireEvent` | The event record, with `WireToolResult`, `WireCompaction`, `WirePlan` and `WireRetry` for its nested parts |
| `to_wire`, `to_wire_compaction`, `to_wire_plan`, `tool_args_raw` | Conversion from the agent `Event` and its parts |
| `USER_MESSAGE`, `TURN_END`, `TURN_END_INTERRUPTED`, `APPROVAL_REQUESTED`, `APPROVAL_DECIDED` | Event-name and status constants |

## Boundaries

- `otto-session` reads `TURN_END`, `TURN_END_INTERRUPTED` and `WireEvent` to scan and recover the turn event log. `otto-http-server` writes the events, and `otto-http-client`, `otto-acp` and `otto-tui` read them. The folding of events into a displayed transcript is in [`otto-transcript-view`](../transcript-view/README.md), and the SSE frame that carries an event is in [`otto-http-transport`](../http-transport/README.md).
- The serialized names and field order are a compatibility contract with persisted event logs, the HTTP client and every other reader of the `otto serve` event stream. Keep the serialized form stable unless the change is intended and documented.
- Dependents: `otto-session`, `otto-transcript-view`, `otto-http-server`, `otto-http-client`, `otto-acp`, `otto-tui`.

## Verification

Run `cargo test -p otto-events`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`. A change to an event also needs `cargo test -p otto-session -p otto-http-server -p otto-http-client`.
