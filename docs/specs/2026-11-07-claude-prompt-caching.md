# Claude prompt caching: request strategy and rationale

Status: approved by the user on 2026-11-07, implemented. The user-facing
behavior is in [getting started](../manual/getting-started.md) and the usage
fields are in [the HTTP API reference](../manual/http-api.md) and the
[architecture guide](../development/architecture.md). This note keeps the reasons
for the request strategy.

## Request strategy

- The encoder uses explicit five-minute `cache_control: {"type":"ephemeral"}`
  breakpoints. It sets no top-level (automatic) `cache_control`: automatic
  caching looks back only about 20 content blocks for an earlier entry, which a
  long turn exceeds. It sets no breakpoint on tool definitions: the system text
  breakpoint covers tools and system, because the API hashes tools, then system,
  then messages.
- Breakpoints: the system text (omitted when empty), the last content block of
  each message prefix named in `Request::cache_boundaries`, and the last content
  block of the request. At most four in total (`MAX_CACHE_BREAKPOINTS` in
  `crates/provider/src/codec/claude/protocol.rs`). When more are requested, the
  system and last-block breakpoints stay and the earliest boundaries are
  dropped. A boundary counts source messages and marks the last block emitted
  for them (reasoning and empty messages emit none, adjacent same-role messages
  coalesce). A count above the message count is ignored.
- The agent loop (`crates/agent/src/provider_request.rs`) sets
  `cache_boundaries` to the prefixes that end before the last two user messages
  of the persisted history. It computes them before the request-local memory
  message is inserted. These are the prefixes that the next turn's requests
  contain unchanged, because the memory message and the live overlay text are
  never persisted.
- A request-local goal snapshot is appended after the persisted history. The
  agent loop then also names the persisted message count as a boundary, and the
  encoder omits the last-block breakpoint when the final source message is a
  context message directly behind a named boundary. The next tool-loop request,
  which moves the snapshot behind its new tool result, reads the prefix written
  at that boundary instead of missing a breakpoint on the snapshot.
- Residual limitation: the first request of a turn writes the previous turn's
  content once more at the write price when that turn used a memory message
  (inserted before its last user message) or a memory-tool overlay (live text in
  place of the stored placeholder). The next turn then reads it. A steering user
  message appended after an overlay result in the same turn can also miss. Other
  providers ignore `cache_boundaries`.
- All calls, child calls, compaction calls, retries and payload-size estimates
  share the same encoder. Retry bodies stay semantically stable. Otto does not
  strip cache controls and resend an API-rejected request at full input price.
- There is no local prompt cache, no invented session cache key, no provider
  switch and no hardcoded model-pricing table. Model and message content are
  unchanged by caching.
- Five minutes avoids the higher one-hour write premium for ordinary active
  coding loops. Expiry or an interrupted prefix can still produce a paid write,
  so the documentation promises no session-wide savings percentage.

## Usage accounting decision

Total input is normalized to uncached input + cache-read input + cache-write
input. Missing breakdowns stay unknown and an explicit zero stays known, in
events, session records, `usage.db` and aggregates. Old rows receive nullable
columns without invented backfills. Offline tests establish the wire contract
and accounting, not a real endpoint's hit rate. Failed calls that report no
usage remain a stated accounting limitation.

## Context management

Automatic compaction defaults on and follows catalog and model overrides. This
change did not lower those limits to save money: that would replace useful
context with a lossy summary and can invalidate the prompt cache. A different
default needs its own task-quality and cost evidence.

Reference: [Anthropic prompt caching](https://platform.claude.com/docs/en/build-with-claude/prompt-caching).
