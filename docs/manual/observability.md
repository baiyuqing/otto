# Logs and diagnostics

[User manual](../user-manual.md)

## Logs, metrics, and request correlation

Native agent runtimes automatically write content-free execution diagnostics to
`~/.otto/logs/diagnostic-<pid>-<random-id>.jsonl`. TUI, REPL, headless, ACP,
and serve share this facility. Attach-mode execution
is recorded on the server host. `--no-session` disables conversation persistence,
not these content-free diagnostics. Each runtime owns an independent file family;
multiple processes and PID reuse cannot share an active log or rotate each
other's files.

Files rotate at 5 MiB with three backups (`.jsonl.1` through `.jsonl.3`). New
files are mode `0600` and the logs directory is mode `0700`. On startup, Otto
removes inactive families whose latest file activity is over seven days old;
a held ownership lock protects active runtimes. Retention cleanup is best effort.

JSONL records contain `time`, `pid`, `instance`, build `version`, `session_id`,
`task_id`, `operation_id`, `span_id`, provider/model identity and operation kind.
Turn records use the persisted turn id as their operation id. Provider/tool
operation ids correlate with session records; child scopes retain the parent
session id and their own task id. No prompts, stream text, reasoning, tool
arguments/results, URLs, headers or raw error messages are written. Metadata
identifiers are bounded and passed through the existing secret redactor.

Operations record start, finish, retries and abandonment when a future is dropped
without settlement. While active, a background thread records a heartbeat every
15 seconds. Provider phases distinguish request preparation, sending, received
HTTP headers/status, received body bytes, decoded model output and retry waits.
`first_network_ms`, `first_model_ms`, `last_network_ms`, `last_model_ms` and
`last_activity_ms` are offsets from `started_at`; `elapsed_ms` and provider
`idle_ms` use a monotonic clock. Tool/turn heartbeats report elapsed time, not
inferred network idleness. These are observed stages, not proof of a remote
server's internal state or a tool subprocess's liveness.

`finish` preserves the typed outcome, attempt count, safe error class and any
provider-reported token usage. Missing usage is unknown, not zero; an explicit
all-zero usage remains present. Input tokens include cached input tokens.
`finish.cached_input_tokens_present` distinguishes a reported cache count from
an unknown cache breakdown; false must not be treated as a zero cache hit. Sum
only final provider/local-compaction/remote-compaction/one-shot usage records,
not heartbeats or turns.
Compaction and one-shot records describe their provider calls, not subsequent
checkpoint/content validation. Cancelled attempts may not return usage. Tool
exit codes and detailed failures remain in session tool results; this file does
not copy their contents. Diagnostic records never enter model context.

`tool_result_usage` groups typed tool-result blocks at each ordinary provider
handoff by registered tool name, with up to 32 named groups and a `null` group
for the rest. Sum `text_bytes` by tool to measure total tool-result input,
or `repeated_text_bytes` to measure the portion carried from one handoff to
the next. `repeated_blocks` counts results also present in the previous
ordinary handoff of the same in-memory agent; `repeated_text_bytes` sums their
current UTF-8 text lengths, even if the text changed. The first
handoff after restart has no comparison baseline. These are guarded request
text bytes, not wire bytes, tokens, cache hits or billing. The event excludes
transport retries, compaction calls, and any excerpts represented as context
rather than typed tool-result blocks. It logs no result text, paths or tool
call IDs. Correlate by `operation_id` with the provider finish record.

For ChatGPT, `prompt_prefix` compares adjacent send attempts in the same
client for the same nonempty prompt cache key and model. `prefix.change` is
`settings`, `instructions`, `tools`, `input`, `append`, `truncate` or
`identical`. `matching_input_items` counts whole unchanged leading input
items and `matching_input_bytes` sums their encoded JSON lengths, excluding
separators. These are **not tokens**. A retry can be `identical`. A client
restart, eviction (16 keys), or oversized input (>4096 items) breaks the
comparison chain. Neither content nor fingerprints are logged. Correlate by
`operation_id` with the finish record: early input changes suggest client-side
prefix churn; append-only input with few reported cached tokens calls for
investigating the endpoint rather than removing context.

To evaluate a cache change, run paired, fresh sessions on the same task set,
workspace revision, model (including children), effort, tools and comparable
cold/warm conditions. Use the same task acceptance checks. After all children
settle, read session detail: `recorded_usage.total.input -
recorded_usage.cached_input_tokens` is the recorded uncached input for the
whole task. Compare the sums divided by the number of completed tasks in each
arm; do not average hit percentages. Report failures, retries and missing
usage separately. With incomplete usage, non-comparable tasks or lower
quality, do not claim a saving. A fivefold reduction means the new mean is at
most 20% of baseline; neither latency nor billing follows from that number.

If file logging cannot initialize, startup emits a warning and continues.
Later write failures do not fail agent operations; `dropped_records` on the next
successful write reports lost records. Forced process termination can leave an
unfinished operation or a partial final line. These logs supplement, rather than
replace, append-only session/operation history.

To locate one session across processes, for example:

```sh
rg 'SESSION_ID' ~/.otto/logs/diagnostic-*.jsonl*
```

Existing frontend logs remain separate: `otto serve` and `otto-connect` write
structured lines to stderr and expose Prometheus metrics on `/metrics`.
To retain those stderr lines as well, redirect them or use a supervisor:

```sh
otto serve --socket ~/.otto/otto.sock --listen 127.0.0.1:9464 2>>~/.otto/serve.log
otto-connect 2>>~/.otto/connect.log
```

The terminal UI suppresses stderr log lines to protect its screen; its execution
diagnostics still go to the private JSONL files.
Plain `otto acp` writes to stderr; when `otto-connect` starts it, the
connector logs each of those lines as `agent stderr: <line>`.

### Log format

Every line has the form

```text
time=2026-10-04T10:15:02.114+08:00 level=INFO msg=turn_finished session_id=... turn_id=... duration_ms=8123
```

`msg` is a stable event name; values that contain spaces or quotes are
quoted. Levels are `INFO`, `WARN`, and `ERROR`; there is no level setting.
Message text, model output, prompts, tool arguments and results, OAuth/API
token values, secrets, and remote-compaction `encrypted_content` are never
logged. Token counts and cache-breakdown presence may be logged. Chat ids and
sender ids are logged; protect the log files accordingly.

Provider runtime events shared by non-interactive frontends:

| Event | Fields |
| --- | --- |
| `provider_operation_finished` | `operation_id`, `kind`, `provider`, `model`, `attempts`, `status`, `disposition`, `effect_certainty`, `stop_reason`, `duration_ms` |
| `remote_compaction_finished` | `checkpoint_id`, `provider`, `reason`, `automatic`, `tail_messages`, `tokens_before`, `usage_present`, `cached_input_tokens_present` |

`otto serve` events:

| Event | Fields |
| --- | --- |
| `http_request` | `method`, `route`, `status`, `duration_ms`, `request_id`, `peer` (TCP and TLS listeners only) |
| `session_evicted` | `session_id`, `idle_ms` |
| `turn_started` | `session_id`, `turn_id`, `trigger`, `request_id`, `inbox_kind` on wake turns |
| `provider_request_finished` | `session_id`, `turn_id`, `request_id`, `provider`, `model`, `status`, `attempts`, `duration_ms` |
| `tool_call_finished` | `session_id`, `turn_id`, `request_id`, `tool`, `status`, `duration_ms` |
| `turn_finished` | `session_id`, `turn_id`, `trigger`, `request_id`, `status`, `duration_ms`, `provider_requests`, `provider_ms`, `tool_calls`, `tool_ms`, `input_tokens`, `output_tokens` |
| `turn_error` | `session_id`, `turn_id`, `trigger`, `request_id`, `error` |
| `event_log_failed` | `session_id`, `turn_id`, `request_id`, `error`; logged once for a turn whose events could no longer be written to the [turn event log](http-api.md#turn-event-log) |
| `event_log_retention_failed` | `session_id`, `turn_id`, `request_id`, `error`; a file older than `[server].event_retention` could not be deleted when the turn started. The file is kept and the next turn tries again |
| `event_log_read_failed` | `session_id`, `turn_id`, `request_id` when the turn is in memory, `error`; a read of a turn's event file failed or a record in it has no `type` field. The event stream that requested it ends |
| `event_log_open_failed` | `session_id`, `turn_id`, `error`; the session's event log could not be opened for a request that names a turn no longer in memory. The request is answered `404` |
| `schedule_run_finished` | `schedule_id`, `due_at`, `outcome`, `duration_ms` |
| `schedule_delivery_finished` | `channel`, `outcome`, `error` on failure |
| `schedule_store_error` | `operation`, `error` |
| `workflow_step_finished` | `run_id`, `workflow`, `step_id`, `status`, `duration_ms` |
| `workflow_run_finished` | `run_id`, `workflow`, `status`, `duration_ms` |
| `workflow_driver_error` | `run_id`, `reason`, `status` |
| `workflow_gate_retire_failed` | `run_id`, `error` |
| `mcp_server_connected` | `server`, `transport`, `tools` |
| `mcp_server_failed` | `server`, `transport`, `error` |

`request_id` is present only on turns whose request carried one. The
schedule, workflow, and MCP events are also written by `otto acp` and
`otto workflow`, which run the same code.

- `schedule_run_finished`: `outcome` is `reply`, `failed_before_tools`, or
  `failed`. It is written after the run is recorded; if recording fails, a
  `schedule_store_error` line (`WARN`) is written instead.
- `schedule_delivery_finished`: `outcome` is `ok` or `error` (`WARN`, with the
  same error text the schedule store records). `channel` is `telegram`,
  `terminal`, or `web`.
- `workflow_step_finished`: `status` is `succeeded`, `failed`, `canceled`, or
  `interrupted` (the run's deadline passed). `workflow_run_finished` is
  written once, when the run ends as `succeeded`, `failed`, or `canceled`; its
  `duration_ms` counts from the run's creation, approval waits included. A
  rejected or canceled run that waited for in-flight attempts writes it when
  the last attempt ends.
- `workflow_driver_error` (`ERROR`): a run's driver stopped on a store or
  runtime error. The in-flight attempts of a running or waiting run were
  interrupted. `status` is the run status that followed: `paused` for an
  explicit resume or retry, or `waiting`, `canceling` or a final status.
- `workflow_gate_retire_failed` (`WARN`): the approval of a gate that a
  failure, cancel or rejection canceled could not be superseded. It is
  superseded when an approval surface next reads it or at the next start;
  answering it is refused.
- `mcp_server_connected`: `tools` is the number of tools kept after filtering.
  `mcp_server_failed` is `WARN` and carries the error `/mcp` shows. A server
  that needs `otto mcp login` or is disabled writes neither event.

`otto-connect` events:

| Event | Fields |
| --- | --- |
| `connector_started` | `platforms`, `agent_mode`, `metrics_listen` |
| `connector_stopping` | `reason` |
| `chat_received` | `request_id`, `platform`, `chat_id`, `sender_id`, `message_id` |
| `chat_rejected` | `platform`, `chat_id`, `sender_id`, `reason` |
| `chat_queued`, `chat_queue_full` | `request_id`, `platform`, `chat_id`, `queue_length` |
| `session_created`, `session_loaded` | `request_id`, `platform`, `chat_id`, `session_id` |
| `session_load_failed` | `request_id`, `platform`, `chat_id`, `session_id`, `error` |
| `turn_started` | `request_id`, `platform`, `chat_id`, `session_id` |
| `turn_finished` | `request_id`, `platform`, `chat_id`, `session_id`, `stop_reason`, `duration_ms`, `reply_bytes` |
| `turn_failed` | `request_id`, `platform`, `chat_id`, `session_id`, `duration_ms`, `error` |
| `chat_reply_sent`, `chat_reply_failed` | `request_id`, `platform`, `chat_id`, `bytes`, `error` on failure |
| `agent_started` | `pid`, `command` |
| `agent_exited` | `status` |
| `agent_restart_scheduled` | `delay_ms` |
| `metrics_listen_failed` | `address`, `error` |

`chat_queue_full`, `session_load_failed`, `turn_failed`, `chat_reply_failed`,
`agent_exited`, and `metrics_listen_failed` are `WARN`; the others are `INFO`.
`connector_stopping` has `reason=signal` or `reason=error`. `chat_reply_sent`
is written for agent replies only; `chat_reply_failed` is written for every
failed send, with an empty `request_id` when the text was a connector notice
(for example `Stopped.`).

### Following one chat message

The connector gives each admitted chat message a `request_id` (32 hex
characters) and sends it with the prompt. Otto attaches it to the turn the
prompt starts when the prompt reaches `otto serve` through `otto acp
--attach`. To follow a message:

```sh
grep 'request_id=<id>' ~/.otto/connect.log   # chat_received ... chat_reply_sent, with session_id
grep 'request_id=<id>' ~/.otto/serve.log     # turn_started, each provider request and tool call, turn_finished
```

`turn_finished` in the serve log splits the turn's time into `provider_ms`
and `tool_ms`; each `provider_request_finished` and `tool_call_finished` line
gives one call's duration. A `/config` command's error reply quotes its
`request_id`. With plain `otto acp` (no `otto serve`), only the connector's
events carry the ID.

### Automatic memory latency

Use the local diagnostics log for individual measurements, or the running
server's Prometheus endpoint for aggregates. These observations measure time,
not relevance. They add nothing to the recalled message and require no new
configuration. Root and child turns using the same recall path are counted
together. The memory measurements carry no record IDs, keys, text, scope IDs
or filesystem paths. With a standalone local TUI and no running server, there
is no Prometheus endpoint; read the JSONL events directly:

```sh
rg --no-filename 'automatic_memory_operation' ~/.otto/logs/diagnostic-*.jsonl*
```

Each `automatic_memory_operation` event reports `stage` and `outcome`.
`duration_seconds` measures elapsed time and is absent for skipped operations.

`otto_memory_operations_total{stage,outcome}` counts operations.
`otto_memory_operation_duration_seconds{stage,outcome}` is a histogram of
elapsed seconds measured with a monotonic clock. Read the stages separately:

| Stage | What one sample measures |
| --- | --- |
| `recall` | One automatic backend call per turn, including file snapshot reads, lock waits and any evidence reconciliation, or the wait for the plugin's reply. Returning no records is still a success. |
| `reconcile` | Evidence reconciliation inside native automatic recall: `unchanged`, `written`, or `failure`. Its time is already included in `recall`; do not add them. |
| `render` | Initial rendering and redaction of the recalled message, not backend access or provider execution. |
| `lifecycle` | One actual lifecycle lookup before a provider step. A tool loop can produce multiple samples per turn. Any reconciliation it triggers is included here, not reported as a separate `reconcile` sample. |

A skipped recall increments the counter without adding a zero-duration sample.
Filter latency by outcome: `success`, `failure`, `timeout` and `cancelled`
are not interchangeable. `timeout` includes both an operation deadline that
expires before plugin admission and a deadline reached while the plugin command
is running. The former can produce a near-zero sample: the histogram measures
the caller's wait, not plugin execution time alone. Revocation of the plugin's
source or trust is a failure. Native reads are synchronous once started:
`cancelled` indicates cancellation before the read, not a lock wait interrupted
in flight. For example, to inspect successful recall latency separately from
skips, use:

```promql
histogram_quantile(0.95, sum by (le) (rate(otto_memory_operation_duration_seconds_bucket{stage="recall",outcome="success"}[5m])))
```

```promql
increase(otto_memory_operations_total{stage="recall",outcome="skipped"}[5m])
```

### Prometheus

Prometheus cannot read a Unix socket, so start `otto serve` with a loopback
TCP listener next to the socket (see [Listener](servers-and-connectors.md#listener)); on a loopback
listener `/metrics` and `/healthz` need no token. On a non-loopback TLS
listener `/metrics` needs the token: add `scheme: https`, a `tls_config` that
trusts the certificate, and `authorization: {type: Bearer, credentials_file:
...}` holding the value of `OTTO_SERVER_TOKEN` to the scrape job.
`otto-connect` serves its metrics on `[metrics].listen`, by default
`127.0.0.1:9465`.

```yaml
scrape_configs:
  - job_name: otto
    static_configs:
      - targets: ["127.0.0.1:9464"]
  - job_name: otto-connect
    static_configs:
      - targets: ["127.0.0.1:9465"]
```

The serve metric families are listed under [HTTP API](http-api.md#http-api). The
connector exports:

| Metric | Type | Labels |
| --- | --- | --- |
| `otto_connect_build_info` | gauge | `version` |
| `otto_connect_messages_total` | counter | `platform`, `outcome` (`accepted`, `rejected`, `queue_full`) |
| `otto_connect_turns_total` | counter | `platform`, `stop_reason` |
| `otto_connect_turn_duration_seconds` | histogram | `platform` |
| `otto_connect_replies_total` | counter | `platform`, `outcome` (`ok`, `error`) |
| `otto_connect_agent_restarts_total` | counter | none |
| `otto_connect_agent_up` | gauge | none |

`accepted` counts every message that passed the chat and sender lists and was
not refused by a full queue, including commands and messages too old to run.
`otto_connect_replies_total` counts sends of agent replies only.
`otto_connect_agent_restarts_total` increases each time the connector replaces
an agent process or connection that ended. `otto_connect_agent_up` is 1 while
a started agent process or connection has not ended. The `version` label is
the module version (`(devel)` for a local build), followed by `+` and the first 7 characters of the Git
revision when the binary was built from a checkout.

No metric has a chat, sender, session, or request label.

---

Previous: [Safety and tools](safety-and-tools.md) · [Documentation index](../README.md) · Next: [Automation](automation.md)

### Optional input source claims

HTTP turn creation (`POST /v1/sessions/{id}/turns`) and active input admission
(`POST /v1/sessions/{id}/inputs`, including the explicit task-steer endpoint)
accept optional `client_source`: `unknown`, `tui`, `repl`, `one_shot`, `http`,
`acp`, `connector`, `runtime`, or `agent`. These are descriptive claims only.
The server always supplies confirmed HTTP source/transport and actual delivery;
a client cannot supply trusted `tui`, `local`, or security authority. Omitting the
field preserves existing API behavior.
Unknown enum values are rejected. Turn creation also accepts `queued_input: true`
for explicit follow-up intent (ACP `/queue`); unlike `queue: true`, which only
permits waiting behind an active turn, this preserves queued delivery even when
admitted while idle. It grants no source or security authority.
User-message events additionally expose
optional `input_id` and `input_provenance` for the accepted input.

ACP clients can declare `_meta.otto.inputSource` in `clientCapabilities` during
initialization. Otto Connect declares `connector`. This becomes only an
unverified `client_source`; ACP source and transport remain runtime-confirmed.
For a full explanation of persistence, legacy unknown provenance and local versus
attached terminals, see [Per-message input origin](sessions.md#per-message-input-origin).

## Input identity, origin, and control dialogue receipts

HTTP and ACP reuse the shared stable input IDs, canonical delivered user messages,
and `InputProvenance` (`source`, `transport`, `delivery`, optional `client_source`).
Delivery values are `direct`, `queued`, and `steering`; they do not imply source or
successful effects. Confirmed HTTP/ACP ingress is never replaced by a client's
TUI/connector claim. Originless legacy records remain unknown, and generated
runtime/control answers remain context rather than human messages.

The native local TUI additionally saves a recoverable intent before clearing its
editor ([local recovery](interactive-use.md#local-input-ids-and-recovery)). This
local editor guarantee does **not** cover external HTTP/ACP client editors.
Existing remote durable turn queues and guidance recovery keep their existing
semantics; they are not replaced with the local journal or new endpoints. Remote
clients own their display and draft retention. A delivered ID is evidence that
its user message entered context, not an exactly-once external-effect guarantee.

Existing HTTP `POST /v1/sessions/{id}/approvals/message` and
`POST /v1/sessions/{id}/tasks/control` accept optional `input_id` and
`client_source`, just like runtime-owned identity/provenance elsewhere. Their
non-null control receipts include `input_id`; omitted IDs are allocated by the
runtime. Existing ACP `_otto/approvals/message` and `_otto/tasks/control` accept
optional `inputId` and return the same receipt ID. ACP source comes from the
connection's observed transport; application claims retain their unverified
meaning. These additions are backward compatible and create no new endpoints.
Approval messages keep original human text/identity; generated dialogue answers
are separate context and cannot grant an approval or authorize effects. A queued
control reply remains an admission instruction to the caller, not delivered
message evidence. An absent/non-applicable control reply is still `null`.
