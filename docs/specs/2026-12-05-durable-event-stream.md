# Durable turn event stream

Status: approved 2026-12-05, including the six decisions listed under
[Decisions](#decisions). Nothing in this note is implemented yet; the manual
pages describe what is shipped.

## Problem

`otto serve` runs a turn independently of its HTTP readers, but the turn's
events exist only in process memory:

- `TurnState.events` is a `Vec<WireEvent>` (`crates/otto-server/src/turn.rs`).
  A process restart, a host loss or a session eviction drops it, and
  `GET /v1/sessions/{id}/turns/{turn_id}/events` then answers `404`
  (`docs/manual/http-api.md`, "Closing a session this way is invisible to a
  client").
- A session retains one started turn (`SessionState.last_turn`,
  `crates/otto-server/src/session_activity.rs`). The events of every earlier
  turn cannot be read.
- The vector has no size limit. Every `text_delta` and `reasoning_delta` adds
  one element, and the elements are held until the next turn starts or the
  session is evicted. Memory grows linearly with the output of a long
  unattended turn.
- A reader that follows a session across turns must read `GET /v1/status` to
  learn each new `turn_id` and then open that turn's event route.
- The event route uses a wire format that only Otto's own clients implement.

The session file `<session-id>.jsonl` already records the conversation
durably, and the writer lease `<session-id>.lease/` already lets another host
continue a session (`docs/manual/sessions.md`, "Continuing a session on
another host"). The event stream is the part that does not survive.

## Goals

- Turn events are stored in files beside the session file and stay readable
  after a process restart, a session eviction and a lease takeover on another
  host, for every turn inside a retention period.
- Memory held for turn events is bounded by the events not yet written, not by
  the length of the turn.
- A reader follows one session across turns with one resumable position.
- The new read routes implement the read path of the
  [Durable Streams protocol](https://github.com/durable-streams/durable-streams/blob/main/PROTOCOL.md)
  (draft, version 1.0), so a client library of that protocol can read an Otto
  session without Otto-specific transport code.

## Non-goals

- The protocol's write path. Otto appends its own events; `PUT`, `POST` and
  `DELETE` on a stream URL answer `405`. Section 3 of the protocol permits a
  server that implements only the read path.
- Protocol forks, subscriptions, webhooks and the `Stream-TTL` /
  `Stream-Expires-At` headers.
- Any storage other than files in the session directory. No database, no
  object storage and no sealing job.
- A summary (`GET /v1/sessions/{id}/turns/{turn_id}`) for a turn that is no
  longer in memory. The summary stays in memory only.
- Moving the terminal UI's attach mode, ACP attach or the chat connector to
  the new routes. They keep the existing event route.
- Serving a session's stream from a process that does not hold the session's
  writer lease.
- CORS and browser clients.

## Assumptions

- One user, and one writer per session, enforced by the existing lease.
- The data home is on a local file system that meets the lease's stated
  requirements: data is durable when `fsync` returns, exclusive create and
  rename are atomic. A block volume attached to one host at a time (for
  example an EBS volume) with ext4 or XFS meets them. Availability of the
  volume is provided by the storage service and is not handled here.
- Events reach the turn already redacted. Text and reasoning deltas pass
  `StreamRedactor` (`crates/otto-core/src/agent/provider_step.rs`), tool
  results pass `Redactor::redact_string`
  (`crates/otto-core/src/agent/tool_dispatch.rs`) and error text passes
  `Controller::redact_error`. The log stores the bytes the turn buffer holds
  today and adds no content. The redaction of `tool_args` in
  `tool_call_started` was not traced for this note; step 1 traces it before
  the log is written.

## Design

### Terms

- **Event log**: the directory `<session-id>.events/` beside
  `<session-id>.jsonl`.
- **Segment**: one file of the event log. It holds the events of one started
  turn.
- **Durable end**: the byte position in the newest segment up to which the
  data has been `fsync`ed.
- **Tail**: the offset that names the durable end of the newest segment.

### Event log layout

```
~/.otto/sessions/<workspace-key>/
  <session-id>.jsonl
  <session-id>.lease/
  <session-id>.events/
    0000000000000001.<turn-id>.jsonl
    0000000000000002.<turn-id>.jsonl
```

- A segment is created when a turn starts running (`Turn::start_running`).
  Its number is the highest existing segment number plus one; the first is 1.
  The file is created with exclusive create and mode `0600`, and the event log
  directory is `fsync`ed.
- `<turn-id>` is the turn's 32-character lowercase hexadecimal id
  (`crates/otto-server/src/middleware.rs`, `new_id`).
- One record is one `WireEvent` as compact JSON followed by `\n`, the framing
  the session file uses. Record bytes are never changed after they are
  written.
- A segment is **ended** when its last complete record has type `turn_end`, or
  when a segment with a higher number exists.
- A segment is limited to 256 MiB, the limit `MAX_SESSION_FILE_BYTES` sets for
  a session file. Reaching the limit is handled as a write failure (below).
- A turn that is canceled while queued never starts and gets no segment. Its
  single `turn_end` event stays in memory and is served by the existing turn
  routes as today. It does not appear in the session stream.
- A session without a file (`--no-session`) has no event log. Its turns keep
  their events in memory and the existing turn routes serve them as today.
- A new session's file is created by its first durable write, which happens
  after the first turn starts. The writer creates the first segment once the
  session file exists; until then the events wait in the pending queue.
- Only turns run by `otto serve` are logged. A turn that a local frontend (the
  terminal UI, the REPL, `--prompt`, `otto acp` without `--attach`) runs on the
  same session writes no segment.

The module is `otto_session::event_log`: `otto-session` owns the session
directory layout and the lease (`crates/otto-session/AGENTS.md`).
`otto-server` owns the routes and the per-turn pending queue.

### Offsets

An offset is `<segment>_<position>`: the segment number and the byte position
of the next record in that segment, each as 16 decimal digits with leading
zeros, for example `0000000000000002_0000000000004096`.

- Fixed width makes string comparison equal to comparison by (segment,
  position), which the protocol requires (section 8: opaque, lexicographically
  sortable, strictly increasing, none of `,&=?/`).
- A read needs no index: the offset names the file and the seek position.
- The end of an ended segment and position 0 of the next segment name the same
  point. A read at the end of an ended segment continues in the next segment.
- `-1` is the start of the oldest retained segment. `now` is the tail.
- Validation: the segment must exist and the position must be 0 or directly
  follow a `\n`, and must not exceed the segment's durable end.

| Request offset | Response |
| --- | --- |
| Not parseable, or position not on a record boundary | `400 invalid_offset` |
| Segment number above the newest, or position beyond the durable end | `400 invalid_offset` (the protocol does not define this case) |
| Segment number below the oldest retained segment | `410 offset_expired` |

### Write path

1. `Turn::emitter` and `Turn::push_event` append the event to the turn's
   pending queue in memory. They perform no I/O and do not block, as today.
2. One writer thread per running turn takes every pending event, checks the
   lease (`WriterOwnership::check`, as `StoreState::check_lease` does before
   each session write), writes the records and calls `sync_all`.
3. After `sync_all` returns, the writer publishes the new durable end and
   increments the session's change counter (`tokio::sync::watch`). Readers are
   served only up to the durable end.
4. The writer starts at most one `sync_all` per `[server].event_sync_interval`
   (default `"50ms"`). Events that arrive in between are written by the next
   one.
5. The batch that holds the `turn_end` record is written without waiting for
   the interval. After the `turn_end` record is durable the writer closes the
   file.
6. The writer thread holds the pending queue, not the `Turn` value: a finished
   turn that the session no longer references (the next turn replaced it) is
   still written to its end. A session with a turn whose `turn_end` record is
   not yet durable is not idle: the idle sweep skips it, and archive, delete
   and server shutdown wait up to 5 s for the record before they close the
   session.

Readers are served only `fsync`ed data because the protocol requires an offset
to stay valid until the stream is deleted or expires (section 8, "Persistent").
An offset handed out for data that a host loss then removes would break that.
The cost is that an event is visible to readers up to one sync interval plus
one `sync_all` after it was emitted.

The pending queue is limited to 8 MiB of serialized events. Exceeding the
limit is handled as a write failure.

#### Write failure

A failed write, a failed `sync_all`, a full pending queue or a full segment
puts the turn's segment in the state `Failed`:

- The writer stops and the pending queue is dropped. `fsync` is not retried on
  the same descriptor: after a failed `fsync` the kernel may have discarded the
  dirty pages, and a second call can report success for data that was not
  written.
- The turn continues. Its messages and tool results are recorded in the
  session file as before, and `GET /v1/sessions/{id}/history` returns them.
- Readers receive no further events of that turn. Live connections on it are
  closed. The next turn opens a new segment.
- The server logs `event_log_failed` with `session_id`, `turn_id` and the
  error, and increments a failure counter.

Lease loss is not a write failure: the existing keeper ends the process.

### Recovery and takeover

When a process opens a session and holds its lease, before any turn starts:

- **Same host, previous process gone**: if the newest segment is not ended,
  the process truncates it to its last complete line and appends
  `turn_end` with the new status `interrupted`.
- **Takeover of an unreleased epoch**: the new holder moves the newest segment
  into the lease directory as `fenced-<epoch>.<segment-file-name>` and writes
  back a copy truncated to its last complete line, then appends `turn_end`
  with status `interrupted`. This is the technique `move_aside_log`
  (`crates/otto-session/src/lease/acquire.rs`) applies to the session file: a
  late write from the stopped host goes to the moved file. Older segments are
  never written again and are left in place.

Every offset a reader received stays valid: readers only received `fsync`ed
data, and the copy keeps every complete record.

The recovery turn that continues an interrupted turn is a new turn with a new
id and a new segment, as today.

### Read path

There is one read path, the segment files. Live readers and catch-up readers
read the same bytes; a live reader waits on the session's change counter and
then reads up to the new durable end.

`GET /v1/sessions/{id}/turns/{turn_id}/events` and the streaming response of
`POST /v1/sessions/{id}/turns` keep their SSE format (`id:` is the event's
sequence number in the turn, `event:` is its type) and are served from the
turn's segment:

- Sequence number N is the Nth record of the segment. The writer keeps the
  byte position of every 256th record in memory; a read seeks to the nearest
  one and skips at most 255 records. For a segment read after a restart the
  positions are rebuilt by one scan.
- A turn that is not in memory is found by its id in the segment file names.
  The route answers for every retained turn, not only the most recent one.
- `GET /v1/sessions/{id}/history?before_turn=<turn_id>` is unchanged and still
  needs the turn in memory.

`TurnState.events` is removed. `Turn` keeps the pending queue, the accumulated
text and the usage totals.

### Stream routes (step 2)

| Operation | Route |
| --- | --- |
| `SessionStreamRead` | `GET /v1/streams/sessions/{id}` |
| `SessionStreamHead` | `HEAD /v1/streams/sessions/{id}` |

Both are registered in `crates/otto-server/src/authorization/operations.rs`
and pass the existing authorization function. Other methods on the path answer
`405`. The session must be open in, or re-openable by, this process, as for
the other session routes.

The stream's content type is `application/json`; each record is one message.

**Catch-up**, `GET ?offset=<offset>` (`offset` optional, default `-1`):

- `200` with a JSON array of the messages from the offset, at most 1 MiB of
  records per response; `[]` at the tail.
- `Stream-Next-Offset`; `Stream-Up-To-Date: true` when the response reaches
  the tail and absent otherwise.
- `ETag: "<session-id>:<start-offset>:<end-offset>"`; a matching
  `If-None-Match` answers `304`. No `ETag` for `offset=now`.
- `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`. The events
  are the user's data, so the protocol's `no-store` recommendation for
  sensitive streams (section 12.7) applies instead of `max-age=60`.

**Long-poll**, `GET ?offset=<offset>&live=long-poll[&cursor=<cursor>]`:

- Data after the offset: `200` as for catch-up, plus `Stream-Cursor`.
- No data within 30 s: `204` with `Stream-Next-Offset`,
  `Stream-Up-To-Date: true` and `Stream-Cursor`.
- `Stream-Cursor` is the number of the current 20-second interval since
  2024-10-09T00:00:00Z as a decimal string; when the request's `cursor` is not
  lower, the response's cursor is higher than the request's (section 10.1).

**SSE**, `GET ?offset=<offset>&live=sse`:

- `Content-Type: text/event-stream`.
- One `data` event per batch of records (a JSON array), each followed by a
  `control` event `{"streamNextOffset","streamCursor","upToDate"}`;
  `upToDate` is present and `true` when the batch reaches the tail.
- A connection that starts at the tail receives a `control` event at once.
- The server closes the connection after 60 s; the client reconnects with the
  last `streamNextOffset`. This also bounds the time an idle connection stays
  open, so no heartbeat frame is added.

**Metadata**, `HEAD`: `200` with `Content-Type: application/json`,
`Stream-Next-Offset` (the tail) and `Cache-Control: no-store`.

A session stream is never closed: a session accepts turns for as long as it
exists. `Stream-Closed` and `streamClosed` are not sent in step 2. A reader
finds the end of a turn in the `turn_end` message.

Errors use the existing JSON error body: `400 invalid_offset`,
`400 bad_request` (unknown `live` value, `live` without `offset`),
`404 not_found` (unknown session), `410 offset_expired`.

Details fixed during implementation:

- A session without a file (`--no-session`) answers `404 not_found`: its
  events are kept in memory and never reach a log. A session with a file
  that has not run a turn yet has an empty stream whose tail is
  `0000000000000001_0000000000000000`.
- An offset beyond the tail answers `400 invalid_offset`. The protocol leaves
  this case open.
- `Stream-Cursor` is the current interval number; when the request's `cursor`
  is not lower, the response's cursor is the request's plus one. The protocol
  describes random jitter for this case, which serves CDN cache keys; no CDN
  is in front of Otto.
- A waiting request (long-poll, SSE) holds the session's event log, not the
  open session, and does not prevent the idle sweep from closing the session.
  A request that waits on a session that was evicted ends at its time limit
  (30 s, 60 s); the next request re-opens the session. On server shutdown a
  waiting long-poll answers `204` and an SSE connection ends.
- Waiting requests are woken by a per-session version counter that the
  writer thread increments after each `append` returned.
- `If-None-Match` is honored on catch-up requests only. A long-poll response
  with data carries an `ETag`; a long-poll that started at `offset=now` does
  not.
- The session is resolved before the query is parsed: an unknown session
  answers `404` also when the query is malformed.
- `HEAD` is registered and authorized as its own operation
  (`SessionStreamHead`); on every other path `HEAD` is still authorized as
  the path's `GET` operation.

### Turn stream (step 3)

`GET` and `HEAD /v1/streams/sessions/{id}/turns/{turn_id}` expose one segment
with the same responses. The stream is closed when the segment is ended:
catch-up at the end answers `200` with `[]` and `Stream-Closed: true`,
long-poll answers `204` with `Stream-Closed: true` without waiting, and SSE
sends a final `control` event with `streamClosed: true` and closes the
connection. A client that starts a turn can then read it to the end with a
protocol client and no knowledge of `turn_end`.

Details fixed during implementation:

- A segment is ended when its last record is `turn_end` or a later segment
  exists. No record is appended to an ended segment, so a closure signal is
  never followed by data.
- A segment whose writer failed is not ended in the running process. Its
  stream stays open until the next turn writes its first record or the
  session is opened again (recovery appends `turn_end` `interrupted`). Marking
  it closed in memory was rejected: recovery in a later process appends to
  the segment, which would add data to a stream reported closed.
- `Stream-Closed: true` is sent on a response that reaches the end of an
  ended segment, with or without records; the `ETag` of such a response ends
  with `:c` (protocol section 10.1). A closed response carries no
  `Stream-Cursor`, and the closing SSE `control` event no `streamCursor`.
- While a request waits for the segment of a queued or just started turn it
  holds the open session, for at most 5 s. Other waiting requests hold only
  the session's event log.
- Offsets are the session stream's offsets. An offset of another segment
  answers `400 invalid_offset`; `410` is not used by this route.
- The stream exists once the segment exists. For a turn in memory that can
  still get a segment (queued, or running before its first append) a request
  waits up to 5 s, then answers `404`. A turn without a segment answers
  `404`.

### Retention

`[server].event_retention`, a duration string, default `"168h"`:

- Meaning: how long an ended segment is kept, measured from its file
  modification time.
- Applied when a turn starts in the session: older ended segments are deleted.
  The newest segment is never deleted, so segment numbers do not repeat.
- `"0"` keeps every segment until the session is deleted or archived.
- Effect when applied: an offset in a deleted segment answers
  `410 offset_expired`, and the turn's event route answers `404`.
- A session that starts no further turn keeps its segments until it is deleted
  or archived.
- A segment that cannot be deleted does not fail the turn's segment: the file
  is kept, the server logs `event_log_retention_failed`, and the next turn
  tries again.

### Session operations

- Permanent delete removes `<session-id>.events/` with the other sidecars
  (`crates/otto-session/src/permanent_delete.rs`).
- Archive removes it, as it removes the other sidecars
  (`crates/otto-session/src/prepared.rs`): archiving ends the session.
- A fork is a new session with an empty event log.

### Wire and document changes

- `turn_end` gains the status `interrupted` (existing: `ok`, `error`,
  `canceled`). It is written only by recovery. `otto acp --attach` answers
  the prompt of such a turn with a JSON-RPC error, and the attached terminal
  UI reports the turn as failed.
- `docs/manual/http-api.md`: the new routes, the offset format, the retained
  turns, the removal of "only the most recent turn" from the event route.
- `docs/manual/sessions.md`: the event log layout, recovery and takeover.
- `docs/manual/http-api.md` and `docs/manual/servers-and-connectors.md`, where
  the other `[server]` keys are described: `[server].event_sync_interval` and
  `[server].event_retention`, each with its meaning, default, unit, the value
  `0` and the effect when applied.
- `docs/manual/observability.md`: the log event and the metrics.
- `testdata/server/openapi.yaml` and its route-coverage test; `CHANGELOG.md`.

## Decisions

Approved by the owner on 2026-12-05.

1. **Readers are served only `fsync`ed events, one `sync_all` per 50 ms at
   most.** The alternative, serving after `write` and syncing later, removes
   the delay but can hand out an offset that a host loss invalidates.
2. **A write failure does not stop the turn.** The alternative, failing the
   turn as a failed session write does, keeps the log complete for every
   finished turn but stops unattended work because a replay log failed.
3. **Retention default of 168 hours, and archive deletes the event log.**
4. **New `turn_end` status `interrupted`.** The alternative is no terminal
   record for an interrupted turn; a reader then learns of the interruption
   only when the next turn starts.
5. **`Cache-Control: no-store`** on stream responses.
6. **No run of the protocol's conformance suite.** The suite creates its
   streams with `PUT` and `POST`, which Otto does not serve. Otto's own tests
   cover the read sections. The suite source was read only in part for this
   note, so a read-only mode in it is not excluded.

## Risks and limits

- **Disk use.** Tool results and model output are stored in the session file
  and again in the event log, with one JSON object per delta. Retention and
  the 256 MiB segment limit bound it; there is no limit per session.
- **Draft protocol.** The specification is marked draft and has internal
  inconsistencies (append success is `204` in section 5.2 and `200` in
  section 5.2.1). A later revision can require changes to the stream routes.
  The existing event route does not depend on it.
- **Latency.** On macOS `sync_all` issues `F_FULLFSYNC`, which takes longer
  than `fsync` on Linux. Events become visible later there; the interval
  setting does not shorten a single `sync_all`.
- **Gap after a write failure.** Readers of a failed segment cannot tell from
  the stream that events are missing; the log line and the counter report it.
- **One process per session.** A second `otto serve` on the same data home
  cannot serve the stream of a session another process holds.
- **Takeover copy.** A takeover copies the newest segment, up to 256 MiB.

## Delivery

One PR per step. Each PR updates its code, tests and documents together.

1. **Event log and existing routes.** `otto_session::event_log` (layout,
   offsets, writer, reader, recovery, takeover, retention), the pending queue
   in `Turn`, the existing event route and the streaming `POST .../turns`
   response on the log, delete/archive, both configuration keys, the
   `interrupted` status. No new route.
2. **Session stream routes.** `GET` and `HEAD /v1/streams/sessions/{id}` with
   catch-up, long-poll and SSE.
3. **Turn stream routes.** `GET` and `HEAD
   /v1/streams/sessions/{id}/turns/{turn_id}` with stream closure.

## Tests (offline)

- `otto-session` unit tests: offset encoding, parsing and ordering; append and
  read across segments; truncation of an incomplete last line; recovery
  appends `turn_end` `interrupted`; takeover moves the newest segment and
  keeps every complete record; retention keeps the newest segment.
- `otto-session` fault-injection tests on `otto-faults` doubles: a failed
  write and a failed `sync_all` leave the durable end unchanged and are not
  retried.
- `otto-server` integration tests, step 1: the existing event-route cases pass
  unchanged; `after=N` and `Last-Event-ID` return the same events from a
  re-opened session after eviction and after a server restart; an earlier
  turn's events are readable; a full pending queue fails the segment and the
  turn still finishes; memory holds no ended turn's events.
- `otto-server` integration tests, step 2: catch-up paging with
  `Stream-Next-Offset` and `Stream-Up-To-Date`; `offset=-1` and `offset=now`;
  `ETag` and `304`; long-poll `200` and `204`; cursor progression; SSE `data`
  and `control` events and the 60 s close; `HEAD`; `400`, `404`, `410` and
  `405` responses; a reader that reconnects with its last offset across a
  server restart receives every event once.
- Step 3: closure signals in the three read modes for an ended segment.
