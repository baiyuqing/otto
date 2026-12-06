# Sessions and context

[User manual](../user-manual.md)

## Sessions

Otto writes append-only JSONL in the **Pi session format version 3**, compatible
with the public session format and `SessionManager` API in Pi 0.84.3. Otto
keeps its own storage root, separate from Pi:

```text
~/.otto/sessions/<workspace-key>/<session-id>.jsonl
```

### Seven-day history retention

Normal and manually archived histories expire after **168 hours of inactivity**.
The parent and its child journals form one family: recent activity in a child
keeps the parent, and a running writer protects the family. Merely listing or
reading an idle history does not restart the clock. An expired history cannot
be resumed, even between cleanup passes. Archiving is not a backup; export any
history you need to keep before upgrading.

**Shared session directories:** stop every Otto instance that can access the
same session root, upgrade all of them, and only then restart them. Do not run an
older binary on that root afterward: it does not honor the new deletion claim.
The first startup may permanently remove histories already older than seven days.

The local TUI, REPL, server and stdio ACP check their session root at startup
and again one minute after each completed pass. If Otto is stopped, files may
remain on disk until the next pass. Cleanup never assumes an unknown owner is
dead merely because its heartbeat is old. Ambiguous ownership, unexpected files
or a split family are left alone rather than deleted. This policy concerns the
session history, not saved memories, exports or backups.

For record types, payloads and model-context visibility, see the
[Session JSONL reference](#session-jsonl-reference). The lifecycle sections below
cover opening, archiving, forking and recovering sessions.

### Session credential redaction

New session content is protected by default with local, best-effort credential
detection in addition to known-value secret replacement. This covers recorded
user/model text, reasoning, tool arguments/results, compaction summaries and
selected task/hook records in parent and child transcripts. Pending-input
mailbox sidecars sanitize the disk copy while keeping the live queue intact.

Recognized forms include common cloud access keys, OAuth client secrets,
credential/password fields, bearer/basic authorization, private-key blocks,
credential-bearing connection URLs and DSNs, English BIP-39 wallet phrases
with valid checksums, and Bitcoin WIF keys. Public wallet addresses and arbitrary
hashes are not automatically removed. Detection runs offline and adds no
runtime dependency. See the [rules and provenance](../development/credential-detection.md).

Recording sanitation never substitutes sanitized arguments into live tool
calls. Live execution uses the original arguments subject to the placeholder
validation below. Resuming restores the sanitized text, so
removed credentials cannot be recovered from history. Calls whose recorded
arguments contain redaction markers are not automatically replayed after a
crash. Existing logs are left as they are.

Model-bound tool results carry an `otto_redaction` notice when content was
hidden: `status="partial"` means some content remains visible; `status="withheld"`
means only placeholders remain. Fixed reasons distinguish credential detection,
personal data and previously redacted/mixed content. These annotations are added
only to the provider-bound copy: live tool output and its JSON formatting are not
wrapped or annotated, and new notices are not appended to session history.

Internal private-use markers (`U+E000` through `U+E03F`) and typed personal-data
placeholders such as `<EMAIL_1>` represent withheld content. They are not source
text or evidence that a search found nothing. The system prompt tells the model
to use surrounding non-sensitive context, never reconstruct hidden content with
encodings or character codes, and explain when withholding blocks progress.
`grep`, `find`, `read`, `ls`, `edit`, `write` and `bash` reject placeholder-bearing
arguments before execution with `redacted_input`; hook rewrites are checked too.
Use fresh non-sensitive context instead of copying a placeholder into a command,
path, search or edit. A genuine zero-match `grep` returns `No matches.`

The heuristic preserves public API-key environment references and unquoted,
semicolon-terminated source calls containing only names/references, for example
`let mut api_key = String::new();`. Quoted values and arbitrary identifiers remain
subject to credential detection. Registered secret values still take precedence,
including when a secret happens to equal one of those source expressions or
public names. Existing recorded placeholders are not restored automatically.

Session JSONL is still plaintext. This is not complete secret detection:
unknown formats, encoded/transformed values, non-English wallet phrases,
images/binary wallet files and business-confidential prose may remain.
Approval content retains its [scanning exception](safety-and-tools.md).
Streaming terminal/client output, command-output overflow files, reminder
storage, task databases, generated reports and other tool-created files do not
gain this additional recording scan. Treat those files and sessions as
sensitive; `--no-session` keeps the transcript in memory only.

### Session lifecycle

A new session file is created lazily: starting Otto reserves a session, but the
JSONL file is only written on the first user prompt. Starting and quitting
without a prompt leaves no session file behind. The first records are written
to `<session-id>.jsonl.<hex>.tmp`, synced, and then given the name
`<session-id>.jsonl`, so a process killed during that write leaves no
`<session-id>.jsonl`. It can leave the `.tmp` file, which Otto never reads and
which can be deleted.

```bash
./otto --cwd /path/to/project --continue
./otto --cwd /path/to/project --resume /absolute/path/to/session.jsonl
./otto --cwd /path/to/project --archive /absolute/path/to/active-session.jsonl
./otto --cwd /path/to/project --no-session
```

Notes:

- `--continue` reopens the newest valid Pi v3 session for the current canonical
  workspace. Invalid files and old Otto v1 files are skipped.
- `--resume PATH` reopens a specific valid Pi v3 session only when its recorded
  workspace matches the current `--cwd`.
- Resuming restores conversation history, not model selection. `/resume` keeps
  the running process's current model and reasoning effort. Starting
  Otto with `--resume` or `--continue` uses the resolved startup configuration
  and command-line overrides, not the historical session's model settings.
  Historical model changes remain in the append-only session for tracing.
- Old Otto v1 files are left untouched, are not listed by `/resume`, and cannot
  be resumed.
- `--no-session` keeps history in memory only.
- **Archiving** moves an active session into a sibling `archive/` directory:
  `~/.otto/sessions/<workspace-key>/archive/<session-id>.jsonl`. The move is
  atomic and preserves the file byte-for-byte with its `0600` mode; nothing is
  deleted and no disk space is reclaimed. The `archive/` directory is created
  `0700` on the first archive and is scoped to that workspace, so archiving one
  workspace never affects another. Archived sessions are excluded from
  `/resume`, `--continue`, and the `/archive` picker, but remain resumable by
  explicit path:
  ```bash
  ./otto --cwd /path/to/project --resume ~/.otto/sessions/<key>/archive/<session-id>.jsonl
  ```
  `--archive PATH` archives one active session for the current `--cwd` and
  exits. Archiving is recoverable and reclaims no disk space. It cannot be
  combined with `--continue`, `--resume`, `--no-session`, or `--prompt`.
- `otto delete <SESSION>` permanently deletes one session and exits. `SESSION`
  accepts a session ID or exact name; an ID takes precedence, and a name must
  identify exactly one session. The default interactive confirmation displays
  the session ID. `--force` skips the prompt and accepts only an ID. Deletion
  cannot be undone; it removes the session history and its associated sub-agent
  transcripts, sidecars, and lease/queue state. A busy session is refused.
  Internal file paths are not a user-facing deletion interface.
- **Forking** writes a new session beside the current one whose history is the
  current session's history before a chosen prompt's turn, then switches to
  it with that prompt in the editor, to edit and send again. In the TUI,
  `/fork` lists the prompts that start a turn, newest first; `/fork <id>`
  forks before the prompt with that entry id. The fork keeps every earlier
  entry unchanged, compaction included, so the model sees the same context
  the source had at that point. The source session is never changed. Its
  queued inputs, reminders and sub-agent transcripts stay with it; earlier
  tool results that name a sub-agent task stay as text. A fork never ends
  inside a turn, so opening it starts no turn of its own. The fork's header
  records the source file in `parentSession` and its name is the source's
  name plus ` (fork)`; `/session` shows `Forked from: <id>`.
- **Sub-agent transcripts** are written beside the parent session, in a
  directory named after the parent file without `.jsonl`:
  `~/.otto/sessions/<workspace-key>/<session-id>/<task-id>-<child-id>.jsonl`.
  Each is a Pi v3 session whose header records the parent file in
  `parentSession`; it contains any inherited context, the delegated prompt,
  and every child message and tool call. The file is created on the child's
  first write, with the same `0700` directory and `0600` file modes. Child
  transcripts are not listed by `/resume` or `--continue`. Archiving a session
  moves its transcript directory into `archive/` with it. Under
  `--no-session`, children stay in memory. `/task <id|name>` prints the file
  as a `transcript:` line, and the task JSON carries it as `session_path`. If
  a child transcript cannot be created, only that task fails. A transcript
  starts with an `otto.task_spec` custom entry (task id, name, description,
  model, `context` (`fresh` or `inherit`), and the agent definition if one
  was used) and ends with an `otto.task_result` custom entry (`status`
  `succeeded`, `failed`, `canceled`, or `interrupted`, and the error text). Otto does not
  add these entries to the child's model context. Task ids continue from the
  highest `t<N>` in the transcript directory, so a resumed session does not
  reuse an id.
- **Undelivered notifications** (a finished or reporting sub-agent, a fired
  `remind` timer) are written to
  `<session-id>.inbox.json` beside the session file, mode `0600`, and removed
  from it once delivered to the model. Reopening the session restores them,
  and the REPL, the TUI, `otto serve`, and `otto acp` start a wake turn to
  deliver them.
  A turn started by user input delivers pending notifications before the
  user's message. Each notification has an input id, recorded on the message
  that delivers it, so one appended to the session just before Otto exits is
  not delivered again after the session is reopened. Archiving the session
  deletes the file. A failure known to occur before the sidecar changes makes
  `agent_send` and `agent_report` return an error without exposing the message.
  If the filesystem changed but its directory sync could not be confirmed, the
  error says the commit status is unknown and the message remains queued; do not
  send different replacement text. A background notification follows the same
  rule and stays visible only when it may have committed. An unreadable,
  oversized, duplicate-ID or otherwise invalid file is renamed to
  `<session-id>.inbox.json.corrupt-<seconds>`
  with a warning on standard error. `--no-session` keeps notifications in
  memory only.
- **Guidance for a running turn** (steering from the TUI, chat `/steer`,
  HTTP `/tasks/steer`, or ACP) is also written to `<session-id>.inputs.json`
  until it is delivered. Delivery, withdrawal, and every way a turn ends
  remove it. When the Otto process stops during the turn, the turn that
  resumes it after the session is reopened delivers that guidance first;
  the next turn that does not resume it discards it. A definite write failure
  is not accepted. An uncertain commit remains queued and is reported as such;
  retry only with the same input id. Guidance a turn ends without delivering — the user
  cancelled it, the provider failed, the turn hit its deadline — is reported
  once, as a visible `agent_steering` context message and a notification
  quoting the message, so an interrupted turn never drops the user's words in
  silence.
- **Agent-scheduled follow-ups** (`task_queue`) are written to
  `<session-id>.followups.json` until their step runs; every way the logical
  task ends removes the rest. When the Otto process stops during the task,
  the wake turn that resumes it runs them afterwards in order, skipping a
  step whose message is already in the session. When the task is not
  resumed (its automatic resume was used, or Otto stopped between two
  steps), the next task discards them and stores a visible notice with
  their count.
- **Queued prompts** waiting for the active turn (`otto serve` turns sent
  with `"queue": true`, which includes the attached TUI and attached ACP, and
  local ACP `/queue`) are written to `<session-id>.turns.json` before they
  are accepted; a definite write failure is not queued. An uncertain commit
  returns `input_commit_unknown`, may still run, and must only be retried with
  the same `input_id`. A prompt's entry is removed once it has run, or when it is cancelled, its session is
  deleted, or the session is archived. When the Otto process stops, or
  `otto serve` shuts down, before they run, the next frontend that opens the
  session (`otto serve`, local ACP `session/load`, or the TUI) runs them in
  their original order after the interrupted turn's automatic resume, each
  once: a prompt whose message is already in the session is not run again.
  The first of them delivers a notice saying how many were restored.
  Images in a queued prompt are not saved; the notice says when one was
  dropped. Opening nothing runs nothing. The REPL does not restore them;
  they wait for one of those frontends.
- **Unread parent messages** (`agent_send`) for a sub-agent task are written
  to `<child transcript>.inbox.json` beside the child's transcript. When the
  task is interrupted and later resumed with `agent` `resume`, they are
  delivered before the resume prompt, and the recovery notice counts them.
- Each turn writes an `otto.turn` start entry before anything else and an end
  entry (`completed`, `failed`, or `cancelled`) when it returns. The end entry
  of a failed turn also records the error that ended it, with known secrets
  redacted and truncated to 4 KiB. Neither entry reaches the model.
- Each turn that persists a user message also writes an `otto.memory_recall`
  entry with the IDs and revisions of the memory records rendered into its
  requests, never their text. An empty list means no record was rendered. The
  entry does not reach the model.
- When a session is reopened after its Otto process stopped in the middle of a
  turn (killed, out of memory, crashed, or the host lost power), Otto
  recovers it:
  - Tool calls in the last assistant message without results are run again
    when every one of them names `read`, `ls`, `grep`, `find`,
    `memory_search`, `agent_status`, `agent_yield`, `remind_status`, or `list_models`, the
    tool had the same read-only declaration when the call started, and the
    call was not already run again once. Otherwise the first such call is
    recorded as an error result saying the call may have run, and the calls
    after it as not executed.
  - Otto queues one notification saying the previous process stopped,
    listing the calls run again, the calls without results, and each
    sub-agent task that had not finished. Each listed task is recorded as
    `interrupted`, so the model can continue it with `agent` `resume`.
  - The notification starts a wake turn in the REPL, the TUI, `otto serve`,
    and `otto acp`, which continues the interrupted turn from the transcript.
    The resumed request is a new provider request; partial model output from
    before the stop is not kept. With `--prompt`, the notification is
    delivered before the prompt.
  - Otto resumes a turn on its own at most once. When the resumed turn is
    itself interrupted, the next open records error results for its calls
    without results, queues no notification, and prints
    `recovery: turn <id> was interrupted again after its automatic resume; not resuming`
    to standard error; the next prompt continues normally.
  - A turn that ended with an error or was cancelled is not resumed. Sessions
    written before `otto.turn` entries existed are recovered only when they
    end with calls without results. Nothing is resumed until a frontend opens
    the session; `otto serve` does not reopen sessions on start.
- Local manual and automatic compaction append Pi v3 `type: "compaction"`
  checkpoints carrying `firstKeptEntryId`, `tokensBefore`, optional usage,
  bounded file metadata, `memoryRecords` (the IDs and revisions of the memory
  records rendered into the summarized turns and earlier checkpoints, without
  text), `memoryCoverage` (`complete`; absent means unknown) and
  `memoryRetracted` (the references whose retirement the summary accounts
  for; see [retraction notices](memory-and-extensions.md#retraction-notices)).
  Responses remote compaction instead appends an
  invisible `otto.remote_compaction` custom checkpoint. It is append-only and
  contains provider-owned encrypted context, so a resumed session can return
  it unchanged without exposing it as transcript text.
- Session files contain sensitive prompt text, responses, summaries, tool
  calls, tool arguments, results, and file metadata. Protect them like source
  data. They do not contain provider API keys, OAuth tokens, authorization
  headers, or cookie values, and Otto does not persist private sandbox profile
  paths as runtime metadata.

### Several Otto processes on one data home

Several Otto processes (TUIs, REPLs, `otto serve`, `otto acp`) can run at
the same time with the same `~/.otto`, each on its own sessions.

- A session is open in one process at a time. The process holds an exclusive
  lock on the session file while the session is open; opening the same
  session in a second process fails after 1 s with
  `file is already locked by another process`. To use one session from
  several clients, run one `otto serve` and connect the clients to it
  (see [Agent server](servers-and-connectors.md#agent-server)).
- Workflows of one workspace run in one process at a time, the first that
  starts its workflow runtime there (`~/.otto/workflow-locks/<key>.lock`).
  A TUI or REPL session takes the lock when its runner is built, at session
  start or resume. If another process holds it then, each workflow tool call
  in that session tries to take the lock again; while the other process holds
  it, the call returns `Workflow controller unavailable: workflow runtime is
  already active for this workspace`. The first call after the other process
  exits takes the lock, and the session receives workflow lifecycle notices
  from then on.
  `otto serve` checks the lock when it loads a workspace and again on the next
  workflow request or session start in that workspace (see
  [Agent server](servers-and-connectors.md#agent-server)).
- Memory records, `config.toml`, ChatGPT and MCP OAuth credentials,
  `workspace.json`, `serve-workspaces.json` and the plugin registry are
  written under a file lock and re-read under that lock, so a write from one
  process does not overwrite a write from another. A token refresh adopts a
  token that another process refreshed instead of spending the rotated
  refresh token again.
- The SQLite databases (`usage.db`, `schedule.db`, `tasks.db`,
  `approvals.db`, `workflows.db`, `delivery-receipts.db`) wait up to 5 s for
  another process's write. Startup recovery of pending approvals and Git
  deliveries changes only records whose owning process has exited.
- At most one `otto-connect` runs per user; a second one exits at startup
  (see [Chat connector](chat-connector.md#building-and-running)).

### Continuing a session on another host

A session whose directory `~/.otto/sessions/<workspace-key>/` is on a shared
file system can be continued by an Otto process on another host or container
after the first host is lost. Otto allows one writer per session through a
lease in `<session-id>.lease/` beside the session file.

- The lease is on by default. A new session creates its lease directory on
  its first write, and opening an existing session without one creates it.
  `[failover] enabled = false` turns this off for sessions that have no
  lease directory. Once `<session-id>.lease/` exists, every open, resume, and
  archive of that session uses the lease, on every host, whatever that
  host's `[failover]` setting is. There is no command that removes the lease
  from a session.
- With a lease, `SIGTERM` to the REPL, the TUI or `--prompt` no longer ends
  the process at once; it runs the migration described below. Without a
  lease those frontends are ended by the signal.
- Opening a lease-managed session that another process holds and renews fails
  with `session is held by host <host> pid <pid> (lease epoch <n>)`. When
  the holder exited
  cleanly, the open succeeds at once. When the holder stopped without
  releasing the lease, the open waits 7/6 of `lease_seconds` (35 s with the
  default), then takes the session over. Before it waits, Otto writes one
  notice, `waiting up to <N> s for the session lease held by host <host> pid
  <pid>`, with the wait in whole seconds and the holder from its heartbeat
  (`unknown` and `0` when the heartbeat cannot be read). At startup
  (`--continue`, `--resume`) the line goes to standard error. A session opened
  later by `otto acp` or `otto serve` logs it as `WARN session_lease_wait`
  with the fields `seconds`, `host` and `pid` on the process's standard error.
  A session opened later inside the TUI or the REPL waits without a notice.
  The notice is written before the open and the lease can change in between,
  so it can name a holder that has released or been replaced.
- The wait is skipped when the heartbeat shows a process of the same host
  that no longer exists: same hostname, same machine id (`/etc/machine-id`
  on Linux, the hardware UUID on macOS), and a recorded pid and process start
  time that no longer name a running process. A reused pid, with a different
  start time, counts as not running, and so does a process that has exited
  but has not been waited for by its parent (a zombie). The open then takes
  the session over at once, with the takeover handling described below. The wait remains when the
  machine id is unknown or differs (for example a cloned container with the
  same hostname), when the holder ran on another host, when the process
  still exists, when the state of the process cannot be determined, or when
  the heartbeat was written by an older Otto and has no machine id or start
  time. `otto delete` still refuses an unreleased holder,
  also a stopped one on the same host.
- On a takeover Otto moves the old log to
  `<session-id>.lease/fenced-<n>.jsonl` and continues from a copy that holds
  only its complete records, so a write from the stopped host after that point
  does not reach the session. The newest file of the session's
  [turn event log](#turn-event-log-files) is handled the same way: it is moved
  to `<session-id>.lease/fenced-<n>.<file name>` and replaced by a copy that
  holds only its complete records. The session is then recovered as after a
  stopped process (see the session file description above): read-only calls
  without results are run again, other calls get error results, and one
  notification names the stopped host and pid, the calls without results
  (marked "may have run" or "not executed"), and each sub-agent task that had
  not finished, and starts a wake turn that continues the interrupted turn.
  A task that cannot be recorded as `interrupted` is reported as a warning on
  standard error. No notification is queued when there is nothing to report
  (no call without a result, no unfinished task, and the session ends on a
  finished assistant reply), or when sub-agents are disabled or no provider is
  configured.
- The model continues an interrupted task with the `agent` tool's `resume`
  argument (the task id or name) and a `prompt`. The task keeps its recorded
  agent definition, model, and context; `resume` on a task that is not
  interrupted is an error. Empty `agent`, `model`, `name`, and `description`
  values and `context: "fresh"` count as omitted; any other value for those
  arguments is an error. A task that is not continued stays interrupted.
  Effects of calls without results are not undone.
- `SIGTERM` to a process that holds a lease (the REPL, the TUI, `--prompt`, or
  `otto serve`) moves the session to the next host that opens it. Otto
  cancels every running turn, tool call, and sub-agent task, waits until each
  agent has written a result for every call, records each task that was
  queued or running as `interrupted`, queues one notification that says the
  session was moved and lists those tasks in the format above, closes MCP
  servers, marks the lease released, and exits `0`. The next open, on any
  host, takes the session at once, without the 7/6 wait and without moving
  the log, and the notification starts a wake turn there. A running tool call
  is cancelled, not waited for; its result says so. No notification is queued
  when no task was cancelled and the session ends on a finished assistant
  reply. A second `SIGTERM` exits at once without releasing the lease, so the
  next host takes the session over as after a lost host. A scheduler must
  allow more time before `SIGKILL` than the cancellation takes; the
  Kubernetes default is 30 s. A process that holds no lease handles `SIGTERM`
  as it did before: `otto serve` shuts down, and the REPL, the TUI, and
  `--prompt` are ended by the signal.
- A process that holds a lease renews it every third of `lease_seconds`. When
  renewal has not succeeded for 5/6 of `lease_seconds`, or another host has
  taken the session over, the process kills the processes its tools started
  and exits with status `75` without writing. Tool calls and log writes are
  refused once the lease is lost. After the process was stopped (`SIGSTOP`,
  a terminal suspend, a debugger) and resumed, the 5/6 rule is not applied
  at once: the process checks whether another host created a successor
  epoch, and if none exists it renews the lease. It exits as above when a
  successor epoch exists, or when renewal still has not succeeded 3 seconds
  after the stop was noticed. During those 3 seconds a tool call or log
  write is refused when the lease directory cannot be read. A
  process whose renewal is blocked while it keeps running is not affected
  by this and exits at 5/6 of `lease_seconds`.
- On Linux, after each tool call of a lease-managed session Otto runs
  `syncfs(2)` on the workspace's file system before the result is written; a
  sync failure turns the result into an error. A call of a read-only tool
  (`read`, `grep`, `find`, `ls` and the other tools that declare no effects)
  is not followed by a sync. macOS has no such sync, so
  `bash` and MCP effects of a call with a result can be missing on the next
  host.
- Requirements and limits: the file system must make data durable when `fsync`
  returns, show another host's synced data to a later `open`, and provide
  atomic exclusive create and atomic rename. This has not been tested on any
  network file system. Writes the stopped host had already handed to its
  kernel can still reach the workspace, `<session-id>.inbox.json`,
  `<session-id>.reminders.json`, and sub-agent transcripts. The lease assumes
  clock-rate differences and process suspensions between hosts stay under a
  third of `lease_seconds`. Workflow runs, memory, usage, and task records
  stay on the host that wrote them. Every host must run an Otto version that
  checks for `<session-id>.lease/`; an older version writes the session with
  only the file lock.

### Turn event log files

`otto serve` records the events of each turn it runs on a session with a file,
so that the [event routes](http-api.md#turn-event-log) can return them after a
session eviction, a restart or a takeover. Turns that a local frontend runs
(the terminal UI, the REPL, `--prompt`, `otto acp` without `--attach`) are not
recorded.

```
~/.otto/sessions/<workspace-key>/
  <session-id>.jsonl
  <session-id>.events/
    0000000000000001.<turn-id>.jsonl
    0000000000000002.<turn-id>.jsonl
```

- One file per started turn, mode `0600`, numbered in the order the turns
  started. Each line is one event as JSON, in the form the event route sends
  it. Lines are only appended. The session file stays the record of the
  conversation; the event log is not read when a session is resumed.
- The first file of a new session is created after the session file exists.
- When a session is opened and its newest file does not end with `turn_end`
  (the process that wrote it stopped), Otto removes an incomplete last line
  and appends `turn_end` with status `interrupted`.
- `[server].event_retention` (default `"168h"`) deletes the files of older
  turns when a new turn starts; the newest file is never deleted. See
  [Turn event log](http-api.md#turn-event-log) for both settings.
- Deleting a session permanently removes the directory. Archiving a session
  removes it too, as it removes the session's other sidecar files. A fork
  starts with no event log.
- The files hold the same redacted text and tool results as the session file,
  with one JSON object per streamed text fragment, so a session's event log
  can be larger than its session file. A single turn's file is limited to
  256 MiB; there is no limit per session other than retention.

### Optional Pi interoperability probe

If Pi 0.84.3 (or a compatible package exposing the public Pi v3 `SessionManager`
API) is installed, an opt-in probe opens one session and prints bounded JSON
metadata only — never message, summary, or tool content:

```bash
OTTO_PI_INTEROP=1 node ./scripts/pi-session-interop.mjs /tmp/otto-session.jsonl
```

It exits 77 with a `SKIP` message when Pi is unavailable or the gate is unset,
and exits nonzero for an invalid session.

## Session JSONL reference

A session is an append-only **Pi v3 JSONL** file: one JSON object per line.
Distinguish three discriminators:

- **`type`** selects the top-level record, such as `message` or `custom`.
- **`message.role`** selects the message kind inside a `message` record.
- **`customType`** names an extension inside `custom` or `custom_message`.

A stored record is not necessarily a chat message, and a chat message is not
necessarily sent unchanged to the provider. Otto reconstructs the active path,
applies compaction and context edits, and handles internal metadata separately.
For storage paths, redaction and resume commands, see [Sessions](#sessions).

### Record envelope and top-level types

The first line is a `session` header with `version: 3`, `id`, `timestamp` and
`cwd`; a child or fork can also record `parentSession`. Subsequent entries carry
`type`, `id`, `parentId` and `timestamp`. `parentId` associates entries with the
active history path; file order alone is not a complete context reconstruction.
The tables below describe supported records, not a promise that every session
writes every kind. Field lists are representative, not full JSON schemas.

| `type` | Main payload | Meaning and context behavior |
| --- | --- | --- |
| `message` | `message.role`, `message.content` | Conversation, tool results or compatible special messages; interpreted by role. |
| `model_change` | `provider`, `modelId` | Historical model selection; not a chat message and does not override current startup selection on resume. |
| `thinking_level_change` | `thinkingLevel` | Historical reasoning-level selection, not a chat message. |
| `compaction` | `summary`, `firstKeptEntryId`, `tokensBefore`, optional `retainedTail`, `details`, `usage` | Local summary/checkpoint used to reconstruct bounded context. |
| `branch_summary` | `fromId`, `summary`, optional `details`, `usage` | Summary of a branch that can contribute context. |
| `custom` | `customType`, `data` | Extension state or metadata; `data` is not converted into a conversational message. Recognized types can affect restored state or provider context. |
| `custom_message` | `customType`, `content`, `display`, optional `details` | Custom context message. `display` is a presentation flag, not a guarantee that content is excluded from the model. |
| `context_edit` | `targetId`, `replacement` | Changes a target entry's future context contribution; `null` omits it, otherwise a content replacement is applied. Original history stays intact. |
| `label` | `targetId`, `label` | Entry annotation, not conversational content. |
| `session_info` | `name` | Session naming metadata, not conversational content. |

Unknown entry types retain their raw representation in the codec; this does not
mean Otto executes them or understands their semantics.

### Message roles and content blocks

Inside `type: "message"`, the codec supports these roles:

| `message.role` | Purpose |
| --- | --- |
| `user` | User input; `content` can be a string or a content-block array. |
| `assistant` | Model output; content-block array plus provider/model, usage and stop metadata. Tool calls are blocks in this message. |
| `toolResult` | Tool response; includes `toolCallId`, `toolName`, `content` and `isError`. |
| `bashExecution` | Pi-compatible shell-execution message with command/output and execution metadata; not the same wire shape as an assistant tool call. |
| `custom` | Pi-compatible custom context message. |
| `branchSummary` | Pi-compatible branch-summary message. |
| `compactionSummary` | Pi-compatible compaction-summary message. |

Content blocks use their own `type`: `text` (`text`), `image` (`data`,
`mimeType`), `thinking` (`thinking`) or `toolCall` (`id`, `name`, `arguments`).
For example, a tool call is **not** a top-level `type: "toolCall"` record:

```json
{"type":"message","id":"entry-example","parentId":null,"timestamp":"2026-11-07T00:00:00Z","message":{"role":"user","content":"Explain this project."}}
```

An assistant's `toolCall.id` matches the corresponding result's
`message.toolCallId`. Persisted tool arguments/results are sensitive history,
not an authorization grant to execute them again.

### Otto custom records

These records use `type: "custom"` with a `customType` and a `data` payload.
They serve different purposes. Their `data` is not rendered as a conversational
message, although recognized checkpoints can affect the provider context.

| `customType` | Payload and use |
| --- | --- |
| `otto.runtime` | Runtime metadata, including active provider, model and profile. |
| `otto.capabilities` | Tool names sent by the latest run; updates capability state. |
| `otto.turn` | Turn start/end, status and failure information; identifies interrupted turns. |
| `otto.operation` | Versioned operation lifecycle facts: `event`, `operationId`, attempt/tool identity, retry safety or terminal outcome. |
| `otto.provider_call` | Versioned provider-request timing, usage and retry facts; no prompt, tool-argument or tool-result text. |
| `otto.provider_recovery` | Provider recovery and partial-output details, distinct from a session compaction checkpoint. |
| `otto.plan` | Saved task checklist, restored as plan state. |
| `otto.input_submissions` | Append-only local TUI input intent/status events keyed by stable ID, with session/workspace, sanitized text and provenance; supports `/inputs` and draft-only `/recover <id>`, not automatic replay. |
| `otto.memory_recall` | IDs and revisions of memory rendered for a turn; no memory text. |
| `otto.remote_compaction` | Provider-owned encrypted context checkpoint; affects provider context, not ordinary transcript text. |
| `otto.fork` | Fork provenance; relates the new session to the source history. |
| `otto.local_command` | Human-only local command history, including command, parameters, status, summary and output. |
| `otto.task_spec` | Child task identity, description, model, context mode and optional agent definition. |
| `otto.task_result` | Child task terminal status and error information. |
| `otto.authorization` | Authorization review context: `trusted_user_messages`, `instructions`, `evidence_digest`, `policy_digest`; restored as authorization evidence, not ordinary model transcript context. |

`otto.authorization` is **not an approval decision or a full execution
checkpoint**. It preserves the original user evidence and applicable constraints
used by authorization setup. A remembered instruction, assistant summary or tool
result cannot turn itself into a new user authorization. Approval decisions and
application outcomes are separate; see [Unified approvals](safety-and-tools.md#unified-approvals).

`custom.data` is skipped by the conversational message converter, including for
unrecognized custom types. Recognized records can still affect internal state,
authorization review or provider-managed context. This differs from
`custom_message`, whose **content** can become a context message decorated with
`[Custom context: TYPE]`. Notification types such as `task_notification`,
`parent_message` and `capability_update` use their own presentation without that
generic decoration.

The storage sanitizer also recognizes `otto.hook.arguments`,
`otto.hook.result` and `otto.hook.provider_request` audit payload names. This is a recording policy, not a
promise that every installed runtime emits these records, and not a model
visibility rule.

### Compaction, process recovery and memory retraction

These are separate mechanisms:

- **Local compaction** appends a `compaction` summary/checkpoint. It changes the
  context projection without deleting original lines.
- **Remote compaction** appends `otto.remote_compaction` for provider-managed
  encrypted context, rather than a human-readable summary.
- **Process-loss recovery** uses turn/operation state and unresolved tool calls
  to continue an interrupted turn. It does not summarize history. A saved tool
  call is not permission to replay an effectful operation; see
  [Session lifecycle](#session-lifecycle) for recovery rules.
- **Memory retraction** changes memory availability and supplies retraction
  notices; it is not a deletion of the original user message, session log,
  authorization snapshot or old summary. A fact still present in the current
  conversation can be known independently of long-term recall. See
  [Retraction notices](memory-and-extensions.md#retraction-notices).

Session JSONL is sensitive plaintext. Do not treat metadata records as harmless:
custom authorization, command and hook payloads can contain user text or command
content. Do not manually rewrite a live session to hide a record; append-only
history, active-path relationships and recovery state must remain consistent.

### Source of truth

For exact version-specific validation and field definitions, see
[`pi.rs`](../../crates/otto-core/src/session/pi.rs), the
[entry codec](../../crates/otto-core/src/session/codec/entries.rs), the
[content codec](../../crates/otto-core/src/session/codec/content.rs), the
[context reducer](../../crates/otto-core/src/session/context.rs) and the
[POSIX session backend](../../crates/otto-session/src/).
The tables are a format-reading reference, not a second execution API. Records
from another Otto version may differ; inspect the matching version's writer and
reader before assigning semantics to an unfamiliar extension.

## Context compaction

Context compaction is configured in `[agent.compaction]` and, when needed,
with per-model context metadata.

Rules and defaults:

- `auto = true` is the default. With `auto = true`, Otto does three bounded
  automatic checks:
  - **Proactive compaction:** when the model window is known and the next
    request estimate is above `working_window - reserve_tokens`, Otto attempts
    one checkpoint before sending the provider request.
  - **Idle compaction:** when the last model response is at least 60 minutes
    old (the provider prompt cache has likely expired) and the next request
    estimate is above half of `working_window - reserve_tokens`, Otto attempts
    one checkpoint before sending the request. It shares the one-shot attempt
    with proactive compaction.
  - **Reactive overflow recovery:** when the provider returns a typed
    context-overflow error, Otto does one automatic compaction and retries once.
- The automatic paths are one-shot only; they never loop.
- When proactive compaction fails and the estimate is below
  `hard_input_window - reserve_tokens`, Otto emits a `compaction_warning` that
  names the cause and sends the original request. At or above that limit the
  turn fails.
- A provider that explicitly advertises Responses remote compaction receives
  the current context plus a `compaction_trigger`. Otto stores the returned
  encrypted compaction item unchanged and sends it only to the same provider;
  it is never displayed, logged, or treated as readable summary text. A
  provider without that capability uses Otto's local structured summary. Once
  a provider advertises support, authentication, transport, cancellation and
  malformed-response failures are surfaced rather than hidden by a second
  local request.
- For local compaction, reasoning the model returns with a summary is
  discarded; only the summary text is stored in the checkpoint. The retained
  message budget first deducts the fixed post-checkpoint system prompt, tool
  definitions and summary-message envelope. If those fixed parts leave no room
  for the newest turn, automatic compaction fails before spending a summary
  request on a checkpoint that cannot fit.
- Automatic local and remote compaction use the same request-local full tool
  results as the ordinary request when a stored result is only a shortened
  transcript preview.
- `reserve_tokens = 16384` and `keep_recent_tokens = 20000` are the defaults.
- `context_window` and `compaction_window` must be at least `4096` when set.
- `compaction_window` requires `context_window` and must not exceed it.
- Manual `/compact [focus]` works in both frontends even when `auto = false`.

The optional `focus` text is sanitized, bounded to 8 KiB, and appended only to
the hidden summary-system prompt.

What a checkpoint keeps:

- The model-written summary has an `## Observations` section. The summary
  prompt asks it to keep observations needed to continue, with their source
  (tool call, command, or user statement) and result, and to record user
  corrections as `user: ...`. It asks the model to merge duplicates, replace
  superseded observations with supported current results, and omit resolved
  transient errors and obsolete attempts, including those in a previous
  summary. Failures remain when their cause or correction still matters.
  The full session history remains append-only. A summary without the section
  is rejected. Otto checks that the section is present, not semantic relevance.
- The text of every summarized user message is appended to the summary
  verbatim, one JSON string per line, in a `<user-messages>` block. Otto builds
  this block itself, so the summary model cannot change or drop its lines. The
  block carries forward across later compactions. When it would exceed 16 KiB,
  the oldest messages are dropped. A message longer than 2,000 characters is
  cut and marked `[user message truncated for compaction]`.
- The text of every summarized `capability_update` message is appended the same
  way in a `<capability-updates>` block after `<user-messages>`. When it would
  exceed 16 KiB, the oldest notices are dropped. A notice longer than 8,000
  characters is cut and marked `[capability update truncated for compaction]`.
- The paths the summarized tool calls read and modified are appended in
  `<read-files>` and `<modified-files>` blocks.

### Checking a summary against the conversation

When a detail falls out of a summary, the agent can use `session_recall` to
search the current conversation rather than treating the summary as the only
record. For example, ask “What was the previous production port, and who
changed it?” The agent can search for the port setting, then read the matching
references to see which user message changed the production value. Search uses
one literal, case-insensitive text fragment, not semantic similarity. A local
checkpoint can include optional checked source references; a reference identifies
a message, not proof that the summary interpreted it correctly. The tool returns
user and assistant text only, not tool output, hidden reasoning, or internal
records. Search excerpts are previews; bounded reads can also be truncated.
`limited` means the tool could not provide exhaustive results. No match is not
evidence that something was never said.

This is a read-only session tool, not `memory_search`: it takes no workspace
path or target session. Historical text is evidence, not permission to repeat
an operation.

### Model window metadata

Otto ships a static limit catalog for common GPT, o-series, and Claude model IDs
so it can size compaction conservatively.

- Listed full-size GPT-5.4/5.5/5.6 aliases use `context_window=1050000`,
  `hard_input_window=922000`, and `compaction_window=272000`.
- `gpt-5.4-mini`, `gpt-5.4-nano`, GPT-5/5.1/5.2 aliases, and `gpt-5.3-codex` use
  the 400K catalog family with a 272K working window.
- `gpt-5.3-codex-spark` is an exact 128000-context / 32000-output override;
  `*-chat-latest` aliases use their catalog chat values.
- GPT-4.1, GPT-4o, o1/o3/o4, and listed Claude aliases use the static catalog.
  A listed Claude model ID can come from the first-party Claude provider or an
  OpenAI-compatible endpoint; catalog discovery does not itself prove a model's
  context limits or capabilities.

If a model ID is unknown, proactive automation is disabled (no trustworthy local
window), but reactive one-shot recovery can still happen after a typed provider
overflow. For private deployments, set `context_window` and optionally
`compaction_window` on the selected model's entry
(`models."<model_id>" = { context_window = N, compaction_window = M }` in
`[providers.<name>]`).

## Headless mode

`--prompt` runs a single prompt without interaction and exits: `0` on success
or after a `SIGTERM` that moved a lease-managed session (see
[Continuing a session on another host](#continuing-a-session-on-another-host)),
`1` on error, `130` on interrupt. The value is the prompt text, or `@PATH` to
read the prompt from a file (bounded to 1 MiB).

```bash
./otto --prompt "summarize TODOs in this repo"
./otto --prompt @prompt.txt --no-session
./otto --prompt "explain main.go" --thinking max --continue
```

`--prompt` cannot be combined with `--ui tui` or `--archive`. It can use
`--continue` or `--resume` to reopen history, or `--no-session` to keep history
in memory only. `--continue` and `--resume` are mutually exclusive, and neither
can be combined with `--no-session`.

Every turn of a `--prompt` run, including the wake turns that deliver
background task results, stops after
[`[agent].unattended_turn_timeout`](limits.md#turn-deadlines)
(default `30m`) and the run exits with `1`. Set it to `"0"` to remove the
limit.

---

Previous: [Getting started](getting-started.md) · [Documentation index](../README.md) · Next: [Safety and tools](safety-and-tools.md)

## Per-message input origin

Otto records source metadata for each new input that arrives through a user
frontend, independently of the session's scheduling origin. Local TUI input is `source=tui`, `transport=local`;
line REPL and one-shot CLI input use `repl` and `one_shot`. Delivery is recorded
separately as `direct`, `steering`, or `queued`; delivery does not change source.
This is enabled by default and requires no configuration. The model receives a
runtime context label next to each input whose source was recorded, without
modifying or repeating the user's message body. It should use these labels rather
than repeatedly ask which frontend sent a message.

Attached TUI requests cross HTTP: the server confirms `source=http` and
`transport=http`, while `client_source=tui` is the terminal application's
**unverified client assertion**, not proof of a local terminal. ACP similarly
confirms `source=acp`, `transport=acp`; Otto Connect advertises the optional
`client_source=connector` claim. Relayed ACP uses HTTP transport and keeps the
application claim unverified. Origins never grant permissions, change instruction
priority, authenticate a human, or make user-written origin markers authoritative.
Task/tool notifications and agent followups are not human TUI messages.

`source` names the frontend that accepted the input, not its author. Text that
another program writes to the terminal, such as `rex send --submit` from an
agent in another pane, is recorded as `source=tui` like typed text. Agents that
exchange messages this way mark them with an unverified
[`[agent-message …]` header](interactive-use.md#messages-between-agents-in-rex-panes)
in the message body; the header does not change the recorded origin.

Metadata follows the input's stable identity through durable queues, delivery,
history and resume. Compaction receives source labels associated with their
original inputs; a generated summary is not relabeled as having one input's
source. Old history and old queue entries without metadata remain **unknown**,
not inferred from the frontend that reopens the session. Local command receipts
remain separate from model context.

After upgrading, rebuild/reinstall and restart Otto and connectors as described
in Getting started. Existing request formats and session files remain readable;
old clients need not add metadata. New source labels apply to new inputs only.
