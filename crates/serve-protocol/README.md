# `otto-serve-protocol`

`otto-serve-protocol` defines the `otto serve` wire format and the reducers that read it. The server serializes [`events::WireEvent`](src/events.rs) into SSE frames. The attached terminal client, the HTTP client and the ACP attach relay parse the same frames back, and the reducers in [`transcript`](src/transcript.rs) turn history and events into transcript items. One definition here replaces two that would have to be kept in step.

The crate is I/O-free: no clock, filesystem, network, process or environment access. It depends on `otto-core` (message, approval and tool-result types the frames carry), `otto-transcript` (the session-plan type), `serde` and `serde_json`.

## Modules

| Module | Contents |
| --- | --- |
| `events` | `WireEvent`, the event-name constants (`TURN_END`, `TURN_END_INTERRUPTED`, `USER_MESSAGE`, `APPROVAL_REQUESTED`, `APPROVAL_DECIDED`) and the conversion from the agent `Event` |
| `mcp` | `McpServer`, the record of `GET /v1/sessions/{id}/mcp` |
| `sse` | `format_frame` and `parse_frames`: the SSE frame of the `otto serve` event stream |
| `transcript` | `Item`, `from_history` (history messages to transcript items), `phase` and `status_line` (turn phase text), and argument formatting |

## Boundaries

- `otto-http-server` serializes these types and `otto-http-client` deserializes them. Neither depends on the other: the client cannot name a server-internal type because only this crate is shared.
- `otto-session` reads `events::TURN_END`, `TURN_END_INTERRUPTED` and `WireEvent` to scan and recover the turn event log. `otto-application`, `otto-acp` and `otto-cli` read the same types.
- Outbound provider SSE (model streaming) is a different parser in [`otto-http-transport`](../http-transport/README.md).
- A wire-format change is a compatibility change for session event logs, the HTTP client and browser assets. Keep the serialized form stable unless the change is intended and documented.

## Verification

Run `cargo test -p otto-serve-protocol`. `tests/io_boundary.rs` fails on filesystem, process, network, environment, stdio and clock access outside `#[cfg(test)]`. A change to a frame also needs `cargo test -p otto-http-server -p otto-http-client`.
