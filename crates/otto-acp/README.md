# `otto-acp` — Agent Client Protocol frontend

`otto-acp` implements the Agent Client Protocol (ACP v1) agent server used by `otto acp`, plus an attach relay that connects ACP clients to a running `otto serve`. It adapts ACP messages and lifecycle to Otto's existing session/controller and HTTP-client APIs.

**Non-goals:** this crate does not own command-line parsing or process lifecycle (`otto-app` does), shared agent/session behavior (`otto_runtime::app` does), or the independent Go client in `chat-connector/`. It does not introduce a second implementation of approvals, task control, or notices.

## Modules

- [`src/lib.rs`](src/lib.rs) — ACP protocol server, JSON-RPC request handling and connection/session coordination. Its module documentation describes framing, concurrency and shutdown ownership.
- [`src/dispatcher.rs`](src/dispatcher.rs), [`src/command.rs`](src/command.rs), [`src/params.rs`](src/params.rs) — request dispatch, supported command handling and parameter decoding.
- [`src/local_session.rs`](src/local_session.rs), [`src/session_lifecycle.rs`](src/session_lifecycle.rs), [`src/session_notices.rs`](src/session_notices.rs) — local session setup/lifecycle and outward notifications.
- [`src/prompt_slot.rs`](src/prompt_slot.rs), [`src/prompt_turns.rs`](src/prompt_turns.rs) — prompt admission, turn execution, steering and queue coordination.
- [`src/approval.rs`](src/approval.rs), [`src/shared_approval.rs`](src/shared_approval.rs) — permission requests and shared approval behavior.
- [`src/memory.rs`](src/memory.rs), [`src/schedule.rs`](src/schedule.rs), [`src/update.rs`](src/update.rs) — memory and schedule operations and ACP updates.
- [`src/attach.rs`](src/attach.rs) — relay to `otto serve` using `otto-http-client`; attached requests pass workspace admission/canonicalization to the server.
- [`src/channel_tests.rs`](src/channel_tests.rs), [`src/prompt_slot_tests.rs`](src/prompt_slot_tests.rs), [`src/schedule/tests.rs`](src/schedule/tests.rs) — focused unit tests.

## Read and trace the flow

1. Start at [`Cargo.toml`](Cargo.toml) for the crate boundary and dependencies, then [`src/lib.rs`](src/lib.rs) for the protocol and concurrency contract.
2. Follow the serve/read loop into [`src/dispatcher.rs`](src/dispatcher.rs) and parameter/command handling. Initialization and cancellation are handled inline; other requests run concurrently so prompts do not block input reads.
3. For a local session, follow [`src/local_session.rs`](src/local_session.rs) and [`src/session_lifecycle.rs`](src/session_lifecycle.rs) into `otto_runtime::app` controllers. Prompt work goes through [`src/prompt_slot.rs`](src/prompt_slot.rs) and [`src/prompt_turns.rs`](src/prompt_turns.rs); outbound frames share the writer channel.
4. For attached operation, follow [`src/attach.rs`](src/attach.rs) into `otto_http_client`; server-side workspace admission remains owned by `otto-http-server`.
5. On connection shutdown, check cancellation and joining in `lib.rs`, then the caller-side cleanup in `otto-app`'s ACP command.

## Verification and upkeep

Run `cargo test -p otto-acp` for crate tests. Stdio and attach process scenarios live in `crates/otto-app/tests/` (`acp_stdio`, `acp_attach`), so update and run the owning scenario when changing process behavior. Test scaffolding comes from `otto_runtime::fixtures` through `test-support`; do not duplicate shared doubles. Keep the crate boundary, module map, flow and verification guidance in this README in the same PR whenever implementation ownership or behavior changes.
