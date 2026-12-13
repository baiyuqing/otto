# Durable turn event stream: decisions and limits

Status: approved 2026-12-05, implemented (event log in `crates/session/src/event_log/`, writer and routes in `crates/http-server`). The behavior, file layout, offsets, routes and settings are in the [HTTP API reference](../manual/http-api.md#turn-event-log) and [session files](../manual/sessions.md#turn-event-log-files). This note keeps the owner's decisions and the known limits.

## Decisions

Approved by the owner on 2026-12-05.

1. **Readers are served only `fsync`ed events, with at most one `sync_all` per `[server].event_sync_interval` (default 50 ms).** The alternative, serving after `write` and syncing later, removes the delay but can hand out an offset that a host loss invalidates. The Durable Streams protocol requires an offset to stay valid until the stream is deleted or expires.
2. **A write failure does not stop the turn.** The alternative, failing the turn as a failed session write does, keeps the log complete for every finished turn but stops unattended work because a replay log failed. The session file stays the record of the conversation. The writer is not retried after a failed `fsync`, because after a failed `fsync` the kernel may have discarded the dirty pages and a second call can report success for data that was not written.
3. **Retention default of 168 hours, and archive deletes the event log.**
4. **`turn_end` gains the status `interrupted`,** written only by recovery when a session is opened again. The alternative is no terminal record for an interrupted turn, and a reader would learn of the interruption only when the next turn starts.
5. **`Cache-Control: no-store`** on stream responses, because the events are the user's data.
6. **The read routes follow the read path of the [Durable Streams protocol](https://github.com/durable-streams/durable-streams/blob/main/PROTOCOL.md) (draft 1.0) only.** Otto is the only writer, so `PUT`, `POST` and `DELETE` on a stream URL answer `405`. The protocol's conformance suite was not run, because it creates its streams with `PUT` and `POST`. Otto's own tests cover the read sections.
7. **The event log lives in files beside the session file.** No database, no object storage and no sealing job. It assumes one writer per session (the writer lease) and a local file system on which data is durable when `fsync` returns.

## Limits

- Tool results and model output are stored in the session file and again in the event log, with one JSON object per delta. Retention and the 256 MiB limit of one turn's file bound it. There is no limit per session.
- The protocol is marked draft and has internal inconsistencies (append success is `204` in section 5.2 and `200` in section 5.2.1). A later revision can require changes to the stream routes. The existing turn event route does not depend on it.
- On macOS `sync_all` issues `F_FULLFSYNC`, which takes longer than `fsync` on Linux, so events become visible to readers later there. The interval setting does not shorten a single `sync_all`.
- After a write failure, a reader of the failed turn cannot tell from the stream that events are missing. Only the log line `event_log_failed` reports it.
- A second `otto serve` on the same data home cannot serve the stream of a session another process holds.
- A takeover of an unreleased lease epoch copies the newest turn file, up to 256 MiB.
- Only turns run by `otto serve` are logged. The terminal UI's attach mode, ACP attach and the chat connector keep the existing turn event route.
