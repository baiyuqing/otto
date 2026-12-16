# HTTP API reference

[User manual](../user-manual.md)

### HTTP API

API endpoints are under `/v1/`; `/healthz` is served at the root. The server
serves no web page or other frontend resource. Request and error bodies are JSON.

| Method and path | Behavior |
| --- | --- |
| `GET /v1/workspaces` | List loaded workspaces, startup first: `{"startup", "roots", "workspaces": [{"path", "open_sessions"}...]}`. |
| `POST /v1/workspaces` | Admit and load a workspace (`{"path":"...","trust":false}`). `201` when newly loaded, `200` when already loaded. `400 INVALID_WORKSPACE` or `403 WORKSPACE_NOT_ADMITTED` otherwise; with `"trust": true` a not-admitted directory is recorded as trusted in the config file, then loaded. Returns one `workspaces` entry. |
| `GET /v1/fs/dirs?path=...` | List subdirectories for the folder picker: `{"path", "parent", "roots", "dirs": [{"name", "path"}...]}`. Limited to the home directory and `workspace_roots`; `400 INVALID_PATH`, `403 PATH_NOT_ALLOWED`. |
| `DELETE /v1/workspaces?path=...` | Unload a workspace and remove it from `~/.otto/serve-workspaces.json`. `204` on success; `404 WORKSPACE_NOT_FOUND`, `409 WORKSPACE_IS_STARTUP`, or `409 WORKSPACE_IN_USE` otherwise. |
| `GET /v1/workspaces/diff?workspace=<path>` | Read-only changes of a working directory (default the startup workspace) against `HEAD`, or the empty tree before the first commit: staged, unstaged, and untracked files under that directory, ignored files excluded. `{"workspace", "repository", "branch", "files": [{"path", "old_path", "status", "binary", "patch", "truncated"}...], "truncated"}`. `status` is `modified`, `added`, `deleted`, `renamed`, or `untracked`; paths are relative to the directory. `repository:false` when the directory is not in a git work tree. git runs through the workspace's sandbox with external diff and textconv drivers disabled. Limits: 256 KiB of patch per file, about 1 MiB in total, patches for the first 200 untracked files, 10 s for all git commands. `400`/`403` as `POST /v1/workspaces`; `501 diff_unavailable` without a usable sandbox; `500 git_failed`; `504 git_timeout`. |
| `POST /v1/sessions` | Create a session (`{}`, optionally `"workspace":"<path>"`, default the startup workspace) or open one by id (`{"resume":"<id>"}`, 32 lowercase hexadecimal characters, looked up in `workspace` if given, else every loaded workspace, including sessions older than the newest 20 listed). Creation may include a stable `"request_id"` (1 to 128 ASCII letters, digits, `.`, `_`, `:`, `-`); a retry after a lost response returns the original session with `200`, even after restart. It cannot accompany `resume`. `201` for a new session, `200` for an existing one. Returns the session object. |
| `GET /v1/status` | `text/event-stream` of `event: status` snapshots of every session open in this process, in every loaded workspace: `{"sessions":[{"id","workspace","turn","turn_id","queued","approvals","tasks"}...]}`, sorted by workspace, then id. `turn` is `running`, the last finished turn's `ok`, `error`, or `canceled`, or `null` before the first turn; `turn_id` is the running turn's id, else the newest turn's; `queued` counts the turns that wait, including those restored after a restart that have not run yet; `approvals` counts approvals waiting for a decision; `tasks` counts queued or running sub-agent tasks. Each entry also carries `human_pending`, `reviewing`, `application_failed`, `auto_mode`, `approval_mode` and `approval_settings`, the approval state described in [Safety and tools](safety-and-tools.md). The current snapshot is sent on connect and again whenever it changes; there is no replay. The stream ends when the server shuts down. |
| `GET /v1/sessions?workspace=<path>` | List sessions: on-disk sessions merged with sessions currently open in this process, each flagged `open`, with `last_user_text` (at most 80 characters) and `modified` (RFC 3339). Without `workspace`, every loaded workspace; with it, that workspace only. |
| `GET /v1/sessions/{id}` | Return one session's info, re-opening it first when the server closed it for being idle (see [Session lifetime](#session-lifetime)). `404` if the session does not exist, or was closed by `DELETE`. |
| `PATCH /v1/sessions/{id}` | Rename an open session with `{"name":"dev"}`. `409 turn_active` while a turn is running. |
| `DELETE /v1/sessions/{id}` | Cancel any active turn, durably clear queued turns, close the session, `204`. This does not delete its history; the session is not re-opened by later requests. If queued-turn cancellation cannot be confirmed, nothing changes: the running turn is not cancelled, the queued turns stay queued, the session remains open and the response is `503 queue_not_persisted` or `503 queue_commit_unknown`. See [Session lifetime](#session-lifetime). |
| `DELETE /v1/sessions/{id}/permanent` | Permanently delete a session only when the JSON body is `{"confirm":"<id>"}` with the exact session id. Deletes its history, sub-agent transcripts, sidecars, and lease/queue state; this cannot be undone. Invalid or mismatched confirmation returns `400`, an unknown session returns `404`, busy or lease conflicts return `409`, and I/O failure returns `500`. |
| `POST /v1/sessions/{id}/archive` | Archive an idle session, as TUI `/archive` does: close it and move its file, with sub-agent transcripts, to the `archive/` directory beside it, returning `200 {"archived_path"}`. Timer, inbox, input, follow-up and turn sidecars are removed. The session leaves `GET /v1/sessions` and cannot be resumed by id. An unknown session returns `404`, busy or lease conflicts return `409`, and I/O failure returns `500` with the session left on disk and resumable. |
| `GET /v1/sessions/{id}/fork-points` | `{"fork_points":[{"entry_id","prompt"}]}`: the user prompts that start a turn, oldest first. Empty for a session with no file yet. |
| `POST /v1/sessions/{id}/fork` | Write a new session from this session's history before the turn that `{"before":"<entry_id>"}` starts, open it, and return it, `201`, with `prompt` (the text of that message) and `forked_from`. Without `before`, the copy keeps everything up to the last finished turn. The source session is not changed, and a running turn on it is left out. An optional stable `"request_id"` returns the original fork with `200` on retry, including after restart; it reopens the source from disk when needed. Reusing that id with another source or `before` returns `409 request_id_conflict`. `409 invalid_fork_point` when `before` is not a fork point or the session has no history yet. |
| `GET /v1/sessions/{id}/history?before_turn=<turn_id>` | Return the session's message history. With `before_turn`, return only the messages that existed when that turn started, so a client can replay a running turn's events from sequence `0` without showing its prompt and finished steps twice; `404` when the turn is no longer in memory (only the queued turns and the most recent started turn are) or has not started. |
| `POST /v1/sessions/{id}/approvals/message` | Restricted dialogue during an unapproved request: `{"text":"..."}`. Returns `null` when none waits, otherwise `{"text","queued"}`. A true `queued` asks the client to put the original message in its normal task queue. Never approves. |
| `POST /v1/sessions/{id}/approvals/{approval_id}` | Decide an elevated Bash command a running turn waits for: `{"decision":"allow"}`, `{"decision":"allow","always":true}` or `{"decision":"deny"}`. `always` also writes the command to `excluded_commands` and adds `"always":true` and a `followup` prompt to the response; `400` with `deny`, and `400 approval_always_failed` when the command cannot be excluded (the approval keeps waiting). `200 {"decision"}` for the first decision; `409 approval_decided` when it was already decided; `409 approval_failed` when the id is not waiting. See [Approvals inside a turn](servers-and-connectors.md#approvals-inside-a-turn). |
| `POST /v1/sessions/{id}/turns` | Start a turn: `{"text":"...","stream":true}`. An optional `input_id` (1 to 128 ASCII letters, digits, `.`, `_`, `:`, `-`) makes a retry safe: the same `input_id` in the same session returns the turn it already started while the server remembers it (its 256 most recent per session), and `409 duplicate_input` once only the transcript holds it, for example after a restart. It is unrelated to the `X-Request-Id` log-correlation header. An optional `image` carries base64 `data` and `mime_type` (`image/png`, `image/jpeg`, or `image/webp`); `text` may be empty when `image` is present. `"queue": true` queues the turn while another runs (see [Turn queue](servers-and-connectors.md#turn-queue)). The response header `Otto-Turn-Id` names the turn. `stream` defaults to `true` and returns a `text/event-stream` response starting at sequence `0`; `stream:false` waits for the turn to finish and returns its summary instead. An optional `origin` (`terminal`, `web`, or `chat:<platform>:<chat id>`) is the turn's origin for [`schedule`](safety-and-tools.md#schedule); it defaults to `web`, and an invalid value, or a chat platform that differs from the optional `channel` (`telegram`), is `400`. `409 turn_active` while a turn runs and `queue` is not set; `409 queue_full` with 16 turns queued or restored and waiting; `503 input_not_persisted` when a queued turn definitely was not saved; `503 input_commit_unknown` when it may have committed and must only be retried with the same `input_id`. |
| `POST /v1/sessions/{id}/image-turns` | Start an idle-only turn with `images`: an ordered array of 1–4 objects in the `image` format above (10 MiB decoded per image; request limit is four base64-encoded maximum images plus 1 MiB). `text` may be empty. Send `queue:false`; do not send `image` or set `queued_input:true`. Invalid attachments, queue requests and unsupported models return `400` before acceptance; a busy session returns `409 turn_active`. Streaming, turn IDs and summaries work as for `/turns`. Never retry `images` on `/turns`: older servers may silently run just the text. |
| `GET /v1/sessions/{id}/turns/{turn_id}` | Return a turn summary. The session's queued turns and its most recent started turn are retained. |
| `GET /v1/sessions/{id}/turns/{turn_id}/events?after=N` | Re-read a turn's event stream from sequence `N+1`; also honors the `Last-Event-ID` header. Answers for the session's queued turns, its most recent started turn, and every earlier turn whose events are still in the session's [turn event log](#turn-event-log), including turns that ran before a session eviction or a server restart. The stream of a turn that is no longer running ends after its last stored event. A queued turn's stream sends nothing until it starts. |
| `POST /v1/sessions/{id}/turns/{turn_id}/cancel` | Cancel the turn, `202`. A queued turn is removed only after its durable queue entry is removed; failure returns `503 queue_not_persisted` or `503 queue_commit_unknown` and leaves it queued. |
| `GET /v1/streams/sessions/{id}` | Read the events of all turns of a session as one stream, from an offset, in three modes (catch-up, long-poll, SSE). See [Session event stream](#session-event-stream). |
| `HEAD /v1/streams/sessions/{id}` | Return the stream's tail offset in `Stream-Next-Offset`, no body. |
| `GET /v1/streams/sessions/{id}/turns/{turn_id}` | Read the events of one turn as a stream that is closed when the turn's events are complete. Same request forms and responses as the session event stream. See [Turn event stream](#turn-event-stream). |
| `HEAD /v1/streams/sessions/{id}/turns/{turn_id}` | Return the turn stream's end offset in `Stream-Next-Offset`, and `Stream-Closed: true` when the stream is closed; no body. |
| `GET /v1/sessions/{id}/skills` | The session's loaded skill catalog: `{skills:[{name,description,location}]}`, where `location` is the skill directory. `404` for an unknown session. |
| `GET /v1/sessions/{id}/skills/{name}` | One catalog entry in the same shape; `404` for an unknown session or skill. |
| `GET /v1/sessions/{id}/skill-manager` | Authenticated, session-scoped management snapshot, including discovered disabled skills. Returns `{global_enabled,skills:[{skill:{name,description,contract,directory,path},enabled,loaded}]}`; `contract` is `null` or `{input,output}`. `global_enabled` reflects the latest persisted `skills.enabled` (default true), even for an empty inventory; row `enabled` is the per-skill preference, and `loaded` reflects the fixed current-session catalog. Discovery inventory remains available when globally disabled; no field implies hot reload. `404` for an unknown session; `500 skill_config_read_failed` if configuration cannot be read. |
| `GET /v1/sessions/{id}/skill-manager/{name}` | Read-only details: `{skill,body}`. `skill` has the same metadata shape as the list's row `skill`. Reads instructions through the confined skill loader, never executes them. Encode the skill name as one URL path segment. `404` for an unknown session; `400 skill_read_failed` for an unknown skill or a confined read failure. |
| `POST /v1/sessions/{id}/skills/{name}/enable` and `/disable` | Persist a skill's configured state through the shared configuration writer. Returns `{name,enabled,restart_required:true}`; restart the serving Otto process to apply it. Does not remove skill files or change the current session catalog. These writes require the same server authentication as other management routes; a failed write must not be shown as a confirmed state change. |
| `GET /v1/sessions/{id}/wake-replies` | The assistant text of this session's finished wake turns, as `{notices:[{id,text}],last}`. Pass `last` as `after` to read only newer replies; the 20 newest are kept. It also carries the one notice per root turn that says notifications are held because the token or active-time budget is used up (see [Turn budget](limits.md#turn-budget)). `otto acp --attach` reads it to send wake replies to its ACP client. |
| `POST /v1/sessions/{id}/compact` | Run one context compaction now, optionally with `{"focus":"..."}`, and return the compaction result (`noop:true` when there was nothing to compact). `409 turn_active` while a turn runs or is queued, or another compaction runs; `409 compaction_failed` when the compaction fails and the previous context stays in effect. Closing the request cancels the compaction. |
| `POST /v1/sessions/{id}/inputs` | Admit ordinary `{"text":"..."}` without model routing or implicit queuing. Returns `"steered"` when bound to the active run's next safe boundary, `"idle"` when the caller may explicitly start a new turn, or `"approval_pending"` while an approval owns input. Nonblank text is limited to 32,000 UTF-8 bytes. An optional `input_id` admits a retry once (`409 duplicate_input` after delivery). `503 input_not_persisted` when the guidance definitely was not saved and was not accepted; `503 input_commit_unknown` when it remains queued but crash durability is uncertain, so retry only with the same `input_id`. |
| `POST /v1/sessions/{id}/tasks/steer` | Explicit steering endpoint. It returns `{id,text,status:"queued",input_id}` immediately, so clients display the exact guidance while it waits for the next safe boundary. An optional `input_id` returns the same message for a retry while it is queued and `409 duplicate_input` after delivery; `503 input_not_persisted` when it definitely was not saved; `503 input_commit_unknown` when it remains queued but crash durability is uncertain, so retry only with the same `input_id`. |
| `GET /v1/sessions/{id}/tasks/steer` | Lists transient steering items and their `queued`, `delivered`, `withdrawn`, or `discarded` status for the active run. |
| `DELETE /v1/sessions/{id}/tasks/steer/{message_id}` | Withdraws exactly one still-`queued` steer. Delivered guidance is append-only session history and cannot be removed; a non-queued or unknown item returns `409 task_steer_withdraw_failed`. If durable withdrawal fails, guidance remains queued and the response is `503 input_withdraw_not_persisted` or `503 input_withdraw_commit_unknown`. |
| `POST /v1/sessions/{id}/tasks/steer/interrupt` | Stops the running provider or tool call and delivers every `queued` steer inside the current turn, which then continues with the next model call. No body. Returns `{"queued_guidance": N}`, the number of messages delivered. The stopped tool call is recorded `cancelled`; the remaining tool calls of that response are settled `not_started`; a stopped model call appends no assistant message. The stream carries `step_interrupted` before the delivered `user_message` frames. `409 no_queued_guidance` when the active run has nothing queued or no turn runs; `409 approval_pending` while an approval waits. |
| `POST /v1/sessions/{id}/tasks/control` | Interpret `{"text":"...","channel":"telegram"}` (`channel` optional, `telegram`) using the restricted control dialogue. Returns null if no active dialogue applies, otherwise `{"text","queued"}`. `queued:true` means the caller must submit the original message as a queued turn; this route does not itself admit a follow-up. `409 task_control_failed` reports routing failure. |
| `GET /v1/sessions/{id}/context` | Return what the next provider request contains: model, context window, compaction threshold, estimated and last reported input tokens, and sections of items with estimated tokens and text. Each item has `position`, its index in request order (system prompt parts, tool definitions, messages); it is absent for the previous turn's recall in `sections`, which the next request does not contain. `last_sent`, absent before the first request, has the `sent_at` time (Unix ms) and the `sections` of the last ordinary request this session handed to the provider, after provider hooks and the redaction guard; its request-local memory message is in the `memory` section with its position. `not_in_request`, absent when the session has no readable session file, lists the session messages on the active path whose text the next request does not contain: `items` in session order with `label`, `tokens`, `reason` (`summarized`, `user_message_truncated`, `user_message_dropped` or `projected`) and `text` (`null` when it was left out for size; the report keeps at most 8 MiB of text, newest first), and `carried_user_messages`, the count of summarized user messages whose full text is in the summary and that are not listed. It is compared with the next request, not with `last_sent`. `409 context_unavailable` when the redaction boundary is closed. |
| `GET /v1/sessions/{id}/trace` | Return the session's turns, provider requests, tool calls, compactions and sub-agent tasks as nested spans with start and end times, status, provider timing and token usage. The JSON holds no message or result text; tool labels carry an argument preview of at most 60 characters and sub-agent labels the first 40 characters of the task description. `404` for an unknown session; `409 trace_unavailable` when the redaction boundary is closed, the session has no file (`--no-session`), or the session file cannot be read. |
| `GET /v1/sessions/{id}/trace/{span_id}` | Return the text of one span from the trace as titled sections: a turn's `input`; a provider request's `input`, `request` (token estimates) and `reply`; a tool's `arguments` and `result`; a compaction's `summary`; a sub-agent's `prompt` and `result`. Empty sections are omitted. The text is the session content as stored, which the agent redacts before writing it. `404` for an unknown session or span; `409 trace_unavailable` as above. |
| `POST /v1/sessions/{id}/model` | With `{"model":"<provider>/<model_id>"}`, rebuild the session on that model and return the session; it makes no model request and never writes the configuration file, so other sessions and the next start keep their model. `400` for a missing, empty, malformed or unknown selector; `409 turn_active` while a turn runs, or `409 model_switch_unavailable` when the session withholds dynamic content or policy forbids a dynamic model. `/v1/sessions/{id}/profile` and `/v1/config/profiles*` are removed and return `404`. |
| `POST /v1/sessions/{id}/thinking` | With `{"thinking":"<level>"}` (`unset`, `default`, `low`, `medium`, `high`, `xhigh` or `max`), rebuild the session with that thinking level and return the session; it makes no model request and never writes the configuration file. `400 invalid_thinking` for bad JSON, an empty or an unknown level; `409 turn_active` while a turn runs, or `409 model_switch_unavailable` when the session withholds dynamic content or policy forbids a dynamic model. |
| `GET /v1/config/providers` | Return `{"default_model","providers":[...]}`. Each provider has `name`, `type`, `builtin`, the optional `base_url`, `api_key_env`, `api_version` and `workspace_id_env`, and `models`, a list of `{model_id, selector, default, thinking?, context_window?, compaction_window?}`. Built-in providers are always listed. API keys appear only as environment variable names. |
| `GET /v1/config/providers/{name}` | Return one provider in the same shape; `404 provider_not_found`. |
| `GET /v1/config/models?provider=<name>` | Query the provider's model catalog: `{"provider","models":[ids]}`. `501 models_unsupported` for `chatgpt`, `400 invalid_provider` for an unsupported provider type, `400 api_key_unavailable` when the key variable is unset, `404 provider_not_found`, `502 models_failed` when the endpoint request fails. |
| `POST /v1/config/changes` | Prepare an approval-gated change to the user configuration. Body `{"kind":...}` with `set_default_model{model}`, `set_provider{provider,type,base_url?,api_key_env?,api_version?,workspace_id_env?}`, `set_provider_field{provider,field,value}`, `remove_provider{provider}`, `set_model{model,thinking?}`, `set_model_field{model,field:"thinking",value}` or `remove_model{model}`. Returns `{"id","expires_in_seconds","operation","target","field"?,"diff"}`; the preview holds no API-key values. `400 invalid_provider`, `invalid_field` or `invalid_change`; `409 model_in_use` when `default_model` or `approval.reviewer_model` selects the target. A prepared change is confirmed with `POST /v1/config/changes/{id}` (`404` unknown or used id, `409` configuration changed since the preview, `410` expired; a restart is required afterwards) or cancelled with `DELETE /v1/config/changes/{id}` (`204`). |
| `GET /v1/sessions/{id}/tasks` | List the session's sub-agent tasks in creation order. |
| `GET /v1/sessions/{id}/tasks/observer` | Read a bounded snapshot of the current parent's live and recorded children for the TUI observer. Returns `{tasks:[{row,entries,missing}],truncated}`; `truncated:true` indicates that only recent tasks are included. Entry tails are bounded and contain visible assistant text and tool activity, not reasoning. Uses ordinary session/workspace access checks, grants no task-control or approval authority, and requires no extra configuration. |
| `GET /v1/sessions/{id}/tasks/{task_id}` | Return one task plus its child session's history. |
| `POST /v1/sessions/{id}/tasks/{task_id}/cancel` | Cancel a running task and return it. `409 task_done` if it already finished. |
| `GET /v1/tasks?status=&workspace=&parent_session=&limit=&before=` | List recorded sub-agent tasks from `~/.otto/tasks.db`, from any session and any Otto process, newest first by `created_at`. `status` is `queued`, `running`, `succeeded`, `failed`, `canceled`, or `interrupted`; `workspace` is an exact path; optional `parent_session` selects one parent session; `limit` defaults to 100 and is capped at 500; `before` is the `next_before` cursor of the previous page (empty when there are no older rows). Each task carries `cancelable: true` only when this server has its parent session open and the task is queued or running. |
| `GET /v1/tasks/{parent_session}/{task_id}` | Return one recorded task under `task`, its child transcript as `history`, and `transcript_missing: true` (with an empty `history`) when the transcript file is absent or unreadable. `404` for an unknown task. |
| `GET /v1/sessions/{id}/timers` | List the session's outstanding timers, soonest first: `id`, `fire_at`, and `message`. |
| `POST /v1/sessions/{id}/timers/{timer_id}/cancel` | Cancel one outstanding timer and return it. `404` if no timer has that id. |
| `POST /v1/schedule/claim` | Body `{}`. Claims up to 10 due [`schedule`](safety-and-tools.md#schedule) items with origin `web` for 120 s and returns `{"items":[{"id":"s7","due_at":<unix ms>,"text":"..."}]}`; a claimed item is not returned again until the claim expires. `503 schedule_unavailable` when `~/.otto/schedule.db` could not be opened. |
| `POST /v1/schedule/{id}/delivered` | Body `{"due_at":<unix ms>}` from the claim. Records the delivery and returns `{}`, also when it was already recorded. `404` for an id that is not `s<n>`, `400` for a bad body, `503` as above. |
| `POST /v1/sessions/{id}/local-commands` | Run a local command such as `/remember` without a model turn, see [Local command history](memory-and-extensions.md#local-command-history). |
| `GET\|PUT /v1/sessions/{id}/approval-mode`, `GET\|PUT /v1/sessions/{id}/approval-policy`, `GET /v1/sessions/{id}/approval-events`, and `/v1/approvals*` | Approval mode, policy, event history and the shared approval queue, see [Safety and tools](safety-and-tools.md) and [Approvals inside a turn](servers-and-connectors.md#approvals-inside-a-turn). |
| `GET /v1/sessions/{id}/deliveries/{approval_id}` | Result of a cross-workspace delivery, see [Cross-workspace deliveries](servers-and-connectors.md#cross-workspace-deliveries). |
| `GET /v1/sessions/{id}/mcp` | List the session's MCP servers and their connection state, in configuration order. |
| `POST /v1/sandbox/reload` | Re-read `[sandbox]` and apply it to every loaded workspace; `409` while any session in any loaded workspace has a turn in flight, or `409 sandbox_reload_failed` when any workspace's reload fails; `501` when the process has no reloadable sandbox. With one loaded workspace, returns the sandbox object now in effect, as before; with more than one, the startup workspace's sandbox fields stay at the top level and an added `workspaces` array carries each workspace's own `{"workspace", "sandbox", "error"}` (`sandbox` and `error` are mutually exclusive). A `summary` warning about cleanup of the previous sandbox is an applied replacement, not a conflict. The optional `excluded_commands` string array lists effective unconfined command rules (empty means none, absent means not reported). The sandbox object carries the optional arrays `inert_read_paths` (`read_paths` entries not below any denied path) and `skipped_deny_paths` (built-in denylist entries that contain a writable root); each is present only when non-empty. |
| `POST /v1/sessions/{id}/sandbox/changes` | Write one `[sandbox]` change to the serve process's configuration file and reload every loaded workspace: `{"change":"allow_read_path"\|"network"\|"exclude_command","value":"..."}`. A read path is resolved to an absolute, symlink-free path first. `200` returns the sandbox object as `POST /v1/sandbox/reload` does, plus `change_summary`, `config_path` and `followup` (the prompt that makes the model retry a refused command; `null` for `network deny`). `400 invalid_sandbox_change`; `404` unknown session; `409 turn_active` while any session has a turn in flight; `409 sandbox_change_failed` (for example the path is already readable, or the reload failed and the change was rolled back); `409 sandbox_reload_failed` when another workspace fails to reload; `501` without a reloadable sandbox. |
| `GET /v1/info` | Process-level static info: workspace, `provider` (provider name), `provider_type`, `model` (model ID), sandbox summary, and `models`, the configured selectors (`<provider>/<model_id>`). |
| `GET /v1/usage?session_id=<id>` | Aggregate persisted provider token usage across all sessions, or one session when `session_id` is set. |
| `GET /v1/usage/daily?days=30&session_id=<id>` | Return zero-filled daily usage and range totals for 1 to 365 UTC days. `session_id` is optional. |
| `GET /v1/openapi.yaml` | The OpenAPI 3.1 document for this API. |
| `GET /healthz` | `{"status":"ok","sessions_open":N}`. |

A turn keeps running after its client disconnects; `POST .../cancel` is the
only way to stop it.

For session creation and fork, choose a new `request_id` for each intended
command and keep it when retrying. The id is scoped to the workspace and
command type and is separate from the `X-Request-Id` logging header. A retried
creation returns the original result while that session still exists. An
idempotent creation writes its session file before acknowledging the request;
ordinary creation still writes the file on first use.

### Session lifetime

The server keeps only the sessions in play. A session with no request, turn
start, or turn end for `[server].session_idle_timeout` (default `"30m"`) is
closed, and when more than `[server].max_open_sessions` (default `64`) sessions
are open the least recently used ones are closed first; the sweep runs once a
minute. A setting of `"0"`, or `0` for the cap, turns that rule off. Both are on
by default and are read at startup. Busy sessions are never closed,
whatever their age or the count: a running or queued turn, a compaction, a
waiting approval, an unfinished sub-agent task, or an undelivered notification
keeps a session open.

Closing a session this way is invisible to a client. The session keeps its file,
its history, and its saved queued turns, and the next request that names it —
`GET /v1/sessions/{id}/history`, `POST /v1/sessions/{id}/turns`, any other
session route — re-opens it from disk and answers as before. An eviction drops
what the server held in memory about the session's most recent turn: its
summary, so `GET /v1/sessions/{id}/turns/{turn_id}` answers `404` afterwards,
and, for a session without a file, its events. The events of a session with a
file stay readable from its [turn event log](#turn-event-log). A session older than
the last 1024 evictions is treated as one that was never opened: it answers
`404` until a client opens it with `POST /v1/sessions` and `{"resume":"<id>"}`.
`GET /v1/sessions` still lists a closed session with `"open": false`, and
`/healthz` counts only the open ones.

`DELETE /v1/sessions/{id}` is not an eviction: it closes the session for good,
and no later request re-opens it. Use `POST /v1/sessions` with
`{"resume":"<id>"}` to open it again.

### Turn event log

For a session with a file, `otto serve` writes the events of every turn it runs
to `<session-id>.events/` beside the session file, one file per started turn
(layout and recovery: [Turn event log files](sessions.md#turn-event-log-files)).
The event routes read these files, so a turn's events survive a session
eviction, a server restart and a takeover of the session by another host.

- An event reaches readers after it was written and `fsync`ed, not when it was
  emitted. Readers therefore never receive an event that a host loss can
  remove.
- A turn that the previous process did not finish ends with a `turn_end` event
  of status `interrupted`, written when the session is opened again.
- A session without a file (`--no-session`) and a turn that is canceled while
  queued keep their events in memory, as before.
- The summary of a turn (`GET .../turns/{turn_id}`) is kept in memory only.
- A session is not evicted while a finished turn still has events waiting to
  be written. Archiving or deleting a session waits up to 5 s for them and
  answers `409 session_busy` after that.

Two `[server]` settings control the log. Both are read at startup.

| Setting | Default | Meaning |
| --- | --- | --- |
| `event_sync_interval` | `"50ms"` | A duration. The shortest time between the starts of two `fsync` calls for one turn; events emitted in between are written together by the next one. A larger value means fewer `fsync` calls and a later delivery of each event to readers (up to the interval plus the time one `fsync` takes). The last events of a turn, including `turn_end`, are written without waiting for the interval. `"0"` sets no minimum: the next write starts as soon as the previous one returned. A negative value is a configuration error. |
| `event_retention` | `"168h"` | A duration. How long the events of a finished turn are kept, measured from the modification time of the turn's file. It is applied when a turn starts in that session: older files are deleted, never the newest one. Afterwards the event route answers `404` for a deleted turn. `"0"` keeps every turn's events until the session is deleted or archived. A session that starts no further turn keeps its files. A file that cannot be deleted is kept, the server logs `event_log_retention_failed`, and the next turn tries again. A negative value is a configuration error. |

When writing the log fails (a failed write or `fsync`, more than 8 MiB of
events waiting to be written, or a turn's file reaching 256 MiB), the turn
continues and its result is recorded in the session file as usual, but no
further event of that turn reaches readers and open event streams of that turn
end. The server logs `event_log_failed` once for the turn. The next turn
writes a new file.

### Session event stream

`GET /v1/streams/sessions/{id}` returns the events in the session's
[turn event log](#turn-event-log) as one stream across turns: every event of
every retained turn, in the order the turns ran, each event one JSON object of
the shape described under [Events](#events). A client that keeps the offset of
its last response receives every event once, also across a lost connection, a
session eviction and a server restart.

The route implements the read operations of the
[Durable Streams protocol](https://github.com/durable-streams/durable-streams/blob/main/PROTOCOL.md)
(sections 5.5 to 5.8), so a client library for that protocol can read it. Otto
is the only writer: the protocol's create, append, close and delete operations
are not served, and other methods on the path answer `405`.

An offset is an opaque string of 33 characters. Use only offsets a response
returned, plus two fixed values: `-1` (or no `offset`) is the oldest retained
event, `now` is the current end of the stream. Offsets compare as strings in
stream order and stay valid until the turn they point into is deleted by
`[server].event_retention`.

Every response carries `Cache-Control: no-store` and
`X-Content-Type-Options: nosniff`.

| Request | Response |
| --- | --- |
| `GET ?offset=<offset>` (catch-up) | `200`, a JSON array of the events from the offset, at most 1 MiB of events; `[]` at the end of the stream. Headers: `Stream-Next-Offset` (pass it as the next `offset`), `Stream-Up-To-Date: true` when the response reaches the end of the stream (absent when more events remain), and `ETag`. A request whose `If-None-Match` equals that `ETag` answers `304`. `offset=now` answers `[]` with the end offset and no `ETag`. |
| `GET ?offset=<offset>&live=long-poll[&cursor=<cursor>]` | Events after the offset exist: `200` as for catch-up, plus `Stream-Cursor`. Otherwise the request waits up to 30 s for an event to be written and then answers `200` with it, or `204` with `Stream-Next-Offset`, `Stream-Up-To-Date: true` and `Stream-Cursor`. Pass the last `Stream-Cursor` as `cursor` on the next request. |
| `GET ?offset=<offset>&live=sse` | `200`, `text/event-stream`. For each batch of events one `data` event (a JSON array, one event per `data:` line) followed by one `control` event `{"streamNextOffset":"...","streamCursor":"...","upToDate":true}`; `upToDate` is present only when the batch reaches the end of the stream. A connection that starts at the end of the stream receives one `control` event at once. The server closes the connection 60 s after it started; reconnect with the last `streamNextOffset`. |
| `HEAD` | `200`, `Content-Type: application/json`, `Stream-Next-Offset` with the end offset, no body. |

- An event is in the stream after it was written and `fsync`ed, as for the
  turn event route.
- The stream of a session is never closed: `Stream-Closed` and `streamClosed`
  are not sent. The end of a turn is its `turn_end` event; the
  [turn event stream](#turn-event-stream) of one turn is closed at that point.
- A session without a file (`--no-session`) has no stream: `404`. A session
  that has not run a turn yet has an empty stream.
- `If-None-Match` is honored on catch-up requests only.
- Waiting requests (long-poll, SSE) do not keep a session open. When the
  session is evicted while a request waits, the request ends at its 30 s or
  60 s limit and the next request re-opens the session. When the server shuts
  down, a waiting long-poll answers `204` and an SSE connection ends.
- Errors: `400 invalid_offset` (not an offset a response returned, or beyond
  the end of the stream), `400 bad_request` (unknown `live` value, or `live`
  without `offset`), `404 not_found`, `410 offset_expired` (the offset points
  into a turn that retention deleted; start again from `-1`).

```bash
# All retained events, then follow new ones
curl -s -D - --unix-socket ~/.otto/otto.sock 'http://otto/v1/streams/sessions/<id>?offset=-1'
curl -N --unix-socket ~/.otto/otto.sock 'http://otto/v1/streams/sessions/<id>?offset=<Stream-Next-Offset>&live=sse'
```

### Turn event stream

`GET /v1/streams/sessions/{id}/turns/{turn_id}` is the
[session event stream](#session-event-stream) restricted to one turn: the same
offsets, request forms, headers, limits and errors. `-1` (or no `offset`) is
the turn's first event and `now` is the end of the turn's events so far. An
offset of another turn answers `400 invalid_offset`.

Unlike a session stream, a turn stream is closed. It is closed when the last
event of the turn is `turn_end`, or when a later turn of the session has
written events. After that nothing is added to it, and a client that reads to
the end is told so:

| Request at the end of a closed stream | Response |
| --- | --- |
| Catch-up | `200` with `Stream-Closed: true` and `Stream-Up-To-Date: true`: on the response that returns the last events, and on a `[]` response at the end. Not on a response that leaves events unread. |
| `live=long-poll` | `204` at once with `Stream-Closed: true`, `Stream-Up-To-Date: true` and no `Stream-Cursor`. A `200` that returns the last events carries `Stream-Closed: true` and no `Stream-Cursor` as well. |
| `live=sse` | A last `control` event `{"streamNextOffset":"...","upToDate":true,"streamClosed":true}` without `streamCursor`, then the server ends the connection. Do not reconnect. |
| `HEAD` | `Stream-Closed: true`. |

The `ETag` of a response that carries `Stream-Closed: true` ends with `:c`, so
`If-None-Match` with the value from before the closure answers `200`.

- A stream exists from the moment the turn's first event is written. For a
  turn that is queued or has just started, a request waits up to 5 s for that
  and then answers `404`.
- `404` also answers for a turn without stored events: a session without a
  file, a turn canceled while queued, and a turn whose events
  `[server].event_retention` deleted.
- When [writing the log fails](#turn-event-log) for a turn, its stream stays
  open and returns no further events. It is closed when the next turn of the
  session writes its first event, or when the session is opened again after an
  eviction or a restart, which adds a `turn_end` event of status
  `interrupted`.

```bash
# Follow one turn from its first event until the server ends the stream
curl -N --unix-socket ~/.otto/otto.sock 'http://otto/v1/streams/sessions/<id>/turns/<turn_id>?offset=-1&live=sse'
# Is the turn's stream closed?
curl -s -I --unix-socket ~/.otto/otto.sock 'http://otto/v1/streams/sessions/<id>/turns/<turn_id>'
```

### Session object

```json
{
  "id": "...",
  "name": "dev",
  "workspace": "...",
  "provider": "...",
  "provider_type": "...",
  "model": "...",
  "thinking": "...",
  "context_window": 0,
  "usage": {
    "input_tokens": 0,
    "output_tokens": 0,
    "cached_input_tokens": 0
  },
  "context_input_tokens": 0,
  "sandbox": {
    "mode": "...",
    "network": "...",
    "bash_available": true,
    "summary": "..."
  },
  "auto_mode": false,
  "approval_mode": "...",
  "approval_settings": {},
  "turn": { "id": "...", "trigger": "user", "status": "..." },
  "forked_from": { "session_id": "...", "entry_id": "..." },
  "plan": [{ "text": "...", "status": "in_progress" }],
  "local_commands": []
}
```

`auto_mode`, `approval_mode` and `approval_settings` report the session'''s approval state ([Safety and tools](safety-and-tools.md)). `local_commands` lists the receipts of local commands ([local command history](memory-and-extensions.md#local-command-history)). `recorded_usage` is described under [Observability](#observability). `plan` is the [session plan](servers-and-connectors.md#session-plan), omitted when there is none.

`forked_from` is present only on a fork: the source session and the user
message the fork stops before (`entry_id` is absent for a fork of the whole
history).

`usage` totals the whole session, including the tokens a sub-agent task
reported when it finished: the notification that carries them is part of the
session history, so the totals survive resume, `--attach` and forks.

`turn` is `null` when no turn has run yet on this session. `trigger` is
`user` for a turn started by `POST .../turns`, `task` for one the server
started to deliver a finished sub-agent task or another notification, and
`recovery` for one that resumes a turn interrupted when the previous Otto
process stopped. The session object
never includes the session's file path; the session ID is the handle used by
every endpoint.

### Turn summary

```json
{
  "id": "...",
  "trigger": "user",
  "status": "ok",
  "error": "",
  "text": "...",
  "usage": { "input_tokens": 0, "output_tokens": 0, "cached_input_tokens": 0 },
  "usage_present": true,
  "started_at": "...",
  "finished_at": "..."
}
```

`status` is one of `queued`, `running`, `ok`, `error`, or `canceled`. `error` is omitted
unless `status` is `error`; `finished_at` is omitted while the turn runs.

### Events

Each SSE frame carries `id: <sequence>`, `event: <name>`, and a JSON `data:`
payload. Event names are the `agent.Event` type names: `agent_started`,
`text_delta`, `reasoning_delta`, `tool_call_started`, `tool_call_finished`, `provider_usage`,
`provider_retry`, `provider_api_call`, `approval_changed`, `compaction_planned`, `compaction_started`, `compaction_completed`,
`compaction_warning`, `memory_warning`, `agent_finished`, and `agent_error`,
plus `notification` when a sub-agent task finishes, `plan_updated` after a
tool call changes the [session plan](servers-and-connectors.md#session-plan), carrying the whole plan as
`steps: [{text, status}]` (empty when it was cleared), and `step_interrupted`
when `POST .../tasks/steer/interrupt` stopped the running step, carrying
`queued_guidance: N`, the number of `user_message` frames that follow before
the turn continues. `reasoning_delta` carries
`text` like `text_delta`. `provider_retry` carries
`retry: {attempt, max_attempts, delay_ms, reason, interrupted_output}`.
`interrupted_output` defaults to false for older events; true marks the preceding
partial response as interrupted, so consumers must separate it from the next
attempt and discard unfinished buffers. `attempt` is the
1-based attempt about to start and `reason` is an HTTP status such as
`HTTP 503`, `connection interrupted`, `request timeout`, `stream read timeout`,
or `model output idle timeout`;
it never contains the response body.

A `notification` carries `task_id`, `text`, `usage` and `usage_present` for the
finished task, exactly like `provider_usage`; `cached_input_tokens_present`
says whether every provider report behind that `usage` carried the cached
breakdown, and is absent when the notification carries no usage.

The last frame of a turn is `turn_end`. It carries `status` (`ok`, `error`,
`canceled` or `interrupted`) and, for `error`, the redacted `error` text.
`interrupted` is written for a turn that the previous server process did not
finish (see [Turn event log](#turn-event-log)); a turn summary never has that
status, because the summary of such a turn is no longer in memory.

### Input source claims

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

### Input identity and control dialogue receipts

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

### Errors

An error body has the shape `{"error":{"code":"...","message":"..."}}`.
Status codes:

| Status | Meaning |
| --- | --- |
| `400` | Empty or missing turn text, or an invalid JSON body. `invalid_offset`: a [session event stream](#session-event-stream) offset that no response returned. |
| `401` | Missing or invalid bearer token (TCP listener only). |
| `403` | `forbidden`: the client may not perform this operation. The owner, the only caller today, never receives it. Workspace routes also answer `403` for a directory outside the admitted workspaces. |
| `404` | Session, turn or task not found. |
| `410` | `offset_expired`: a [session event stream](#session-event-stream) offset points into a turn whose events were deleted. |
| `409` | `turn_active`: a turn is running or queued, or a compaction is active, on this session. `queue_full`: 16 turns are already queued. `approval_decided` and `approval_failed` name the approval conflicts. `compaction_failed`, `sandbox_reload_failed`, and `task_done` name the other conflicts. |
| `500` | Internal error. The response body is a fixed `internal error` message; details go to the server log only. |

### Observability

Each normal provider response, compaction summary, and sub-agent provider
response appends a content-free row to `~/.otto/usage.db`. The row contains
time, workspace/session/task identifiers, provider/model (the model column stores the selector), usage
presence, and token counts; it never contains prompts, response text, tool
arguments, or tool output. Collection, SQLite storage, and the HTTP/UI query
path are separate boundaries.

Session detail can include `recorded_usage`, scoped to both workspace and
session. Its `main`, `children`, `other` and `total` are input/output pairs
from one ledger read; `cached_input_tokens` is nullable. Native `t<digits>`
child IDs are grouped together across all their recorded calls. Named internal
callers are not children. The field is absent without reported rows or when
storage is unavailable. Legacy transcript `usage` is unchanged.

`GET /v1/usage` returns all recorded totals; pass `session_id` to restrict the
query. `cache_hit_rate` is the weighted ratio
`cached_input_tokens / input_tokens`. Input includes ordinary input, cache reads
and cache writes. Claude reports these separately; Otto normalizes their sum
before context accounting and display. A missing cache-read breakdown makes
`cached_input_tokens` and `cache_hit_rate` unknown (`null`), not zero.

`cache_write_input_tokens` counts newly cached input; `cache_write_1h_input_tokens`
is its one-hour subset. They are optional in provider/turn `usage` values and
nullable in aggregate/daily results. Each aggregate is known only when every
reported usage contributing to it supplies that counter. Old records remain
unknown; an explicit zero stays known. Database upgrades add nullable columns
without rewriting session history or inventing historic cache counts.
Pi sessions retain writes in `cacheWrite`/`cacheWrite1h`, with exact optional
presence in Otto details. Monetary amounts are not calculated from these totals;
read and write tokens have different prices, and failed/canceled calls may
provide no usage.

`GET /v1/usage/daily` returns the same metrics grouped by UTC date and fills
days without provider calls with zeroes.

Otto logs one line per HTTP request, turn, provider request, and tool call.
See [Logs, metrics, and request correlation](observability.md#logs-metrics-and-request-correlation)
for the events and their fields.

### Sub-agent task records

Every sub-agent task started by the `agent` tool is recorded in
`~/.otto/tasks.db` (SQLite, file mode `0600`), one row per task, keyed by
parent session and task id. Otto writes the row when the task is queued and
again when it starts, after each provider step and tool call, and when it
finishes. Each Otto process writes only its own tasks; `/agents` and `GET /v1/tasks` read every process's rows.

A row holds the workspace, the parent session id and file (for a
`--no-session` parent, the id is `memory:<pid>:<process start time>` and the
file is empty), the agent, name, description, model, and context mode, the
status and its timestamps, step and tool-call counts and the last tool,
input, output, and cached tokens, the child transcript path, the owning
process id and start time, and the first 64 KiB each of the prompt, the
result, and the error. These texts are stored in plaintext, like the session
files that already hold them in full. Nothing is sent off the machine, and
rows are never pruned.

A queued or running row whose owning process has exited (or whose process id
now belongs to a different process) is shown as `interrupted`; the stored row
is not changed.

If `tasks.db` cannot be opened, or its schema version is not 2, the version
this build writes (a different Otto version wrote it; delete the file to start
fresh), Otto prints one warning at
startup and runs without recording. A write error later in the process stops recording for that
process without output. Neither affects the task.

`agent_send` messages and `agent_report` calls are not rows in `tasks.db`. If
the child receives an `agent_send` message, it is written into that child's
transcript as parent-message context when the child reaches the next normal
notification checkpoint; until then it waits in the child's pending-message
file (see [Sessions](sessions.md#sessions)).

### Agent server shutdown

`otto serve` shuts down on `SIGINT` or `SIGTERM`: it stops accepting new
requests, cancels every active turn and compaction, closes every session,
removes the socket file (socket mode), and exits `0`. When an open session
holds a lease, `SIGTERM` first moves every open session as described in
[Continuing a session on another host](sessions.md#continuing-a-session-on-another-host),
and a second `SIGTERM` exits at once; without a lease a second `SIGTERM` has
no effect.

### Examples

```bash
curl -s --unix-socket ~/.otto/otto.sock -X POST http://otto/v1/sessions -d '{}'
curl -N --unix-socket ~/.otto/otto.sock -X POST http://otto/v1/sessions/<id>/turns -d '{"text":"list files"}'
curl -s --unix-socket ~/.otto/otto.sock -X POST http://otto/v1/sessions/<id>/turns/<turn_id>/cancel

# TCP listener; TOKEN is the value printed at startup
curl -s -H "Authorization: Bearer $TOKEN" -X POST http://127.0.0.1:8787/v1/sessions -d '{}'
curl -s -H "Authorization: Bearer $TOKEN" -X POST http://127.0.0.1:8787/v1/sessions/<id>/compact -d '{}'
```

### Not supported

- CORS on the TCP listener; a browser page on another origin cannot call the
  API directly. Client certificates and certificate reload without a restart.
- Authentication on the Unix socket beyond file permissions (owner-only
  directory and socket modes); there is no peer-uid check. More than one
  token, or a token with less than the host user's authority.
- Streaming compaction progress; `POST .../compact` returns only the result.
- A summary for a turn that is no longer in memory.
- On the [session](#session-event-stream) and [turn](#turn-event-stream)
  event streams: the Durable Streams create, append, close and delete
  operations.
- SSE heartbeats.
