# `otto-herdr`

`otto-herdr` reports an Otto session's lifecycle to a Herdr pane. Herdr is a terminal workspace manager for coding agents. The agent reports its own state over a socket that Herdr injects through the environment, and Herdr treats the report as the authority for the pane's agent. This crate is Otto's side of that protocol. It depends on `otto-agent` (the agent `Event`), `otto-core` (the approval types), `serde_json` and `tokio`.

## Scope and entry points

- [`src/lib.rs`](src/lib.rs): `Config::from_environment` (the pane and socket from `HERDR_ENV` (must be `1`), `HERDR_PANE_ID` and `HERDR_SOCKET_PATH`), `Reporter::start`, the reported `State` (`working`, `blocked`, `idle`), `SessionRef` (session id, path and the `resume_argv` Herdr restores the session with), `Metadata` (model identifier and approval mode as sidebar tokens) and `observing`, which wraps an event sink so each agent `Event` also reaches the reporter.
- [`src/tests.rs`](src/tests.rs): unit tests of the configuration, the state mapping and the request parameters.
  [`src/reporter_tests.rs`](src/reporter_tests.rs): unit tests of the requests the `Reporter` writes, read back from a test Unix socket.

## Boundaries

- Inert unless Herdr started the process: without the three environment variables there is no socket, no task and no work. A missing socket or refused connection is dropped, so Otto behaves the same with and without Herdr.
- Reports carry no prompt, tool argument, path (other than the session file path Herdr restores) or approval text.
- `otto-cli` creates the `Reporter` (`run/process/terminal.rs`). `otto-controller` holds it in the session `Controller` (`otto-controller/src/reporting.rs`, `otto-controller/src/prompt.rs`) and fills `SessionRef` and `Metadata`.

## Trace a change

For a state that does not appear in the Herdr sidebar, start at `observing` and the `report_loop` in `src/lib.rs`, then the controller call sites in `otto-controller/src/`. A new reported field changes `Metadata` or `SessionRef` and the callers that build them.

## Verification

Run `cargo test -p otto-herdr`. The report round trip against a fake Herdr socket is also covered by `cargo test -p otto-assembly --test herdr_report`. Follow [local verification](../../docs/development/workflow.md#local-verification) for the wider checks.
